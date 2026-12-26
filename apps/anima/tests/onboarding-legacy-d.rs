// SPDX-License-Identifier: MIT
//! Behavior carried over from the Flutter onboarding widget cases.
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::settings::{OnboardingSettings, onboarding_module_preset};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value as Node;
use rune::{Env, Key, KeyEvent, Mods, Runtime as Ui};
use serde_json::Value;
use serde_json::json;
use std::time::Duration;

const SIZE: (f32, f32) = (960.0, 800.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if tree.get("key").and_then(rune::rune_json::Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn text_present(tree: &rune::rune_json::Value, needle: &str) -> bool {
    ["name", "value"].iter().any(|field| {
        tree.get(field)
            .and_then(rune::rune_json::Value::as_str)
            .is_some_and(|text| text.contains(needle))
    }) || tree
        .get("children")
        .and_then(rune::rune_json::Value::as_array)
        .is_some_and(|children| children.iter().any(|child| text_present(child, needle)))
}

fn has_state(tree: &Node, key: &str, expected: &str) -> bool {
    node(tree, key)
        .and_then(|control| control.get("states"))
        .and_then(Node::as_array)
        .is_some_and(|states| states.iter().any(|state| state.as_str() == Some(expected)))
}

fn property<'a>(tree: &'a Node, key: &str, field: &str) -> &'a str {
    node(tree, key)
        .and_then(|control| control.get(field))
        .and_then(Node::as_str)
        .unwrap_or_else(|| panic!("missing {field} on {key}"))
}

fn press(rt: &mut Ui<State>, key: &str) {
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view(target));
    rt.frame(DT);
    rt.click(key);
}

fn jump_keys(tree: &rune::rune_json::Value, keys: &mut Vec<String>) {
    if let Some(key) = tree
        .get("key")
        .and_then(rune::rune_json::Value::as_str)
        .filter(|key| key.starts_with("setup-jump-"))
    {
        keys.push(key.to_owned());
    }
    if let Some(children) = tree
        .get("children")
        .and_then(rune::rune_json::Value::as_array)
    {
        for child in children {
            jump_keys(child, keys);
        }
    }
}

fn wait_for(rt: &mut Ui<State>, key: &str) {
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), key).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("setup did not expose {key}");
}

fn setup() -> Ui<State> {
    let mut rt =
        test_app("onboarding", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    rt
}

fn jump(rt: &mut Ui<State>, step: &str) {
    press(rt, "setup-all-steps");
    press(rt, &format!("setup-jump-{step}"));
    wait_for(rt, &format!("setup-step-{step}"));
    wait_for(
        rt,
        if step == "finale" {
            "setup-launch"
        } else {
            "setup-next"
        },
    );
}

fn replace_text(rt: &mut Ui<State>, key: &str, text: &str) {
    press(rt, key);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent::from(Key::Backspace));
    if !text.is_empty() {
        rt.key(KeyEvent::from(Key::Text(text.into())));
    }
    rt.frame(DT);
}

fn modules(enabled: &[&str]) -> Value {
    let mut map = serde_json::Map::new();
    for key in [
        "hearing",
        "speech",
        "thinking",
        "emotions",
        "memory",
        "vision",
        "screen",
        "proactivity",
        "artistry",
        "tools",
    ] {
        map.insert(key.to_owned(), json!(enabled.contains(&key)));
    }
    Value::Object(map)
}

fn setup_with_draft(draft: Value) -> (Ui<State>, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database)
        .set(
            "settings/onboarding",
            &json!({"onboarding/v3-draft": draft}),
        )
        .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths).unwrap() });
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    (rt, directory)
}

fn visible_jump_keys(rt: &mut Ui<State>) -> Vec<String> {
    press(rt, "setup-all-steps");
    let mut keys = Vec::new();
    jump_keys(&rt.accessibility_json(), &mut keys);
    keys.into_iter()
        .map(|key| key.trim_start_matches("setup-jump-").to_owned())
        .collect()
}

const SCREEN_PRIVACY: &str = "without granting screen access";

fn check_help(tree: &Node, key: &str, expected: &str) {
    let help = property(tree, key, "description");
    if expected == SCREEN_PRIVACY {
        assert!(help.contains(SCREEN_PRIVACY), "{key}: {help}");
    } else {
        assert_eq!(help, expected, "{key}");
    }
}

