#!/usr/bin/env python3
"""Wave-4 Phase-0 frozen evidence builder (NARROW scope). Adapted from
docs/autonomous-parity/wave3-evidence/wave3-build-evidence.py (see that file
for the full-universe original; sections 1 verb-registry, Flutter wrapper map,
and 2 importer resolver are reused verbatim, only scope/outputs narrow).

Scope (Wave-4): verbs V-16 acp.list_agents + V-01..V-08 providers.* /
speech.synthesize / stt.transcribe (+ display-model.resolve for F-03),
Flutter F-14 (providers screens, speech/stt callers) + F-03 (display-model),
TS providers subtree: packages/stage-ui/src/stores/providers/** (incl.
free-ai-catalog.ts, registry/**) + display-models.ts.
Deterministic, read-only vs repo except outputs under wave4-evidence/.
Blob pins git SHA at build time.
"""
import pathlib, re, json, hashlib, subprocess, collections, datetime, posixpath

ROOT = pathlib.Path('/home/vi/7n1m4')
OUTDIR = ROOT / 'docs/autonomous-parity/wave4-evidence'
OUT = OUTDIR / 'frozen-evidence.json'
HEAD = subprocess.check_output(['git','rev-parse','HEAD'], cwd=ROOT, text=True).strip()
NOW = datetime.datetime.now(datetime.timezone.utc).isoformat()

# ---------- Wave-4 TS targets ----------
stores_dir = ROOT/'packages/stage-ui/src/stores'
providers_tree = sorted(
    p.relative_to(ROOT).as_posix() for p in (stores_dir/'providers').rglob('*.ts')
    if '.test.' not in p.name and not p.name.endswith('.spec.ts'))
extra_targets = [
    'packages/stage-ui/src/stores/providers/free-ai-catalog.ts',  # in providers/**, named in brief
    'packages/stage-ui/src/stores/display-models.ts',
]
targets = sorted(set(providers_tree) | set(extra_targets))
for f in targets:
    assert (ROOT/f).exists(), f"expected present {f}"
print(f"providers_tree_nontest={len(providers_tree)} targets={len(targets)}")
for t in targets: print(" TARGET", t)

def strip_ext_str(p):
    for ext in ('.tsx','.ts','.vue','.js'):
        if p.endswith(ext): return p[:-len(ext)]
    return p

WAVE4_VERBS = [
    # V-16
    "acp.list_agents",
    # V-01..V-08 surface: existing providers.* + speech/stt (V-01..V-04,V-08 are gaps on these)
    "providers.list","providers.save","providers.delete","providers.models",
    "speech.synthesize","stt.transcribe",
    # F-03
    "display-model.resolve",
]
V_MAP = {
 "acp.list_agents":"V-16",
 "providers.list":"V-01..V-08 (existing)","providers.save":"V-01..V-08 (existing)",
 "providers.delete":"V-01..V-08 (existing)","providers.models":"V-03/V-08-adjacent (existing)",
 "speech.synthesize":"V-05/V-06","stt.transcribe":"V-07",
 "display-model.resolve":"F-03 (+V-15 catalog gap)",
}

# ---------- 1. Verb registry (wave3 section, verbatim logic) ----------
gw_path = ROOT/'crates/anima-daemon/src/gateway.rs'
gw_text = gw_path.read_text(errors='ignore')
verbs=[]
for m in re.finditer(r'm\.insert\(\s*"([^"]+)"\.to_string\(\)', gw_text):
    verb=m.group(1); line=gw_text[:m.start()].count("\n")+1
    nxt=gw_text.find('m.insert(', m.start()+10)
    window=gw_text[m.start(): (nxt if nxt!=-1 else len(gw_text))]
    implemented = 'is not implemented by the daemon' not in window
    entry={"verb":verb,"gateway_loc":f"crates/anima-daemon/src/gateway.rs:{line}","implemented":implemented}
    if not implemented: entry["note"]="handler returns Err not-implemented literal"
    if verb=="speech.synthesize":
        am=re.search(r'const ALLOWED[^=]*=\s*&\[(.*?)\];', gw_text[m.start():m.start()+3000], re.S)
        entry["allowlist"]=re.findall(r'"([^"]+)"', am.group(1)) if am else []
    verbs.append(entry)
