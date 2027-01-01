<!-- SPDX-License-Identifier: MIT -->
# Decision D5: How Dart (Flutter) obtains the daemon wire types

- **Status:** accepted (user, 2026-11-21). Bead `airi-wxp.10` is **CLOSED (ratified)**; this document is the accepted ADR, not a recommendation.
- **Date:** 2026-11-21
- **Blocks:** `airi-wxp.2` (E2 protocol work) and `airi-wxp.3` (E3 Flutter). The Godot wave (E4) is retired with the Godot renderer (2026-11-25).
- **Cross-links:** [Flutter-first pivot](./design-flutter-godot-pivot.md) (decision 1 = reuse Rust gateway, decision 9 = JSON only, Wave 0 "Bindings" bullet, §8 "Wire drift" risk, §5 resolved D5) · [Daemon-hosted gateway](./design-daemon-gateway.md) (WS :6121 topology, "Protocol stays 1", gRPC/UDS parked, control-plane DTOs) · [feature-parity checklist](./feature-parity-checklist.md) (Flutter is the sole active renderer and is held to full parity on this wire).
- **Amendment (2026-11-25):** the C#/Godot half of this ADR is **moot** — the Godot renderer is purged. The Dart codec, the Rust-generated golden fixtures and the `flutter test` conformance job remain exactly as ratified; `specta-csharp` is no longer a live option.
- **Supersession (2026-12-15).** The original requirement to generate, retain and drift-check TypeScript bindings is withdrawn. Rust serde types in `crates/anima-channel/src/wire.rs` define the wire format. The shared golden JSON and Flutter conformance tests remain required.
- Bare `wire.rs` and `dispatch.rs` references point to `crates/anima-channel/src/`.

## Historical context at ratification (2026-11-21)

The original review used a Specta-generated TypeScript reference alongside the Rust wire types. The following review evidence and line numbers describe that snapshot.

- **Flutter is the daemon-driven renderer client; bindings/conformance coverage is what this ADR secures.** At the original review it was a scaffold without bindings or tests: `apps/flutter/pubspec.yaml:1-20` (only `web_socket_channel`, `flutter_test`) is a transport/render skeleton. The Dart side already hand-writes a total frame parser (`apps/flutter/lib/daemon_client/protocol.dart:34-132`) and hand-writes the auth/RPC shapes from `wire.rs` (`apps/flutter/lib/daemon_client/rpc.dart:1-7`); event payloads are deliberately left as `Map<String,dynamic>` pending "generated Dart bindings" (`protocol.dart:45-69`). There are no `*_test.dart` files and no Dart CI job at review time (`.github/workflows/ci.yml:15-165`).
- **The written plan assumed generation (pre-ratification).** At review time, pivot Wave 3/4 scope said "generated Dart bindings" and "generated GDScript/C# bindings" (`design-flutter-godot-pivot.md:313,322`), and Wave 0 asked for "a generator plan ... with checked-in generated files and a drift check" (`:275-278`). D5 had to **confirm or explicitly redirect** those in-tree TODOs; the pivot wording was redirected on 2026-11-21 (Wave 4 is retired as of 2026-11-25), while the in-tree Dart source TODOs remain for their owning implementation wave.
- Upstream Specta's language table (crates.io / docs.rs snapshot read 2026-11-21, **external, not in-tree**) lists TypeScript + Swift as stable; Rust, OpenAPI, Go, Kotlin, JSON Schema, Zod, Valibot, Python, **C# (`specta-csharp`, experimental)** and Java as experimental; **no Dart exporter**. Exporter versions do not track the core version, so adopting `specta-csharp` would add a pre-1.0 dependency whose compatibility with the pinned rc.28 is unverified.
- The vocabulary is small and stable. Client frames: auth, `module:authenticate`, ping, heartbeat, `rpc` (`wire.rs:478-520`). Server frames: auth, `module:authenticated`, pong, heartbeat, `rpc`, `error` plus the new Wave-0 `event` (`wire.rs:526-590`, event variant at `:579-589`). Built-in RPC methods: exactly four (`dispatch.rs:255-260`); the daemon adds `core.status` (`design-daemon-gateway.md:175`). Wave 0 adds five topics (`EventTopic`, `wire.rs:222-239`), five payload structs plus an untagged `EventPayload` (`wire.rs:295-401`), `GatewayEvent`/`EventSubscriptionReply` (`wire.rs:440-474`) and `event.subscribe`/`event.unsubscribe`. Everything is additive; protocol stays 1 (`dispatch.rs:73`, `design-daemon-gateway.md:91`).
- The wire is **JSON text** with type-tagged frames (`wire.rs:479,525`; `session.rs:173,363`) and a few deliberately untyped slots (`payload`/`id` as `serde_json::Value`, mapped with `specta_typescript::Unknown` at `wire.rs:513,517,560,567,587`). The `specta(...)` overrides are themselves exporter-specific (`wire.rs:103,139,448`), so a second exporter would need its own override syntax, not just a new dependency.
- Named-string carve-outs survive the AIRI→Anima rename and must stay literal in any binding: protocol `airi-channel/1` (`dispatch.rs:73`), D-Bus `org.moeru.airi.Daemon1` (`crates/anima-daemon/src/control.rs:39-41`), and persisted `airi:*` keys (`docs/data-catalog.md:1054-1064,1193-1204`).