const GUIDED: [(&str, &str, &str); 19] = [
    (
        "welcome",
        "Welcome",
        "Choose Quick Start or take the guided tour.",
    ),
    (
        "triage",
        "This device",
        "Learn what stays local and how to import your data.",
    ),
    (
        "appearance",
        "Appearance",
        "Choose your language and theme.",
    ),
    (
        "experience",
        "Experience",
        "Pick a starting point and adjust the included steps.",
    ),
    (
        "profile",
        "Your profile",
        "Tell your companion how to address you.",
    ),
    (
        "vessel",
        "Physical vessel",
        "Choose a model or continue without a body.",
    ),
    (
        "consciousness",
        "Reasoning engine",
        "Choose the provider and model for conversation.",
    ),
    (
        "persona",
        "Your companion",
        "Choose a personality and a name.",
    ),
    (
        "hearing",
        "Hearing",
        "Transcribe speech locally or in the cloud.",
    ),
    ("speech", "Speech", "Choose how replies sound."),
    ("thinking", "Thinking", "Set the pace and thinking asides."),
    ("emotions", "Emotions", "Explore expressions and motion."),
    ("vision", "Vision", "Choose how to handle attached photos."),
    ("screen", "Screen", SCREEN_PRIVACY),
    (
        "proactivity",
        "Proactivity",
        "Plan check-ins and quiet hours.",
    ),
    (
        "artistry",
        "Artistry",
        "Image journal (deprecated). No image service runs.",
    ),
    (
        "memory",
        "Memory",
        "Choose summaries, journal context and reflection.",
    ),
    (
        "tools",
        "Tools",
        "Search, files and motion need separate permission.",
    ),
    (
        "finale",
        "Ready for the stage",
        "Review your choices before launching your companion.",
    ),
];

#[test]
fn guided_navigation_pairs_every_saved_step_with_its_title_help_and_selected_shortcut() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (mut rt, _directory) = setup_with_draft(json!({
        "experienceArchetype": "swiss-army", "modules": {"screen": true},
        "currentStep": "welcome", "label": "", "subtitle": "NOT THE SUBTITLE",
        "steps": {"finale": {"label": "NOT THE LABEL", "subtitle": ""}}
    }));
    let handle = rt.state.runtime_handle().unwrap();
    for (index, (id, title, subtitle)) in GUIDED.into_iter().enumerate() {
        if index != 0 {
            press(&mut rt, "setup-next");
            wait_for(&mut rt, &format!("setup-step-{id}"));
        }
        let tree = rt.accessibility_json();
        let n = index + 1;
        let heading = node(&tree, "setup-progress").unwrap();
        assert!(
            text_present(heading, &format!("Step {n} of 19 · {title}")),
            "{id}"
        );
        assert!(
            text_present(node(&tree, "setup-subtitle").unwrap(), subtitle),
            "{id}"
        );
        let start = index.saturating_sub(2).min(14);
        for (position, (candidate, name, description)) in GUIDED.into_iter().enumerate() {
            let key = format!("setup-near-{candidate}");
            if !(start..start + 5).contains(&position) {
                assert!(node(&tree, &key).is_none(), "{key} at {id}");
                continue;
            }
            assert_eq!(
                property(&tree, &key, "name"),
                format!("Step {}: {name}", position + 1)
            );
            check_help(&tree, &key, description);
            assert!(has_state(
                &tree,
                &key,
                if position == index {
                    "selected"
                } else {
                    "unselected"
                }
            ));
        }
        assert_eq!(node(&tree, "setup-previous-step").is_some(), index > 0);
        assert_eq!(node(&tree, "setup-next-step").is_some(), n < 19);
        assert_eq!(
            executor
                .block_on(handle.settings::<OnboardingSettings>())
                .unwrap()
                .draft["currentStep"],
            id
        );
        press(&mut rt, "setup-all-steps");
        let picker = rt.accessibility_json();
        assert!(text_present(
            node(&picker, "setup-picker").unwrap(),
            "All Onboarding Steps (19)"
        ));
        for (candidate, name, description) in GUIDED {
            let key = format!("setup-jump-{candidate}");
            assert_eq!(property(&picker, &key, "name"), name);
            check_help(&picker, &key, description);
            assert!(has_state(
                &picker,
                &key,
                if candidate == id {
                    "selected"
                } else {
                    "unselected"
                }
            ));
        }
        assert!(!text_present(&picker, "NOT THE LABEL"));
        assert!(!text_present(&picker, "NOT THE SUBTITLE"));
        rt.key(KeyEvent::from(Key::Escape));
        rt.frame(DT);
        assert!(node(&rt.accessibility_json(), &format!("setup-step-{id}")).is_some());
    }
    assert!(node(&rt.accessibility_json(), "setup-launch").is_some());
    for (id, _, _) in GUIDED.into_iter().rev().skip(1) {
        press(&mut rt, "setup-back");
        wait_for(&mut rt, &format!("setup-step-{id}"));
        assert_eq!(
            executor
                .block_on(handle.settings::<OnboardingSettings>())
                .unwrap()
                .draft["currentStep"],
            id
        );
    }
    assert!(node(&rt.accessibility_json(), "setup-back").is_none());
}

