---
name: airi-docs-site-maintenance
description: >-
  Maintain docs/content/en user guides, root docs/*.md engineering record, and Flutter About third-party notices. No in-app docs viewer: About opens external docs links and bundles notices separately. Translation keys use airi-i18n-localization.
---

# Docs maintenance: content + About notices (no viewer)

## Ownership

- Rust daemon (`crates/anima-daemon`, `crates/anima-core`) owns state/business logic; Flutter (`apps/flutter`) is the sole renderer and holds only view/client-local state. Docs never move logic: `docs/README.md` (code wins; fix the doc when they disagree).
- This skill: `docs/content/en/**/*.md` user guides, root `docs/*.md` engineering record, and the About notices surface. Translation keys/locales: `airi-i18n-localization`. Release packaging: `airi-release-packaging-deploy`.

## Two doc trees (do not duplicate)

- Root `docs/*.md`: engineering record — architecture, decisions, RFCs (`arch-*`, `design-*`/`decision-*`, `proposal-*`/`project-*`, `research-*`). Shipped/died proposals move to `docs/archive/` with a row in `docs/archive/README.md`.
- `docs/content/en/`: user-facing how-to only (e.g. `docs/content/en/docs/manual/memory.md`, `docs/content/en/docs/showcase/*.md`, `docs/content/en/index.md`). Free of RPC names, store schemas, blueprints.
- Per-feature technical detail lives beside the code: memory `crates/anima-core/src/memory/`, cards `crates/anima-core/src/cards.rs`, stage/captions `apps/flutter/lib/features/stage/`. (Live2D DSL `crates/anima-core/src/live2d_dsl/` was retired in w7387 — see the airi-live2d-dsl-interpreter historical pointer; do not point new detail there.) Manual pages are short stubs linking out; extend the code-colocated doc, keep the stub a stub.

## No docs viewer in Flutter

- `docs/content/en/**` is source content, not rendered in-app. There is no Flutter Markdown viewer and no sidebar/route wiring; do not add one or claim Flutter renders these files. Symptom of stale text: viewer, sidebar-file, or web-rendering claims.
- About is the docs entry point instead: `apps/flutter/lib/features/about/about_screen.dart` (`AboutLinksSection`, `aboutLinks`) hands exact canonical URLs (e.g. `https://dasilva333.github.io/airi/en/docs/overview/`) to `url_launcher` via injectable `LaunchUrl` (`_launchExternal` in production). External docs open in the browser; the app stays a thin view client.
- `docs/content/en/about/privacy.md` / `terms.md` are not rendered by Flutter; do not maintain them as the shipped legal surface.

## Content conventions

1. Frontmatter on content guides:
   ```yaml
   ---
   title: Page Title
   description: One-line user-facing summary.
   ---
   ```
2. Relative Markdown links must resolve to real files under `docs/content/en/` or root `docs/`. A moved technical page leaves a stub/link, not a dead relative link.

## About notices (bundled separately from docs)

- `apps/flutter/lib/features/about/third_party_notices.dart`: `thirdPartyNoticesAssetPath` (`assets/notices/THIRD_PARTY_NOTICES.md`), `licenseTextsAssetDirectory` (`assets/notices/LICENSES`), `bundledLicenseNotices` (reading order), `distributionNoticeFacts`, `projectLicenseSummary` = `MIT`.
- `apps/flutter/assets/notices/README.md` rule: `THIRD_PARTY_NOTICES.md` + `LICENSES/*.txt` there are byte-identical copies of repo-root `/THIRD_PARTY_NOTICES.md` + `/LICENSES/`, declared in `apps/flutter/pubspec.yaml` and read via `rootBundle` (`ThirdPartyNoticesScreen`, `_NoticesTile`, `_openText` in `about_screen.dart`). Never edit the copy — change root files and re-copy, or app text and repo text disagree.
- Notices are shipped-artifact facts in the client, not daemon settings: no daemon verb, no wire change. Adding a licence: add verbatim text to root `LICENSES/`, copy into `apps/flutter/assets/notices/LICENSES/`, add a `BundledLicenseNotice` row, update root `THIRD_PARTY_NOTICES.md` (+ copy), record facts in `distributionNoticeFacts` (e.g. Spine Editor licence held by user; Live2D/Cubism deliberately absent per `docs/design-live2d-legal-gate.md`).

## Pitfalls

- Claiming an in-app docs viewer, or adding sidebar/route wiring for `docs/content/en/**`.
- Editing the bundled copy under `apps/flutter/assets/notices/` instead of the repo-root notice set.
- Duplicating a root `docs/*.md` spec into a manual page instead of updating the code-colocated doc and stubbing.

## Verify (reader-run; cwd matters)

- Docs/prose-only edits need no fake tests; any accompanying code, script, or dependency behavior change follows [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) Red→Green TDD.
- From repo root: relative links in edited docs resolve to existing files.
- From `apps/flutter`: `flutter test test/about_screen_test.dart` — `AboutScreen` renders links, injections show exact canonical URLs launched.
- From `apps/flutter`: `flutter test test/third_party_notices_test.dart` — `ThirdPartyNoticesScreen` opens the bundled `MIT.txt` with Anima's license terms and Neko Ayaka attribution. The historical JSZip alternative opens `GPL-3.0-or-later.txt` through the same `rootBundle` path.
