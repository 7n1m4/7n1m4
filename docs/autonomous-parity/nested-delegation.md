# Nested Coordinator Design — Scaling the Deletion-Mapping Swarm to ~100 Agents

Status: PROPOSAL for director review. No repo files changed by this document.
Grounding: `/tmp/retro-evidence.md` (50-worker swarm, 2026-12-09) and
`/tmp/deletion-map.md` (169 files, 3 DELETE-READY / 166 BLOCKED).
Doctrine extended, not replaced: AGENTS.md §§11–13 (async-first execution,
ownership matrix §11.6, verify-by-read §11.7, roster hygiene §11.8, active
supervisor §12, orchestrator judgment §13).

## Evidence baseline this design must beat

| Metric (50-worker flat swarm) | Value | Design target at ~100 agents |
|---|---|---|
| Wall clock, 169 files | 15 min | ≤20 min for ~310 files |
| Worker-minutes spent | 346 (mean shard 6.9m, median 6.0m, p95 11.5m, max 14m) | Mean shard ≤6m (evidence pre-built, no rebuilds) |
| Tool calls | 1,926 (grep 1,117 = 58%, read 686 = 36%) | grep share ≤35%; total ≈7–8 calls/file, not 11.4 |
| Verb-registry / Flutter-caller rebuilds | 50× `gateway.rs` + 50× `apps/flutter/lib` greps | Exactly 1 builder run, frozen and sliced |
| Importer-index rebuilds | Coordinator rebuilt 3× (v1 invalidated by multiline imports, shard-20 catch) | Exactly 1 multiline-aware resolver run, TC spot-checked before fan-out |
| Handoff-JSON compliance | 11/50 (22%); dual-send chat+handoff 50/50 | ≥90% first-pass parseable JSONL; single channel 100% |
| Slowest-shard tail | Shards 17 (12m) + 32 (14m) silent at write time → 2 post-write patches, pure overhead (both all-BLOCKED) | 0 post-write patches; early-close at hard deadline |
| DELETE-READY verification | Coordinator re-verified every READY claim personally (2 upgrades, 1 downgrade flip) | Same guarantee, split: lane lead first pass, TC re-verifies READY only |
| Zero stalls / rate limits | 0 restarts, 0 cooling waits at 50-way fan-out | Assume holds at 100; no throttle machinery added |

What worked and is preserved verbatim: disjoint 3–4-file shards, verify-by-read
before admitting any DELETE-READY, script-verified N/N completeness, one
coordinator owns integration and closure.

---

## 1. Topology

### 1.1 Three levels, fixed fan-out

```
Level 0  Top Coordinator (TC)               ×1    (the supervisor, AGENTS §12)
Level 1  Lane Leads (LL)                    ×10   (spawned only by TC)
Level 2  Workers                            ×90   (spawned only by their LL)
Total                                          101 agents
```

Sizing formulas (use these, not the constants, when scope differs):

- Workers = ceil(target_files / 3.5). Evidence: 3–4 files/worker produced
  mean 6.9m shards; 169 files / 3.38 avg = 50 workers. Keep 3–4 files/worker,
  hard cap 4, floor 2 (a 1-file worker wastes a slot; a 5+-file worker
  recreates the p95 tail).
- Workers per lead = 9 nominal, hard cap 12, floor 6. A lead must validate
  9 JSONL handoffs, apply rulings, and harvest stragglers; >12 makes the lead
  itself the bottleneck the TC was at 50.
- Lane leads = ceil(workers / 9), hard cap 12. The TC supervises leads
  directly (§12 re-scoped): 10 concurrent lane handoffs is the TC's span;
  100 worker handoffs was the failure mode (22% parseable, ~15 TC turns spent
  recording IRC verdicts one-by-one).

Instantiation for the next wave (~310 files): 1 TC + 10 LL + 90 workers
(9/lane), each lane owning 27–36 files (plan lists avg 31). If the next wave
re-covers the same 169 files with implementation (not mapping) work, it is
1 + 6 + 50 ≈ 57 agents — same formulas, smaller constants. The topology
scales by formula; the constants above are the ~100-agent instantiation.

### 1.2 What a lane owns

A lane = one TC matrix row (see §1.3). Bounds:

- **Target files:** 25–36 files (9 workers × 3–4), pairwise disjoint from
  every other lane. A lane may not exceed 40 files even for cluster reasons
  (§1.4); overflow becomes a new lane.
- **Lane type:** one lane = one type per §11.6: mapping/audit (read-only),
  implementation (write), or test-only. No mixed read+write lane.
- **Shared read-only surfaces** (never owned, §1.5): `gateway.rs` verb
  registry, `apps/flutter/lib` caller tree, importer universe, known
  barrels. Workers read evidence slices (§2), not these trees.
- **Output:** exactly one lane handoff (§3.3). A lane owns no repo paths
  outside its row; its only other artifacts are its sub-matrix and roster
  section (§6), both under `/tmp/<wave>-*`.

### 1.3 How the TC matrix (§11.6) composes with per-lane sub-matrices

Two-tier matrix, TC row is authoritative:

**TC matrix** (`/tmp/<wave>-matrix.md`, TC single writer, published before
any spawn). One row per lane:

```
lane_id | lead agent id | owned_files[] (exact paths) | lane_type |
cluster_ids[] | frozen_evidence_sha | rulings_through | deadline |
writer_count (per §11.6 recorded-count rule)
```

**Lane sub-matrix** (`/tmp/<wave>-lane-<id>-submatrix.md`, LL single writer,
published at lane dispatch +1m). One row per worker:

