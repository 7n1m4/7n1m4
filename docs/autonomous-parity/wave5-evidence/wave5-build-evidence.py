#!/usr/bin/env python3
"""Wave-5 Phase-0 frozen evidence builder. Adapted from wave4 builder (which reused
wave3 sections verbatim). Deterministic, read-only vs repo except outputs under
wave5-evidence/. Blob pins git SHA at build time.

Changes vs wave4 (narrow, reuse-first):
- Allowlist for speech.synthesize now lives in crates/anima-daemon/src/core.rs
  (SPEECH_SYNTHESIZE_ALLOWED, 25 ids at HEAD); builder falls back to gateway
  inline const if present, else core.
- Targets WIDENED to the purge-candidate universe: all non-test TS stores under
  packages/stage-ui/src/stores/** plus ALL Vue SFCs under apps/+packages/ except
  apps/stage-tamagotchi/** (reference-only, excluded from targets but inside the
  importer universe). Census gate: resolver keys == targets == slice count (N/N).
- Settings-section inventory restored from wave3 (25 sections at HEAD).
- Slices emitted per target (wave3 layout) under wave5-evidence/slices/.
"""
import pathlib, re, json, hashlib, subprocess, collections, datetime, posixpath

ROOT = pathlib.Path('/home/vi/7n1m4')
OUTDIR = ROOT / 'docs/autonomous-parity/wave5-evidence'
OUT = OUTDIR / 'frozen-evidence.json'
HEAD = subprocess.check_output(['git','rev-parse','HEAD'], cwd=ROOT, text=True).strip()
NOW = datetime.datetime.now(datetime.timezone.utc).isoformat()

# ---------- Wave-5 TS targets: full purge-candidate universe ----------
stores_dir = ROOT / 'packages/stage-ui/src/stores'
ts_targets = sorted(
    p.relative_to(ROOT).as_posix() for p in stores_dir.rglob('*.ts')
    if '.test.' not in p.name and not p.name.endswith('.spec.ts'))
TAMAGOTCHI = (ROOT / 'apps/stage-tamagotchi').as_posix()
vue_targets = sorted(
    p.relative_to(ROOT).as_posix()
    for base in ('apps', 'packages')
    for p in (ROOT / base).rglob('*.vue')
    if 'node_modules' not in p.parts
    and not p.as_posix().startswith(TAMAGOTCHI))
targets = sorted(set(ts_targets) | set(vue_targets))
for f in targets:
    assert (ROOT / f).exists(), f"expected present {f}"
print(f"ts_targets={len(ts_targets)} vue_targets={len(vue_targets)} targets={len(targets)}")

def sanitize(p): return re.sub(r'[^A-Za-z0-9._-]+', '_', p)
def strip_ext_str(p):
    for ext in ('.tsx', '.ts', '.vue', '.js'):
        if p.endswith(ext): return p[:-len(ext)]
    return p

WAVE5_VERBS = [
    "acp.list_agents", "providers.list", "providers.save", "providers.delete",
    "providers.get_instance", "providers.validate", "providers.voices",
    "providers.capabilities", "providers.load_model", "providers.dispose_instance",
    "providers.voice_designs.list", "providers.voice_designs.save",
    "providers.voice_designs.delete", "providers.catalog", "providers.registry",
    "providers.models", "speech.synthesize", "stt.transcribe",
    "display-model.resolve", "display-model.list",
    "stickers.list", "stickers.put", "stickers.get", "stickers.delete",
    "gaming.ping",
]
V_MAP = {
    "acp.list_agents": "D1 (implemented Wave-4)",
    "providers.get_instance": "D2 spine V-01..V-05+V-08",
    "providers.validate": "D2 spine", "providers.voices": "D2 spine",
    "providers.capabilities": "D2 spine", "providers.load_model": "D2 spine",
    "providers.dispose_instance": "D2 spine",
    "providers.voice_designs.list": "D2 spine", "providers.voice_designs.save": "D2 spine",
    "providers.voice_designs.delete": "D2 spine", "providers.catalog": "D2 spine",
    "providers.registry": "D2 spine",
    "providers.list": "D2 (existing)", "providers.save": "D2 (existing)",
    "providers.delete": "D2 (existing)", "providers.models": "D2 (existing)",
    "speech.synthesize": "V-05/V-06 (specced)", "stt.transcribe": "V-06/V-07 (specced)",
    "display-model.resolve": "F1 (implemented Wave-4)",
    "display-model.list": "Wave-6 gap verb (d4f65c24)",
    "stickers.list": "Wave-6 gap verb (d4f65c24)", "stickers.put": "Wave-6 gap verb (d4f65c24)",
    "stickers.get": "Wave-6 gap verb (d4f65c24)", "stickers.delete": "Wave-6 gap verb (d4f65c24)",
    "gaming.ping": "Wave-6 gap verb (d4f65c24)",
}

