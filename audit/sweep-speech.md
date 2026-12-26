# Anima-Speech Test Sweep Audit

**Command:** `cargo test --locked -p anima-speech --no-fail-fast`
**Env:** `CARGO_INCREMENTAL=0 RUSTFLAGS="-C debuginfo=0 -C link-arg=-fuse-ld=lld" AWS_LC_SYS_USE_SYSTEM=0 TMPDIR=/tmp`
**Working directory:** /mnt/scratch/7n1m4
**Full log:** /tmp/anima_speech_sweep.log

**Result:** green. EXIT=0, zero failures across `--no-fail-fast`.
- lib unit tests (src/lib.rs): 516 passed, 0 failed
- All client/integration test suites (nem_199 polly/minimax, nem_200 openrouter/unspeech/player2, plus per-client tdd_w007–tdd_w020 suites): all passed
- doc-tests anima_speech (lib.rs:52): 1 passed

**Classification (Step 2):** no reds exist, so no test is tagged product-bug-suspect / stale-test / legacy-doomed / flake. Classification set is empty: `reds: []`.

{"status":"done","exit":0,"passed":516,"reds":[]}
