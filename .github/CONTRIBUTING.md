# Start contributing to [Project AIRI](https://github.com/moeru-ai/airi)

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

3. If you would love to help to develop the desktop version, you will need those dependencies:

   ```shell
   sudo apt install \
      libssl-dev \
      libglib2.0-dev \
      libgtk-3-dev \
      libjavascriptcoregtk-4.1-dev \
      libwebkit2gtk-4.1-dev
   ```

</details>

## If you have already contributed to this project before

> [!WARNING]
>
> If you haven't cloned this repository, skip this section.

Make sure your local repository is up to date with the upstream repository:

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

## Fork this project

Click on the **Fork** button on the top right corner of the [moeru-ai/airi](https://github.com/moeru-ai/airi) page.

## Clone

```shell
git clone https://github.com/<your-github-username>/airi.git
cd airi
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

### Discord bot integration

Discord ships in the daemon crate (`crates/anima-discord`), in-process. Run the daemon (above) and configure the bot token through the Flutter settings UI (`settings/discord/token`); the daemon connects it. No standalone bot service, database, or Docker is involved.

## Commit

### Before commit

Please make sure the checks for the surface you touched pass:

```shell
cargo test --workspace --locked
cargo fmt --all --check
```

For Dart changes inside `apps/flutter`: `flutter analyze lib/<changed.dart>` and `flutter test test/<changed>_test.dart`. For typed wire changes, also run `cargo run -p anima-channel --example export-wire-types --locked -- --check`.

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

> [!NOTE]
>
> If this is your first time contributing to this project, you need to add the upstream repository too:
>
> ```shell
> git remote add upstream https://github.com/moeru-ai/airi.git
> ```

## Creating Pull Request

Navigate to [moeru-ai/airi](https://github.com/moeru-ai/airi) page, click on the **Pull requests** tab, and click on the **New pull request** button, click on the **Compare across forks** link, and select your fork repository.

Review the changes, and click on the **Create pull request** button.

## Whooo-ya! You made it!

Congratulations! You made your first contribution to this project. You can now wait for the maintainers to review your pull request.