# ---------- 1. Verb registry (wave3/wave4 section, verbatim logic) ----------
gw_path = ROOT / 'crates/anima-daemon/src/gateway.rs'
gw_text = gw_path.read_text(errors='ignore')
core_text = (ROOT / 'crates/anima-daemon/src/core.rs').read_text(errors='ignore')
verbs = []
for m in re.finditer(r'm\.insert\(\s*"([^"]+)"\.to_string\(\)', gw_text):
    verb = m.group(1); line = gw_text[:m.start()].count("\n") + 1
    nxt = gw_text.find('m.insert(', m.start() + 10)
    window = gw_text[m.start():(nxt if nxt != -1 else len(gw_text))]
    implemented = 'is not implemented by the daemon' not in window
    entry = {"verb": verb, "gateway_loc": f"crates/anima-daemon/src/gateway.rs:{line}", "implemented": implemented}
    if not implemented: entry["note"] = "handler returns Err not-implemented literal"
    if verb == "speech.synthesize":
        am = re.search(r'const ALLOWED[^=]*=\s*&\[(.*?)\];', gw_text[m.start():m.start() + 3000], re.S)
        if am:
            entry["allowlist"] = re.findall(r'"([^"]+)"', am.group(1))
            entry["allowlist_source"] = "gateway.rs inline const"
        else:
            cm = re.search(r'SPEECH_SYNTHESIZE_ALLOWED[^=]*=\s*&\[(.*?)\];', core_text, re.S)
            entry["allowlist"] = re.findall(r'"([^"]+)"', cm.group(1)) if cm else []
            entry["allowlist_source"] = "crates/anima-daemon/src/core.rs SPEECH_SYNTHESIZE_ALLOWED"
    verbs.append(entry)
seen = set(); v2 = []
for v in verbs:
    if v["verb"] not in seen: seen.add(v["verb"]); v2.append(v)
verbs = v2; verb_set = {v["verb"] for v in verbs}
print(f"verbs={len(verbs)} not_implemented={[v['verb'] for v in verbs if not v['implemented']]}")
for v in verbs:
    if v["verb"] in WAVE5_VERBS:
        print(" W5VERB", v["verb"], v["gateway_loc"], "implemented=", v["implemented"], "allowlist_n=", len(v.get("allowlist", [])) if "allowlist" in v else "-")

# ---------- Flutter wrapper map (verbatim logic) ----------
dc_path = ROOT / 'apps/flutter/lib/daemon_client/daemon_client.dart'
dc_file = "apps/flutter/lib/daemon_client/daemon_client.dart"
dc_lines = dc_path.read_text(errors='ignore').splitlines()
decls = []
for i, line in enumerate(dc_lines):
    s = line.strip()
    if s.startswith('Future') and '(' in s and ('async' in s or s.rstrip().endswith('{') or s.rstrip().endswith('=>') or '(' in s):
        head = s[:s.find('(')]
        ids = re.findall(r'[A-Za-z_]\w*', head)
        if ids:
            meth = ids[-1]
            if meth not in ('Future', 'if', 'for', 'while'):
                decls.append((i, meth))
