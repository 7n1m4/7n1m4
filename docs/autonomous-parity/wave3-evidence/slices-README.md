# Wave-3 evidence slices

Per-target slices (164 files, one JSON per target, named `<sanitized-full-path>.json`)
live in `/tmp/wave3-slices/` — deliberately NOT committed here (large, regenerable).

- Built against frozen blob: `/tmp/wave3-frozen-evidence.json`
  sha256 `d65ee637c7ab83222b1417417dddc6118686613ca32381db13ade2ac3bdf6bf2`
  (git HEAD `2d71bb44619be3fe7fd8bc1f5384e0de0891a6ed`; each slice's `evidence_ref`
  field carries this sha).
- If `/tmp` was wiped, rebuild with the committed builder (one pass, ~5s, rewrites
  blob + `.sha256` sidecar + all slices; output is deterministic except `built_at`):

```bash
python3 docs/autonomous-parity/wave3-evidence/wave3-build-evidence.py
```

  Note: the builder writes to `/tmp/wave3-*` paths (hardcoded), not this directory.