seen=set(); v2=[]
for v in verbs:
    if v["verb"] not in seen: seen.add(v["verb"]); v2.append(v)
verbs=v2; verb_set={v["verb"] for v in verbs}
print(f"verbs={len(verbs)} not_implemented={[v['verb'] for v in verbs if not v['implemented']]}")
wave4_verb_entries=[v for v in verbs if v["verb"] in WAVE4_VERBS]
for v in wave4_verb_entries: print(" W4VERB", v["verb"], v["gateway_loc"], "implemented=",v["implemented"],
                                    "allowlist=",v.get("allowlist"))

# ---------- Flutter wrapper map (wave3 section, verbatim logic) ----------
dc_path=ROOT/'apps/flutter/lib/daemon_client/daemon_client.dart'
dc_file="apps/flutter/lib/daemon_client/daemon_client.dart"
dc_lines=dc_path.read_text(errors='ignore').splitlines()
decls=[]
for i,line in enumerate(dc_lines):
    s=line.strip()
    if s.startswith('Future') and '(' in s and ('async' in s or s.rstrip().endswith('{') or s.rstrip().endswith('=>') or '(' in s):
        head=s[:s.find('(')]
        ids=re.findall(r'[A-Za-z_]\w*', head)
        if ids:
            meth=ids[-1]
            if meth not in ('Future','if','for','while'):
                decls.append((i,meth))
decls_sorted=sorted(set(decls))
wrapper_by_verb=collections.defaultdict(list)
method_to_verbs=collections.defaultdict(set)
method_calls=collections.defaultdict(set)
all_methods={m for _,m in decls_sorted}
for idx,(li,meth) in enumerate(decls_sorted):
    end=decls_sorted[idx+1][0] if idx+1<len(decls_sorted) else len(dc_lines)
    body="\n".join(dc_lines[li:end])
    for vm in re.finditer(r"(?:_callOk|_call)\s*\(\s*'([^']+)'", body):
        verb=vm.group(1); vline=li+body[:vm.start()].count("\n")+1
        wrapper_by_verb[verb].append({"method":meth,"file":dc_file,"wrapper_line":vline,"decl_line":li+1})
        method_to_verbs[meth].add(verb)
    for cm in re.finditer(r'\b([a-zA-Z_]\w*)\s*\(', body):
        if cm.group(1) in all_methods and cm.group(1)!=meth:
            method_calls[meth].add(cm.group(1))
changed=True
while changed:
    changed=False
    for meth, callees in method_calls.items():
        for c in callees:
            before=len(method_to_verbs[meth])
            method_to_verbs[meth]|=method_to_verbs.get(c,set())
            if len(method_to_verbs[meth])!=before: changed=True
verb_to_methods=collections.defaultdict(set)
for meth,vs in method_to_verbs.items():
    for v in vs: verb_to_methods[v].add(meth)

flutter_lib=sorted((ROOT/'apps/flutter/lib').rglob('*.dart'))
flutter_test=sorted((ROOT/'apps/flutter/test').rglob('*.dart')) if (ROOT/'apps/flutter/test').exists() else []
def is_test_path(p): return '/test/' in p.as_posix() or p.name.endswith('_test.dart')
flutter_callers={}
def add_caller(verb,entry):
    flutter_callers.setdefault(verb,[]).append(entry)
extra_literals=collections.Counter()
for path in flutter_lib+flutter_test:
    rel=path.relative_to(ROOT).as_posix()
    is_dc=(rel==dc_file); is_test=is_test_path(path)
    lines=path.read_text(errors='ignore').splitlines()
    for idx,line in enumerate(lines,1):
        for vm in re.finditer(r"'([a-z][a-z0-9_]*\.[a-z0-9_.]+)'", line):
            lit=vm.group(1)
            if lit in verb_set:
                kind="wrapper" if is_dc else ("test" if is_test else "feature")
                add_caller(lit,{"file":rel,"line":idx,"kind":kind,"via":"verb-literal"})
            elif not lit.endswith(('.dart','.ts','.json')):
                extra_literals[lit]+=1
        if not is_dc:
            for meth,vs in method_to_verbs.items():
                if re.search(r'\b'+re.escape(meth)+r'\s*\(', line):
                    for v in vs:
                        if v in verb_set:
                            add_caller(v,{"file":rel,"line":idx,"kind":("test" if is_test else "feature"),"via":f"wrapper:{meth}"})
        for sm in re.finditer(r"(?:settingsGet|settingsSet)\s*\(\s*'([a-z0-9_-]+)'", line):
            sec=sm.group(1); v="settings.get" if "settingsGet" in sm.group(0) else "settings.set"
            add_caller(v,{"file":rel,"line":idx,"kind":("test" if is_test else ("wrapper" if is_dc else "feature")),"via":f"settings-section:{sec}","section":sec})