decls_sorted = sorted(set(decls))
wrapper_by_verb = collections.defaultdict(list)
method_to_verbs = collections.defaultdict(set)
method_calls = collections.defaultdict(set)
all_methods = {m for _, m in decls_sorted}
for idx, (li, meth) in enumerate(decls_sorted):
    end = decls_sorted[idx + 1][0] if idx + 1 < len(decls_sorted) else len(dc_lines)
    body = "\n".join(dc_lines[li:end])
    for vm in re.finditer(r"(?:_callOk|_call)\s*\(\s*'([^']+)'", body):
        verb = vm.group(1); vline = li + body[:vm.start()].count("\n") + 1
        wrapper_by_verb[verb].append({"method": meth, "file": dc_file, "wrapper_line": vline, "decl_line": li + 1})
        method_to_verbs[meth].add(verb)
    for cm in re.finditer(r'\b([a-zA-Z_]\w*)\s*\(', body):
        if cm.group(1) in all_methods and cm.group(1) != meth:
            method_calls[meth].add(cm.group(1))
changed = True
while changed:
    changed = False
    for meth, callees in method_calls.items():
        for c in callees:
            before = len(method_to_verbs[meth])
            method_to_verbs[meth] |= method_to_verbs.get(c, set())
            if len(method_to_verbs[meth]) != before: changed = True
verb_to_methods = collections.defaultdict(set)
for meth, vs in method_to_verbs.items():
    for v in vs: verb_to_methods[v].add(meth)

flutter_lib = sorted((ROOT / 'apps/flutter/lib').rglob('*.dart'))
flutter_test = sorted((ROOT / 'apps/flutter/test').rglob('*.dart')) if (ROOT / 'apps/flutter/test').exists() else []
def is_test_path(p): return '/test/' in p.as_posix() or p.name.endswith('_test.dart')
flutter_callers = {}
def add_caller(verb, entry):
    flutter_callers.setdefault(verb, []).append(entry)
extra_literals = collections.Counter()
for path in flutter_lib + flutter_test:
    rel = path.relative_to(ROOT).as_posix()
    is_dc = (rel == dc_file); is_test = is_test_path(path)
    lines = path.read_text(errors='ignore').splitlines()
    for idx, line in enumerate(lines, 1):
        for vm in re.finditer(r"'([a-z][a-z0-9_]*\.[a-z0-9_.]+)'", line):
            lit = vm.group(1)
            if lit in verb_set:
                kind = "wrapper" if is_dc else ("test" if is_test else "feature")
                add_caller(lit, {"file": rel, "line": idx, "kind": kind, "via": "verb-literal"})
            elif not lit.endswith(('.dart', '.ts', '.json')):
                extra_literals[lit] += 1
        if not is_dc:
            for meth, vs in method_to_verbs.items():
                if re.search(r'\b' + re.escape(meth) + r'\s*\(', line):
                    for v in vs:
                        if v in verb_set:
                            add_caller(v, {"file": rel, "line": idx, "kind": ("test" if is_test else "feature"), "via": f"wrapper:{meth}"})
        for sm in re.finditer(r"(?:settingsGet|settingsSet)\s*\(\s*'([a-z0-9_-]+)'", line):
            sec = sm.group(1); v = "settings.get" if "settingsGet" in sm.group(0) else "settings.set"
            add_caller(v, {"file": rel, "line": idx, "kind": ("test" if is_test else ("wrapper" if is_dc else "feature")), "via": f"settings-section:{sec}", "section": sec})
for v in list(flutter_callers):
    seen2 = set(); out = []
    for c in flutter_callers[v]:
        k = (c["file"], c["line"], c["kind"], c.get("via", ""))
        if k not in seen2: seen2.add(k); out.append(c)
    flutter_callers[v] = sorted(out, key=lambda c: (c["file"], c["line"], c["kind"]))