#[test]
fn quiet_switches_reindex_only_their_own_steps_without_writing_on_picker_dismissal() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (mut rt, _directory) = setup_with_draft(json!({
        "experienceArchetype":"quiet", "currentStep":"experience", "modules":modules(&[]),
        "steps":{"hearing":{"label":"BOGUS LABEL", "subtitle":"BOGUS SUBTITLE", "moduleKey":null}}
    }));
    let handle = rt.state.runtime_handle().unwrap();
    let original = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    let fixed = [
        "welcome",
        "triage",
        "appearance",
        "experience",
        "profile",
        "consciousness",
        "persona",
        "finale",
    ];
    assert_eq!(visible_jump_keys(&mut rt), fixed);
    press(&mut rt, "setup-all-steps");
    for (module, label, help) in &GUIDED[8..18] {
        let key = format!("setup-module-{module}");
        let tree = rt.accessibility_json();
        assert!(text_present(
            node(&tree, "setup-progress").unwrap(),
            "Step 4 of 8 · Experience"
        ));
        assert!(has_state(&tree, &key, "unchecked"));
        check_help(&tree, &key, help);
        press(&mut rt, &key);
        let tree = rt.accessibility_json();
        assert_eq!(property(&tree, &key, "name"), format!("{label}: On"));
        assert!(has_state(&tree, &key, "checked"));
        assert!(text_present(
            node(&tree, "setup-progress").unwrap(),
            "Step 4 of 9 · Experience"
        ));
        let mut expected = fixed.to_vec();
        expected.insert(7, *module);
        assert_eq!(visible_jump_keys(&mut rt), expected);
        let picker = rt.accessibility_json();
        let jump = format!("setup-jump-{module}");
        assert_eq!(property(&picker, &jump, "name"), *label);
        check_help(&picker, &jump, help);
        assert!(!text_present(&picker, "BOGUS"));
        press(&mut rt, "setup-all-steps");
        press(&mut rt, &key);
        assert!(has_state(&rt.accessibility_json(), &key, "unchecked"));
        assert_eq!(visible_jump_keys(&mut rt), fixed);
        press(&mut rt, "setup-all-steps");
    }
    let unchanged = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(unchanged.draft["modules"], original.draft["modules"]);
    assert_eq!(unchanged.draft["currentStep"], "experience");
}

#[test]
fn quiet_body_policy_keeps_every_eligible_module_in_order_and_resists_non_boolean_flags() {
    let all: Vec<_> = GUIDED[8..18].iter().map(|entry| entry.0).collect();
    let (mut rt, _directory) =
        setup_with_draft(json!({"experienceArchetype":"quiet", "modules":modules(&all)}));
    let expected: Vec<_> = GUIDED
        .iter()
        .map(|entry| entry.0)
        .filter(|&id| id != "vessel")
        .collect();
    assert_eq!(visible_jump_keys(&mut rt), expected);
    let (mut rt, _directory) = setup_with_draft(json!({"experienceArchetype":"quiet"}));
    let restored = visible_jump_keys(&mut rt);
    assert!(restored.iter().any(|id| id == "memory"));
    assert!(!restored.iter().any(|id| id == "vessel"));
    let (mut rt, _directory) = setup_with_draft(json!({
        "experienceArchetype":"quiet", "modules":modules(&["tools", "hearing", "memory"])
    }));
    assert_eq!(
        visible_jump_keys(&mut rt),
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "consciousness",
            "persona",
            "hearing",
            "memory",
            "tools",
            "finale"
        ]
    );
    let mut invalid = modules(&[]);
    for (index, key) in all.iter().enumerate() {
        invalid[*key] = match index {
            0 => Value::Null,
            1 => json!(0),
            4 => json!([]),
            _ => json!(1),
        };
    }
    invalid["vessel"] = json!("yes");
    let (mut rt, _directory) = setup_with_draft(json!({"modules": invalid}));
    assert_eq!(
        visible_jump_keys(&mut rt),
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "vessel",
            "consciousness",
            "persona",
            "finale"
        ]
    );
}

