// SPDX-License-Identifier: MIT

use std::{borrow::Cow, collections::BTreeMap};

use rune::{El, col, el, row, text};
use serde_json::{Map, Value};

const CATALOG: &str = "https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json";
const LEGACY_CATALOG: &str = "https://a2ui.org/specification/v0_9/basic_catalog.json";
const MAX_BYTES: usize = 256 * 1024;
const MAX_MESSAGES: usize = 256;
const MAX_SURFACES: usize = 16;
const MAX_COMPONENTS: usize = 256;
const MAX_DEPTH: usize = 24;
const MAX_EXPANSION: usize = 512;
const MAX_TEXT: usize = 128 * 1024;

// Frozen from genui 0.10.4 BasicCatalogItems.asNoAssetCatalog(), locked with
// a2ui_core 0.1.1. Button/Modal remain recognizable but cannot be instantiated:
// their actions require capabilities that generated chat content must not have.
const CATALOG_ITEMS: &[&str] = &[
    "Button",
    "Card",
    "CheckBox",
    "ChoicePicker",
    "Column",
    "DateTimeInput",
    "Divider",
    "Icon",
    "List",
    "Modal",
    "Row",
    "Slider",
    "Tabs",
    "Text",
    "TextField",
];

type Object = Map<String, Value>;

struct Surface {
    id: String,
    active: bool,
    components: BTreeMap<String, Value>,
    data: Value,
}

enum Part<'a> {
    Prose(&'a str),
    Surface(usize),
}

struct Turn<'a> {
    parts: Vec<Part<'a>>,
    surfaces: Vec<Surface>,
    messages: usize,
}

/// Only completed assistant turns reach this boundary. Parsing and construction
/// are atomic: the caller keeps its readable text view if any attempted surface
/// is malformed or unsupported. No surface can register handlers or load data.
pub(super) fn render(t: &crate::theme::Theme, raw: &str) -> Option<El> {
    let turn = Turn::parse(raw)?;
    if turn.messages == 0 {
        return None;
    }
    let mut budget = Budget {
        nodes: MAX_EXPANSION,
        text: MAX_TEXT,
    };
    let mut surfaces = Vec::with_capacity(turn.surfaces.len());
    for surface in &turn.surfaces {
        if !surface.active {
            surfaces.push(None);
            continue;
        }
        let body = surface.build(t, "root", "", &mut Vec::new(), &mut budget)?;
        surfaces.push(Some(
            col()
                .w_full()
                .min_w(0.0)
                .padding(12.0)
                .gap(8.0)
                .fill(t.surface)
                .radius(12.0)
                .border(1.0, t.border)
                .role("group")
                .child(body),
        ));
    }
    let mut view = col().w_full().min_w(0.0).gap(8.0);
    for (index, part) in turn.parts.into_iter().enumerate() {
        match part {
            Part::Prose(value) if !value.trim().is_empty() => {
                let value = anima_runtime::display::strip_markers(value);
                if !value.trim().is_empty() {
                    view = view.child(
                        document(t, value, "body", 0, &mut budget)?
                            .key(format!("surface-prose-{index}")),
                    );
                }
            }
            Part::Surface(index) => {
                if let Some(surface) = surfaces[index].take() {
                    view = view.child(surface.key(format!("generated-surface-{index}")));
                }
            }
            Part::Prose(_) => {}
        }
    }
    Some(view)
}

impl<'a> Turn<'a> {
    fn parse(raw: &'a str) -> Option<Self> {
        if raw.len() > MAX_BYTES {
            return None;
        }
        let mut turn = Self {
            parts: Vec::new(),
            surfaces: Vec::new(),
            messages: 0,
        };
        let mut cursor = 0;
        let mut prose = 0;
        while cursor < raw.len() {
            let tail = &raw[cursor..];
            if tail.starts_with("```") || tail.starts_with("~~~") {
                let (body_start, body_end, end, language) = fence(raw, cursor)?;
                if matches!(language, "" | "json" | "a2ui")
                    && let Some(messages) = decode(&raw[body_start..body_end])?
                {
                    turn.parts.push(Part::Prose(&raw[prose..cursor]));
                    for message in messages {
                        turn.apply(message)?;
                    }
                    prose = end;
                }
                cursor = end;
                continue;
            }
            // Inline code is an example, not permission to create a surface.
            if tail.starts_with('`') {
                let count = tail.bytes().take_while(|b| *b == b'`').count();
                let marker = &tail[..count];
                cursor += count;
                if let Some(end) = raw[cursor..].find(marker) {
                    cursor += end + count;
                } else {
                    break;
                }
                continue;
            }
            if tail.starts_with('{') || tail.starts_with('[') {
                let Some(end) = balanced_end(raw, cursor) else {
                    if attempted(tail) {
                        return None;
                    }
                    break;
                };
                if let Some(messages) = decode(&raw[cursor..end])? {
                    turn.parts.push(Part::Prose(&raw[prose..cursor]));
                    for message in messages {
                        turn.apply(message)?;
                    }
                    prose = end;
                }
                cursor = end;
                continue;
            }
            cursor += tail.chars().next()?.len_utf8();
        }
        turn.parts.push(Part::Prose(&raw[prose..]));
        Some(turn)
    }

    fn apply(&mut self, message: Value) -> Option<()> {
        self.messages += 1;
        if self.messages > MAX_MESSAGES {
            return None;
        }
        let Value::Object(mut message) = message else {
            return None;
        };
        if message.remove("version")?.as_str()? != "v0.9" || message.len() != 1 {
            return None;
        }
        let (operation, body) = message.into_iter().next()?;
        let Value::Object(mut body) = body else {
            return None;
        };
        let id = identifier(body.get("surfaceId")?)?;
        if operation == "createSurface" {
            only(&body, &["surfaceId", "catalogId", "sendDataModel"])?;
            let catalog = body.get("catalogId")?.as_str()?;
            if !matches!(catalog, CATALOG | LEGACY_CATALOG) {
                return None;
            }
            if body
                .get("sendDataModel")
                .is_some_and(|value| !value.is_boolean())
            {
                return None;
            }
            if self.surfaces.iter().any(|s| s.active && s.id == id) {
                return Some(());
            }
            if self.surfaces.len() >= MAX_SURFACES {
                return None;
            }
            self.parts.push(Part::Surface(self.surfaces.len()));
            self.surfaces.push(Surface {
                id: id.to_owned(),
                active: true,
                components: BTreeMap::new(),
                data: Value::Object(Map::new()),
            });
            return Some(());
        }
        let surface = self.surfaces.iter_mut().find(|s| s.active && s.id == id)?;
        match operation.as_str() {
            "updateComponents" => {
                only(&body, &["surfaceId", "components"])?;
                let Value::Array(components) = body.remove("components")? else {
                    return None;
                };
                if components.is_empty() || components.len() > MAX_COMPONENTS {
                    return None;
                }
                for component in components {
                    let object = component.as_object()?;
                    let id = identifier(object.get("id")?)?.to_owned();
                    validate_component(object)?;
                    surface.components.insert(id, component);
                    if surface.components.len() > MAX_COMPONENTS {
                        return None;
                    }
                }
                Some(())
            }
            "updateDataModel" => {
                only(&body, &["surfaceId", "path", "value"])?;
                let path = match body.get("path") {
                    Some(path) => path.as_str()?,
                    None => "/",
                };
                let path = path_segments(path)?;
                set_data(
                    &mut surface.data,
                    &path,
                    body.remove("value").unwrap_or(Value::Null),
                )
            }
            "deleteSurface" => {
                only(&body, &["surfaceId"])?;
                surface.active = false;
                Some(())
            }
            _ => None,
        }
    }
}