summary = {}; wrapper_only = []
for v in sorted(verb_set):
    cs = flutter_callers.get(v, [])
    w = [c for c in cs if c["kind"] == "wrapper"]; f = [c for c in cs if c["kind"] == "feature"]; t = [c for c in cs if c["kind"] == "test"]
    cls = "wrapper-only" if (w and not f) else ("feature" if f else ("test-only" if t else "none"))
    if cls == "wrapper-only": wrapper_only.append(v)
    summary[v] = {"wrapper": len(w), "feature": len(f), "test": len(t), "class": cls, "methods": sorted(verb_to_methods.get(v, []))}

# ---------- 2. Importer resolver (wave3 section, verbatim logic) ----------
universe = []
for base in ['apps', 'packages']:
    for p in (ROOT / base).rglob('*'):
        if p.is_file() and p.suffix in ('.ts', '.vue', '.tsx') and 'node_modules' not in p.parts:
            universe.append(p)
universe = sorted(universe); print(f"universe={len(universe)}")
target_by_noext = {strip_ext_str(t): t for t in targets}
def is_test_file(rel):
    pp = pathlib.Path(rel)
    return '.test.' in pp.name or '.spec.' in pp.name or '__tests__' in pp.parts or pp.name.endswith('_test.ts')
importers = {t: {"prod": [], "test": [], "via_barrel": [], "direct": [], "package_export_path": [], "dynamic_risk": []} for t in targets}
barrel_reexports = {t: [] for t in targets}
dynamic_risk_global = []
import_re = re.compile(r"""(?:import|export)\s+(?:type\s+)?(?:[^'";]*?\s+from\s+)?['"]([^'"]+)['"]""", re.S)
dynamic_re = re.compile(r"""import\s*\(\s*([^)]*?)\)""", re.S)
def resolve_spec(spec, importer_rel):
    spec = spec.split('?')[0].split('#')[0].strip()
    if not spec or spec.startswith(('http', 'data:', 'node:', 'bun:', 'vertx')): return []
    cands = []
    if spec.startswith('.'):
        cands.append(posixpath.normpath(posixpath.join(posixpath.dirname(importer_rel), spec)))
    elif spec == '@proj-anima/stage-ui':
        cands.append('packages/stage-ui/src/index.ts')
    elif spec.startswith('@proj-anima/stage-ui/'):
        rest = spec.removeprefix('@proj-anima/stage-ui/')
        if rest.startswith('src/'): cands.append('packages/stage-ui/' + rest)
        else: cands.append('packages/stage-ui/src/' + rest)
    else:
        cands.append(spec)
        if 'stores/' in spec: cands.append('packages/stage-ui/src/stores/' + spec.split('stores/', 1)[1])
        if spec.startswith(('@/','~/')): cands.append('packages/stage-ui/src/' + spec[2:])
    out = []
    for cand in cands:
        cs = strip_ext_str(cand)
        for variant in [cand, cs, cs + '.ts', cs + '.vue', cs + '.tsx', cs + '/index.ts', cs + '/index.vue']:
            key = strip_ext_str(variant)
            if key in target_by_noext and target_by_noext[key] not in out:
                out.append(target_by_noext[key])
        if 'stores/' in cand:
            tail = cand.split('stores/', 1)[1]; base = 'packages/stage-ui/src/stores/' + tail; bs = strip_ext_str(base)
            for variant in [base, bs, bs + '.ts', bs + '.vue', bs + '/index.ts']:
                key = strip_ext_str(variant)
                if key in target_by_noext and target_by_noext[key] not in out: out.append(target_by_noext[key])
    return out

