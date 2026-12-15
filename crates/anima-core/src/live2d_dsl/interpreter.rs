// SPDX-License-Identifier: GPL-3.0-or-later

//! DSL entry dispatcher / state engine, ported from
//! `packages/live2d-runtime/src/dsl/interpreter.ts` (spec S0 §5).
//!
//! Given a manifest's motion groups, the VM selects an eligible entry
//! (guards → intimacy → time → weighted pick), applies its mutations
//! atomically, runs its command chain through the output ports, writes
//! back the intimacy bonus, presents choices/text, then follows `NextMtn`
//! chains under a hop limit. The renderer is owned by the host; this VM
//! touches only the injected [`Live2dPorts`].

use std::collections::HashMap;
use std::sync::Arc;

use crate::live2d_dsl::command_parser::{parse_command_chain, parse_motion_ref};
use crate::live2d_dsl::ports::{
    default_random, Live2dPorts, PendingChoices, SoundOptions, TextEvent,
};
use crate::live2d_dsl::selector::{filter_eligible_entries, weighted_pick, SelectionContext};
use crate::live2d_dsl::template::interpolate;
use crate::live2d_dsl::types::{DslCommand, DslEntry, DslMotionGroup, ResolvedChoice};
use crate::live2d_dsl::var_store::ReactiveVarStore;

/// Default `NextMtn`/group hop limit per dispatch (TS `maxHops ?? 64`).
pub const DEFAULT_MAX_HOPS: usize = 64;

/// The Live2D DSL entry dispatcher/state engine (TS `DSLVirtualMachine`).
pub struct DslVirtualMachine {
    /// The `VarFloats` heap (survives costume swaps).
    pub vars: ReactiveVarStore,
    groups: HashMap<String, DslMotionGroup>,
    group_order: Vec<String>,
    ports: Live2dPorts,
    random: Arc<dyn Fn() -> f64 + Send + Sync>,
    max_hops: usize,
    language: Option<String>,
    motion_group_enabled: HashMap<String, bool>,
    hit_area_enabled: HashMap<String, bool>,
    pending_choices: Option<PendingChoices>,
}

impl DslVirtualMachine {
    /// Create a VM over the given ports with the default 64-hop limit.
    /// The heap shares the ports' RNG (TS: options random → host random →
    /// `Math.random`; here `ports.random` → [`default_random`]).
    pub fn new(ports: Live2dPorts) -> Self {
        let random = ports.random.clone().unwrap_or_else(default_random);
        Self {
            vars: ReactiveVarStore::new(random.clone()),
            groups: HashMap::new(),
            group_order: Vec::new(),
            ports,
            random,
            max_hops: DEFAULT_MAX_HOPS,
            language: None,
            motion_group_enabled: HashMap::new(),
            hit_area_enabled: HashMap::new(),
            pending_choices: None,
        }
    }

    /// Set the preferred UI language for `Language`-tagged entry variants.
    pub fn set_language(&mut self, language: Option<String>) {
        self.language = language;
    }

    /// Set the maximum `NextMtn`/group hops per dispatch before bailing.
    pub fn set_max_hops(&mut self, max_hops: usize) {
        self.max_hops = max_hops;
    }

    /// Register/replace the motion groups. Heap state is preserved.
    pub fn load_groups(&mut self, groups: Vec<DslMotionGroup>) {
        self.groups.clear();
        self.group_order.clear();
        self.add_groups(&groups);
    }

    /// Merge more groups in without clearing. Every trimmed non-empty
    /// `VarFloat` name is touched, so the heap snapshot shows all declared
    /// variables at 0 (TS `addGroups`).
    pub fn add_groups(&mut self, groups: &[DslMotionGroup]) {
        for group in groups {
            if !self.groups.contains_key(&group.name) {
                self.group_order.push(group.name.clone());
            }
            self.groups.insert(group.name.clone(), group.clone());
            for entry in &group.entries {
                for vf in &entry.var_floats {
                    let name = vf.name.trim();
                    if !name.is_empty() {
                        self.vars.touch(name);
                    }
                }
            }
        }
    }

    fn intimacy(&self) -> f64 {
        self.ports
            .intimacy
            .as_ref()
            .map_or(0.0, |store| store.get_intimacy())
    }

    fn now_ms(&self) -> Option<i64> {
        self.ports.clock.as_ref().map(|clock| clock())
    }

