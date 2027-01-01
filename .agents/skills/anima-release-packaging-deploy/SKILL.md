---
name: anima-release-packaging-deploy
description: >-
  Inspect unsigned anima-app Rune preview builds and native staging for Wayland
  Linux, Windows MSVC, universal macOS, iOS and Android. Distinguish package
  contents, signing, profile adoption and release blockers; never deploy by default.
---

# Inspect native preview delivery

Start with `apps/anima` (binary `anima`, local `anima-runtime`) and
[build-anima-native.yml](../../../.github/workflows/build-anima-native.yml).
`.github/workflows/ci.yml` calls this read-only workflow. It builds and stages
**unsigned preview** artifacts, not a production installer. Follow
[AGENTS.md](../../../AGENTS.md); no app launch, service changes, installation,
SDK license acceptance, signing, credential reads, tagging or publishing here.

## Follow the built artifact

Desktop CI tests the three local packages with `anima-app/ui-test`, then builds
`anima-app --bin anima` with `--locked --release --no-default-features` for the
selected target. Tests do not imply optional local engines were packaged.
`VERSION`, `BRANCH`, `COMMIT` and `BUILT_ON` are supplied stamps;
`apps/anima/build.rs` watches them and runs the resource compiler only for
Windows MSVC. Keep missing metadata unstamped. For a coordinator's scoped
in-process document check: `cargo test --locked -p anima-app --features ui-test --test data`.
That is not a package or device check.

| Target | Source and inspection points |
| --- | --- |
| Linux x64 | `scripts/package-anima-linux.sh` checks an executable ELF, stages `bin/anima`, optional `.so` files and `launch-anima` with a native Wayland guard. Check real runtime library requirements; ELF magic alone proves neither architecture nor launch. |
| Windows x64 | `scripts/package-anima-windows.ps1` checks PE machine `0x8664`, stages `anima.exe` and optional DLLs on Windows. Check MSVC `rc.exe` or supplied `RC`, manifest, resources and UCRT availability. |
| macOS | `scripts/package-anima-macos.sh` checks two thin macOS 12-compatible Mach-O inputs, combines arm64 and x86_64, and stages a universal `.app`. Entitlements next to it do not activate App Sandbox. |
| iOS | `scripts/package-anima-ios.sh` checks platform as well as architecture for iOS 15. CI builds `sim` and `device` separately. Locked Rune `ios-app` uses `--binary --no-sign`; inspect privacy manifest, assets and dependencies in the final unsigned `.ipa`. |
| Android | `apps/anima/android` Gradle owns cargo-ndk, JNI and libc++. CI requires JDK 17, Gradle 8.14, SDK 36, build-tools 35.0.0 and an installed NDK. Check debug/release APK and release AAB for `libanima_android.so` and `libc++_shared.so` in arm64-v8a, armeabi-v7a and x86_64, without Flutter libraries or signing blocks. |

Desktop and Apple staging uses fresh directories under `target/anima-packages/`;
Android outputs are under `target/android-preview/gradle/app/outputs/`. Ordinary
pushes and pull requests do not upload native packages. Only direct manual
dispatch of the native workflow on `main` with `upload_artifacts=true` requests
retention. Check the pinned Rune and font notices with `scripts/anima_notices.py`,
executable modes after extraction, native dependencies and bundled backgrounds.
Desktop and iOS scripts stage `crates/anima-runtime/assets/backgrounds/`, the
same source embedded by `crates/anima-runtime/src/scenes.rs`. Check upstream AIRI artwork
redistribution rights separately from successful packaging. Apple wrappers
verify the pinned Rune checkout offline. Never bundle proprietary SDKs.

## Stop at the evidence boundary

Keep `.preview` identities and disposable profiles separate. Old `packaging/systemd/`,
`packaging/dbus/` and `release-flutter-mobile.yml` are legacy comparison material,
not parts of the local binary. No daemon, listener or Flutter fallback belongs in
its dependency graph or artifact. A missing toolchain or device stays blocked.

[Cutover](../../../ARCHITECTURE.md) requires all five actual target packages,
retained behavior, signing/identity continuity, upgrade and rollback rehearsals,
permissions, lifecycle, accessibility, graphics and audio evidence. Linux needs
manual real-presentation and subscription timings on the user's own Wayland
compositor. CI staging, simulated hosts and headless tests cannot substitute.