for v in list(flutter_callers):
    seen2=set(); out=[]
    for c in flutter_callers[v]:
        k=(c["file"],c["line"],c["kind"],c.get("via",""))
        if k not in seen2: seen2.add(k); out.append(c)
    flutter_callers[v]=sorted(out,key=lambda c:(c["file"],c["line"],c["kind"]))
summary={}; wrapper_only=[]
for v in sorted(verb_set):
    cs=flutter_callers.get(v,[])
    w=[c for c in cs if c["kind"]=="wrapper"]; f=[c for c in cs if c["kind"]=="feature"]; t=[c for c in cs if c["kind"]=="test"]
    cls="wrapper-only" if (w and not f) else ("feature" if f else ("test-only" if t else "none"))
    if cls=="wrapper-only": wrapper_only.append(v)
    summary[v]={"wrapper":len(w),"feature":len(f),"test":len(t),"class":cls,"methods":sorted(verb_to_methods.get(v,[]))}

# ---------- 2. Importer resolver (wave3 section, verbatim logic, targets narrowed) ----------
universe=[]
for base in ['apps','packages']:
    for p in (ROOT/base).rglob('*'):
        if p.is_file() and p.suffix in ('.ts','.vue','.tsx') and 'node_modules' not in p.parts:
            universe.append(p)
universe=sorted(universe); print(f"universe={len(universe)}")
target_by_noext={strip_ext_str(t):t for t in targets}
def is_test_file(rel):
    pp=pathlib.Path(rel)
    return '.test.' in pp.name or '.spec.' in pp.name or '__tests__' in pp.parts or pp.name.endswith('_test.ts')
importers={t:{"prod":[],"test":[],"via_barrel":[],"direct":[],"package_export_path":[],"dynamic_risk":[]} for t in targets}
barrel_reexports={t:[] for t in targets}
dynamic_risk_global=[]
import_re=re.compile(r"""(?:import|export)\s+(?:type\s+)?(?:[^'";]*?\s+from\s+)?['"]([^'"]+)['"]""", re.S)
dynamic_re=re.compile(r"""import\s*\(\s*([^)]*?)\)""", re.S)
def resolve_spec(spec, importer_rel):
    spec=spec.split('?')[0].split('#')[0].strip()
    if not spec or spec.startswith(('http','data:','node:','bun:','vertx')): return []
    cands=[]
    if spec.startswith('.'):
        cands.append(posixpath.normpath(posixpath.join(posixpath.dirname(importer_rel), spec)))
    elif spec=='@proj-anima/stage-ui':
        cands.append('packages/stage-ui/src/index.ts')
    elif spec.startswith('@proj-anima/stage-ui/'):
        rest=spec.removeprefix('@proj-anima/stage-ui/')
        if rest.startswith('src/'): cands.append('packages/stage-ui/'+rest)
        else: cands.append('packages/stage-ui/src/'+rest)
    else:
        cands.append(spec)
        if 'stores/' in spec: cands.append('packages/stage-ui/src/stores/'+spec.split('stores/',1)[1])
        if spec.startswith(('@/','~/')): cands.append('packages/stage-ui/src/'+spec[2:])
    out=[]
    for cand in cands:
        cs=strip_ext_str(cand)
        for variant in [cand, cs, cs+'.ts', cs+'.vue', cs+'.tsx', cs+'/index.ts', cs+'/index.vue']:
            key=strip_ext_str(variant)
            if key in target_by_noext and target_by_noext[key] not in out:
                out.append(target_by_noext[key])
        if 'stores/' in cand:
            tail=cand.split('stores/',1)[1]; base='packages/stage-ui/src/stores/'+tail; bs=strip_ext_str(base)
            for variant in [base,bs,bs+'.ts',bs+'.vue',bs+'/index.ts']:
                key=strip_ext_str(variant)
                if key in target_by_noext and target_by_noext[key] not in out: out.append(target_by_noext[key])
    return out

