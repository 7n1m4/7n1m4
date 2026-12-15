<!-- SPDX-License-Identifier: MIT -->
# Packaging

## Linux daemon installation

From the repository root, build the daemon and install it for your user account.

```sh
cargo build --locked --release -p anima-daemon --bin anima-daemon
ANIMA_BIN_DIR=target/release cargo run --locked --release -p anima-daemon --example install-user-services
```

If Cargo uses a custom target directory, set `ANIMA_BIN_DIR` to its `release`
subdirectory. The installer defaults to `dist-daemon/` in the checkout. It
prefers the first `*-${ANIMA_ARTIFACT}-anima-daemon` file in filename order
and falls back to `anima-daemon`. `ANIMA_ARTIFACT` defaults to `linux-x64`.

| File | Default directory | Override |
| --- | --- | --- |
| `anima-daemon` | `~/.local/bin` | `ANIMA_USER_BIN` |
| `anima-daemon.service` | `${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user` | `ANIMA_SYSTEMD_USER_DIR` |
| `org.moeru.airi.Daemon1.service` | `${XDG_DATA_HOME:-$HOME/.local/share}/dbus-1/services` | `ANIMA_DBUS_SERVICES_DIR` |

Both service files reference `%h/.local/bin/anima-daemon`. Changing
`ANIMA_USER_BIN` only changes where the installer copies the binary.

The installer reloads the user manager when `systemctl` is available.
To enable and start the daemon, run the following command.

```sh
systemctl --user enable --now anima-daemon.service
```

## Determination: deleted Slint packaging files are intentional (domain migration complete)

The port removed `packaging/airi-slint.desktop`, `packaging/build-deb.sh`, and
`packaging/airi-qt.png` in commit `fae2ee2b`. This is **not** a premature deletion:
the ADR's Wave 6 gate (`docs/design-flutter-godot-pivot.md:390-399`) requires the
big-bang Slint deletion to happen **after** domain migration, and that migration
is complete. Evidence:

- All domain-migration beads are **CLOSED**: epic `airi-wxp.1` and its children
  (`airi-wxp.1.1`–`.8`), plus `airi-wes.1`–`.8` (settings, providers, STMM/journal,
  cards/sessions, and `airi-wes.8` "Delete crates/airi-slint after domain migration").
- `crates/anima-slint` no longer exists in the tree; all Slint business logic was
  absorbed into `anima-daemon`.
- The deletions were staged under bead `airi-wxp.1.7` ("Delete crates/airi-slint
  from workspace/CI/docs/packaging") — packaging cleanup was part of the gated
  cutover, not an early removal.
- `packaging/systemd/airi-daemon.service` was updated in the same commit; it
  intentionally allow-lists both the legacy `airi-slint` data dir (still
  holding `airi.sqlite` and related daemon state) and the newer
  `anima-daemon` dir as writable under its read-only home hardening.

The files were therefore **not restored**. Remaining mentions of them live only
under `docs/archive/qt-port/`; the ADR explicitly preserves audit archives
("no deletion path"), so those are expected and are not broken live links.