for path in universe:
    rel = path.relative_to(ROOT).as_posix(); text = path.read_text(errors='ignore'); test_imp = is_test_file(rel)
    specs = []
    for m in import_re.finditer(text):
        stmt = text[m.start():m.end()]; is_reexport = stmt.lstrip().startswith('export')
        specs.append((m.group(1), text[:m.start()].count("\n") + 1, is_reexport))
    for m in dynamic_re.finditer(text):
        arg = m.group(1).strip(); ln = text[:m.start()].count("\n") + 1
        lm = re.match(r"""^['"]([^'"]+)['"]$""", arg)
        if lm: specs.append((lm.group(1), ln, False))
        else:
            dynamic_risk_global.append({"file": rel, "line": ln, "arg": arg[:200]})
            for t in targets:
                relt = t.removeprefix('packages/stage-ui/src/stores/'); noext = strip_ext_str(relt); base = pathlib.Path(noext).name
                if noext in arg or (len(base) >= 6 and base in arg):
                    importers[t]["dynamic_risk"].append({"file": rel, "line": ln, "kind": "dynamic-import", "arg": arg[:200]})
    for spec, ln, is_reexport in specs:
        for t in resolve_spec(spec, rel):
            if t == rel: continue
            entry = {"file": rel, "line": ln, "spec": spec}
            importers[t]["test" if test_imp else "prod"].append(entry)
            if spec.startswith('@proj-anima/stage-ui/stores/') or spec.startswith('@proj-anima/stage-ui/src/stores/'):
                importers[t]["package_export_path"].append(entry)
            if is_reexport and rel in barrel_reexports and t not in barrel_reexports[rel]:
                barrel_reexports[rel].append(t)
for t in targets:
    for e in list(importers[t]["prod"]) + list(importers[t]["test"]):
        if e["file"] in barrel_reexports and t in barrel_reexports[e["file"]]:
            if e not in importers[t]["via_barrel"]: importers[t]["via_barrel"].append(e)
    importers[t]["direct"] = [e for e in importers[t]["prod"] if not (e["file"] in barrel_reexports and t in barrel_reexports[e["file"]])]
barrels = {t: {"reexports": sorted(set(barrel_reexports[t]))} for t in targets if barrel_reexports[t]}

# settings-section inventory (wave3 section)
core_lines = core_text.splitlines()
settings_sections = {}
for i, l in enumerate(core_lines, 1):
    m = re.search(r'\(\s*"([^"]+)"\s*,\s*anima_core::settings::(\w+)', l)
    if m: settings_sections[m.group(1)] = {"daemon": f"crates/anima-daemon/src/core.rs:{i}", "type": m.group(2)}
flutter_settings = {}
for p in flutter_lib + flutter_test:
    rel = p.relative_to(ROOT).as_posix()
    for idx, line in enumerate(p.read_text(errors='ignore').splitlines(), 1):
        for m in re.finditer(r"(?:settingsGet|settingsSet)\s*\(\s*'([a-z0-9_-]+)'", line):
            flutter_settings.setdefault(m.group(1), []).append(f"{rel}:{idx}")
for sec, info in settings_sections.items(): info["flutter"] = flutter_settings.get(sec, [])

adj = collections.defaultdict(set)
for t in targets:
    for e in importers[t]["prod"] + importers[t]["test"]:
        if e["file"] in importers: adj[e["file"]].add(t); adj[t].add(e["file"])
visited = set(); clusters = []
for t in targets:
    if t in visited: continue
    stack = [t]; visited.add(t); comp = []
    while stack:
        n = stack.pop(); comp.append(n)
        for nb in adj.get(n, []):
            if nb not in visited: visited.add(nb); stack.append(nb)
    clusters.append(sorted(comp))
clusters.sort(key=lambda c: (-len(c), c[0] if c else ""))
cluster_of = {}
for ci, c in enumerate(clusters):
    for f in c: cluster_of[f] = ci

