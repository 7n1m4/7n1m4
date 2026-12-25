---
name: airi-llm-dispatch-gateway
description: >-
  Trace and change in-process Rune chat dispatch: exact provider selection,
  bounded streaming turns, structured completion, cancellation, and explicit
  tool permission. Legacy gateway and wire behavior is comparison material only.
---

# In-process LLM dispatch

The native application has one typed runtime, not a daemon/client protocol. Start
at `crates/anima-runtime/src/chat.rs`:

- `RuntimeHandle::send` validates a `ChatSendRequest`, rejects
  `tools_enabled`, persists ordinary user turns and a pending assistant row, and returns a
  stable session/message identity before generation.
- `accept` captures the card/persona and calls
  `crate::providers::selection(&services.core)`. A named `provider:instance`
  selection is exact; a missing or disabled row is stale and does not fall back
  to a sibling. An empty active model uses the selected row's configured model.
- `generate` calls `ChatService::send_accepted_message_with_attachments` with
  the selected `ProviderConfig`, model, cancellation flag, attachments and
  persona. `Turn::produced` publishes ordered invalidations and
  `Turn::finish` seals one terminal outcome after durable metadata is written.
  Stop is generation-fenced; it cannot finish a newer turn.
- `RuntimeHandle::turn` and `subscribe_turn` expose the authoritative snapshot;
  a view must refresh the snapshot after lag or resume instead of replaying
  deltas.

`crates/anima-core/src/chat.rs` remains the shared inference implementation
while the migration is in progress. Its `send_accepted_message_with_attachments`
path owns provider client construction, streaming, structured tool rounds and
hosted search. `crates/anima-llm/src/registry.rs` and `crates/anima-llm/src/lib.rs`
are the adapter registry and `ChatProvider`/`build_client` boundary. Do not put
selection policy, credentials or a second client registry in the Rune view.

## One-shot and structured completion

`crates/anima-core/src/chat.rs::ChatService::complete` is bounded and stateless:
it does not create a session, persist messages, accept client credentials, or
run model tools. `crates/anima-runtime/src/composer.rs::producer_request` builds
the producer's plain system/user messages and JSON schema with no provider or
model hint; `RuntimeHandle::suggest_replies` resolves the saved selection,
reads only the last six user/assistant rows, and returns safe parsed
`Suggestion`s. Keep provider identity and API keys inside the runtime.

When changing dispatch, preserve these invariants:

- active stored selection wins over ambient or row-order guesses; a stale
  exact selection returns a value-free missing-provider outcome;
- provider errors, credentials, endpoint text and model-owned diagnostics never
  reach `TurnSnapshot`, Rune accessibility text, logs or persisted metadata;
- stop targets the session and matching assistant id. A produced prefix can
  remain durable; an empty cancelled or failed row is removed. A trigger-only
  turn is not an ordinary new user message;
- `complete` clamps temperature to 0–2 and tokens to 1–8192 (default 1024),
  bounds the timeout to 1 ms–120 s (default 30 s), and requires a JSON object
  for structured output. Never expose unparsed provider text on failure;
- model tool use needs a separate explicit local permission surface. A request
  flag or card field is not authority.

The former `crates/anima-daemon/src/gateway.rs` actions and
`crates/anima-channel/src/wire.rs` envelopes are historical comparison only.
Do not add a local RPC, WebSocket, D-Bus verb, transport fallback or a second
selection implementation. See [`../../../AGENTS.md`](../../../AGENTS.md) and
[`airi-provider-core-registry`](../airi-provider-core-registry/SKILL.md) for
registry boundaries.

## Focused checks

Coordinator-owned examples (run from the repository root, after a behavior
change has a red test):

```text
cargo test --locked -p anima-runtime --test providers
cargo test --locked -p anima-runtime --test composer
cargo test --locked -p anima-app --features ui-test --test providers
```

For provider registration or wire-adapter behavior, inspect the tests in
`crates/anima-llm/tests/` as comparison coverage; they do not authorize moving
transport code into the Rune app.