#[test]
fn setup_step_labels_resolve_from_step_identity() {
    let (mut rt, _directory) = setup_with_draft(json!({
        "experienceArchetype": "swiss-army",
        "modules": {"screen": true}
    }));
    press(&mut rt, "setup-all-steps");
    let tree = rt.accessibility_json();
    for label in [
        "Welcome",
        "This device",
        "Appearance",
        "Experience",
        "Your profile",
        "Physical vessel",
        "Reasoning engine",
        "Your companion",
        "Hearing",
        "Speech",
        "Thinking",
        "Emotions",
        "Vision",
        "Screen",
        "Proactivity",
        "Artistry",
        "Memory",
        "Tools",
        "Ready for the stage",
    ] {
        assert!(text_present(&tree, label), "missing step label {label}");
    }
    assert!(node(&tree, "setup-jump-tools").is_some());
    assert!(node(&tree, "setup-jump-finale").is_some());
}

#[test]
fn all_modules_enabled_exposes_full_canonical_step_sequence() {
    let all = modules(&[
        "hearing",
        "speech",
        "thinking",
        "emotions",
        "memory",
        "vision",
        "screen",
        "proactivity",
        "artistry",
        "tools",
    ]);
    let (mut rt, _directory) =
        setup_with_draft(json!({"experienceArchetype": "casual", "modules": all}));
    assert_eq!(
        visible_jump_keys(&mut rt),
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "vessel",
            "consciousness",
            "persona",
            "hearing",
            "speech",
            "thinking",
            "emotions",
            "vision",
            "screen",
            "proactivity",
            "artistry",
            "memory",
            "tools",
            "finale",
        ]
    );
}

#[test]
fn module_pruning_hides_gated_steps_and_ignores_non_bool_values() {
    let (mut rt, _directory) =
        setup_with_draft(json!({"experienceArchetype": "casual", "modules": modules(&[])}));
    assert_eq!(
        visible_jump_keys(&mut rt),
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "vessel",
            "consciousness",
            "persona",
            "finale",
        ]
    );

    let mut non_bool = serde_json::Map::new();
    for key in [
        "hearing",
        "speech",
        "thinking",
        "emotions",
        "memory",
        "vision",
        "screen",
        "proactivity",
        "artistry",
        "tools",
    ] {
        non_bool.insert(key.to_owned(), json!("true"));
    }
    let (mut rt, _directory) =
        setup_with_draft(json!({"experienceArchetype": "casual", "modules": non_bool}));
    assert_eq!(
        visible_jump_keys(&mut rt),
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "vessel",
            "consciousness",
            "persona",
            "finale",
        ]
    );

    let mut mixed = modules(&[]).as_object().unwrap().clone();
    mixed.insert("bogus".to_owned(), json!(true));
    mixed.insert(String::new(), json!(true));
    mixed.insert("hearing".to_owned(), json!(true));
    let mut draft = serde_json::Map::new();
    draft.insert("experienceArchetype".to_owned(), json!("casual"));
    draft.insert("modules".to_owned(), Value::Object(mixed));
    let (mut rt, _directory) = setup_with_draft(Value::Object(draft));
    assert_eq!(
        visible_jump_keys(&mut rt),
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "vessel",
            "consciousness",
            "persona",
            "hearing",
            "finale",
        ]
    );
}

#[test]
fn explicit_false_and_vessel_rules_prune_setup_steps() {
    let mut all_on = modules(&[
        "hearing",
        "speech",
        "thinking",
        "emotions",
        "memory",
        "vision",
        "screen",
        "proactivity",
        "artistry",
        "tools",
    ]);
    all_on["speech"] = json!(false);
    let (mut rt, _directory) =
        setup_with_draft(json!({"experienceArchetype": "casual", "modules": all_on}));
    let keys = visible_jump_keys(&mut rt);
    assert!(!keys.contains(&"speech".to_owned()));
    assert_eq!(keys.last().map(String::as_str), Some("finale"));

    let mut vessel_off = modules(&["hearing", "memory", "tools"]);
    vessel_off["vessel"] = json!(false);
    let (mut rt, _directory) =
        setup_with_draft(json!({"experienceArchetype": "casual", "modules": vessel_off}));
    let keys = visible_jump_keys(&mut rt);
    assert!(keys.contains(&"vessel".to_owned()));
    assert_eq!(
        &keys[keys.len() - 4..],
        ["hearing", "memory", "tools", "finale"]
    );

    let mut vessel_on = modules(&["memory", "tools"]);
    vessel_on["vessel"] = json!(true);
    let (mut rt, _directory) =
        setup_with_draft(json!({"experienceArchetype": "quiet", "modules": vessel_on}));
    let keys = visible_jump_keys(&mut rt);
    assert!(!keys.contains(&"vessel".to_owned()));
}