    /// Whether a named motion pool is enabled (`motions` gate).
    pub fn is_motion_group_enabled(&self, name: &str) -> bool {
        self.motion_group_enabled.get(name).copied().unwrap_or(true)
    }

    /// Whether a named hit area is enabled (`hit_areas` gate).
    pub fn is_hit_area_enabled(&self, name: &str) -> bool {
        self.hit_area_enabled.get(name).copied().unwrap_or(true)
    }

    /// Whether a `Choices` menu awaits selection.
    pub fn has_pending_choices(&self) -> bool {
        self.pending_choices.is_some()
    }

    /// The pending `Choices` menu, when one is open.
    pub fn get_pending_choices(&self) -> Option<&PendingChoices> {
        self.pending_choices.as_ref()
    }

    /// Dispatch a trigger by group name (`Group[#lane][:item]`). Returns
    /// the final executed entry, or `None` when no eligible entry exists.
    pub fn dispatch(&mut self, target: &str) -> Option<DslEntry> {
        let motion_ref = parse_motion_ref(target);
        // A `#lane` hint must not shadow a group literally named `Sound#1`:
        // try the full name first when it exists and the base group does not.
        if motion_ref.lane.is_some()
            && self.groups.contains_key(target)
            && !self.groups.contains_key(&motion_ref.group)
        {
            return self.run_group(target, motion_ref.item.as_deref(), 0);
        }
        let group = motion_ref.group.clone();
        self.run_group(&group, motion_ref.item.as_deref(), 0)
    }

    /// Resume a pending choice menu: pick by index and follow its
    /// `NextMtn`. Out-of-range indexes are a safe no-op (still consuming
    /// the pending menu, mirroring TS).
    pub fn select_choice(&mut self, index: usize) -> Option<DslEntry> {
        let pending = self.pending_choices.take()?;
        let choice = pending.choices.get(index)?;
        let next = choice.next_mtn.clone()?;
        self.dispatch(&next)
    }

    /// Execute a raw `;`-delimited command chain (parsed + run).
    pub fn run_command_chain(&mut self, chain: &str) {
        let commands = parse_command_chain(Some(chain));
        self.run_commands(&commands, 0);
    }

    fn find_group_key(&self, name: &str) -> Option<String> {
        if self.groups.contains_key(name) {
            return Some(name.to_string());
        }
        // Case-insensitive / singular-plural fallback over insertion order
        // (e.g. `choices` -> `choice`, `CHOICE` -> `choice`).
        let lower = name.to_ascii_lowercase();
        self.group_order
            .iter()
            .find(|key| {
                let key_lower = key.to_ascii_lowercase();
                key_lower == lower
                    || (lower.ends_with('s') && key_lower == lower[..lower.len() - 1])
                    || (key_lower.ends_with('s') && lower == key_lower[..key_lower.len() - 1])
            })
            .cloned()
    }

    fn run_group(&mut self, group_name: &str, item: Option<&str>, hop: usize) -> Option<DslEntry> {
        if hop > self.max_hops {
            // Cycles are possible in hand-authored NextMtn chains; bail
            // loudly via events, not console.
            if let Some(show_text) = &self.ports.show_text {
                show_text(TextEvent {
                    text: format!(
                        "[live2d-runtime] NextMtn chain exceeded {} hops at \"{}\" \u{2014} possible cycle; bailing.",
                        self.max_hops, group_name
                    ),
                    duration: None,
                    entry: DslEntry::default(),
                });
            }
            return None;
        }
        let key = self.find_group_key(group_name)?;
        let entry: DslEntry = {
            let group = self.groups.get(&key)?;
            // Clone candidates so selection borrows end before execution
            // (execution mutates the heap and may recurse into `run_group`).
            let mut candidates: Vec<DslEntry> = group.entries.clone();
            if let Some(item) = item {
                // 1. Exact Name match (named entries: `Leaveon`, `cos`, ...).
                if let Some(named) = candidates.iter().find(|e| e.name.as_deref() == Some(item)) {
                    candidates = vec![named.clone()];
                } else if !item.is_empty() && item.bytes().all(|b| b.is_ascii_digit()) {
                    // 2. Positional index. Only fully-numeric items count, so a
                    // voice id like `011501_002_05_02` never coerces to 11501.
                    if let Ok(idx) = item.parse::<usize>() {
                        if let Some(indexed) = candidates.get(idx) {
                            candidates = vec![indexed.clone()];
                        }
                    }
                }
            }
            if let Some(language) = &self.language {
                let matches: Vec<DslEntry> = candidates
                    .iter()
                    .filter(|e| {
                        e.language
                            .as_deref()
                            .is_some_and(|l| l.eq_ignore_ascii_case(language))
                    })
                    .cloned()
                    .collect();
                if !matches.is_empty() {
                    candidates = matches;
                }
            }
            let intimacy = self.intimacy();
            let now_ms = self.now_ms();
            let mut ctx = SelectionContext {
                vars: &mut self.vars,
                intimacy,
                now_ms,
            };
            let eligible = filter_eligible_entries(&candidates, &mut ctx);
            weighted_pick(&eligible, &*self.random)?.clone()
        };
        Some(self.execute_entry(&entry, hop))
    }

