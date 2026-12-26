# Audit: anima-acp + anima-a11y test sweep

## Step 1 — Read-only sweep

Command: `cargo test --locked -p anima-acp -p anima-a11y --no-fail-fast`

Result: all test binaries `ok`, **0 failed**.

| Crate | Passed | Failed | Ignored | Red binaries |
|-------|--------|--------|---------|--------------|
| anima-acp | ~271 | 0 | 0 | none |
| anima-a11y | ~99 | 0 | 0 | none |
| Total | **370** | **0** | **0** | **none** |

Per-binary results (anima-acp): units 139/11/10/18/9/10/12/90/12/6/6/7/7/9 + integration `nem_175_client.rs` 9/9 + `stdio_mock.rs` 24/24 + doc-tests 0/0 — all `ok`.

Per-binary results (anima-a11y): all `ok` (counts included in the 370 total), doc-tests 0/0.

No FAILED lines, no failure counts, no ignored/filtered tests.

## Step 2 — Classify reds

No reds exist (zero failures across both crates). Nothing falls into `product-bug-suspect`, `stale-test`, `legacy-doomed`, or `flake`.

## Step 3 — Conclusion

The `anima-acp` and `anima-a11y` crates are green. No remediation, retest, or deletion action is required.
