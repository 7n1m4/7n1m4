// SPDX-License-Identifier: GPL-3.0-or-later

/// True when a `token.delta` frame ends its turn.
///
/// The gateway marks `cancelled`/`error` frames terminal even when `final` is
/// false (events.rs:376-378). Pure and Flutter-free so the composer's early
/// buffer and the screen's live/buffered sinks apply one predicate.
bool isTerminalTokenFrame(Map<String, dynamic> data) =>
    data['final'] == true ||
    data['reason'] == 'cancelled' ||
    data['reason'] == 'error';
