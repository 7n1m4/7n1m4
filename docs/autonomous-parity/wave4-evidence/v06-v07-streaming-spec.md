# V-06 / V-07 streaming gap spec (W4-D2, 2026-12-09)

Status: **specced-only, deliberately not implemented in this wave.** Buffered
replies stand and work today; the two items below are net-new protocol
surface, not contained edits. Anchors are current line numbers at
`be29601f` + W4-D2 hunks.

## V-06 — `speech.synthesize` streaming

Today: `crates/anima-daemon/src/gateway.rs:4073` (`speech.synthesize`)
collects the full byte stream (`for each chunk { buf.extend }`), then
returns one base64 blob. The Rust client is already streaming-shaped
(`client.synthesize(...).await` yields a chunk stream); the gateway is
what buffers.

Follow-up spec (contained, one verb):

1. Keep the unary verb unchanged for compatibility.
2. Add `speech.synthesize_stream` gated identically. Reply shape:
   `{ streamId }` first frame, then server frames
   `{ type: "event", topic: "speech.chunk", data: { streamId, seq, audio_b64, done } }`
   reusing the existing `GatewayEvent`/`EventTopic` machinery, ending with
   a terminal `done: true` frame or an `rpc.error` frame.
3. Backpressure: forward chunks as produced; abort the upstream stream
   when the client socket closes (drop the receiver).
4. Tests: chunk ordering + terminal frame + no secret echo (existing
   `speech.synthesize` tests at `gateway.rs` speech region are the
   template).

Why not now: the unary path is correct and covered; streaming changes the
wire contract (new topic + lifecycle), which needs a client-side consumer
decision first. Estimated one afternoon.

## V-07 — `chat.send` streaming + server-side token minting

Today: `chat.send` (`gateway.rs:1468`) is buffered unary. Token-delta
events already exist on the wire (`TokenDeltaData`,
`crates/anima-channel/src/wire.rs:1517`) and the LLM layer already streams
(`ChatProvider::stream`), so the *generation* side needs no new engine
work — only plumbing.

Follow-up spec:

1. Add `chat.send_stream` (gated like `chat.send`): emits
   `event.token_delta` frames (`TokenDeltaData{partial, final}`) as the
   provider stream arrives, then one terminal reply with the full text.
2. **Server-side token minting is the real gap.** Today clients mint
   their own tokens (see gateway auth region); a streaming verb cannot
   trust a client-minted mid-stream credential. The daemon must mint a
   scoped, short-lived stream token bound to `(sessionId, verb)` at
   stream open and revoke it at stream end. That touches `gateway.rs`
   auth + `anima-channel` wire (new `StreamOpenReply{streamId, token}`),
   and needs a threat-model note in `docs/design-daemon-gateway.md`
   before implementation.
3. Tests: partial-then-final ordering, token expiry mid-stream,
   cross-session token rejection.

Why not now: token minting is a security-surface change, not a contained
edit; shipping streaming without it would either skip auth (unacceptable)
or fake it. Buffered `chat.send` remains the supported path.

## Recommendation

Land V-06 first (mechanical, no auth change), then V-07 behind its own
design note. Neither blocks the providers spine (V-01..V-05, V-08),
which is implemented and tested in this wave.