fn attempted(raw: &str) -> bool {
    [
        "\"version\"",
        "\"createSurface\"",
        "\"updateComponents\"",
        "\"updateDataModel\"",
        "\"deleteSurface\"",
    ]
    .iter()
    .any(|key| raw.contains(key))
}

/// Decode only actual protocol messages. Ordinary JSON, including code examples,
/// stays byte-for-byte in the prose rather than being silently normalized away.
fn decode(raw: &str) -> Option<Option<Vec<Value>>> {
    let mut messages = Vec::new();
    let mut ordinary = false;
    let stream = serde_json::Deserializer::from_str(raw).into_iter::<Value>();
    for value in stream {
        let value = match value {
            Ok(value) => value,
            Err(_) if attempted(raw) => return None,
            Err(_) => return Some(None),
        };
        let values = match value {
            Value::Array(values) => values,
            value => vec![value],
        };
        for value in values {
            let is_message = value.as_object().is_some_and(|object| {
                object.keys().any(|key| {
                    matches!(
                        key.as_str(),
                        "version"
                            | "createSurface"
                            | "updateComponents"
                            | "updateDataModel"
                            | "deleteSurface"
                    )
                })
            });
            if is_message {
                messages.push(value);
            } else {
                ordinary = true;
            }
            if messages.len() > MAX_MESSAGES {
                return None;
            }
        }
    }
    if messages.is_empty() {
        Some(None)
    } else if ordinary {
        None
    } else {
        Some(Some(messages))
    }
}

