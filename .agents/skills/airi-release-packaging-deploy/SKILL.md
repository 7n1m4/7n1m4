---
name: airi-release-packaging-deploy
description: >-
  Inspect Flutter mobile release builds, Linux daemon user-service packaging, and check-only update detection. No publishing, tagging, store submission, install, enable, or self-update replacement. CI gates use airi-codebase-verification.
---

# Release Packaging (build/inspect only)

Rust daemon owns state/logic; Flutter in `apps/flutter` is the sole renderer.
This guide inspects surviving build automation only — no tagging, publishing,
store/TestFlight upload, service install/enable, or in-place replacement; do not
add one without task authorization.

## Mobile release workflow

`.github/workflows/release-flutter-mobile.yml` (`Release: Flutter Mobile`);
triggers `release: prereleased` + manual `workflow_dispatch`:

- `android` (`ubuntu-latest`, Flutter stable): decodes `ANDROID_KEYSTORE_BASE64` to `/tmp/release.keystore`; from `apps/flutter` builds AAB (`flutter build appbundle --release`) and sideload APK (`flutter build apk --release`), each `--dart-define=BRANCH/COMMIT/BUILT_ON`. Cleanup (`if: always()`) removes `/tmp/release.keystore`.
- `ios` (`macos-latest`, Flutter stable): imports cert P12 into throwaway `build.keychain`; installs provisioning profile separately under `~/Library/MobileDevice/Provisioning Profiles/`; builds `flutter build ipa --release` from `apps/flutter`. Cleanup (`if: always()`) removes `/tmp/cert.p12` and deletes keychain — it does NOT remove the installed profile; flag that residue, never copy it into repo.
- Artifacts only when `build_only=false`, both `if-no-files-found: error`: `airi-flutter-android` (`apps/flutter/build/app/outputs/bundle/release/*.aab`, `apps/flutter/build/app/outputs/flutter-apk/*.apk`) and `airi-flutter-ios` (`apps/flutter/build/ios/ipa/*.ipa`).
- Despite `artifacts_only`/`tag` inputs and `contents: write`, no GitHub Release publish job exists — treat inputs as inert. Version: `apps/flutter/pubspec.yaml` (`0.1.0+1`); tag defaults to it per workflow.
- Before trusting a run: signing steps succeeded, cleanup ran, names/globs match. Never print/commit decoded signing material.

## CI boundary

`.github/workflows/ci.yml` is verification, explicitly NOT release validation
(no desktop `flutter build` there). Job gates live in
[airi-codebase-verification](../airi-codebase-verification/SKILL.md); do not
duplicate that list here.

## Linux daemon user packaging (inspect, don't run)

`packaging/README.md`, `crates/anima-daemon/examples/install-user-services.rs`, `packaging/systemd/airi-daemon.service`, `packaging/dbus/org.moeru.airi.Daemon1.service`:

- Example is Linux-only; source defaults to `dist-daemon/` (`ANIMA_BIN_DIR`), preferring `*-${ANIMA_ARTIFACT}-anima-daemon` (default `linux-x64`) then fallback `anima-daemon`.
- It atomically replaces `anima-daemon` in `~/.local/bin` (`ANIMA_USER_BIN`); installs source `airi-daemon.service` AS `anima-daemon.service` in systemd user dir (`ANIMA_SYSTEMD_USER_DIR`); installs `org.moeru.airi.Daemon1.service` in dbus-1 services (`ANIMA_DBUS_SERVICES_DIR`); then `systemctl --user daemon-reload` if present. Service files hard-reference `%h/.local/bin/anima-daemon`.
- Do not run installer or any enable/start command from this guide; verify filenames/overrides only.
- Invariant: unit `ReadWritePaths=` covers both `%h/.local/share/airi-slint` and `%h/.local/share/anima-daemon` under `ProtectHome=read-only`.

## Check-only update detection

`crates/anima-core/src/update.rs`: unauthenticated `GET LATEST_RELEASE_URL`
(`api.github.com/repos/anlmalabs/airi/releases/latest`, 8s) via
`fetch_latest_release`/`evaluate_update`/`check_for_update`; `/latest` excludes
drafts/prereleases. No download/self-replacement by design.

## Verification (scoped, named)

Packaging/research inspection needs no fake runtime tests; any authorized code/packaging-script/tooling change follows [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) Red→Green TDD.

- Repo root: `cargo test --locked -p anima-core update` — expect `parse_release_strips_leading_v`, `evaluate_detects_update_available`, mock-server `fetch_latest_release_against_mock_server` pass; no real GitHub call in tests.
- Repo root: `cargo test --locked -p anima-daemon --test systemd_unit_test read_write_paths_covers_both_data_dirs` — expect pass when both data dirs appear in `ReadWritePaths=`.
- Workflow shape: re-read both workflow files; artifact globs must match above.