## Decision as amended

**Adopt Option 3 with Rust-generated conformance fixtures.** The daemon serializes the Rust wire types with serde. Protocol `airi-channel/1`, auth, TLS, D-Bus and JSON framing remain unchanged.

1. Flutter maintains a thin Dart codec for frames, RPCs and events. It dispatches event payloads by `topic` and preserves arbitrary JSON in `payload` and `id`.
2. Rust serializes representative wire values into `crates/anima-channel/fixtures/golden/` using `crates/anima-channel/examples/export-golden-fixtures.rs`.
3. Flutter tests its codec against those same JSON files. A wire change requires both the Rust drift check and Flutter conformance to pass in the same PR.

## Original rationale (2026-11-21)

- **No Dart generator exists.** Option 1 is not a "turn on a generator" decision for Flutter; it means authoring and permanently maintaining a new Specta exporter (untagged enums, internally tagged enums, exporter-specific `specta(...)` overrides, arbitrary `Unknown` values). A third-party OSS exporter would itself be a pre-1.0 dependency. The cost is unbounded; the vocabulary is ~12 frame variants.
- **C# has only an experimental exporter** (external check above). Taking it would have coupled the retired Godot bindings to an rc-pinned core and to exporter output churn; moot after the 2026-11-25 purge.
- **A neutral schema would create a second source of truth or change the wire.** protobuf/flatbuffers would replace JSON text frames (forbidden: protocol v1 is additive/JSON only, pivot decision 9, `design-daemon-gateway.md:138-145`). JSON Schema `specta-jsonschema` does not change the wire but is experimental, still exported from the same Rust types (so it adds a second artifact and drift check), and Dart would need runtime validation + model codegen tooling on top. gRPC is already rejected at `design-daemon-gateway.md:138-145`.
- **One wire for the renderer + a tiny stable vocabulary makes a hand-written codec cheap.** Flutter consumes the daemon wire (the Vue reference that shared it was deleted web-death C1–C3); the client holds view state only and never owns core state (pivot invariants 1-3, `design-flutter-godot-pivot.md` §3). Full parity here means the renderer implements the capability, not that it owns the state. Most payload fields are strings, `bool`, `f32`, `u64` and optional values; the only non-obvious case is untagged `EventPayload` (`wire.rs:388-401`), which clients already dispatch by `topic` — no schema tool is needed to express that.
- **The in-tree scaffold already proves the hand-written path is viable.** It parses/dispatches JSON frames in a few dozen lines (`protocol.dart:90-132`). The missing piece is five typed event payloads and a subscribe RPC — a bounded, reviewable change, not a generator project.
- **Conformance fixtures replace generated-code safety with verified behavior.** They are derived from the Rust types, so they cannot silently drift from the daemon; each language proves it decodes real daemon JSON, including the new event frames, rather than a hand-maintained document.
- **Reversibility.** If a Dart exporter appears or the model surface grows, Dart can move to generation later behind the same conformance suite. Nothing in this recommendation forecloses that; it just does not pay for it up front.

## Alternatives considered at ratification (2026-11-21)

### Option 1 — Extend specta + generated bindings to Dart (and C#, historically)

- **Pros:** one generator, typed models in every language; C# exporter exists upstream (experimental); no hand-maintained model code.
- **Cons:** **no Dart exporter exists** — a custom exporter is net-new work and permanent maintenance; `specta(...)` overrides are TS-exporter-specific (`wire.rs:103,448,587`) so a second exporter is more than a dependency bump; untagged `EventPayload` and `Unknown` fields may not round-trip cleanly through generated models.
- **Verdict:** reject.