    fn execute_entry(&mut self, entry: &DslEntry, hop: usize) -> DslEntry {
        // 1. Atomic guard+mutation application.
        self.vars.apply_all(&entry.var_floats);

        // 2. Command chain.
        if let Some(command) = &entry.command {
            let commands = parse_command_chain(Some(command));
            self.run_commands(&commands, hop);
        }

        // 3. Bound sound + expression.
        if let (Some(sound), Some(play)) = (&entry.sound, &self.ports.play_sound) {
            play(
                sound.clone(),
                SoundOptions {
                    channel: entry.sound_channel.unwrap_or(0),
                    is_loop: entry.sound_loop,
                    volume: entry.sound_volume,
                },
            );
        }
        if let (Some(expression), Some(apply)) = (&entry.expression, &self.ports.apply_expression) {
            apply(expression.clone());
        }

        // 4. Intimacy reward write-back.
        if let (Some(bonus), Some(store)) =
            (entry.intimacy.and_then(|b| b.bonus), &self.ports.intimacy)
        {
            if bonus != 0.0 {
                store.add_intimacy(bonus);
                let next = store.get_intimacy();
                if let Some(changed) = &self.ports.on_intimacy_changed {
                    changed(next, bonus);
                }
            }
        }

        // 5. Choices / text through the UI bridge (interpolated).
        let text = entry
            .text
            .as_ref()
            .map(|raw| interpolate(raw, &self.vars, self.intimacy(), self.now_ms()));
        if !entry.choices.is_empty() {
            let choices: Vec<ResolvedChoice> = entry
                .choices
                .iter()
                .map(|choice| ResolvedChoice {
                    text: interpolate(&choice.text, &self.vars, self.intimacy(), self.now_ms()),
                    next_mtn: choice.next_mtn.clone(),
                })
                .collect();
            let pending = PendingChoices {
                text,
                text_duration: entry.text_duration,
                choices,
                entry: entry.clone(),
            };
            self.pending_choices = Some(pending.clone());
            if let Some(show_choices) = &self.ports.show_choices {
                show_choices(pending);
            }
            // A Choices menu suspends the chain until select_choice().
            return entry.clone();
        }
        if let (Some(text), Some(show_text)) = (&text, &self.ports.show_text) {
            if !text.is_empty() {
                show_text(TextEvent {
                    text: text.clone(),
                    duration: entry.text_duration,
                    entry: entry.clone(),
                });
            }
        }

        // 6. PostCommand runs after immediate effects resolve (never on
        // the Choices path above).
        if let Some(post) = &entry.post_command {
            let commands = parse_command_chain(Some(post));
            self.run_commands(&commands, hop);
        }

        // 7. Follow NextMtn.
        if let Some(next_mtn) = &entry.next_mtn {
            let next = parse_motion_ref(next_mtn);
            let group = next.group.clone();
            let item = next.item.clone();
            let followed = self.run_group(&group, item.as_deref(), hop + 1);
            return followed.unwrap_or_else(|| entry.clone());
        }
        entry.clone()
    }