fn balanced_end(raw: &str, start: usize) -> Option<usize> {
    let mut stack = Vec::new();
    let mut quoted = false;
    let mut escaped = false;
    for (offset, byte) in raw.as_bytes()[start..].iter().copied().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => {
                if stack.len() >= 128 {
                    return None;
                }
                stack.push(byte);
            }
            b'}' | b']' => {
                let expected = if byte == b'}' { b'{' } else { b'[' };
                if stack.pop()? != expected {
                    return None;
                }
                if stack.is_empty() {
                    return Some(start + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn fence(raw: &str, start: usize) -> Option<(usize, usize, usize, &str)> {
    let tail = &raw[start..];
    let marker = tail.as_bytes()[0];
    let count = tail.bytes().take_while(|b| *b == marker).count();
    let newline = tail.find('\n')?;
    let language = tail[count..newline].trim();
    let body = start + newline + 1;
    let mut offset = body;
    for line in raw[body..].split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.bytes().take_while(|b| *b == marker).count() >= count
            && trimmed.bytes().all(|b| b == marker)
        {
            return Some((body, offset, offset + line.len(), language));
        }
        offset += line.len();
    }
    None
}

fn identifier(value: &Value) -> Option<&str> {
    let value = value.as_str()?;
    (!value.trim().is_empty() && value.len() <= 256).then_some(value)
}

fn only(object: &Object, allowed: &[&str]) -> Option<()> {
    object
        .keys()
        .all(|key| allowed.contains(&key.as_str()))
        .then_some(())
}

fn validate_component(component: &Object) -> Option<()> {
    identifier(component.get("id")?)?;
    let kind = component.get("component")?.as_str()?;
    if !CATALOG_ITEMS.contains(&kind) {
        return None;
    }
    let properties: &[&str] = match kind {
        "Text" => &["text", "variant"],
        "Column" | "Row" => &["children", "justify", "align"],
        "List" => &["children", "direction", "align"],
        "Card" => &["child"],
        "Divider" => &["axis"],
        "Icon" => &["name"],
        "CheckBox" => &["label", "value"],
        "ChoicePicker" => &[
            "label",
            "options",
            "value",
            "variant",
            "displayStyle",
            "filterable",
        ],
        "Slider" => &["label", "value", "min", "max"],
        "DateTimeInput" => &["label", "value", "variant", "min", "max"],
        "TextField" => &["label", "value", "variant"],
        "Tabs" => &["tabs", "activeTab"],
        // No action dispatcher, navigation, function evaluator or resource loader
        // exists here. The caller's text fallback retains the label and intent.
        "Button" | "Modal" => return None,
        _ => return None,
    };
    component
        .keys()
        .all(|key| {
            matches!(key.as_str(), "id" | "component" | "weight")
                || properties.contains(&key.as_str())
        })
        .then_some(())?;
    match kind {
        "Text" => dynamic(component.get("text")?)?,
        "Card" => {
            identifier(component.get("child")?)?;
        }
        "Icon" => dynamic(component.get("name")?)?,
        "CheckBox" => {
            dynamic(component.get("label")?)?;
            dynamic(component.get("value")?)?;
        }
        "ChoicePicker" => {
            component.get("options")?;
            dynamic(component.get("value")?)?;
        }
        "Slider" | "DateTimeInput" => dynamic(component.get("value")?)?,
        "Column" | "Row" | "List" => {
            component.get("children")?;
        }
        "Tabs" => {
            component.get("tabs")?.as_array()?;
        }
        _ => {}
    }
    if let Some(weight) = component.get("weight") {
        let weight = weight.as_f64()?;
        if !weight.is_finite() || weight < 0.0 {
            return None;
        }
    }
    Some(())
}

fn dynamic(value: &Value) -> Option<()> {
    if let Value::Object(object) = value {
        only(object, &["path"])?;
        path_segments(object.get("path")?.as_str()?)?;
    }
    Some(())
}

struct Budget {
    nodes: usize,
    text: usize,
}

impl Budget {
    fn node(&mut self) -> Option<()> {
        self.nodes = self.nodes.checked_sub(1)?;
        Some(())
    }

    fn words(&mut self, value: &str) -> Option<()> {
        self.text = self.text.checked_sub(value.len())?;
        Some(())
    }
}

impl Surface {
    fn resolve<'a>(&'a self, value: &'a Value, scope: &str) -> Option<&'a Value> {
        match value {
            Value::Object(object) => {
                only(object, &["path"])?;
                let path = object.get("path")?.as_str()?;
                self.data.pointer(&binding_path(scope, path)?)
            }
            value => Some(value),
        }
    }

    fn string<'a>(&'a self, object: &'a Object, key: &str, scope: &str) -> Option<&'a str> {
        self.resolve(object.get(key)?, scope)?.as_str()
    }

    fn build<'a>(
        &'a self,
        t: &crate::theme::Theme,
        id: &'a str,
        scope: &str,
        ancestors: &mut Vec<&'a str>,
        budget: &mut Budget,
    ) -> Option<El> {
        budget.node()?;
        if ancestors.len() >= MAX_DEPTH || ancestors.contains(&id) {
            return None;
        }
        let component = self.components.get(id)?.as_object()?;
        ancestors.push(id);
        let kind = component.get("component")?.as_str()?;
        let built = match kind {
            "Text" => {
                let value = self.string(component, "text", scope)?;
                let variant = enumeration(
                    component,
                    "variant",
                    &["body", "h1", "h2", "h3", "h4", "h5", "caption"],
                    "body",
                )?;
                document(t, Cow::Borrowed(value), variant, ancestors.len(), budget)?
            }
            "Column" | "Row" | "List" => {
                let horizontal = kind == "Row"
                    || (kind == "List"
                        && enumeration(
                            component,
                            "direction",
                            &["vertical", "horizontal"],
                            "vertical",
                        )? == "horizontal");
                let mut view = if horizontal {
                    row().gap(16.0).flex_wrap()
                } else {
                    col().gap(8.0)
                }
                .w_full()
                .min_w(0.0);
                view = alignment(view, component)?;
                let children = component.get("children")?;
                if let Some(children) = children.as_array() {
                    for child in children {
                        view = view.child(self.build(
                            t,
                            identifier(child)?,
                            scope,
                            ancestors,
                            budget,
                        )?);
                    }
                } else {
                    let template = children.as_object()?;
                    only(template, &["componentId", "path"])?;
                    let child = identifier(template.get("componentId")?)?;
                    let path = binding_path(scope, template.get("path")?.as_str()?)?;
                    match self.data.pointer(&path)? {
                        Value::Array(values) => {
                            if values.len() > budget.nodes {
                                return None;
                            }
                            for index in 0..values.len() {
                                view = view.child(self.build(
                                    t,
                                    child,
                                    &format!("{path}/{index}"),
                                    ancestors,
                                    budget,
                                )?);
                            }
                        }
                        Value::Object(values) => {
                            if values.len() > budget.nodes {
                                return None;
                            }
                            for key in values.keys() {
                                let key = key.replace('~', "~0").replace('/', "~1");
                                view = view.child(self.build(
                                    t,
                                    child,
                                    &format!("{path}/{key}"),
                                    ancestors,
                                    budget,
                                )?);
                            }
                        }
                        _ => return None,
                    }
                }
                view
            }
            "Card" => col()
                .w_full()
                .min_w(0.0)
                .padding(8.0)
                .radius(8.0)
                .fill(t.subtle)
                .child(self.build(
                    t,
                    identifier(component.get("child")?)?,
                    scope,
                    ancestors,
                    budget,
                )?),
            "Divider" => {
                if enumeration(component, "axis", &["horizontal", "vertical"], "horizontal")?
                    == "vertical"
                {
                    el().w(1.0).min_h(20.0).fill(t.border)
                } else {
                    el().w_full().h(1.0).fill(t.border)
                }
            }
            "Icon" => {
                let name = self.string(component, "name", scope)?;
                rune::icon(glyph(name)?, 20.0)
                    .color(t.muted)
                    .role("image")
                    .label(name)
            }
            "CheckBox" => {
                let label = self.string(component, "label", scope)?;
                let selected = self.resolve(component.get("value")?, scope)?.as_bool()?;
                read_only(t, label, if selected { "Yes" } else { "No" }, budget)?
            }
            "Slider" => {
                let value = self.resolve(component.get("value")?, scope)?.as_f64()?;
                let min = number_or(component, "min", 0.0)?;
                let max = number_or(component, "max", 1.0)?;
                if !value.is_finite() || min >= max || value < min || value > max {
                    return None;
                }
                let label = match component.get("label") {
                    Some(_) => self.string(component, "label", scope)?,
                    None => "Value",
                };
                read_only(t, label, &value.to_string(), budget)?
            }
            "TextField" | "DateTimeInput" => {
                let label = match component.get("label") {
                    Some(_) => self.string(component, "label", scope)?,
                    None => "Value",
                };
                let value = match component.get("value") {
                    Some(value) => self.resolve(value, scope)?.as_str()?,
                    None if kind == "TextField" => "",
                    None => return None,
                };
                if kind == "TextField" {
                    let variant = enumeration(
                        component,
                        "variant",
                        &["shortText", "longText", "number", "obscured"],
                        "shortText",
                    )?;
                    read_only(
                        t,
                        label,
                        if variant == "obscured" {
                            "Hidden value"
                        } else {
                            value
                        },
                        budget,
                    )?
                } else {
                    enumeration(
                        component,
                        "variant",
                        &["date", "time", "datetime"],
                        "datetime",
                    )?;
                    for bound in ["min", "max"] {
                        if let Some(value) = component.get(bound) {
                            value.as_str()?;
                        }
                    }
                    read_only(t, label, value, budget)?
                }
            }
            "ChoicePicker" => {
                enumeration(
                    component,
                    "variant",
                    &["multipleSelection", "mutuallyExclusive"],
                    "multipleSelection",
                )?;
                enumeration(
                    component,
                    "displayStyle",
                    &["checkbox", "chips"],
                    "checkbox",
                )?;
                if component.get("filterable").is_some_and(|v| !v.is_boolean()) {
                    return None;
                }
                let selected = self.resolve(component.get("value")?, scope)?;
                let selected: Vec<&str> = match selected {
                    Value::String(value) => vec![value],
                    Value::Array(values) => {
                        values.iter().map(Value::as_str).collect::<Option<_>>()?
                    }
                    _ => return None,
                };
                let options = self.resolve(component.get("options")?, scope)?.as_array()?;
                if options.len() > budget.nodes {
                    return None;
                }
                let mut view = col().w_full().gap(4.0);
                if let Some(label) = component.get("label") {
                    let label = self.resolve(label, scope)?.as_str()?;
                    budget.words(label)?;
                    view = view.child(words(t, label));
                }
                let mut values = Vec::new();
                for option in options {
                    budget.node()?;
                    let option = option.as_object()?;
                    only(option, &["label", "value"])?;
                    let label = self.string(option, "label", scope)?;
                    let value = option.get("value")?.as_str()?;
                    if values.contains(&value) {
                        return None;
                    }
                    values.push(value);
                    view = view.child(read_only(
                        t,
                        label,
                        if selected.contains(&value) {
                            "Selected"
                        } else {
                            "Not selected"
                        },
                        budget,
                    )?);
                }
                if selected.iter().any(|value| !values.contains(value)) {
                    return None;
                }
                view
            }
            "Tabs" => {
                let tabs = component.get("tabs")?.as_array()?;
                if tabs.is_empty() || tabs.len() > budget.nodes {
                    return None;
                }
                if let Some(active) = component.get("activeTab") {
                    let active = self.resolve(active, scope)?.as_u64()?;
                    if active >= tabs.len() as u64 {
                        return None;
                    }
                }
                // A completed turn is a document: expand every labelled section,
                // rather than present tab controls with no executable actions.
                let mut view = col().w_full().gap(12.0);
                for tab in tabs {
                    budget.node()?;
                    let tab = tab.as_object()?;
                    only(tab, &["label", "content"])?;
                    let label = self.string(tab, "label", scope)?;
                    budget.words(label)?;
                    view = view.child(
                        col()
                            .w_full()
                            .gap(8.0)
                            .child(words(t, label).font(t.kit.text(rune::tok::type_::LABEL)))
                            .child(self.build(
                                t,
                                identifier(tab.get("content")?)?,
                                scope,
                                ancestors,
                                budget,
                            )?),
                    );
                }
                view
            }
            _ => return None,
        };
        ancestors.pop();
        Some(built)
    }
}

fn document(
    t: &crate::theme::Theme,
    source: Cow<'_, str>,
    variant: &str,
    depth: usize,
    budget: &mut Budget,
) -> Option<El> {
    budget.words(&source)?;
    let parsed = rune_kit::markdown::parse_cached_with(&source, super::TRANSCRIPT_DIALECT);
    reserve_markdown(&parsed, depth, budget)?;
    let mut style = rune_kit::MarkdownStyle::from_kit(&t.kit)
        .text(t.text)
        .muted(t.muted);
    let level = match variant {
        "h1" => 1,
        "h2" => 2,
        "h3" => 3,
        "h4" => 4,
        "h5" => 5,
        _ => 0,
    };
    if level > 0 {
        style = style.body_font(t.kit.text(rune::tok::type_::TITLE));
    } else if variant == "caption" {
        style = style
            .body_font(t.kit.text(rune::tok::type_::LABEL))
            .text(t.muted);
    }
    let mut view = super::transcript_markdown(source.into_owned())
        .style(style)
        .build(&t.kit)
        .w_full()
        .min_w(0.0);
    if level > 0 {
        view = view.role("heading").level(level);
    }
    Some(view)
}

fn reserve_markdown(
    blocks: &[rune_kit::markdown::Block],
    depth: usize,
    budget: &mut Budget,
) -> Option<()> {
    use rune_kit::markdown::Block;
    if depth >= MAX_DEPTH {
        return None;
    }
    for block in blocks {
        budget.node()?;
        match block {
            Block::List { items, .. } => {
                for item in items {
                    budget.node()?;
                    reserve_markdown(item, depth + 2, budget)?;
                }
            }
            Block::Quote(children) => reserve_markdown(children, depth + 1, budget)?,
            Block::Code(source) => {
                for _ in source.lines() {
                    budget.node()?;
                }
            }
            Block::Table(table) => {
                for row in std::iter::once(&table.head).chain(&table.rows) {
                    budget.node()?;
                    for _ in row {
                        budget.node()?;
                    }
                }
            }
            // The frozen basic Text component supports simple Markdown without
            // image references. Extended renderer hooks are not a capability of
            // a generated surface, either.
            Block::Image { .. } | Block::Mermaid(_) | Block::Diff(_) => return None,
            Block::Para(_) | Block::Heading(_, _) | Block::Rule => {}
        }
    }
    Some(())
}

fn words(t: &crate::theme::Theme, value: &str) -> El {
    text(value.to_owned())
        .font(t.kit.text(rune::tok::type_::BODY))
        .color(t.text)
        .w_full()
        .min_w(0.0)
        .wrap_anywhere()
}

fn read_only(t: &crate::theme::Theme, label: &str, value: &str, budget: &mut Budget) -> Option<El> {
    budget.words(label)?;
    budget.words(value)?;
    Some(
        col()
            .w_full()
            .gap(2.0)
            .child(words(t, &format!("{label}: {value}")))
            .child(
                text("Read-only")
                    .font(t.kit.text(rune::tok::type_::LABEL))
                    .color(t.muted),
            ),
    )
}

fn enumeration<'a>(
    object: &'a Object,
    key: &str,
    allowed: &[&str],
    default: &'a str,
) -> Option<&'a str> {
    match object.get(key) {
        Some(value) => value.as_str().filter(|value| allowed.contains(value)),
        None => Some(default),
    }
}