```
worker_id | transcript_ref | owned_files[] (3–4 exact paths) |
evidence_slice_ref | deadline | status
```

Composition invariants (TC validates mechanically before authorizing the
lane's worker spawns; a failing check is a spawn-time error, §11.6):

1. `union(worker rows in lane) == lane owned_files[]` exactly — no gaps,
   no extras, no duplicates within the lane.
2. Lane rows are pairwise disjoint across the TC matrix (checked by TC
   before publishing; re-checked on any amendment).
3. `union(lane rows) == wave target file set` exactly (the 169/169-style
   completeness check, enforced up front instead of at synthesis).
4. Every worker row satisfies 2 ≤ files ≤ 4, except a declared cluster row
   (§1.4) which may declare 5 and must name the cluster id.
5. No sub-matrix row names a shared read-only surface (§1.5) as owned.
6. Sub-matrices are subordinate: an LL may not move a file across lanes,
   borrow a file, or reassign a cluster. Cross-lane moves are TC matrix
   amendments recorded in the ruling escrow (§5) with a new matrix version;
   affected LLs re-issue sub-matrices only after the amendment.

### 1.4 Cluster co-location rule (new, from deletion-map evidence)

Files chained by import/behavior must be decided together and therefore sit
in the **same lane** (workers within the lane may still split them):

- Transitive clusters named in the map: `sync-engine.*` cluster
  (sync-engine + merge + lease + tombstones), providers chain
  (`providers.ts` + `runtime/*` + `registry/*`), character cluster
  (`character/notebook.ts` + `orchestrator/{index,store}.ts` +
  `agents/event-handler-spark-notify/`), `chat.ts` + context-providers,
  embassy chain (`embassy-inbox` + `peers` + cloudflare chain).
- Rule: if file A's verdict depends on file B's consumers/behavior
  (import edge A→B or B→A in the frozen resolver, §2), A and B are
  co-located. The TC's frozen resolver emits connected components over
  target files; components ≤40 files become one lane's core; components
  >40 files are split at the minimum edge cut and the cut edges are listed
  in the TC matrix as declared cross-lane dependencies (read-only for the
  receiving lane).
- Reason: in the flat swarm, 13 shared-consumer clusters were cited by 2+
  shards (125 citations across 45 shards) because cluster mates were
  scattered across shards. Co-location turns cross-shard contradictions
  into intra-lane checks the LL resolves once (§3.3).

### 1.5 Shared-file rules between lanes

Three classes, declared in the TC matrix header:

| Class | Examples | Rule |
|---|---|---|
| (a) Target files | the 169 (or ~310) files under verdict | Owned by exactly one lane/worker. No other lane edits or claims verdicts on them. |
| (b) Shared evidence surfaces | `crates/anima-daemon/src/gateway.rs`, `apps/flutter/lib/**`, all other `apps/`+`packages/` importers, `stores/index.ts`-class barrels | Read-only for everyone; owned by nobody. Evidence comes from the frozen blob (§2). A worker who finds blob evidence wrong files a discrepancy (§7), never patches the surface. |
| (c) Shared edit surfaces (write waves only) | `stores/index.ts` barrel edits, `settings/index.ts` unified store, generated bindings | Assigned to exactly one owner lane in the TC matrix (§11.6 "shared files go to one lane"). Other lanes anchor to distinct symbols read-only and submit required edits to the owner lane via ruling escrow (§5); the owner lane applies them in its own batch. Symbol-level splits inside (c) are declared in the TC matrix, not negotiated lane-to-lane. |

Direct lane-to-lane file negotiation is prohibited at every level. All
cross-lane surface traffic goes LL → escrow → TC → owner LL.

---

## 2. Evidence pipeline (fixes bottlenecks #1 and #2)

Goal: the 50× verb-registry rebuild, 50× Flutter-caller rebuild, and 3×
importer-resolver rebuild (bottlenecks #1, #2; ~⅓ of all 1,926 calls were
duplicated evidence gathering) become exactly one frozen build, sliced per
file, consumed read-only.

### 2.1 Who builds it, when

- **Builder:** one dedicated Evidence Builder agent (a Level-2 worker
  spawned by the TC in Phase 0, before any LL dispatch), running a
  deterministic script — not LLM grep variants. The script lives at
  `/tmp/<wave>-build-evidence.*` (never committed; §11.9 evidence-pack rule).
  Phase 0 costs one builder agent run to save ~100 rebuilds.
- **Verifier:** the TC personally spot-checks the frozen blob against the
  4 known-tricky cases (§2.4) before authorizing fan-out. No LL or worker
  spawns until the blob hash is published in the TC matrix.
- **Freeze:** blob is immutable for the wave's duration. It records the
  git SHA it was built at; a HEAD change touching evidence surfaces
  (`gateway.rs`, `apps/flutter/lib`, importer universe) invalidates the
  blob hash → TC re-runs Phase 0 (§7 abort rule). Workers never patch the
  blob locally.

### 2.2 What the builder runs (three inventories, one script)

1. **Verb registry** from `crates/anima-daemon/src/gateway.rs`: every verb
   string, its handler line, implemented vs not-implemented literal
   (e.g. `acp.list_agents`), and any per-verb allowlist (e.g.
   `speech.synthesize` ALLOWED ids — the 6-id gateway allowlist that
   excluded kokoro/moss/pocket/etc. in the map).
2. **Flutter caller map** over `apps/flutter/lib`: per verb, every call
   site classified `wrapper` (in `daemon_client.dart` only), `feature`
   (called from a screen/feature), or `test`. Wrapper-with-zero-feature
   is the `wrapper-only` class (dating-sim, echo, `speechSynthesize`
   cases in the map) — precomputed so no worker re-derives it. Includes
   settings-section coverage (`settings.get('mmd')`-style section names
   → Flutter editor anchors).
3. **Importer resolver** over all `apps/` + `packages/` `.ts`/`.vue`
   (2,408 files in the reference wave): **multiline-aware** (the shard-20
   discord-outbound catch that invalidated resolver v1 is a regression
   fixture, §2.4). Per target file: prod importers, test importers,
   direct importers vs via-barrel importers, and package-export-path
   importers (`./stores/*` path hits). Also emits: barrel registry
   (known barrels + what each re-exports), settings-section inventory
   (`settings.rs`/`core.rs` sections), and connected components for §1.4.

### 2.3 Frozen blob schema and per-shard slices

Full blob: `/tmp/<wave>-frozen-evidence.json` (+ `.sha256` sidecar).

```json
{
  "wave_id": "<wave>", "git_sha": "<sha>", "built_at": "<iso>",
  "builder_id": "<agent id>", "resolver_version": "multiline-v3",
  "verbs": [{"verb": "speech.synthesize", "gateway_loc": "gateway.rs:3869",
              "implemented": true, "allowlist": ["…6 ids…"]}],
  "flutter_callers": {"echo.upsert": [{"file": "…", "line": 0, "kind": "wrapper"}]},
  "importers": {"providers/registry/metadata.ts":
    {"prod": [], "test": ["providers/registry/metadata.test.ts:5-10"], "via_barrel": []}},
  "barrels": {"chat/state.ts": {"reexports": ["session-store.ts", "stream-store.ts"]}},
  "settings_sections": {"mmd": {"daemon": "core.rs:417", "flutter": "avatar_model_settings_editor.dart:277"}},
  "clusters": [["sync-engine.ts", "sync-engine-merge.ts", "…"]]
}
```

Per-worker slices: the builder also emits `/tmp/<wave>-slices/<target-file>.json`
(one small file per target file: its `importers` entry, its barrel entry if
any, and its cluster mates). The LL mechanically concatenates its workers'
slices into the brief — no LL investigation. Each worker brief embeds:

- its 3–4 file slices verbatim (importer lists are the consumer evidence);
- the compact global verb table (65 rows in the reference wave: verb +
  implemented + caller-class summary line, e.g. `echo.* — wrapper:0 feature:0`);
- the standing rulings (§5, R-001…R-006) and the tool ban (§2.5);
- the JSONL reporting template with one worked example (§3.2).

Workers are **forbidden** to rebuild any of the three inventories: no
grep sweeps of `gateway.rs`, `apps/flutter/lib`, or the importer universe.
Allowed greps are narrow and listed in the brief: (i) reading/searching
their own owned files, (ii) the dynamic-import probe for a zero-consumer
claim (§5, R-002: string-built import patterns), (iii) confirming one
named anchor line. Expected effect per evidence: kills ~⅓ of grep calls
(bottleneck #1 fix) and the coordinator's 3× resolver rebuild (#2 fix).

### 2.4 TC verification gate on the blob (before fan-out)

The TC reuses the reference wave's known answers as fixtures; all must pass
or Phase 0 re-runs:

1. Multiline import: `discord-outbound.ts` shows its multiline importer(s)
   (shard-20 catch present in resolver output).
2. Wrapper-only: `dating_sim.*` and `echo.*` classify `feature:0`.
3. Allowlist: `speech.synthesize` allowlist = 6 ids, kokoro-local absent.
4. Zero-consumer: `chat/state.ts` prod importers = 0, `metadata.ts` test-only.
5. Census: `importers` keys == target file set exactly (N/N completeness,
   machine-checked, as the flat swarm did at synthesis — now moved up front).

### 2.5 Tool constraint (fixes bottleneck #3 as a rider)

41 of 42 tool failures were bash-grep probes by 30/50 shards, each then
redoing the search with the `grep` tool. Briefs mandate `grep`/`read`
tools only for search and ban bash for searching. Zero-cost; removes ~40
wasted calls per 50 workers, ~80 at 100.

---

## 3. Reporting contract (fixes bottlenecks #4 and #5)

Baseline failures: prose handoffs, 22% trailing-JSON compliance, mixed
verdict vocabulary, dual-send (chat + handoff) 50/50 with the chat copy
truncated. Replacement: one channel, one schema, machine-validated at
each level.

### 3.1 Single-channel rule

- The **only** worker→LL channel is the worker's final agent output
  (the harness-delivered result), containing the JSONL block (§3.2) plus
  exactly one trailing summary object (§3.4). No chat/IRC messages to the
  LL or TC, no `write`-tool verdict files, no mid-work prose reports.
- The **only** LL→TC channel is the lane handoff (§3.3), same shape.
- Sole exception: a blocker question to one's own lead, one line,
  `RULE-QUERY <file> <ambiguity>` (§5). Workers never message the TC;
  leads never message other leads. A question that blocks work is answered
  by ruling (§5), not by chat.
- Anything arriving off-channel is ignored by the receiving level (it does
  not enter synthesis). This halves reporting traffic (bottleneck #5) and
  deletes transcript archaeology (the flat swarm's silent-shard harvest
  reads of `agent://shard-{02,07,17,22,32}`).

### 3.2 Worker per-file JSON-lines schema (exact)

One JSON object per owned file, one per line, in owned-files order.
Field set is closed — unknown fields are a schema violation.

| Field | Type | Rule |
|---|---|---|
| `file` | string | Exact repo-relative path from the sub-matrix row |
| `verdict` | enum | `DELETE-READY` \| `BLOCKED` |
| `gap` | enum | `none` \| `no-verb` \| `no-flutter-caller` \| `wrapper-only-caller` \| `partial-coverage` \| `live-consumers` \| `dynamic-import-risk` \| `ambiguous` \| `unverified-straggler` |
| `confidence` | enum | `high` \| `med` \| `low` (caps in §3.5) |
| `prod_consumers` | int | Count from the frozen slice; must match slice or discrepancy flagged |
| `test_consumers` | string[] | Test importers (file:line ranges where known) |
| `co_delete` | string[] | Files that delete with this one (own test / dead block), per R-001 |
| `verb` | string\|null | Covering daemon verb, or null |
| `flutter_caller` | string\|null | `file:line` of a feature caller, or null |
| `anchors` | string[] | `file:line` evidence pointers (minimums in §3.5) |
| `evidence_ref` | string | `frozen:<blob_sha>#<file>` — proves which snapshot was judged |

Worked example (from the reference wave's READY #1):

```json
{"file":"providers/registry/metadata.ts","verdict":"DELETE-READY","gap":"none","confidence":"high","prod_consumers":0,"test_consumers":["providers/registry/metadata.test.ts:5-10"],"co_delete":["providers/registry/metadata.test.ts"],"verb":null,"flutter_caller":null,"anchors":["registry/index.ts:9-12","providers.ts:19"],"evidence_ref":"frozen:<sha>#providers/registry/metadata.ts"}
```

A BLOCKED line names its single deciding gap (primary reason): one line
per file, `gap` is the *first* failing
criterion in the fixed order consumers → verb → caller → dynamic-risk,
and `anchors` carry the rest. Fixed vocabulary replaces the mixed
"0/N ready / all BLOCKED / none DELETE-READY" prose (28/50 explicit
summaries, 22 required per-file tallying — both deleted by construction:
the LL counts lines mechanically).

### 3.3 Lane-lead aggregation into one lane handoff

The LL is the first validator and first verify-by-read pass (§11.7 split
across levels). Steps, in order, before emitting the lane handoff:

1. **Parse & schema-validate** every worker handoff: valid JSON per line,
   closed enums, field set exact, line count == sub-matrix row size,
   file set == row exactly. Failure → §7 retry path (one reformat request).
2. **Consistency-check** against the frozen slice: `prod_consumers`,
   `test_consumers`, `verb`, `flutter_caller` must match the blob or the
   line is downgraded (`gap:ambiguous` if evidence conflict unresolved).
3. **Intra-lane verify-by-read (first pass):** for every `DELETE-READY`
   line, the LL opens each anchor and confirms it supports the claim
   (consumer absence in slice + coverage anchors real). Unsupported READY
   is downgraded to `BLOCKED`/`gap:unverified-straggler`-style `ambiguous`
   with `confidence:low` — the LL may downgrade freely, may never upgrade
   a worker BLOCKED to READY (§7 escalation list).
4. **Apply standing rulings retroactively** (§5): lines whose `gap`
   matches a ruling's scope are flipped mechanically (the shard-37
   test-only flip becomes one escrow application, not a synthesis-time
   relitigation). Record `rulings_through` in the lane summary.
5. **Fill straggler lines** from the frozen slice at lane deadline (§4):
   provisional BLOCKED lines, listed in `missing_workers`.
6. **Emit one lane handoff:** all worker JSONL lines verbatim (post-step-2/3
   adjustments are emitted as corrected lines, never silently edited: the
   LL emits the validated line and sets
   `"lane_adjusted":true` — one extra permitted field at lane level only),
   followed by the lane summary object (§3.4).

### 3.4 Summary objects (extend §11.7's four-field gate, don't replace it)

Worker trailing object (after its JSONL):

```json
{"status":"complete|blocked|failed","owned_files":["…"],"dispatch":"<lane>/<worker>",
 "gate_check":"<verbatim gate output ref>","transcript_ref":"history://<id>",
 "tool_calls":{"grep":0,"read":0,"bash":0,"write":0}}
```

Lane trailing object (the TC's acceptance unit):

```json
{"status":"complete|complete-with-stragglers|aborted","lane_id":"L03",
 "owned_files":[130 total paths…],"dispatch":"<wave>/L03",
 "gate_check":"<lane gate output>","transcript_ref":"history://<ll-id>",
 "workers":[{"id":"…","transcript_ref":"history://…","status":"delivered|straggler|provisional"}],
 "counts":{"total":31,"DELETE-READY":0,"BLOCKED":31},
 "rulings_through":"R-006","frozen_evidence_sha":"<sha>",
 "missing_workers":["<worker ids>"],"matrix_version":1}
```

TC validation of a lane handoff (mechanical, in order): JSON parses →
schema licenses (enums, closed fields) → `counts.total` == TC matrix row
size → union of lane file sets across accepted lanes == wave target set
(N/N) → `frozen_evidence_sha` matches → `rulings_through` ≤ current escrow
head. Any failure rejects the lane handoff back to the LL (§7) — prose
fallback is not accepted at any level, which is what moves compliance
from 22% to a structural ~100% (the brief embeds the template + example;
the LL's reformat loop absorbs residual errors inside the lane).

### 3.5 Confidence caps and anchor minimums (closed rules, no judgment calls)

- `dynamic-import-risk` present or barrel-zero-consumer ⇒ confidence ≤ `med`
  (the `chat/state.ts` MEDIUM case).
- `prod_consumers == 0` claimed from slice without the R-002 probe ⇒
  verdict BLOCKED, `gap:dynamic-import-risk`.
- DELETE-READY requires ≥2 anchors (one consumer-evidence, one coverage)
  and `verb`+`flutter_caller` or a pure-barrel justification anchor pair.
- BLOCKED requires ≥1 anchor naming the deciding evidence.
- `ambiguous` ⇒ verdict BLOCKED always (anything ambiguous is BLOCKED —
  the map's standing rule, now in the schema).

### 3.6 What verify-by-read means at each level (preserves §11.7)

| Level | Verify duty |
|---|---|
| Worker | Anchors must be real lines it opened (evidence, not verdicts — §13) |
| Lane lead | Re-opens every READY anchor in-lane; downgrades unsupported READY; schema-validates 100% of lines |
| TC | Re-verifies **every** DELETE-READY personally (fresh R-002 probe + anchor open) — the flat swarm's proven guarantee, now affordable because READY is the small minority (3/169 last wave) and BLOCKED lines are machine-checked in bulk; samples BLOCKED anchors only on escalation/dispute |

---

## 4. Straggler control (fixes bottleneck #6)

Baseline: median shard 6.0m, mean 6.9m, p95 11.5m, max 14m (shard-32);
shards 17+32 landed after the map was written, forcing 2 post-write
patches for all-BLOCKED confirmations already covered by resolver evidence.

### 4.1 Deadlines (relative to lane dispatch, all lanes dispatched in one batch)

| Mark | Time | Meaning |
|---|---|---|
| Worker soft deadline | T+9m (median × 1.5) | LL sends one `STATUS?` line to silent workers; worker replies only via its final channel or a `RULE-QUERY`. Silence is legal until hard deadline. |
| Worker hard deadline | T+12m (≈p95) | Worker is a straggler. LL kills/replaces per §6–§7 and fills provisional lines (§4.2). |
| Lane close | T+14m | LL emits lane handoff (complete or complete-with-stragglers). Workers still running are killed at lane close. |
| Wave close | T+15m from worker dispatch | TC closes the wave map on accepted lane handoffs. Matches the reference wave's 15m wall, minus the patch cycle. |
| Amendment window | T+20m | Late READY claims only (§4.3). After T+20m the wave is closed, period. |

Retries (§7) consume remaining lane time only — a retry never extends
the lane hard deadline. This is the anti-tail-regrowth rule.

### 4.2 Early-close rule (conservative by construction)

At lane hard deadline the LL closes the lane without waiting. For each
missing worker, provisional lines are derived **mechanically from the
frozen slice**:

- Slice shows `prod_consumers > 0` ⇒ BLOCKED, `gap:live-consumers`.
- Slice shows no covering verb or `feature:0` caller ⇒ BLOCKED with that gap.
- Slice shows a *potentially* READY file (0 prod, verb+caller present) ⇒
  BLOCKED, `gap:unverified-straggler`, `confidence:low`.

Early close can therefore only ever produce BLOCKED. A READY verdict
requires a completed worker line + LL anchor check + TC re-verification;
no deadline pressure can manufacture one. The verify-by-read guarantee
is preserved because the close rule is one-directional (toward BLOCKED).

### 4.3 Late-arrival rule (deletes the post-write patch cycle)

A worker finishing after its lane closed is harvested by its LL (transcript
ref already in the lane roster) and classified:

- **Late BLOCKED** (confirms or extends the provisional BLOCKED): folded
  silently as a completeness tick in the wave log. No map patch, no
  re-open. (Shards 17/32 would have cost zero under this rule.)
- **Late DELETE-READY** contradicting a provisional BLOCKED: the LL
  forwards the lines to the TC inside the amendment window; the TC
  verify-by-reads (§3.6) and, if sustained, appends a numbered map
  addendum. If not sustained, discarded with reason logged.
- **Late anything after T+20m:** discarded, noted in the wave log by
  transcript ref only.

The wave map is written once, at wave close, from accepted lane handoffs
plus any sustained amendments. Completeness stays script-verified N/N
because provisional lines guarantee every target file has exactly one line
regardless of worker survival.

---

## 5. Ruling escrow (fixes bottlenecks #7 and #8)

Ambiguous classes were relitigated per-shard in the flat swarm (test-only
consumers: shard-37 vs coordinator flip; dynamic-import risk: shard-10 vs
shard-46; barrel counting: 17 shards re-deriving `stores/index.ts`
semantics; orphan panel: `LHackerPanel.vue` bottomed out at shard-14 with
"needs ruling"). Escrow = one append-only file, one writer, pre-seeded.

### 5.1 Location, ownership, format

- File: `/tmp/<wave>-rulings.jsonl` (evidence pack, §11.9; never committed).
- Single writer: the TC. LLs and workers are read-only consumers.
- One ruling per line:
  `{"id":"R-007","class":"test-co-delete-edge","scope":["<files or class glob>"],"ruling":"<one-line decision>","decided_at":"<iso>","supersedes":null,"evidence":"<anchor>"}`.
- Append-only; a ruling is overturned only by a later ruling naming it in
  `supersedes`. Lane handoffs cite `rulings_through` (highest applied id),
  so any line can be audited against the exact ruling set in force.
- Workers receive the standing rulings embedded in their brief (§2.3);
  mid-wave rulings reach running workers only via their LL as a one-line
  brief amendment. Finished workers are never re-polled — the LL applies
  the ruling retroactively during aggregation (§3.3 step 4).

### 5.2 Pre-seeded rulings (issued by the TC in Phase 0, before fan-out)

| ID | Class | Standing decision | Origin |
|---|---|---|---|
| R-001 | Test co-delete (#7) | Test-only consumers that delete with the file do not block; list them in `test_consumers` AND `co_delete`. A test block covering other behavior is co-delete-scoped to its block (e.g. `daemon-bridged.test.ts` mmd block :23, :269-277), not the whole test file. | `metadata.ts`, `mmd.ts` flips |
| R-002 | Dynamic-import risk (#7) | Zero-consumer READY requires a fresh probe for string-built/dynamic imports (listed patterns: template-built specifiers, `import(` with non-literal, package-export path hits) immediately before claiming; any residual doubt caps confidence at `med` and the TC re-probes (§3.6). | `chat/state.ts` MEDIUM; shard-10 upgrade |
| R-003 | Barrel semantics (#8) | Re-export ≠ consumer when direct imports exist (frozen slice `via_barrel` vs direct fields decide). A barrel is judged on its own importers. Known barrels pre-listed in the blob: `stores/index.ts`, `chat/state.ts`, `registry/metadata.ts`, `settings/index.ts`, `hearing.ts`, `context-providers/index.ts`. | 17 shards re-counting `stores/index.ts` |
| R-004 | Orphan components | A component with zero importers (e.g. `LHackerPanel.vue`) is neither a prod consumer nor coverage evidence. Its store's verdict rests on successor absence (still BLOCKED if successor unported), decided once per orphan. | shard-14 `lhack.ts` |
| R-005 | Wrapper-only caller | Flutter wrapper with zero feature callers = no caller (frozen `flutter_callers` classification is authoritative; workers do not re-grep). | dating-sim / echo / speechSynthesize |
| R-006 | Partial coverage | Verb exists but any named behavior uncovered ⇒ BLOCKED `gap:partial-coverage` (verb-presence half-coverage blocked `memory-*`, session-store, providers runtime in the map). Ambiguous ⇒ BLOCKED. | map group B wholesale |

### 5.3 Mid-wave ruling flow

1. Worker hits an unruled ambiguity → its line carries `gap:ambiguous`
   (it does not stall; evidence is reported, §13) or, if work cannot
   proceed, one `RULE-QUERY` to its LL (§3.1).
2. LL batches ambiguity classes per lane (deduplicated; a class raised by
   3 workers is one query) and forwards to the TC at the lane's mid-point
   checkpoint or lane close, whichever first.
3. TC decides once, appends `R-NNN` to escrow, notifies all LLs in one
   batch message. LLs apply to (a) running workers via brief amendment,
   (b) finished lines retroactively at aggregation.
4. No worker or LL decides a new class locally (§7 escalation list).
   Judgment stays with the orchestrator (§13) — escrow is where that
   judgment is recorded once so 100 workers apply it identically.

Escrow also records TC matrix amendments (§1.3 invariant 6: cross-lane
file moves, shared-edit-surface assignments) as ruling-class `matrix`
lines, keeping one auditable decision log per wave.

---

## 6. Roster protocol (§11.8, nested)

### 6.1 Spawn / kill authority (exactly one owner per agent)

| Action | Authority | Scope |
|---|---|---|
| Spawn lane lead | TC only | 10 leads, one batch |
| Spawn worker | Owning LL only | 9/lane nominal, ≤12 |
| Spawn evidence builder | TC only (Phase 0) | 1 |
| Kill/replace worker | Owning LL | At hard deadline, proven stall (no final output by hard deadline), or §7 budget decision |
| Kill lane lead (cascade to its workers) | TC only | LL dead/unresponsive, lane abort (§7) |
| Kill worker directly | TC only if its LL is dead | Succession exception; logged as escrow matrix ruling |
| Spawn below worker | Nobody | Workers spawn no subagents; depth is exactly 3 |

No overlapping kill authority at any level (§11.8 preserved): every agent
has exactly one kill owner, known from the roster before spawn.

### 6.2 Liveness reporting upward (fixed checkpoints, one-line JSON)

Chatty liveness recreates the flat swarm's ~15-turn IRC bookkeeping. The
replacement is three mechanical lines per LL, plus implicit worker liveness:

- **LL → TC at dispatch+1m:** sub-matrix ack
  `{"lane":"L03","workers":9,"files":31,"matrix_ok":true}` (TC spawns
  workers only after this ack + invariant check §1.3).
- **LL → TC at T+7m** (mid-point): `{"lane":"L03","delivered":5,"stragglers_at_risk":1,"ruling_queries":1}`.
- **LL → TC at lane close:** the lane handoff itself (§3.4) — no separate
  prose status.
- **Worker → LL:** silent until final output (single channel, §3.1). The
  LL's roster is the liveness record: a worker with no final output at
  hard deadline is a straggler by definition. One optional mid-work line
  is permitted only as `RULE-QUERY` (§5.3).

### 6.3 Roster artifacts and transcript refs

- Wave roster: `/tmp/<wave>-roster.jsonl`, TC single writer, one line per
  agent: `{"agent":"<id>","level":0|1|2,"lane":"L03|null","parent":"<id>","transcript_ref":"history://<id>","state":"spawned|delivered|straggler|killed|provisional","dispatched_at":"…","closed_at":"…"}`.
  LLs report lane roster deltas in their checkpoint lines; the TC appends.
- Every handoff (worker, lane, wave log) carries `transcript_ref` for its
  agent (§3.4). Harvest = roster lookup, never transcript archaeology.
- Reconcile-on-drift (§11.8) applies per level: before spawning a
  replacement, the LL enumerates its lane's live agents and reconciles
  count vs sub-matrix; the TC does the same across lanes before any
  re-dispatch. Discrepancy ⇒ stop and reconcile, cite transcript refs.

---

## 7. Failure budget (per-lane retry/abort; decide-alone vs escalate)

### 7.1 Budgets (hard numbers, charged per lane unless stated)

| Budget | Limit | On exhaustion |
|---|---|---|
| Reformat retry per worker (malformed JSONL/schema) | 1 | Second failure → provisional slice lines (§4.2), worker killed, charged 1 lane replacement |
| Evidence-miss retry per worker (anchor unopenable, slice contradiction) | 1 | → line `gap:ambiguous`, LL batches to escrow; no re-investigation retry |
| Worker replacements per lane | ≤2 of 9 | 3rd failure → lane abort path (§7.3) |
| Ruling queries per lane | Unbounded count, batched (§5.3) — queries are cheap, relitigation is not | — |
| Deadline extensions | 0 (retries eat remaining lane time, §4.1) | — |
| Wave-level: aborted lanes | ≥3 lanes aborted ⇒ TC aborts the wave phase, re-freezes evidence, re-plans | — |

Tool-failure budget is expected near-zero under the §2.5 tool ban
(baseline: 41 wasted bash probes per 50 workers). A worker burning ≥3
tool failures on search still stops and reports what it has — the
`gap:ambiguous` + anchors path exists precisely so failure degrades to a
conservative verdict, not a stall.

### 7.2 Lane lead may decide alone (mechanical/enumerated classes only)

- Re-dispatch a worker slice within budget (same files, same slice).
- Downgrade any READY → BLOCKED (unsupported anchor, schema/slice mismatch).
- Apply standing rulings R-001…R-006 mechanically to worker lines.
- Fill provisional BLOCKED lines for stragglers at hard deadline (§4.2).
- Kill + replace own worker within §7.1 budgets.
- Reject a worker handoff once for reformatting (§3.3 step 1).

### 7.3 Must escalate to the TC (ruling escrow or direct)

- Any new ruling class (test-co-delete edge not covered by R-001,
  dynamic-import judgment beyond R-002 probe, orphan-component decision,
  partial-coverage boundary call).
- Upgrade BLOCKED → DELETE-READY on any grounds (especially
  dynamic-import/zero-consumer grounds — the flat swarm's 2 upgrades both
  needed TC re-verification).
- Frozen-blob contradiction (slice vs reality): TC halts affected lanes,
  builder re-runs, new blob hash = new matrix version. Workers/LLs never
  patch evidence.
- Cross-lane file move, cluster split, or shared-edit-surface request.
- Lane abort: ≥4 of 9 workers missing/failed at hard deadline (>⅓), or
  budget exhaustion, or unresolved ruling contradiction at lane close.
  An aborted lane still emits a lane handoff: provisional BLOCKED lines
  for all undelivered files + `status:"aborted"` + reasons. The wave
  closes without it; the TC decides re-dispatch as a fresh lane.
- Committing anything (write waves): the TC is the sole committer (§11.7
  unchanged). LLs prepare lane diffs and run scoped lane gates; staging
  uses explicit `git add -- <matrix row paths>` per lane batch.

### 7.4 Worker-level failure handling (evidence, not verdicts — §13)

Workers never improvise on underspecified briefs (§13): contradiction or
ambiguity becomes a `gap:ambiguous` line with anchors, delivered on time.
A worker's failure budget is spent on its LL's reformat/retry decisions,
not on unilateral scope expansion. Zero-delivery (killed straggler) is
indistinguishable from provisional at the TC — by design (§4.2).

---

## 8. AGENTS.md patch plan (for director authorization; NOT applied this turn)

Numbered amendments, in application order. Thread: add §§11.10–11.13,
amend §§11, 11.5–11.9, 12, 13. Each item is one edit block.

1. **§11.10 Nested delegation (new section after §11.9):** three-level
   topology (TC ×1, LL ≤12, workers ≤12/LL), sizing formulas
   (files/worker 3–4, workers/lead 9±3, leads = ceil(workers/9)), depth
   exactly 3, workers spawn nobody.
2. **Amend §11 (Async-First Execution):** add Phase-0 evidence-freeze gate
   (no fan-out before frozen blob published); TC supervises leads, LLs
   supervise workers; consume lane handoffs, not worker chat.
3. **Amend §11.6 (Ownership matrix):** two-tier matrix — TC matrix rows =
   lanes, LL sub-matrices subordinate; six composition invariants (§1.3);
   cluster co-location rule (§1.4); three shared-file classes (§1.5);
   recorded writer count now per level (read-only audit waves exempt from
   the 4–5 writer cap; commit authority remains TC-only).
4. **Amend §11.7 (Verify-by-read & commit batch):** JSONL per-file schema
   + closed enums (§3.2) replaces prose handoffs as the acceptance unit;
   single-channel rule (§3.1); LL aggregation + first verify pass (§3.3);
   TC re-verifies READY only, bulk machine-checks BLOCKED (§3.6);
   handoff summary extended with transcript_ref/counts/rulings fields
   (§3.4) while retaining the original four-field gate.
5. **§11.11 Frozen evidence pipeline (new):** single builder (deterministic
   script, TC-spawned), blob schema + hash + git-SHA pin (§2.3), TC
   5-fixture verification gate (§2.4), per-file slices, no-rebuild rule
   with narrow allowed greps, bash-search ban (§2.5), blob invalidation =
   re-freeze.
6. **Amend §11.8 (Roster hygiene):** spawn/kill authority table per level
   (§6.1), checkpoint liveness lines (§6.2), wave roster artifact +
   transcript_ref requirement (§6.3), reconcile-before-replace per level.
7. **§11.12 Ruling escrow (new):** `/tmp/<wave>-rulings.jsonl`, TC single
   writer, append-only R-IDs, pre-seeded classes (test co-delete,
   dynamic-import, barrel semantics, orphan components, wrapper-only,
   partial coverage), batch ruling points, retroactive LL application,
   matrix amendments logged as rulings (§5).
8. **§11.13 Deadlines, stragglers & failure budget (new):** soft/hard
   deadlines scaled from observed median/p95 (§4.1), conservative
   early-close (BLOCKED-only provisional from frozen slice), late-arrival
   amendment rule (BLOCKED folds silently, READY needs TC verify),
   per-lane retry caps and decide-alone vs escalate lists (§7).
9. **Amend §11.9 (Evidence-pack convention):** per-wave pack now also
   holds frozen blob + slices dir, rulings file, roster file, and lane
   sub-matrices under `/tmp/<wave>-*`; stray-file check unchanged.
10. **Amend §11.5 (Execution record):** wave record cites lane handoffs +
   roster refs as the durable checkpoint chain (lane close = checkpoint),
   completed-todos-still-need-acceptance rule unchanged.
11. **Amend §12 (Active supervisor):** TC's direct-report set is the LLs;
   TC→worker contact prohibited except LL-dead succession (§6.1); TC
   batch-decides rulings at checkpoints instead of per-worker interrupts.
12. **Amend §13 (Orchestrator judgment):** judgment classes delegated to
   LLs are enumerated-mechanical only (§7.2); ruling authority remains TC
   and is exercised once via escrow; worker "evidence, not verdicts"
   unchanged, now enforced by schema (§3.5 caps).

Patch mechanics when authorized: one commit, AGENTS.md only, sections in
the order above; no other doc touched. The wave log
(`docs/autonomous-parity/parity-loop-log.md`) gets one entry citing this
design and the retro evidence, per §11.5.

---

## 9. Wave sequence (how a ~100-agent wave runs, end to end)

| Phase | Actor(s) | Output | Gate to proceed |
|---|---|---|---|
| 0. Freeze | TC spawns Evidence Builder; TC verifies | Frozen blob + slices + rulings R-001…R-006 seeded + TC matrix v1 | 5-fixture check (§2.4) + N/N census; blob hash in matrix |
| 1. Lane ack | TC spawns 10 LLs (one batch) | 10 lane sub-matrices | TC invariant check (§1.3) per lane |
| 2. Fan-out | LLs spawn 90 workers (one batch per lane) | Worker slices in briefs | Roster lines written (§6.3) |
| 3. Execute | Workers (evidence slices + own files only) | JSONL final outputs | Hard deadline T+12m (§4) |
| 4. Aggregate | LLs validate, verify READY anchors, apply rulings, fill stragglers | 10 lane handoffs | Lane close T+14m |
| 5. Close | TC validates lanes mechanically, re-verifies READY, writes map once | Wave map + addenda window to T+20m | N/N line completeness script check |
| 6. (Write waves) Commit | TC stages per-lane explicit paths (§11.7) | Local commits, no push | Scoped gates exit 0 per lane |

Expected wall for ~310 files: Phase 0 ≈3–4m (one builder run + TC fixtures),
Phases 1–4 ≈14m, Phase 5 ≈2m ⇒ ~20m total, with zero post-write patches and
the TC handling 10 handoffs instead of 100.

## 10. Success metrics for the nested wave (measured against retro baseline)

1. Evidence rebuilds: exactly 1 builder run; worker grep calls touching
   `gateway.rs` / `apps/flutter/lib` / importer universe = 0 (auditable via
   worker `tool_calls` + transcript spot-check).
2. Handoff compliance: ≥90% worker handoffs parse first-pass; 100% lane
   handoffs parse (LL reformat loop absorbs the rest inside the lane).
3. Single-channel violations: 0 off-channel verdicts entering synthesis.
4. Tail: 0 post-write map patches; stragglers closed provisionally at
   T+12m; late-BLOCKED folded silently.
5. Rulings: every ambiguity class decided ≤1 escrow line; zero per-worker
   relitigation (count ruling_ids cited in lane handoffs).
6. Guarantee intact: 100% of admitted DELETE-READY personally re-verified
   by TC; 0 READY admitted from provisional/straggler lines.
7. Roster: 101/101 agents accounted by transcript_ref at wave close; kill
   authority exercised only by recorded owners.

## 11. Risks and open decisions for the director

- **Lead quality variance:** LLs now do real anchor verification (§3.3
  step 3). Mitigation: downgrade-only authority (§7.2) bounds LL error to
  the safe direction; TC re-verifies all READY regardless.
- **Blob staleness in fast-moving trees:** evidence surfaces changing
  mid-wave invalidate the freeze (§2.1). Mitigation: short waves (≤20m)
  make drift unlikely; re-freeze path is defined (§7.3), not improvised.
- **Write-wave writer cap tension:** §11.6's recorded writer count (4–5)
  was written for flat waves. This design reads it as a cap on concurrent
  commit authority (still 1: the TC), letting read-only/audit fan-out
  scale to ~100 while write waves sequence commits per lane (§1.1, §9
  Phase 6). If the director reads the cap as concurrent editors, write
  waves stay at ≤5 editing lanes and the remaining lanes queue — stated
  here as the one interpretation decision the patch (item 3) needs.
- **100-agent read-only fan-out rate limits:** unobserved at 50 (0 cooling
  waits). If 100 trips limits, LL-level batching (10 dispatches of 9)
  already staggers naturally; no extra machinery proposed until observed.
