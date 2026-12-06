<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# anima-discord

Anima Discord bot — blocking REST client plus v10 Gateway WebSocket slice.

**Not yet wired to the daemon.** The crate builds and tests standalone, but no
`anima-daemon` module or gateway message exposes it: the bot never connects on
its own (connecting is the caller's opt-in policy) and there is no caller yet.
The crate is kept in the workspace so the REST/Gateway contract stays compiled
and reviewable while the daemon-side wiring is pending.