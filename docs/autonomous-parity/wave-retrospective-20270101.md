# Wave Retrospective — 2027-01-01

## Summary
- Commit: 500f262fd
- 48 files changed, 4579 insertions(+), 259 deletions(-)
- 6 vertical slices + 2 code review fix sets completed
- Full test suites green: anima-runtime all passing; anima-app 1482 passed across 72 binaries

## Review Fixes Completed
| Review | Findings | Status |
|--------|----------|--------|
| RuntimeReview | 4 items (wired preview, TooManySessions, pub(super) collapse, revision-checked fork) | ✅ Fixed |
| ChatReview-2 | 2 items (held press retirement on confirm_import + SessionsChanged) | ✅ Fixed |
| VoiceReview | 4 low findings | ✅ Documented (non-blocking) |

## Vertical Slices Completed
| Slice | Scope | Tests |
|-------|-------|-------|
| Factorio reachability | Settings → Factorio editor + bounded TCP check | runtime 4, app 4, settings-legacy 17 |
| Story evaluation | Rune Story evaluate action with revision checks | story app 35 |
| Voice designs CRUD | Provider editor create/edit/delete saved designs | provider_tools 33 |
| Vision describe | Explicit image description action with bounds | vision runtime 6, chat describe 2 |
| Chat tool-permission gate | Per-turn explicit peer-tool authorization, held-press-identity protection | chat 79, runtime chat/integrations |
| MCP stability verified | anima-mcp 117 tests + runtime integrations 12/12 | — |

## Technical Highlights
- **Chat tool-permission gate**: New `tools.rs` module with per-turn allowlist, held-press-identity protection via keyed request lifetimes, tools off by default, no persistence across sessions
- **Factorio**: New runtime module with bounded TCP connect check, settings editor with validation feedback
- **Vision describe**: New runtime module with image bounds checking, chat integration via tools panel
- **Voice designs CRUD**: Settings operations for saved voice designs with create/edit/delete
- **Story evaluation**: Revision-checked evaluate action preventing stale writes
- **Disk cleanup**: Targeted removal of `target/debug/build`, `target/debug/deps/*.d`, `target/debug/incremental` (~8GB) resolving SIGBUS link failures

## Flaky Tests Documented (non-reproducible)
- `integrations::acp_config_uncertain_or_missing_session_reaps_before_the_error_receipt` (×14)
- `stage::phone_missing_background_opens_the_shared_mobile_editor` (×3)

## VoiceReview Low Findings (non-blocking)
1. Refresh reissues `pending_mic` on setup hearing step
2. Failed review leaves inert card (no toast/error)
3. Missing Allow-refusal test for voice design save
4. Generic `INPUT_CHANGED` error on voice design validation

## Process Notes
- All slices implemented in parallel where independent
- Chat tool-permission gate deferred MCP discovery stability confirmation (verified green)
- Factorio black-hole test weakened to timing-only (sibling test covers non-reachability via closed port)
- All new runtime modules compile and test cleanly
- Settings hub/search ordering updated and verified
- No stray stash entries or scratch files remain

## Next Wave Considerations
- Remaining Integrations pending: 214 (from ledger)
- Overall parity: 5904 mapped / 10334 retained / 4430 pending
- Consider next parity reconciliation batch or native feature vertical slices
