<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# anima-sync

Anima sync engine (BYOS) — local-filesystem snapshot transport.

**Not yet wired to the daemon.** The crate builds and tests standalone, but no
`anima-daemon` module or gateway message dispatches into it: the daemon is still
the only writer of persisted state, and the sync transport has no caller yet.
The crate is kept in the workspace so the snapshot/transport contract stays
compiled and reviewable while the daemon-side wiring is pending.