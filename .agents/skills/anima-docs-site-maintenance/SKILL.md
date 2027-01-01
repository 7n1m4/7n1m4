---
name: anima-docs-site-maintenance
description: >-
  Maintain Rune About, official outbound links, build stamps and offline license notices in apps/anima/src/settings.rs. Distinguish user guides from engineering records and check that instructions describe actual local runtime behavior.
---

# About, guides and distribution notices

Start at `apps/anima/src/settings.rs`: `DESTINATIONS` → `Screen::About` → `about` → `AboutPage`. About is part of the Rune app, not a runtime setting or an embedded documentation site. Follow [AGENTS.md](../../../AGENTS.md) and [the migration contract](../../../AGENTS.md#12-repository-and-dependency-direction).

## Trace a user action

- **Settings → About Anima** displays `build_card`. `BuildInfo::compiled` reads `VERSION`, `BRANCH`, `COMMIT` and `BUILT_ON` at compile time; `resolve` trims each independently. A missing stamp is unspecified, not the current checkout, local date or latest release. Do not query a service to fill it in.
- **Documentation** opens [the repository docs](https://github.com/7n1m4/7n1m4/tree/main/docs); **GitHub** opens [the repository](https://github.com/7n1m4/7n1m4). Use the explicit `open_url_then` action, retain the accessible link label and visible destination, and handle both immediate and asynchronous failures. Opening About alone must not initiate network activity.
- **Third-party notices** opens `AboutPage::Notices`. `Reading(&'static Notice)` shows the selected distribution notice, license or Live2D policy as selectable offline text. This is a fixed list, not a file picker. `back` restores the source row and focus; platform Back, Escape and the visible Back button should each unwind one level, not skip the list. Reopening another document must not show text from the previous selection.

## Change the right source

1. For an instruction, follow the named view action into `crates/anima-runtime/src/` before describing a result. Distinguish Rune preview behavior from the retained Flutter comparison path; an existing guide is not proof of availability. Keep task-oriented guides under `docs/content/en/` with `title` and `description` frontmatter. Resolve relative links from the page and keep detailed technical material near its owner. `docs/*.md` holds engineering decisions and records, not a second copy of the manual.
2. For attribution, start with [the distribution notice set](../../../THIRD_PARTY_NOTICES.md) and [verbatim licenses](../../../LICENSES/). `LICENSES` in `settings.rs` pairs each filename with coverage and an `include_str!` of the root text. Keep coverage, order and the root documents consistent. Never accept a path from a model or profile. About does not read Flutter assets or render `docs/content/en/`.
3. Preserve MIT attribution, the two version-specific Spine agreements and user licensing obligations, user-supplied character assets, and the [Cubism legal gate](../../../docs/design-live2d-legal-gate.md). A historical entry does not mean a component ships in the Rust app. Do not bundle Cubism Core. While Flutter ships, keep `apps/flutter/lib/legacy/about/third_party_notices.dart` and its [bundled notices](../../../apps/flutter/assets/notices/README.md) in sync. Only the license texts are byte-identical; the Markdown copy rebases two links.

## Evidence for the coordinator

```sh
cargo test --locked -p anima-app --features ui-test --test about-legacy
cargo test --locked -p anima-app --features ui-test --test settings about_opens_bundled_notice
cargo test --locked -p anima-app --features ui-test --lib about_build_card
```

Check URL requests without launching a browser, and open the actual notice body, not just its menu entry. Headless evidence does not prove a package contains every required distribution file or that the OS accepted the link. Prose-only changes need a link and accuracy review, not a new test.