fn number_or(object: &Object, key: &str, default: f64) -> Option<f64> {
    let value = match object.get(key) {
        Some(value) => value.as_f64()?,
        None => default,
    };
    value.is_finite().then_some(value)
}

fn alignment(mut view: El, object: &Object) -> Option<El> {
    view = match enumeration(
        object,
        "align",
        &["start", "center", "end", "stretch"],
        "start",
    )? {
        "center" => view.items_center(),
        "end" => view.items_end(),
        "stretch" => view.items_stretch(),
        _ => view.items_start(),
    };
    view = match enumeration(
        object,
        "justify",
        &[
            "start",
            "center",
            "end",
            "spaceBetween",
            "spaceAround",
            "spaceEvenly",
            "stretch",
        ],
        "start",
    )? {
        "center" => view.justify_center(),
        "end" => view.justify_end(),
        "spaceBetween" => view.justify_between(),
        "spaceAround" => view.justify_around(),
        "spaceEvenly" => view.justify_evenly(),
        _ => view.justify_start(),
    };
    Some(view)
}

fn path_segments(path: &str) -> Option<Vec<String>> {
    if path.is_empty() || path == "/" {
        return Some(Vec::new());
    }
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix('/').unwrap_or(path);
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segments.len() >= MAX_DEPTH {
            return None;
        }
        let mut decoded = String::new();
        let mut chars = segment.chars();
        while let Some(character) = chars.next() {
            if character == '~' {
                decoded.push(match chars.next()? {
                    '0' => '~',
                    '1' => '/',
                    _ => return None,
                });
            } else {
                decoded.push(character);
            }
        }
        segments.push(decoded);
    }
    Some(segments)
}

fn binding_path(scope: &str, path: &str) -> Option<String> {
    let mut result = if path.starts_with('/') {
        String::new()
    } else {
        scope.to_owned()
    };
    for segment in path_segments(path)? {
        result.push('/');
        result.push_str(&segment.replace('~', "~0").replace('/', "~1"));
    }
    (result.matches('/').count() <= MAX_DEPTH).then_some(result)
}