### Option 2 — Language-neutral schema (JSON Schema / protobuf / flatbuffers) + thin hand-written client

- **Pros:** one language-neutral artifact; schema tooling is mature for JSON Schema; decouples client model docs from TS syntax.
- **Cons:** binary formats violate the additive-JSON-only protocol constraint (`design-daemon-gateway.md:91,138-145`; pivot decision 9 at `design-flutter-godot-pivot.md:72`); JSON Schema would be a *second* generated artifact from the same Rust types (`specta-jsonschema` is experimental externally) with its own drift check and no compile-time tie to `serde`; Dart/C# still need codegen or runtime validation to use it, so it does not remove hand-written client work — it relocates it.
- **Verdict:** reject; pays a new toolchain and second source of truth without changing the wire or eliminating client code.

### Option 3 — Hand-written client with conformance fixtures

- **Pros:** zero new dependencies or generators; works for the target language immediately; Rust remains the only source of truth; goldens come from the daemon's Rust types; bounded cost proportional to a small stable vocabulary; no wire-format change; reversible.
- **Cons:** model code must be updated manually when a new frame/topic lands; conformance is a CI guard, not compile-time type safety; untagged-union discrimination must be implemented by hand (mitigated: dispatch on `topic`, which clients must do anyway); **requires redirecting the written plan** — the pivot Wave 3 wording (`design-flutter-godot-pivot.md:313`) and the Dart scaffold TODOs (`protocol.dart:47-50`, `rpc.dart:3-7`) promised generated bindings at review time (pivot wording since redirected; source TODOs remain for their owning wave).
- **Verdict:** **recommended**.

### Option 4 (hybrid) — generated C# via `specta-csharp`, hand-written Dart (moot)

- **Pros (historical):** typed C# models without authoring an exporter.
- **Cons (historical):** experimental-dependency and version-pin risks; two maintenance paths; still needs the same conformance fixtures.
- **Verdict:** moot — the Godot client is retired (2026-11-25).

## Consequences

The Dart codec is maintained by hand. A new topic requires a representative Rust fixture and corresponding Dart coverage. CI detects mismatches for the cases those fixtures exercise.

## Verification and CI ownership

There is no wire conformance CI workflow in this tree; run both checks locally, as scoped in [AGENTS.md §18](../AGENTS.md#18-legacy-clientserver-protocol-anima-channel).

| Artifact | Command | Owner |
|---|---|---|
| Shared golden JSON | `cargo run -p anima-channel --example export-golden-fixtures --locked -- --check` | `anima-channel` maintainers |
| Dart codec | `flutter test test/golden_fixtures_test.dart` from `apps/flutter` | Flutter maintainers |

- Regenerate fixtures with `cargo run -p anima-channel --example export-golden-fixtures --locked` and commit them with the wire change. Never hand-edit the JSON.
- A wire change requires `cargo test --workspace --locked` and both conformance checks to pass.
- Desktop and mobile Flutter clients share the same transport-independent JSON fixtures.
- **CI ownership rule:** the Rust side owns *producing* fixtures; each client owner owns *consuming* them. The Rust owner cannot land a wire change that breaks a client without that client's job going red — that is the cross-language drift guard.

## Questions recorded at the original review (historical)

1. Who is the named owner for the Dart conformance job and for correcting the Dart "generated bindings" TODOs? (The pivot Wave 0/3 wording was already corrected on 2026-11-21.)
2. Should fixtures have a dedicated exporter? Resolved with `export-golden-fixtures` and its `--check` flag.
3. Should fixtures be derived from the existing wire-shape assertions (`wire.rs:641-702,875-908`) or written as separate expected JSON? Recommendation: derive, to avoid two sets of literals.
4. Can the Dart JSON library decode untagged `EventPayload` (`wire.rs:388-401`) from shape alone, or must the client dispatch by `topic` first? Needs a spike in Wave 3; the recommendation assumes topic-driven dispatch.
5. ~~Is there a `specta-csharp` release compatible with `specta =2.0.0-rc.28`?~~ Moot — Option 4 died with the Godot renderer (2026-11-25).
6. The rename question about generated binding names became moot when the binding requirement was withdrawn.
7. Wave 0's event frame/payload types are present in the working tree at review time but not yet committed at `bad8fc69`; this recommendation assumes they land. If the event vocabulary changes, fixtures and the Dart codec change with it by the CI rule above.
