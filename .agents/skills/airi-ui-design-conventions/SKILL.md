---
name: airi-ui-design-conventions
description: >-
  Build accessible Rune controls and adaptive layouts with apps/anima/src/theme.rs, settings.rs and adaptive.rs. Trace OKLCH contrast, dynamic hue, reduced motion, keyboard focus, phone insets, tablet reflow and modal Back handling.
---

# Rune controls, color and adaptive layout

Start with `apps/anima/src/theme.rs` (`Theme`, `action`, `field_changed`, `Selected`) and `apps/anima/src/adaptive.rs` (`view`, `overlay`, `dismiss`). Follow [AGENTS.md](../../../AGENTS.md) and [the local app contract](../../../ARCHITECTURE.md). Use the shared Rune kit, not a second palette or Material widget layer.

## Choose the control for the task

- Use `theme::primary` for the main action, `button` for alternatives and `tx_button` for focus or native effects. Keep stable keys, visible focus and Return/Space activation. Shared actions have a 48-point minimum touch target. Label a switch and expose `.checked(...)`; `Selected::selected` announces the choice in a group. Hide decorative shapes from accessibility, not the name or the action.
- `field` provides a labelled input; `field_changed` receives the edited value before its callback, useful for invalidating stale results. `area` is a bounded multiline document editor whose Return inserts a newline. Do not reuse it for a chat submit shortcut. Pair color with descriptive text, announce success as status and actionable failures as alerts. Avoid exposing a skeleton's hidden content or stacking stale messages.
- `Theme::at_millis` maps `ThemeSettings` into gamut-mapped OKLCH, corrects contrast on opaque `bg`, `surface` and `subtle`, and chooses black or white `on_accent`. Keep reading surfaces opaque over imagery. Target 4.5:1 for normal text/action labels and 3:1 for focus. Test both polarities and zero chroma; a corrected output color is not a persisted hue.

## Diagnose motion and appearance

`apps/anima/src/shell.rs` applies the profile snapshot and schedules dynamic color updates. `Theme::new` avoids a clock read for fixed or reduced palettes. Dynamic hue rotates once per hour without changing storage. Respect reduced motion from General Preferences and the host; avoid forced animations inside a reduced scope. Test the actual feedback as well as the theme calculation.

`apps/anima/src/settings.rs` previews a draft in `appearance`. The 24 choices in `SWATCHES` retain exact hue values; picking one disables dynamic hue. Dynamic mode disables manual hue but not vibrancy. Reset restores the palette from `ThemeSettings::default()` without changing brightness. Only **Save theme** commits. See [settings](../airi-settings/SKILL.md) for persistence. `apps/flutter/lib/theme/app_theme.dart` is a behavior reference, not the native color algorithm.

## Diagnose clipped controls or lost edits

- `adaptive::view` owns the mobile Stage/Chat layout. Keep the keyed conversation and composer through reflow. Tablet starts at 768 points only if safe width fits the 56-point rail, 240-point stage and at least 320 points of chat. Constrain resize to the remaining space. Use the larger of the keyboard inset and bottom safe area, never their sum. Settings, Appearance and About use `settings::view`, not the Stage overlay.
- A committed horizontal right swipe of at least 56 points opens contacts. Only the drawer handle accepts the downward dismissal drag; scrolling and cancellation must not dismiss. Sibling overlays replace each other, pause the stage and restore the originating focus on dismissal. Back closes the top layer before leaving the conversation; do not duplicate the draft or session to manage layout.

## Evidence for the coordinator

```sh
cargo test --locked -p anima-app --features ui-test --test theme --test adaptive
cargo test --locked -p anima-app --features ui-test --test settings-legacy-d all_twenty_four_swatches
cargo test --locked -p anima-app --features ui-test --lib theme::tests
```

These headless tests exercise production views, not a live compositor. Inspect keyboard navigation, text scaling, contrast over real imagery and motion manually on the user's Wayland compositor. Do not infer visual or screen-reader parity from an accessibility tree alone.