for path in universe:
    rel=path.relative_to(ROOT).as_posix(); text=path.read_text(errors='ignore'); test_imp=is_test_file(rel)
    specs=[]
    for m in import_re.finditer(text):
        stmt=text[m.start():m.end()]; is_reexport=stmt.lstrip().startswith('export')
        specs.append((m.group(1), text[:m.start()].count("\n")+1, is_reexport))
    for m in dynamic_re.finditer(text):
        arg=m.group(1).strip(); ln=text[:m.start()].count("\n")+1
        lm=re.match(r"""^['"]([^'"]+)['"]$""", arg)
        if lm: specs.append((lm.group(1), ln, False))
        else:
            dynamic_risk_global.append({"file":rel,"line":ln,"arg":arg[:200]})
            for t in targets:
                relt=t.removeprefix('packages/stage-ui/src/stores/'); noext=strip_ext_str(relt); base=pathlib.Path(noext).name
                if noext in arg or (len(base)>=6 and base in arg):
                    importers[t]["dynamic_risk"].append({"file":rel,"line":ln,"kind":"dynamic-import","arg":arg[:200]})
    for spec,ln,is_reexport in specs:
        for t in resolve_spec(spec, rel):
            if t==rel: continue
            entry={"file":rel,"line":ln,"spec":spec}
            importers[t]["test" if test_imp else "prod"].append(entry)
            if spec.startswith('@proj-anima/stage-ui/stores/') or spec.startswith('@proj-anima/stage-ui/src/stores/'):
                importers[t]["package_export_path"].append(entry)
            if is_reexport and rel in barrel_reexports and t not in barrel_reexports[rel]:
                barrel_reexports[rel].append(t)
for t in targets:
    for e in list(importers[t]["prod"])+list(importers[t]["test"]):
        if e["file"] in barrel_reexports and t in barrel_reexports[e["file"]]:
            if e not in importers[t]["via_barrel"]: importers[t]["via_barrel"].append(e)
    importers[t]["direct"]=[e for e in importers[t]["prod"] if not (e["file"] in barrel_reexports and t in barrel_reexports[e["file"]])]
barrels={t:{"reexports":sorted(set(barrel_reexports[t]))} for t in targets if barrel_reexports[t]}
for t in targets:
    print(f" IMPORTERS {t} prod={len(importers[t]['prod'])} test={len(importers[t]['test'])} dynamic_risk={len(importers[t]['dynamic_risk'])}")

adj=collections.defaultdict(set)
for t in targets:
    for e in importers[t]["prod"]+importers[t]["test"]:
        if e["file"] in importers: adj[e["file"]].add(t); adj[t].add(e["file"])
visited=set(); clusters=[]
for t in targets:
    if t in visited: continue
    stack=[t]; visited.add(t); comp=[]
    while stack:
        n=stack.pop(); comp.append(n)
        for nb in adj.get(n,[]):
            if nb not in visited: visited.add(nb); stack.append(nb)
    clusters.append(sorted(comp))
clusters.sort(key=lambda c:(-len(c), c[0] if c else ""))
cluster_of={}
for ci,c in enumerate(clusters):
    for f in c: cluster_of[f]=ci

# ---------- Fixtures / gate ----------
fixtures={}
v16=[v for v in verbs if v["verb"]=="acp.list_agents"][0]
fixtures["V16_stub_not_implemented"] = (v16["implemented"] is False)
fixtures["V16_note_head"] = v16.get("note","")[:80]
fixtures["V16_gateway_loc"] = v16["gateway_loc"]  # expect crates/anima-daemon/src/gateway.rs:3669 (m.insert line+1 pattern: verb string line)
speech=[v for v in verbs if v["verb"]=="speech.synthesize"][0]
fixtures["speech_allowlist_exact6"] = (speech.get("allowlist")==["airi-audio-server","openai-audio-speech","openai-compatible-audio-speech","xai-audio-speech","index-tts-vllm","comet-api-speech"])
prov={v["verb"]:v for v in verbs}
fixtures["providers_handlers_present_implemented"] = all(
    prov.get(x,{}).get("implemented") is True for x in ["providers.list","providers.save","providers.delete","providers.models"])