#[test]
fn onboarding_module_presets_match_every_archetype() {
    let quiet = onboarding_module_preset("quiet");
    assert_eq!(quiet["hearing"], false);
    assert_eq!(quiet["speech"], false);
    assert_eq!(quiet["memory"], true);
    assert_eq!(quiet["tools"], true);
    assert_eq!(quiet["vision"], false);

    let muse = onboarding_module_preset("muse");
    assert_eq!(muse["speech"], true);
    assert_eq!(muse["vision"], true);
    assert_eq!(muse["artistry"], true);
    assert_eq!(muse["hearing"], false);

    let copilot = onboarding_module_preset("copilot");
    assert_eq!(copilot["hearing"], true);
    assert_eq!(copilot["proactivity"], true);
    assert_eq!(copilot["vision"], false);
    assert_eq!(copilot["emotions"], false);

    let roommate = onboarding_module_preset("roommate");
    assert_eq!(roommate["proactivity"], true);
    assert_eq!(roommate["vision"], false);
    assert_eq!(roommate["tools"], false);

    for archetype in ["swiss-army", "performer"] {
        let preset = onboarding_module_preset(archetype);
        for key in [
            "hearing",
            "speech",
            "thinking",
            "emotions",
            "memory",
            "vision",
            "proactivity",
            "artistry",
            "tools",
        ] {
            assert_eq!(preset[key], true, "{archetype} {key}");
        }
        assert_eq!(preset["screen"], false);
    }

    for archetype in ["casual", "unknown", ""] {
        let preset = onboarding_module_preset(archetype);
        assert_eq!(preset["hearing"], true);
        assert_eq!(preset["vision"], true);
        assert_eq!(preset["screen"], false);
        assert_eq!(preset["tools"], false);
    }
}

#[test]
fn draft_defaults_and_explicit_module_overlays_survive_normalization() {
    let defaults: OnboardingSettings = serde_json::from_value(json!({})).unwrap();
    assert_eq!(defaults.draft["experienceArchetype"], "casual");
    assert_eq!(
        defaults.draft["modules"],
        onboarding_module_preset("casual")
    );

    let overlaid: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {
            "experienceArchetype": "quiet",
            "modules": {"vision": true, "speech": true}
        }
    }))
    .unwrap();
    assert_eq!(overlaid.draft["experienceArchetype"], "quiet");
    assert_eq!(overlaid.draft["modules"]["vision"], true);
    assert_eq!(overlaid.draft["modules"]["speech"], true);
    assert_eq!(overlaid.draft["modules"]["hearing"], false);
    assert_eq!(overlaid.draft["modules"]["memory"], true);
}

#[test]
fn setup_text_field_edits_and_clears_draft_values() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (mut rt, _directory) = setup_with_draft(json!({
        "userName": "Ada",
        "currentStep": "profile"
    }));
    wait_for(&mut rt, "setup-step-profile");
    assert!(text_present(&rt.accessibility_json(), "Ada"));
    let help = "For example, Alex. Some starter greetings use this name.";
    let initial = rt.accessibility_json();
    let input = node(&initial, "setup-user-name").unwrap();
    assert_eq!(property(input, "input", "name"), "Your name");
    assert_eq!(property(input, "input", "value"), "Ada");
    assert!(text_present(
        node(&initial, "setup-user-name-guide").unwrap(),
        help
    ));
    replace_text(&mut rt, "setup-user-name", "Grace");
    let edited = rt.accessibility_json();
    assert!(text_present(&edited, "Grace"));
    assert!(text_present(
        node(&edited, "setup-step-profile").unwrap(),
        help
    ));
    let handle = rt.state.runtime_handle().unwrap();
    let prior = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(prior.draft["userName"], "Ada");
    assert_eq!(prior.draft["currentStep"], "profile");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["userName"], "Grace");

    jump(&mut rt, "profile");
    replace_text(&mut rt, "setup-user-name", "");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    let cleared = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(cleared.draft["userName"], "");
}