# ---------- Fixtures / gate ----------
fixtures = {}
prov = {v["verb"]: v for v in verbs}
fixtures["providers_get_instance_implemented_true"] = prov.get("providers.get_instance", {}).get("implemented") is True
fixtures["acp_list_agents_implemented_true"] = prov.get("acp.list_agents", {}).get("implemented") is True
fixtures["display_model_list_present"] = prov.get("display-model.list", {}).get("implemented") is True
fixtures["stickers_verbs"] = {v: prov.get(v, {}).get("implemented") is True for v in ("stickers.list", "stickers.put", "stickers.get", "stickers.delete")}
fixtures["gaming_ping_present"] = prov.get("gaming.ping", {}).get("implemented") is True
fixtures["settings_twitter_factorio_backup_registered"] = all(s in settings_sections for s in ("twitter", "factorio", "backup"))
fixtures["settings_sections_count"] = len(settings_sections)
def _has_imp(t, sub):
    return any(sub in e["file"] for e in importers.get(t, {}).get("prod", []) + importers.get(t, {}).get("test", []))
fixtures["multiline_import_catch_display_models"] = _has_imp("packages/stage-ui/src/stores/display-models.ts", "CharacterAvatar.vue")
fixtures["multiline_import_catch_session_store"] = _has_imp("packages/stage-ui/src/stores/chat/session-store.ts", "MessagingFriends.vue")
fixtures["multiline_import_catch_settings_index"] = _has_imp("packages/stage-ui/src/stores/settings/index.ts", "HeadTetheredCanvas2D.vue")
fixtures["dating_sim_feature_zero"] = all(summary.get(v, {}).get("feature") == 0 for v in ("dating_sim.get", "dating_sim.set", "dating_sim.evaluate", "dating_sim.generate_choices"))
fixtures["zero_prod_importer_count"] = sum(1 for t in targets if not importers[t]["prod"])
fixtures["flutter_display_model_list_summary"] = summary.get("display-model.list")
fixtures["flutter_gaming_ping_summary"] = summary.get("gaming.ping")
fixtures["flutter_stickers_list_summary"] = summary.get("stickers.list")
fixtures["speech_allowlist_is_25_ids"] = len([v for v in verbs if v["verb"] == "speech.synthesize"][0].get("allowlist", [])) == 25
speech_e = [v for v in verbs if v["verb"] == "speech.synthesize"][0]
fixtures["speech_allowlist"] = speech_e.get("allowlist")
fixtures["speech_allowlist_source"] = speech_e.get("allowlist_source")
fixtures["census_importer_keys_eq_targets"] = (set(importers.keys()) == set(targets))
fixtures["census_counts"] = f"{len(importers)}/{len(targets)}"
fixtures["providers_gateway_locs"] = {x: prov[x]["gateway_loc"] for x in ["providers.get_instance", "providers.validate", "providers.voices", "providers.capabilities", "providers.load_model", "providers.dispose_instance", "providers.voice_designs.list", "providers.voice_designs.save", "providers.voice_designs.delete", "providers.catalog", "providers.registry", "providers.list", "providers.save", "providers.delete", "providers.models"] if x in prov}
fixtures["flutter_display_model_resolve_summary"] = summary.get("display-model.resolve")
fixtures["flutter_providers_get_instance_summary"] = summary.get("providers.get_instance")
fixtures["flutter_speech_summary"] = summary.get("speech.synthesize")
fixtures["flutter_stt_summary"] = summary.get("stt.transcribe")
print(json.dumps(fixtures, indent=1, sort_keys=True))

# ---------- Blob + slices ----------
OUTDIR.mkdir(parents=True, exist_ok=True)
SLICES = OUTDIR / 'slices'
SLICES.mkdir(parents=True, exist_ok=True)
for old in SLICES.glob("*.json"):
    if old.is_symlink() or old.is_file(): old.unlink()