fixtures["providers_gateway_locs"] = {x:prov[x]["gateway_loc"] for x in ["providers.list","providers.save","providers.delete","providers.models"] if x in prov}
fixtures["display_model_resolve_present"] = prov.get("display-model.resolve",{}).get("implemented") is True
fixtures["census_importer_keys_eq_targets"] = (set(importers.keys())==set(targets))
fixtures["census_counts"] = f"{len(importers)}/{len(targets)}"
fixtures["flutter_display_model_resolve_summary"] = summary.get("display-model.resolve")
fixtures["flutter_speech_summary"] = summary.get("speech.synthesize")
fixtures["flutter_stt_summary"] = summary.get("stt.transcribe")
fixtures["flutter_providers_list_summary"] = summary.get("providers.list")
fixtures["flutter_acp_list_agents_summary"] = summary.get("acp.list_agents")
fixtures["flutter_display_model_manual_topup"] = "apps/flutter/lib/ui/model_stage.dart:217 literal client.call('display-model.resolve') (generic call(), builder verb-literal regex misses; feature=1 manually, wrapper=0)"
fixtures["flutter_providers_models_method_heuristic"] = "wave3 wrapper-method attribution lands providers.models on declaring method settingsSet due to multi-line Future decl at daemon_client.dart:961-962; read-verified correct owner is providersModels (decl 961, _callOk 963-964)"
print(json.dumps(fixtures,indent=1,sort_keys=True))

blob={
 "wave_id":"wave4","git_sha":HEAD,"built_at":NOW,"builder_id":"wave4-phase0",
 "builder":"docs/autonomous-parity/wave4-evidence/wave4-build-evidence.py",
 "adapted_from":"docs/autonomous-parity/wave3-evidence/wave3-build-evidence.py (verb/flutter/importer sections verbatim; scope narrowed)",
 "resolver_version":"multiline-v3 (wave3 verbatim)",
 "scope":"NARROW: V-16 + V-01..V-08 providers.*/speech/stt + display-model.resolve (F-03); Flutter F-14+F-03; TS providers subtree + display-models.ts",
 "target_count":len(targets),"targets":targets,
 "verbs":verbs,"verb_summary":summary,"wrapper_only_verbs":sorted(wrapper_only),
 "wave4_verbs":{v:{"v_item":V_MAP.get(v),"entry":[x for x in verbs if x["verb"]==v],
                   "summary":summary.get(v),"wrapper_methods":wrapper_by_verb.get(v,[]),
                   "flutter_callers":flutter_callers.get(v,[])} for v in WAVE4_VERBS},
 "flutter_callers_wave4":{v:flutter_callers.get(v,[]) for v in WAVE4_VERBS},
 "importers":importers,"barrels":barrels,"clusters":clusters,"cluster_of":cluster_of,
 "dynamic_risk_global_count":len(dynamic_risk_global),
 "dynamic_risk_global_wave4_relevant":[d for d in dynamic_risk_global if any(
    strip_ext_str(t).removeprefix('packages/stage-ui/src/stores/') in d.get("arg","") for t in targets)],
 "universe_count":len(universe),"flutter_lib_count":len(flutter_lib),"flutter_test_count":len(flutter_test),
 "fixtures":fixtures,
}
OUTDIR.mkdir(parents=True,exist_ok=True)
OUT.write_text(json.dumps(blob,indent=1,sort_keys=True))
sha=hashlib.sha256(OUT.read_bytes()).hexdigest()
(OUTDIR/'frozen-evidence.json.sha256').write_text(f"{sha}  frozen-evidence.json\n")
print(f"blob sha256={sha} HEAD={HEAD} targets={len(targets)} verbs={len(verbs)}")
(OUTDIR/'gate.json').write_text(json.dumps({"fixtures":fixtures,"git_sha":HEAD,"blob_sha256":sha,"targets":len(targets)},indent=1,sort_keys=True))