#[test]
fn draft_edit_resumes_after_step_switch() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (mut rt, _directory) = setup_with_draft(json!({
        "userName": "Ada",
        "currentStep": "profile"
    }));
    wait_for(&mut rt, "setup-step-profile");
    replace_text(&mut rt, "setup-user-name", "Grace");

    jump(&mut rt, "appearance");
    wait_for(&mut rt, "setup-step-appearance");
    jump(&mut rt, "profile");
    wait_for(&mut rt, "setup-step-profile");
    assert!(text_present(&rt.accessibility_json(), "Grace"));

    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    let handle = rt.state.runtime_handle().unwrap();
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["userName"], "Grace");
}

#[test]
fn setup_choices_toggles_and_info_steps_write_draft() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (mut rt, _directory) = setup_with_draft(json!({
        "themeMode": "light",
        "subconsciousAsides": true,
        "modules": {"artistry": true},
        "currentStep": "appearance"
    }));
    wait_for(&mut rt, "setup-step-appearance");
    assert!(has_state(
        &rt.accessibility_json(),
        "setup-theme-dark",
        "unchecked"
    ));
    press(&mut rt, "setup-theme-dark");
    assert!(has_state(
        &rt.accessibility_json(),
        "setup-theme-dark",
        "checked"
    ));
    assert!(has_state(
        &rt.accessibility_json(),
        "setup-theme-light",
        "unchecked"
    ));
    press(&mut rt, "setup-theme-dark");
    assert!(has_state(
        &rt.accessibility_json(),
        "setup-theme-dark",
        "checked"
    ));
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-experience");
    let handle = rt.state.runtime_handle().unwrap();
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["themeMode"], "dark");

    jump(&mut rt, "thinking");
    assert!(text_present(
        &rt.accessibility_json(),
        "Thinking asides: On"
    ));
    assert!(has_state(
        &rt.accessibility_json(),
        "setup-asides",
        "checked"
    ));
    assert!(text_present(
        &rt.accessibility_json(),
        "Save a preference for short remarks"
    ));
    press(&mut rt, "setup-asides");
    assert!(has_state(
        &rt.accessibility_json(),
        "setup-asides",
        "unchecked"
    ));
    assert!(text_present(
        &rt.accessibility_json(),
        "Thinking asides: Off"
    ));
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-emotions");
    let toggled = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(toggled.draft["subconsciousAsides"], false);

    jump(&mut rt, "artistry");
    let info = rt.accessibility_json();
    assert!(text_present(&info, "image journal"));
    assert!(!text_present(&info, "W192"));
}

#[test]
fn footer_exposes_back_continue_and_launch_for_step_position() {
    let mut rt = setup();
    let first = rt.accessibility_json();
    assert!(node(&first, "setup-next").is_some());
    assert!(node(&first, "setup-back").is_none());
    assert!(text_present(&first, "Continue"));
    assert!(text_present(&first, "Anima Companion Setup"));
    assert_eq!(property(&first, "setup-next", "name"), "Continue");
    assert_eq!(property(&first, "setup-skip", "name"), "Setup Later");
    assert!(
        property(&first, "setup-skip", "description")
            .contains("Close setup and save your draft for later")
    );
    assert!(text_present(
        node(&first, "setup-step-welcome").unwrap(),
        "Setup Later saves your draft without creating a companion"
    ));

    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-artistry");
    jump(&mut rt, "artistry");
    let unavailable = rt.accessibility_json();
    let step = node(&unavailable, "setup-step-artistry").unwrap();
    assert!(text_present(step, "image generation is disabled"));
    assert!(text_present(
        node(step, "setup-module-unavailable").unwrap(),
        "continue without setting up image generation"
    ));
    assert_eq!(property(&unavailable, "setup-back", "name"), "Back");
    assert_eq!(property(&unavailable, "setup-next", "name"), "Continue");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-memory");
    assert!(node(&rt.accessibility_json(), "setup-module-unavailable").is_none());

    jump(&mut rt, "appearance");
    let middle = rt.accessibility_json();
    assert!(node(&middle, "setup-back").is_some());
    assert!(node(&middle, "setup-next").is_some());

    jump(&mut rt, "finale");
    let finale = rt.accessibility_json();
    assert!(node(&finale, "setup-launch").is_some());
    assert!(node(&finale, "setup-next").is_none());
    assert!(text_present(&finale, "Launch Anima Stage"));
    assert_eq!(
        property(&finale, "setup-launch", "name"),
        "Launch Anima Stage"
    );
    assert!(text_present(
        node(&finale, "setup-progress").unwrap(),
        "Ready for the stage"
    ));
}
