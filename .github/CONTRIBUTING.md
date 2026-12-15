# Start contributing to [Anima](../README.md)

Hello! Thank you for your interest in contributing to this project. This guide will help you get started.

## Prerequisites

- [Git](https://git-scm.com/downloads)
- [Rust](https://rustup.rs/) (`cargo`) for the daemon workspace
- [Flutter SDK](https://docs.flutter.dev/get-started/install) for `apps/flutter`

<details>
<summary>Windows setup</summary>

0. Download [Visual Studio](https://visualstudio.microsoft.com/downloads/) and follow the instructions here: https://rust-lang.github.io/rustup/installation/windows-msvc.html#walkthrough-installing-visual-studio-2022

   > Make sure to install Windows SDK and C++ build tools when installing Visual Studio.

1. Open PowerShell
2. Install [`scoop`](https://scoop.sh/)

   ```powershell
   Set-ExecutionPolicy -ExecutionPolicy RemoteSigned -Scope CurrentUser
   Invoke-RestMethod -Uri https://get.scoop.sh | Invoke-Expression
   ```

3. Install `git`, `rustup`, `msvc` through `scoop`

   ```powershell
   scoop install git rustup

   # For Rust dependencies
   scoop install main/rust-msvc
   # Rust & Windows specific
   rustup toolchain install stable-x86_64-pc-windows-msvc
   rustup default stable-x86_64-pc-windows-msvc
   ```

   > https://stackoverflow.com/a/64121601

</details>

<details>
<summary>macOS setup</summary>

0. Open Terminal (or iTerm2, Ghostty, Kitty, etc.)
1. Install `git` and the Rust toolchain through `brew`/`rustup`

   ```shell
   brew install git
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

</details>

<details>
<summary>Linux setup</summary>

0. Open terminal
1. Follow [Git](https://git-scm.com/downloads/linux) to install `git`
2. Install the Rust toolchain with `rustup` and the Flutter SDK from the [Flutter install page](https://docs.flutter.dev/get-started/install/linux)

3. On Debian or Ubuntu, install the Flutter Linux desktop build dependencies:

   ```shell
   sudo apt install \
      libssl-dev \
      libglib2.0-dev \
      libgtk-3-dev \
      clang cmake ninja-build pkg-config libstdc++-12-dev
   ```

</details>

## Fork and clone Anima

Click **Fork** on this Anima repository. Copy the clone URL from **Code** on your fork and use this repository’s clone URL for `upstream`.

```shell
git clone <your-fork-url> anima
cd anima
git remote add upstream <anima-repository-url>
```

## Update an existing checkout

If you already have a clone, sync `main` with the Anima repository:

```shell
git fetch --all
git checkout main
git pull upstream main --rebase
```

If you have a working branch, to make your branch up to date with the upstream repository:

```shell
git checkout <your-branch-name>
git rebase main
```

## Create your working branch

```shell
git checkout -b <your-branch-name>
```

## Install dependencies

```shell
# Rust dependencies (the crate workspace at the repo root)
cargo fetch

# Flutter dependencies (apps/flutter)
cd apps/flutter && flutter pub get
```

## Choose the application you want to develop on

### Flutter app (desktop and mobile)

The Flutter app (`apps/flutter`) is the sole active renderer. Run it with the Flutter SDK:

```shell
cd apps/flutter
flutter run -d linux
```

Run the daemon separately:

```shell
cargo run -q -p anima-daemon -- --foreground
```

### Documentation site

Documentation is Markdown under `docs/content/en/docs` and read by the in-app manual viewer in the Flutter app. There is no docs site build.

### Discord (stub surface)

Discord is a stub surface only — there is no `crates/anima-discord` crate and the daemon never connects a bot. `discord.status`/`discord.start`/`discord.stop` flip a local in-memory running flag (replies are stub-shaped: `{ok:true, connected:false, stub:true}`; `running=true` is not a live Discord login) and never read a token or open a Discord gateway connection. Settings are secret-free: the Flutter modules editor (`settingsGet/settingsSet('discord')` in `modules_screen.dart`) shows only the token-free projection (`hasToken`, never a stored token); a token can be written only from a fresh typed entry and is never echoed back. Run the daemon (above) to use the settings/status surface; no standalone bot service, database, or Docker is involved.

## Commit

### Before commit

Please make sure the checks for the surface you touched pass:

```shell
cargo test --workspace --locked
cargo fmt --all --check
```

For Dart changes inside `apps/flutter`, run `flutter analyze lib/<changed.dart>` and `flutter test test/<changed>_test.dart`.

For wire changes, run the [Rust and Dart conformance checks](workflows/ci-wire-conformance.yml) from the repository root. Both test suites use the same golden JSON fixtures.

```shell
cargo run -p anima-channel --example export-golden-fixtures --locked -- --check
cargo test -p anima-channel --locked golden_fixtures
(cd apps/flutter && flutter test test/golden_fixtures_test.dart)
```

### Commit

```shell
git add .
git commit -m "<your-commit-message>"
```

### Push to your fork repository

```shell
git push origin <your-branch-name> -u
```

You should be able to browse the branch on your fork repository.

## Create a pull request

Open **Pull requests** in this Anima repository and select **New pull request** → **Compare across forks**. Choose this repository’s `main` as the base and your fork’s working branch as the head. Review the changes and click **Create pull request**.

## Whooo-ya! You made it!

Congratulations! You made your first contribution to this project. You can now wait for the maintainers to review your pull request.