    fn run_commands(&mut self, commands: &[DslCommand], hop: usize) {
        for command in commands {
            match command {
                DslCommand::StartMtn { target, .. } => {
                    // Always a viewport motion directive; also a DSL group
                    // dispatch when the VM holds that group (exact key).
                    if let Some(start) = &self.ports.start_motion {
                        start(target.clone());
                    }
                    if self.groups.contains_key(&target.group) {
                        let group = target.group.clone();
                        let item = target.item.clone();
                        self.run_group(&group, item.as_deref(), hop + 1);
                    }
                }
                DslCommand::ClearExp { .. } => {
                    if let Some(clear) = &self.ports.clear_expressions {
                        clear();
                    }
                }
                DslCommand::ChangeCos {
                    model_file, index, ..
                } => {
                    // Heap + intimacy deliberately untouched: a costume swap
                    // only swaps the renderable.
                    if let Some(will_swap) = &self.ports.on_costume_will_swap {
                        will_swap(model_file.clone(), *index);
                    }
                    if let Some(swap) = &self.ports.change_costume {
                        swap(model_file.clone(), *index);
                    }
                }
                DslCommand::Motions {
                    enabled, target, ..
                } => {
                    self.motion_group_enabled
                        .insert(target.group.clone(), *enabled);
                    if let Some(set_enabled) = &self.ports.set_motion_group_enabled {
                        set_enabled(target.clone(), *enabled);
                    }
                }
                DslCommand::MouseTracking { enabled, .. } => {
                    if let Some(set) = &self.ports.set_mouse_tracking {
                        set(*enabled);
                    }
                }
                DslCommand::EyeBlink { enabled, .. } => {
                    if let Some(set) = &self.ports.set_eye_blink {
                        set(*enabled);
                    }
                }
                DslCommand::StopSound { channel, .. } => {
                    if let Some(stop) = &self.ports.stop_sound {
                        stop(*channel);
                    }
                }
                DslCommand::ReplaceTex {
                    texture_index,
                    file,
                    ..
                } => {
                    if let Some(replace) = &self.ports.replace_texture {
                        replace(*texture_index, file.clone());
                    }
                }
                DslCommand::HitAreas {
                    enabled, targets, ..
                } => {
                    for target in targets {
                        self.hit_area_enabled.insert(target.clone(), *enabled);
                    }
                }
                DslCommand::Noop { .. } => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live2d_dsl::ports::IntimacyStore;
    use crate::live2d_dsl::types::{DslChoice, IntimacyBounds, MotionRef, VarFloat};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    // ------------------------------------------------------------------
    // Recorder host mirroring the TS makeHost() spies
    // (interpreter.test.ts). Self-contained: L-DSL-6 owns the shared
    // harness mirror; this recorder stays local to the VM tests.
    // ------------------------------------------------------------------

    #[derive(Default)]
    struct Rec {
        intimacy: Arc<Mutex<f64>>,
        motions: Arc<Mutex<Vec<MotionRef>>>,
        cleared: Arc<Mutex<i64>>,
        applied: Arc<Mutex<Vec<String>>>,
        costume: Arc<Mutex<Vec<crate::live2d_dsl::ports::CostumeSwap>>>,
        will_swap: Arc<Mutex<Vec<crate::live2d_dsl::ports::CostumeSwap>>>,
        texts: Arc<Mutex<Vec<String>>>,
        choices_events: Arc<Mutex<i64>>,
        intimacy_changes: Arc<Mutex<Vec<(f64, f64)>>>,
        sounds: Arc<Mutex<Vec<(String, i64)>>>,
        stopped: Arc<Mutex<Vec<i64>>>,
        mouse: Arc<Mutex<Vec<bool>>>,
        blink: Arc<Mutex<Vec<bool>>>,
        textures: Arc<Mutex<Vec<(i64, String)>>>,
        gates: Arc<Mutex<HashMap<String, bool>>>,
        stopped_groups: Arc<Mutex<Vec<String>>>,
    }

    struct MemIntimacy(Arc<Mutex<f64>>);

    impl IntimacyStore for MemIntimacy {
        fn get_intimacy(&self) -> f64 {
            *self.0.lock().unwrap()
        }
        fn add_intimacy(&self, delta: f64) {
            *self.0.lock().unwrap() += delta;
        }
    }

    impl Rec {
        fn new(intimacy: f64) -> Self {
            let rec = Self::default();
            *rec.intimacy.lock().unwrap() = intimacy;
            rec
        }

        fn ports(&self, random_value: f64) -> Live2dPorts {
            self.ports_with_random(Arc::new(move || random_value))
        }

        fn ports_with_random(&self, random: Arc<dyn Fn() -> f64 + Send + Sync>) -> Live2dPorts {
            let motions = self.motions.clone();
            let gates = self.gates.clone();
            let stopped_groups = self.stopped_groups.clone();
            let sounds = self.sounds.clone();
            let stopped = self.stopped.clone();
            let applied = self.applied.clone();
            let cleared = self.cleared.clone();
            let costume = self.costume.clone();
            let will_swap = self.will_swap.clone();
            let mouse = self.mouse.clone();
            let blink = self.blink.clone();
            let textures = self.textures.clone();
            let texts = self.texts.clone();
            let choices_events = self.choices_events.clone();
            let intimacy_changes = self.intimacy_changes.clone();
            Live2dPorts {
                start_motion: Some(Arc::new(move |motion_ref| {
                    motions.lock().unwrap().push(motion_ref);
                })),
                set_motion_group_enabled: Some(Arc::new(move |motion_ref, enabled| {
                    gates
                        .lock()
                        .unwrap()
                        .insert(motion_ref.group.clone(), enabled);
                    if !enabled {
                        stopped_groups
                            .lock()
                            .unwrap()
                            .push(motion_ref.group.clone());
                    }
                })),
                play_sound: Some(Arc::new(move |file, options| {
                    sounds.lock().unwrap().push((file, options.channel));
                })),
                stop_sound: Some(Arc::new(move |channel| {
                    stopped.lock().unwrap().push(channel);
                })),
                apply_expression: Some(Arc::new(move |file| {
                    applied.lock().unwrap().push(file);
                })),
                clear_expressions: Some(Arc::new(move || {
                    *cleared.lock().unwrap() += 1;
                })),
                change_costume: Some(Arc::new(move |model_file, index| {
                    costume.lock().unwrap().push((model_file, index));
                })),
                set_mouse_tracking: Some(Arc::new(move |enabled| {
                    mouse.lock().unwrap().push(enabled);
                })),
                set_eye_blink: Some(Arc::new(move |enabled| {
                    blink.lock().unwrap().push(enabled);
                })),
                replace_texture: Some(Arc::new(move |index, file| {
                    textures.lock().unwrap().push((index, file));
                })),
                show_text: Some(Arc::new(move |event| {
                    texts.lock().unwrap().push(event.text);
                })),
                show_choices: Some(Arc::new(move |_| {
                    *choices_events.lock().unwrap() += 1;
                })),
                on_costume_will_swap: Some(Arc::new(move |model_file, index| {
                    will_swap.lock().unwrap().push((model_file, index));
                })),
                on_intimacy_changed: Some(Arc::new(move |next, delta| {
                    intimacy_changes.lock().unwrap().push((next, delta));
                })),
                intimacy: Some(Arc::new(MemIntimacy(self.intimacy.clone()))),
                clock: None,
                random: Some(random),
            }
        }

        fn intimacy(&self) -> f64 {
            *self.intimacy.lock().unwrap()
        }

        fn set_intimacy(&self, value: f64) {
            *self.intimacy.lock().unwrap() = value;
        }
    }

    fn vf1(name: &str, code: &str) -> VarFloat {
        VarFloat::condition(name, code)
    }

    fn vf2(name: &str, code: &str) -> VarFloat {
        VarFloat::mutation(name, code)
    }

    fn grp(name: &str, entries: Vec<DslEntry>) -> DslMotionGroup {
        DslMotionGroup {
            name: name.to_string(),
            entries,
        }
    }

    fn vm_with(groups: Vec<DslMotionGroup>, rec: &Rec) -> DslVirtualMachine {
        let mut vm = DslVirtualMachine::new(rec.ports(0.0));
        vm.load_groups(groups);
        vm
    }

    // ------------------------------------------------------------------
    // VM pins (TS test/interpreter.test.ts, 13 cases)
    // ------------------------------------------------------------------

    #[test]
    fn vm_promise_toggle_dispatch() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![
                grp(
                    "A",
                    vec![DslEntry {
                        var_floats: vec![vf1("var", "equal 1"), vf2("var", "assign 0")],
                        ..Default::default()
                    }],
                ),
                grp(
                    "B",
                    vec![DslEntry {
                        var_floats: vec![vf1("var", "equal 0"), vf2("var", "assign 1")],
                        ..Default::default()
                    }],
                ),
            ],
            &rec,
        );
        vm.vars.set("var", 1.0);
        let executed = vm.dispatch("A").expect("A resolves at var=1");
        assert_eq!(executed.var_floats[1].code, "assign 0");
        assert_eq!(vm.vars.get("var"), 0.0);
        assert!(vm.dispatch("A").is_none());
        assert!(vm.dispatch("B").is_some());
        assert_eq!(vm.vars.get("var"), 1.0);
    }

    #[test]
    fn vm_flandre_start_chain() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![grp(
                "Start",
                vec![DslEntry {
                    command: Some(
                        "start_mtn B10;start_mtn Sound#1:011501_051_01_01;start_mtn Face#2:07;clear_exp"
                            .to_string(),
                    ),
                    var_floats: vec![vf2("act", "assign 1")],
                    ..Default::default()
                }],
            )],
            &rec,
        );
        vm.dispatch("Start");
        assert_eq!(vm.vars.get("act"), 1.0);
        let groups: Vec<String> = rec
            .motions
            .lock()
            .unwrap()
            .iter()
            .map(|m| m.group.clone())
            .collect();
        for expected in ["B10", "Sound", "Face"] {
            assert!(groups.iter().any(|g| g == expected), "{groups:?}");
        }
        assert!(*rec.cleared.lock().unwrap() > 0);
    }

    #[test]
    fn vm_bound_sound_expression_text() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![grp(
                "Sound#1",
                vec![DslEntry {
                    sound: Some("Motions_Sound#1_0_Sound_0.wav".to_string()),
                    sound_channel: Some(1),
                    expression: Some("exp01.exp3".to_string()),
                    text: Some("これは咲夜が着付けしてくれたの！".to_string()),
                    ..Default::default()
                }],
            )],
            &rec,
        );
        vm.dispatch("Sound#1");
        assert_eq!(
            *rec.sounds.lock().unwrap(),
            vec![("Motions_Sound#1_0_Sound_0.wav".to_string(), 1)]
        );
        assert_eq!(*rec.applied.lock().unwrap(), vec!["exp01.exp3".to_string()]);
        assert!(rec
            .texts
            .lock()
            .unwrap()
            .contains(&"これは咲夜が着付けしてくれたの！".to_string()));
    }

    #[test]
    fn vm_tapbody_intimacy_bonus_writeback() {
        let rec = Rec::new(0.0);
        // Varying RNG: the constant-0 recorder would always pick the first
        // weighted entry, so the high-intimacy pool check needs real rolls.
        let counter = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut vm = DslVirtualMachine::new(rec.ports_with_random(Arc::new(move || {
            let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            ((n.wrapping_mul(2_654_435_761) % 1000) as f64) / 1000.0
        })));
        vm.load_groups(vec![grp(
            "Tapbody",
            vec![
                DslEntry {
                    command: Some("start_mtn B40".to_string()),
                    intimacy: Some(IntimacyBounds {
                        bonus: Some(1.0),
                        ..Default::default()
                    }),
                    weight: Some(1.0),
                    ..Default::default()
                },
                DslEntry {
                    command: Some("start_mtn B50".to_string()),
                    intimacy: Some(IntimacyBounds {
                        min: Some(100.0),
                        bonus: Some(1.0),
                        ..Default::default()
                    }),
                    weight: Some(1.0),
                    ..Default::default()
                },
            ],
        )]);
        let entry = vm.dispatch("Tapbody").expect("low entry resolves");
        assert_eq!(entry.command.as_deref(), Some("start_mtn B40"));
        assert_eq!(rec.intimacy(), 1.0);
        assert_eq!(*rec.intimacy_changes.lock().unwrap(), vec![(1.0, 1.0)]);

        // At higher intimacy both entries pool and both can appear.
        rec.set_intimacy(500.0);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            seen.insert(
                vm.dispatch("Tapbody")
                    .and_then(|e| e.command)
                    .unwrap_or_default(),
            );
        }
        assert_eq!(seen.len(), 2);
    }

    fn tapchange_menu() -> DslMotionGroup {
        grp(
            "Tapchange",
            vec![DslEntry {
                text: Some("菜单".to_string()),
                text_duration: Some(5000.0),
                choices: vec![
                    DslChoice {
                        text: "更换造型：原版皮肤".to_string(),
                        next_mtn: Some("Next:cos".to_string()),
                    },
                    DslChoice {
                        text: "放置动作".to_string(),
                        next_mtn: Some("Leave60_70_80".to_string()),
                    },
                ],
                ..Default::default()
            }],
        )
    }

    #[test]
    fn vm_choices_menu_presented_and_suspends() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![
                tapchange_menu(),
                grp(
                    "Next",
                    vec![DslEntry {
                        command: Some("change_cos model1.json".to_string()),
                        ..Default::default()
                    }],
                ),
            ],
            &rec,
        );
        vm.dispatch("Tapchange");
        assert!(vm.has_pending_choices());
        assert_eq!(*rec.choices_events.lock().unwrap(), 1);
        let pending = vm.get_pending_choices().expect("pending menu");
        assert_eq!(pending.text.as_deref(), Some("菜单"));
        assert_eq!(pending.text_duration, Some(5000.0));
        assert_eq!(pending.choices.len(), 2);
        assert_eq!(pending.choices[0].text, "更换造型：原版皮肤");
        assert_eq!(pending.choices[0].next_mtn.as_deref(), Some("Next:cos"));
    }

    #[test]
    fn vm_select_choice_follows_nextmtn_and_preserves_heap() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![
                tapchange_menu(),
                grp(
                    "Next",
                    vec![DslEntry {
                        command: Some("change_cos model1.json".to_string()),
                        ..Default::default()
                    }],
                ),
            ],
            &rec,
        );
        vm.vars.set("KeepMe", 7.0);
        vm.dispatch("Tapchange");
        vm.select_choice(0);
        assert_eq!(
            *rec.will_swap.lock().unwrap(),
            vec![("model1.json".to_string(), None)]
        );
        assert_eq!(
            *rec.costume.lock().unwrap(),
            vec![("model1.json".to_string(), None)]
        );
        assert_eq!(vm.vars.get("KeepMe"), 7.0);
        assert!(!vm.has_pending_choices());
    }

    #[test]
    fn vm_select_choice_out_of_range_noop() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(vec![tapchange_menu()], &rec);
        vm.dispatch("Tapchange");
        assert!(vm.select_choice(99).is_none());
        assert!(!vm.has_pending_choices());
    }

    #[test]
    fn vm_choices_suspend_queued_transition_until_selection() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![
                grp(
                    "Menu",
                    vec![DslEntry {
                        choices: vec![DslChoice {
                            text: "Go".to_string(),
                            next_mtn: Some("Next:cos".to_string()),
                        }],
                        // Queued transition behind the suspended menu: neither
                        // the post-command nor this NextMtn may run pre-selection.
                        post_command: Some("change_cos queued.json".to_string()),
                        next_mtn: Some("Next:never".to_string()),
                        ..Default::default()
                    }],
                ),
                grp(
                    "Next",
                    vec![
                        DslEntry {
                            name: Some("cos".to_string()),
                            command: Some("change_cos model1.json".to_string()),
                            ..Default::default()
                        },
                        DslEntry {
                            name: Some("never".to_string()),
                            command: Some("change_cos never.json".to_string()),
                            ..Default::default()
                        },
                    ],
                ),
            ],
            &rec,
        );
        vm.dispatch("Menu");
        assert!(vm.has_pending_choices());
        assert!(rec.costume.lock().unwrap().is_empty());
        vm.select_choice(0);
        assert_eq!(
            *rec.costume.lock().unwrap(),
            vec![("model1.json".to_string(), None)]
        );
        assert!(!vm.has_pending_choices());
    }

    #[test]
    fn vm_double_click_guard() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![
                grp(
                    "DoubliClick",
                    vec![DslEntry {
                        text: Some("菜单{$br}好感度: {$vi_IntimacyVI}".to_string()),
                        choices: vec![DslChoice {
                            text: "送礼".to_string(),
                            next_mtn: Some("送礼菜单#99".to_string()),
                        }],
                        var_floats: vec![
                            vf1("DoubleClickTimer", "greater 0"),
                            vf2("DoubleClickTimer", "assign 0"),
                        ],
                        ..Default::default()
                    }],
                ),
                grp(
                    "DoubliClickAdd",
                    vec![DslEntry {
                        var_floats: vec![vf2("DoubleClickTimer", "add 1")],
                        ..Default::default()
                    }],
                ),
            ],
            &rec,
        );
        assert!(vm.dispatch("DoubliClick").is_none());
        assert!(!vm.has_pending_choices());
        vm.dispatch("DoubliClickAdd");
        assert_eq!(vm.vars.get("DoubleClickTimer"), 1.0);
        assert!(vm.dispatch("DoubliClick").is_some());
        assert!(vm.has_pending_choices());
        assert_eq!(vm.vars.get("DoubleClickTimer"), 0.0);
    }

    #[test]
    fn vm_feature_ports_routing() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![grp(
                "ctl",
                vec![DslEntry {
                    command: Some(
                        "motions disable Leave60_70_80;mouse_tracking enable;stop_sound 2;replace_tex 0 base.png"
                            .to_string(),
                    ),
                    ..Default::default()
                }],
            )],
            &rec,
        );
        vm.dispatch("ctl");
        assert!(!vm.is_motion_group_enabled("Leave60_70_80"));
        assert_eq!(rec.gates.lock().unwrap().get("Leave60_70_80"), Some(&false));
        assert_eq!(*rec.mouse.lock().unwrap(), vec![true]);
        assert_eq!(*rec.stopped.lock().unwrap(), vec![2]);
        assert_eq!(
            *rec.textures.lock().unwrap(),
            vec![(0, "base.png".to_string())]
        );
        // eye_blink + hit_areas route through their own surfaces.
        vm.run_command_chain("eye_blink disable;hit_areas disable head,menu");
        assert_eq!(*rec.blink.lock().unwrap(), vec![false]);
        assert!(!vm.is_hit_area_enabled("head"));
        assert!(!vm.is_hit_area_enabled("menu"));
    }

    #[test]
    fn vm_nextmtn_hop_limit_bails() {
        let rec = Rec::new(0.0);
        let mut vm = DslVirtualMachine::new(rec.ports(0.0));
        vm.set_max_hops(5);
        vm.load_groups(vec![grp(
            "Loop",
            vec![DslEntry {
                next_mtn: Some("Loop".to_string()),
                ..Default::default()
            }],
        )]);
        let result = vm.dispatch("Loop");
        assert!(result.is_some());
        assert!(rec
            .texts
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.contains("exceeded")));
    }

    #[test]
    fn vm_next_item_index_selection() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![
                grp(
                    "Open",
                    vec![DslEntry {
                        next_mtn: Some("送礼#99:2".to_string()),
                        ..Default::default()
                    }],
                ),
                grp(
                    "送礼",
                    vec![
                        DslEntry {
                            command: Some("start_mtn X;start_mtn Sound#1:item0".to_string()),
                            ..Default::default()
                        },
                        DslEntry {
                            command: Some("start_mtn X;start_mtn Sound#1:item1".to_string()),
                            ..Default::default()
                        },
                        DslEntry {
                            command: Some("start_mtn X;start_mtn Sound#1:item2".to_string()),
                            ..Default::default()
                        },
                    ],
                ),
            ],
            &rec,
        );
        let result = vm.dispatch("Open").expect("indexed entry resolves");
        assert!(result
            .command
            .as_deref()
            .unwrap_or_default()
            .contains("item2"));
    }

    #[test]
    fn vm_group_name_fallback_matching() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![grp(
                "choice",
                vec![DslEntry {
                    choices: vec![DslChoice {
                        text: "Option A".to_string(),
                        next_mtn: Some("A".to_string()),
                    }],
                    ..Default::default()
                }],
            )],
            &rec,
        );
        assert!(vm.dispatch("choices").is_some());
        assert!(vm.has_pending_choices());
        assert_eq!(
            vm.get_pending_choices().map(|p| p.choices[0].text.as_str()),
            Some("Option A")
        );
        vm.select_choice(0);
        assert!(vm.dispatch("CHOICE").is_some());
        assert!(vm.has_pending_choices());
    }

    #[test]
    fn delayed_motion_precedes_variable_change() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![
                grp(
                    "Delayed",
                    vec![DslEntry {
                        // `delay` is an unrecognized verb preserved as a
                        // Noop so the sequencer keeps it ahead of `wave`.
                        command: Some("delay 250;start_mtn wave".to_string()),
                        next_mtn: Some("Assign".to_string()),
                        ..Default::default()
                    }],
                ),
                grp(
                    "Assign",
                    vec![DslEntry {
                        var_floats: vec![vf2("x", "assign 2")],
                        ..Default::default()
                    }],
                ),
            ],
            &rec,
        );
        vm.vars.set("x", 0.0);
        vm.dispatch("Delayed");
        let groups: Vec<String> = rec
            .motions
            .lock()
            .unwrap()
            .iter()
            .map(|m| m.group.clone())
            .collect();
        assert_eq!(groups, vec!["wave".to_string()]);
        assert_eq!(vm.vars.get("x"), 2.0);
    }

    #[test]
    fn vm_language_preference() {
        let rec = Rec::new(0.0);
        let mut vm = vm_with(
            vec![grp(
                "Greet",
                vec![
                    DslEntry {
                        text: Some("こんにちは".to_string()),
                        language: Some("ja".to_string()),
                        ..Default::default()
                    },
                    DslEntry {
                        text: Some("Hello".to_string()),
                        language: Some("en".to_string()),
                        ..Default::default()
                    },
                ],
            )],
            &rec,
        );
        vm.set_language(Some("en".to_string()));
        vm.dispatch("Greet");
        assert!(rec.texts.lock().unwrap().contains(&"Hello".to_string()));
    }
}