fn set_data(target: &mut Value, path: &[String], value: Value) -> Option<()> {
    let Some((key, rest)) = path.split_first() else {
        *target = value;
        return Some(());
    };
    match target {
        Value::Object(object) => {
            if rest.is_empty() && value.is_null() {
                object.remove(key);
                return Some(());
            }
            let child = object
                .entry(key.clone())
                .or_insert_with(|| Value::Object(Map::new()));
            set_data(child, rest, value)
        }
        Value::Array(array) => {
            let index = key.parse::<usize>().ok()?;
            let child = array.get_mut(index)?;
            if rest.is_empty() && value.is_null() {
                array.remove(index);
                Some(())
            } else {
                set_data(child, rest, value)
            }
        }
        _ => None,
    }
}

fn glyph(name: &str) -> Option<&'static rune::Icon> {
    macro_rules! icon {
        ($name:literal, $body:literal) => {{
            static GLYPH: rune::Icon = rune::Icon::svg($name, concat!(
                "<svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",
                $body, "</svg>"
            ));
            &GLYPH
        }};
    }
    Some(match name {
        "accountCircle" => icon!(
            "account",
            "<circle cx=\"12\" cy=\"12\" r=\"9\"/><circle cx=\"12\" cy=\"9\" r=\"3\"/><path d=\"M5 18q7-8 14 0\"/>"
        ),
        "add" => icon!("add", "<path d=\"M12 4v16M4 12h16\"/>"),
        "arrowBack" => icon!("back", "<path d=\"m10 5-7 7 7 7M3 12h18\"/>"),
        "arrowForward" => icon!("forward", "<path d=\"m14 5 7 7-7 7M3 12h18\"/>"),
        "attachFile" => icon!(
            "attach",
            "<path d=\"m8 13 7-7a3 3 0 0 1 4 4L9 20a5 5 0 0 1-7-7L13 2\"/>"
        ),
        "calendarToday" | "event" => icon!(
            "calendar",
            "<rect x=\"3\" y=\"5\" width=\"18\" height=\"16\" rx=\"2\"/><path d=\"M7 3v4m10-4v4M3 10h18\"/>"
        ),
        "call" | "phone" => icon!(
            "phone",
            "<path d=\"m5 3 4 4-2 3q3 5 7 7l3-2 4 4-3 3Q4 20 2 6Z\"/>"
        ),
        "camera" => icon!(
            "camera",
            "<path d=\"M3 7h4l2-3h6l2 3h4v13H3Z\"/><circle cx=\"12\" cy=\"13\" r=\"4\"/>"
        ),
        "check" => icon!("check", "<path d=\"m4 12 5 5L20 6\"/>"),
        "close" => icon!("close", "<path d=\"m5 5 14 14M5 19 19 5\"/>"),
        "delete" => icon!(
            "delete",
            "<path d=\"M3 6h18M9 3h6M6 6l1 15h10l1-15M10 10v7m4-7v7\"/>"
        ),
        "download" => icon!(
            "download",
            "<path d=\"M12 3v13m-5-5 5 5 5-5M3 17v4h18v-4\"/>"
        ),
        "upload" => icon!("upload", "<path d=\"M12 16V3m-5 5 5-5 5 5M3 17v4h18v-4\"/>"),
        "edit" => icon!("edit", "<path d=\"m15 3 6 6L8 22H2v-6Zm-2 2 6 6\"/>"),
        "error" => icon!(
            "error",
            "<circle cx=\"12\" cy=\"12\" r=\"9\"/><path d=\"M12 6v7m0 4v.1\"/>"
        ),
        "favorite" => icon!(
            "favorite",
            "<path fill=\"currentColor\" d=\"M12 21 3 12C-2 4 7-1 12 6c5-7 14-2 9 6Z\"/>"
        ),
        "favoriteOff" => icon!(
            "favorite-off",
            "<path d=\"M12 21 3 12C-2 4 7-1 12 6c5-7 14-2 9 6Z\"/>"
        ),
        "folder" => icon!("folder", "<path d=\"M2 5h8l3 3h9v13H2Z\"/>"),
        "help" => icon!(
            "help",
            "<circle cx=\"12\" cy=\"12\" r=\"9\"/><path d=\"M9 9c0-4 7-4 6 0-.5 2-3 2-3 5m0 3v.1\"/>"
        ),
        "home" => icon!("home", "<path d=\"m2 11 10-9 10 9M5 9v13h5v-8h4v8h5V9\"/>"),
        "info" => icon!(
            "info",
            "<circle cx=\"12\" cy=\"12\" r=\"9\"/><path d=\"M12 11v7m0-12v.1\"/>"
        ),
        "locationOn" => icon!(
            "location",
            "<path d=\"M12 23S3 14 3 9a9 9 0 0 1 18 0c0 5-9 14-9 14Z\"/><circle cx=\"12\" cy=\"9\" r=\"3\"/>"
        ),
        "lock" => icon!(
            "lock",
            "<rect x=\"4\" y=\"10\" width=\"16\" height=\"12\" rx=\"2\"/><path d=\"M7 10V6a5 5 0 0 1 10 0v4m-5 5v3\"/>"
        ),
        "lockOpen" => icon!(
            "unlock",
            "<rect x=\"4\" y=\"10\" width=\"16\" height=\"12\" rx=\"2\"/><path d=\"M7 10V6a5 5 0 0 1 10 0m-5 9v3\"/>"
        ),
        "mail" => icon!(
            "mail",
            "<rect x=\"2\" y=\"4\" width=\"20\" height=\"16\" rx=\"2\"/><path d=\"m2 5 10 8L22 5\"/>"
        ),
        "menu" => icon!("menu", "<path d=\"M3 5h18M3 12h18M3 19h18\"/>"),
        "moreHoriz" => icon!(
            "more-horizontal",
            "<circle cx=\"4\" cy=\"12\" r=\"1\"/><circle cx=\"12\" cy=\"12\" r=\"1\"/><circle cx=\"20\" cy=\"12\" r=\"1\"/>"
        ),
        "moreVert" => icon!(
            "more-vertical",
            "<circle cx=\"12\" cy=\"4\" r=\"1\"/><circle cx=\"12\" cy=\"12\" r=\"1\"/><circle cx=\"12\" cy=\"20\" r=\"1\"/>"
        ),
        "notifications" => icon!(
            "notifications",
            "<path d=\"M3 18h18l-3-4V8a6 6 0 0 0-12 0v6Zm6 3h6\"/>"
        ),
        "notificationsOff" => icon!(
            "notifications-off",
            "<path d=\"M3 18h18l-3-4V8a6 6 0 0 0-12 0v6Zm6 3h6M2 2l20 20\"/>"
        ),
        "payment" => icon!(
            "payment",
            "<rect x=\"2\" y=\"4\" width=\"20\" height=\"16\" rx=\"2\"/><path d=\"M2 9h20M5 15h5\"/>"
        ),
        "person" => icon!(
            "person",
            "<circle cx=\"12\" cy=\"7\" r=\"4\"/><path d=\"M3 22v-3c0-8 18-8 18 0v3\"/>"
        ),
        "photo" => icon!(
            "photo",
            "<rect x=\"2\" y=\"3\" width=\"20\" height=\"18\" rx=\"2\"/><circle cx=\"7\" cy=\"8\" r=\"2\"/><path d=\"m3 20 7-8 4 4 4-6 4 10\"/>"
        ),
        "print" => icon!(
            "print",
            "<path d=\"M6 8V2h12v6M6 17H2V8h20v9h-4M6 14h12v8H6Zm12-3h1\"/>"
        ),
        "refresh" => icon!("refresh", "<path d=\"M21 10a9 9 0 1 0-2 8M21 3v7h-7\"/>"),
        "search" => icon!(
            "search",
            "<circle cx=\"10\" cy=\"10\" r=\"7\"/><path d=\"m15 15 7 7\"/>"
        ),
        "send" => icon!("send", "<path d=\"m2 2 21 10L2 22l4-10Zm4 10h17\"/>"),
        "settings" => icon!(
            "settings",
            "<circle cx=\"12\" cy=\"12\" r=\"7\"/><circle cx=\"12\" cy=\"12\" r=\"3\"/><path d=\"M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2\"/>"
        ),
        "share" => icon!(
            "share",
            "<circle cx=\"5\" cy=\"12\" r=\"3\"/><circle cx=\"19\" cy=\"4\" r=\"3\"/><circle cx=\"19\" cy=\"20\" r=\"3\"/><path d=\"m8 10 8-5M8 14l8 5\"/>"
        ),
        "shoppingCart" => icon!(
            "cart",
            "<path d=\"M1 2h3l3 15h12l3-11H5\"/><circle cx=\"8\" cy=\"21\" r=\"1\"/><circle cx=\"18\" cy=\"21\" r=\"1\"/>"
        ),
        "star" => icon!(
            "star",
            "<path fill=\"currentColor\" d=\"m12 2 3 6 7 2-5 5 1 7-6-3-6 3 1-7-5-5 7-2Z\"/>"
        ),
        "starHalf" => icon!(
            "star-half",
            "<path d=\"m12 2 3 6 7 2-5 5 1 7-6-3-6 3 1-7-5-5 7-2Z\"/><path fill=\"currentColor\" d=\"M12 2v17l-6 3 1-7-5-5 7-2Z\"/>"
        ),
        "starOff" => icon!(
            "star-off",
            "<path d=\"m12 2 3 6 7 2-5 5 1 7-6-3-6 3 1-7-5-5 7-2Z\"/>"
        ),
        "visibility" => icon!(
            "visibility",
            "<path d=\"M1 12q11-18 22 0Q12 30 1 12Z\"/><circle cx=\"12\" cy=\"12\" r=\"3\"/>"
        ),
        "visibilityOff" => icon!(
            "visibility-off",
            "<path d=\"M1 12q11-18 22 0Q12 30 1 12ZM2 2l20 20\"/>"
        ),
        "warning" => icon!("warning", "<path d=\"m12 2 11 20H1Zm0 7v6m0 3v.1\"/>"),
        _ => return None,
    })
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use rune::{App, AppSpec, Cx, Env};
    use serde_json::json;

    struct Fixture {
        theme: crate::theme::Theme,
        raw: String,
    }

    impl Default for Fixture {
        fn default() -> Self {
            Self {
                theme: crate::theme::Theme::new(&Default::default(), true),
                raw: String::new(),
            }
        }
    }

    fn view(s: &Fixture, _: &mut Cx<Fixture>) -> El {
        render(&s.theme, &s.raw).unwrap_or_else(|| rune::text(s.raw.clone()).w_full().wrap())
    }

    fn tree(raw: &str) -> rune::rune_json::Value {
        let raw = raw.to_owned();
        let mut rt = App::new(AppSpec::new(
            "Generated content",
            (640.0, 1600.0),
            Fixture::default,
            view,
        ))
        .init(move || Fixture {
            raw,
            ..Fixture::default()
        })
        .headless_runtime_with_on_ready((640.0, 1600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.accessibility_json()
    }

    fn names(node: &rune::rune_json::Value) -> Vec<String> {
        let mut result = Vec::new();
        if let Some(name) = node.get("name").and_then(|v| v.as_str()) {
            result.push(name.to_owned());
        }
        if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
            for child in children {
                result.extend(names(child));
            }
        }
        result
    }

    fn surface(id: &str, components: Value) -> String {
        format!(
            "{}\n{}",
            json!({"version":"v0.9", "createSurface":{
                "surfaceId":id, "catalogId":CATALOG
            }}),
            json!({"version":"v0.9", "updateComponents":{
                "surfaceId":id, "components":components
            }})
        )
    }

    fn text_surface(id: &str, text: &str) -> String {
        surface(id, json!([{"id":"root","component":"Text","text":text}]))
    }

    #[test]
    fn enlarged_unbroken_read_only_value_wraps_inside_a_narrow_surface() {
        let value = "AB1234567890".repeat(8);
        let raw = surface(
            "narrow",
            json!([{"id":"root","component":"TextField","label":"Code","value":value}]),
        );
        let size = (320., 1200.);
        let mut ui = App::new(AppSpec::new(
            "Generated content",
            size,
            Fixture::default,
            view,
        ))
        .init(move || {
            let mut fixture = Fixture::default();
            fixture.theme = fixture.theme.scaled_conversation(1.5).unwrap();
            fixture.raw = raw;
            fixture
        })
        .headless_runtime(size, Env::new(true, 1.));
        ui.frame(0.);
        let elements = ui.elements();
        let panel = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("generated-surface-0"))
            .unwrap();
        let expected = format!("Code: {value}");
        let field = elements
            .iter()
            .find(|e| e.text.as_deref() == Some(expected.as_str()))
            .unwrap();
        let [x, _, width, height] = field.rect;
        let [left, _, right, _] = panel.inset;
        assert!(x >= panel.rect[0] + left - 0.5);
        assert!(x + width <= panel.rect[0] + panel.rect[2] - right + 0.5);
        assert!(height > field.text_style.as_ref().unwrap().line_height * 2.);
        assert!(!field.text_cut && field.visible[3] >= height - 0.5);
    }

    #[test]
    fn raw_and_fenced_turns_render_content_between_ordinary_text() {
        for payload in [
            text_surface("raw", "Widget body"),
            text_surface("adjacent", "Widget body").replace('\n', ""),
            format!("```json\n{}\n```", text_surface("fenced", "Widget body")),
        ] {
            let output = names(&tree(&format!("Before\n{payload}\nAfter")));
            assert_eq!(
                output
                    .iter()
                    .filter(|s| s.as_str() == "Widget body")
                    .count(),
                1
            );
            let before = output.iter().position(|s| s.contains("Before")).unwrap();
            let body = output.iter().position(|s| s == "Widget body").unwrap();
            let after = output.iter().position(|s| s.contains("After")).unwrap();
            assert!(before < body && body < after);
            assert!(!output.iter().any(|s| s.contains("createSurface")));
        }
    }

    #[test]
    fn ordinary_json_and_non_json_code_are_not_consumed() {
        let example = format!("```rust\n{}\n```", text_surface("example", "Not a surface"));
        let prose = "Keep {braces}, [an ordinary list], and {\"answer\":42}.";
        let raw = format!(
            "{prose}\n{example}\n{}",
            text_surface("real", "Real content")
        );
        let output = names(&tree(&raw));
        assert!(output.iter().any(|s| s.contains(prose)));
        assert!(output.iter().any(|s| s.contains("createSurface")));
        assert!(output.iter().any(|s| s.contains("Not a surface")));
        assert_eq!(
            output
                .iter()
                .filter(|s| s.as_str() == "Real content")
                .count(),
            1
        );
        assert!(!output.iter().any(|s| s.as_str() == "Not a surface"));
        assert!(render(&Fixture::default().theme, "{\"answer\":42}").is_none());
    }

    #[test]
    fn mixed_prose_hides_display_markers_and_renders_markdown_without_source_delimiters() {
        let raw = format!(
            "**Before**<|ACTOR:emotion:happy|>\n{}\n*After*",
            text_surface("md", "**Widget body**")
        );
        let output = names(&tree(&raw));
        assert!(output.iter().any(|s| s == "Before"));
        assert!(output.iter().any(|s| s == "Widget body"));
        assert!(output.iter().any(|s| s == "After"));
        assert!(
            !output
                .iter()
                .any(|s| s.contains("ACTOR") || s.contains("**") || s.contains("createSurface"))
        );
    }

    #[test]
    fn resource_markdown_in_a_generated_text_cannot_load_an_image() {
        let raw = text_surface("resource", "![Private image](file:///private/image.png)");
        assert!(render(&Fixture::default().theme, &raw).is_none());
    }

    #[test]
    fn repeated_creation_is_deduped_but_repeated_child_placements_are_kept() {
        let raw = surface(
            "same",
            json!([
                {"id":"root","component":"Column","children":["label","label"]},
                {"id":"label","component":"Text","text":"Original"}
            ]),
        );
        let replacement = surface(
            "same",
            json!([
                {"id":"root","component":"Column","children":["label","label"]},
                {"id":"label","component":"Text","text":"Latest"}
            ]),
        );
        let output = names(&tree(&format!("{raw}\n{replacement}")));
        assert_eq!(output.iter().filter(|s| s.as_str() == "Latest").count(), 2);
        assert!(!output.iter().any(|s| s == "Original"));
    }

    #[test]
    fn repeated_component_definitions_use_the_last_update_not_duplicate_text() {
        let raw = surface(
            "same-batch",
            json!([
                {"id":"root","component":"Column","children":["label"]},
                {"id":"label","component":"Text","text":"Superseded"},
                {"id":"label","component":"Text","text":"Current"}
            ]),
        );
        let output = names(&tree(&raw));
        assert_eq!(output.iter().filter(|s| s.as_str() == "Current").count(), 1);
        assert!(!output.iter().any(|s| s == "Superseded"));
    }

    #[test]
    fn independent_surfaces_keep_creation_order() {
        let output = names(&tree(&format!(
            "{}\n{}",
            text_surface("first", "First widget"),
            text_surface("second", "Second widget")
        )));
        let first = output.iter().position(|s| s == "First widget").unwrap();
        let second = output.iter().position(|s| s == "Second widget").unwrap();
        assert!(first < second);
        assert_eq!(
            output
                .iter()
                .filter(|s| s.as_str() == "First widget")
                .count(),
            1
        );
    }

    #[test]
    fn template_bindings_and_later_data_updates_show_only_current_values() {
        let raw = surface(
            "bound",
            json!([
                {"id":"root","component":"List","children":{"componentId":"item","path":"/items"}},
                {"id":"item","component":"Text","text":{"path":"name"}}
            ]),
        );
        let data = json!({"version":"v0.9","updateDataModel":{
            "surfaceId":"bound", "value":{"items":[{"name":"First"},{"name":"Old"}]}
        }});
        let update = json!({"version":"v0.9","updateDataModel":{
            "surfaceId":"bound", "path":"/items/1/name", "value":"Second {\"quoted\"} 雪"
        }});
        let output = names(&tree(&format!("{raw}\n{data}\n{update}")));
        assert!(output.iter().any(|s| s == "First"));
        assert!(output.iter().any(|s| s == "Second {\"quoted\"} 雪"));
        assert!(!output.iter().any(|s| s == "Old"));
    }

    #[test]
    fn allowed_value_components_show_read_only_values_not_fake_controls() {
        let raw = surface(
            "summary",
            json!([
                {"id":"root","component":"Card","child":"column"},
                {"id":"column","component":"Column","children":["check","choice","slider","date","field","tabs","divider"]},
                {"id":"check","component":"CheckBox","label":"Packed","value":true},
                {"id":"choice","component":"ChoicePicker","label":"Drink","options":[
                    {"label":"Tea","value":"tea"},{"label":"Coffee","value":"coffee"}
                ],"value":["tea"]},
                {"id":"slider","component":"Slider","label":"Distance","value":4,"min":0,"max":10},
                {"id":"date","component":"DateTimeInput","label":"Visit","value":"2026-12-23","variant":"date"},
                {"id":"field","component":"TextField","label":"Notes","value":"Bring a coat"},
                {"id":"tabs","component":"Tabs","tabs":[{"label":"Details","content":"details"}]},
                {"id":"details","component":"Row","children":["detail"]},
                {"id":"detail","component":"Text","text":"Warm indoors"},
                {"id":"divider","component":"Divider"}
            ]),
        );
        let rendered = tree(&raw);
        let output = names(&rendered);
        for value in [
            "Packed: Yes",
            "Tea: Selected",
            "Coffee: Not selected",
            "Distance: 4",
            "Visit: 2026-12-23",
            "Notes: Bring a coat",
            "Details",
            "Warm indoors",
        ] {
            assert!(output.iter().any(|s| s == value), "missing {value}");
        }
        let encoded = rendered.to_string();
        for role in ["\"button\"", "\"textInput\"", "\"slider\"", "\"checkBox\""] {
            assert!(
                !encoded.contains(role),
                "read-only content exposed as {role}"
            );
        }
    }

    #[test]
    fn malformed_or_unsupported_turns_leave_the_entire_readable_fallback() {
        let create =
            json!({"version":"v0.9","createSurface":{"surfaceId":"s","catalogId":CATALOG}})
                .to_string();
        let cases = [
            "before ```json\n{\"version\":\"v0.9\",\"createSurface\": nope}\n``` after".to_owned(),
            json!({"version":"v0.9","createSurface":{"surfaceId":42,"catalogId":CATALOG}})
                .to_string(),
            create.clone(),
            surface(
                "s",
                json!([{"id":"child","component":"Text","text":"No root"}]),
            ),
            surface(
                "s",
                json!([{"id":"root","component":"DoesNotExist","text":"Unsupported"}]),
            ),
            text_surface("s", "Wrong catalog").replace(CATALOG, "https://example.invalid/catalog"),
            format!(
                "{}\n{}",
                text_surface("good", "Good"),
                surface(
                    "bad",
                    json!([{"id":"root","component":"Image","url":"file:///private"}])
                )
            ),
        ];
        for raw in cases {
            assert!(render(&Fixture::default().theme, &raw).is_none());
            assert!(names(&tree(&raw)).iter().any(|s| s == &raw));
        }
    }

    #[test]
    fn assets_actions_and_function_calls_cannot_create_capabilities() {
        let mut components = vec![
            json!({"id":"root","component":"Text","text":{"call":"openUrl","args":{"url":"https://example.invalid"}}}),
            json!({"id":"root","component":"Button","child":"label","action":{"event":{"name":"runTool"}}}),
            json!({"id":"root","component":"Modal","trigger":"label","content":"label"}),
            json!({"id":"root","component":"Text","text":"Hello","onPress":{"script":"run()"}}),
        ];
        for asset in ["Image", "AudioPlayer", "Video"] {
            components
                .push(json!({"id":"root","component":asset,"url":"https://example.invalid/asset"}));
        }
        for component in components {
            let raw = surface(
                "unsafe",
                json!([component, {"id":"label","component":"Text","text":"Run"}]),
            );
            assert!(render(&Fixture::default().theme, &raw).is_none());
        }
    }

    #[test]
    fn cycles_missing_references_and_explosive_expansion_fail_without_partial_content() {
        for children in [json!(["root"]), json!(["absent"])] {
            let raw = surface(
                "bad",
                json!([{"id":"root","component":"Column","children":children}]),
            );
            assert!(render(&Fixture::default().theme, &raw).is_none());
        }
        let mut components = vec![json!({"id":"root","component":"Column","children":["n0"]})];
        for i in 0..10 {
            components.push(json!({"id":format!("n{i}"),"component":"Column","children":vec![format!("n{}", i + 1); 8]}));
        }
        components.push(json!({"id":"n10","component":"Text","text":"Too many copies"}));
        assert!(
            render(
                &Fixture::default().theme,
                &surface("large", json!(components))
            )
            .is_none()
        );
        let output = names(&tree(&text_surface("later", "Still fine")));
        assert!(output.iter().any(|s| s == "Still fine"));
    }

    #[test]
    fn json_arrays_and_escaped_bindings_are_real_surface_data() {
        let messages = json!([
            {"version":"v0.9","createSurface":{"surfaceId":"list","catalogId":CATALOG}},
            {"version":"v0.9","updateComponents":{"surfaceId":"list","components":[
                {"id":"root","component":"Text","text":{"path":"/a~1b/~0name"}}
            ]}},
            {"version":"v0.9","updateDataModel":{"surfaceId":"list","value":{"a/b":{"~name":"A \"quoted\" brace } and 雪"}}}}
        ]);
        let output = names(&tree(&messages.to_string()));
        assert!(output.iter().any(|s| s == "A \"quoted\" brace } and 雪"));
        assert!(!output.iter().any(|s| s.contains("createSurface")));
    }

    #[test]
    fn deleted_surface_is_not_shown_and_recreation_has_no_stale_components() {
        let deleted = json!({"version":"v0.9","deleteSurface":{"surfaceId":"same"}});
        let raw = format!(
            "{}\n{deleted}\n{}",
            text_surface("same", "Deleted"),
            text_surface("same", "Replacement")
        );
        let output = names(&tree(&raw));
        assert!(output.iter().any(|s| s == "Replacement"));
        assert!(!output.iter().any(|s| s == "Deleted"));
    }

    #[test]
    fn deletion_keeps_prose_without_exposing_deleted_content_or_protocol_source() {
        let deleted = json!({"version":"v0.9","deleteSurface":{"surfaceId":"gone"}});
        let raw = format!(
            "Before\n{}\n{deleted}\nAfter",
            text_surface("gone", "Deleted")
        );
        let output = names(&tree(&raw));
        assert!(output.iter().any(|s| s == "Before"));
        assert!(output.iter().any(|s| s == "After"));
        assert!(!output.iter().any(|s| s.contains("Deleted")
            || s.contains("createSurface")
            || s.contains("deleteSurface")));
    }

    #[test]
    fn icon_values_resolve_only_to_bundled_non_resource_glyphs() {
        let raw = surface(
            "icon",
            json!([
                {"id":"root","component":"Row","children":["icon","label"]},
                {"id":"icon","component":"Icon","name":"check"},
                {"id":"label","component":"Text","text":"Packed"}
            ]),
        );
        let output = names(&tree(&raw));
        assert!(output.iter().any(|s| s == "check"));
        assert!(output.iter().any(|s| s == "Packed"));
        let raw = surface(
            "icon",
            json!([{"id":"root","component":"Icon","name":"file:///private/icon.svg"}]),
        );
        assert!(render(&Fixture::default().theme, &raw).is_none());
    }

    #[test]
    fn excessive_depth_or_missing_bound_values_keeps_the_readable_turn() {
        let mut components = vec![json!({"id":"root","component":"Column","children":["n0"]})];
        for i in 0..MAX_DEPTH {
            components.push(json!({"id":format!("n{i}"),"component":"Column","children":[format!("n{}", i + 1)]}));
        }
        components.push(
            json!({"id":format!("n{MAX_DEPTH}"),"component":"Text","text":"Too deeply nested"}),
        );
        let raw = surface("deep", json!(components));
        assert!(render(&Fixture::default().theme, &raw).is_none());
        let unbound = surface(
            "missing",
            json!([{"id":"root","component":"Text","text":{"path":"/private/key"}}]),
        );
        assert!(render(&Fixture::default().theme, &unbound).is_none());
    }

    #[test]
    fn secret_field_value_is_never_drawn_as_visible_text() {
        let raw = surface(
            "secret",
            json!([{"id":"root","component":"TextField","label":"Password","value":"not-for-display","variant":"obscured"}]),
        );
        let output = names(&tree(&raw));
        assert!(output.iter().any(|s| s == "Password: Hidden value"));
        assert!(!output.iter().any(|s| s.contains("not-for-display")));
    }

    #[test]
    fn canonical_and_legacy_catalog_ids_resolve_without_loading_them() {
        for catalog in [CATALOG, LEGACY_CATALOG] {
            let raw = text_surface("known", "Known catalog").replace(CATALOG, catalog);
            assert!(names(&tree(&raw)).iter().any(|s| s == "Known catalog"));
        }
    }
}