blob = {
    "wave_id": "wave5", "git_sha": HEAD, "built_at": NOW, "builder_id": "wave5-phase0",
    "builder": "docs/autonomous-parity/wave5-evidence/wave5-build-evidence.py",
    "adapted_from": "docs/autonomous-parity/wave4-evidence/wave4-build-evidence.py (verb/flutter/importer sections verbatim; scope widened to full purge-candidate universe; allowlist source moved to core.rs)",
    "resolver_version": "multiline-v3 (wave3/wave4 verbatim)",
    "scope": f"FULL purge-candidate universe: non-test TS stores under packages/stage-ui/src/stores/** + all Vue SFCs under apps/+packages/ except apps/stage-tamagotchi/** (reference-only, in universe but not a target); verbs all ({len(verbs)} at build HEAD) with wave5 verb detail for providers spine + acp.list_agents + display-model.resolve/list + speech/stt + Wave-6 gap verbs (stickers.*, gaming.ping)",
    "target_count": len(targets), "ts_target_count": len(ts_targets), "vue_target_count": len(vue_targets),
    "targets": targets,
    "verbs": verbs, "verb_summary": summary, "wrapper_only_verbs": sorted(wrapper_only),
    "wave5_verbs": {v: {"v_item": V_MAP.get(v), "entry": [x for x in verbs if x["verb"] == v],
                        "summary": summary.get(v), "wrapper_methods": wrapper_by_verb.get(v, []),
                        "flutter_callers": flutter_callers.get(v, [])} for v in WAVE5_VERBS},
    "flutter_callers_wave5": {v: flutter_callers.get(v, []) for v in WAVE5_VERBS},
    "flutter_callers": flutter_callers,
    "importers": importers, "barrels": barrels, "settings_sections": settings_sections,
    "clusters": clusters, "cluster_of": cluster_of,
    "dynamic_risk_global_count": len(dynamic_risk_global),
    "dynamic_risk_global": dynamic_risk_global,
    "universe_count": len(universe), "flutter_lib_count": len(flutter_lib), "flutter_test_count": len(flutter_test),
    "fixtures": fixtures,
}
OUT.write_text(json.dumps(blob, indent=1, sort_keys=True))
sha = hashlib.sha256(OUT.read_bytes()).hexdigest()
(OUTDIR / 'frozen-evidence.json.sha256').write_text(f"{sha}  frozen-evidence.json\n")
print(f"blob sha256={sha} HEAD={HEAD} targets={len(targets)} verbs={len(verbs)}")

def relevant_verbs(t):
    rel = t.removeprefix('packages/stage-ui/src/stores/'); vs = []
    for v in verb_set:
        pref = v.split('.')[0]
        if pref in rel or pref.replace('_', '-') in rel.replace('_', '-'): vs.append(v)
    if rel.startswith('settings/') and rel != 'settings/index.ts':
        if pathlib.Path(rel).stem in settings_sections:
            for v in ('settings.get', 'settings.set'):
                if v not in vs: vs.append(v)
    return sorted(set(vs))

for t in targets:
    rv = relevant_verbs(t)
    sl = {"file": t, "importers": importers[t], "barrel": barrels.get(t), "reexports": barrel_reexports.get(t, []),
          "cluster": clusters[cluster_of[t]], "cluster_id": cluster_of[t],
          "relevant_verbs": [{"verb": v, **summary.get(v, {})} for v in rv],
          "flutter_callers_for_relevant": {v: flutter_callers.get(v, []) for v in rv},
          "evidence_ref": f"frozen:{sha}#{t}", "git_sha": HEAD}
    (SLICES / (sanitize(t) + ".json")).write_text(json.dumps(sl, indent=1, sort_keys=True))
nslices = len(list(SLICES.glob('*.json')))
print(f"slices={nslices}")
assert nslices == len(targets) == len(importers), f"census mismatch slices={nslices} targets={len(targets)} importers={len(importers)}"
(OUTDIR / 'gate.json').write_text(json.dumps({"fixtures": fixtures, "git_sha": HEAD, "blob_sha256": sha, "targets": len(targets), "slices": nslices}, indent=1, sort_keys=True))
