#!/usr/bin/env python3
"""Wave-3 Phase-0 frozen evidence builder. Fork of wave2 builder; deterministic, read-only vs repo.

Delta vs wave2 (HEAD 9a65acc4 -> 2d71bb44): targets 166 -> 164 (cadence-delivery.ts,
startup-resources.ts deleted by commit 2d71bb44). REMOVED batch = wave2 REMOVED4 +
the 2 wave3 deletions + their tests. Historical 169-count preserved as a literal.
Blob/header fields updated (wave_id wave3); resolver/verb/flutter sections re-run.
"""
import pathlib, re, json, hashlib, subprocess, collections, datetime, posixpath

ROOT = pathlib.Path('/home/vi/7n1m4')
OUT = pathlib.Path('/tmp/wave3-frozen-evidence.json')
SLICES = pathlib.Path('/tmp/wave3-slices')
RULINGS = pathlib.Path('/tmp/wave3-rulings.jsonl')
HEAD = subprocess.check_output(['git','rev-parse','HEAD'], cwd=ROOT, text=True).strip()
NOW = datetime.datetime.now(datetime.timezone.utc).isoformat()

REMOVED4 = [
 "packages/stage-ui/src/stores/chat/state.ts",
 "packages/stage-ui/src/stores/providers/registry/metadata.ts",
 "packages/stage-ui/src/stores/providers/registry/metadata.test.ts",
 "packages/stage-ui/src/stores/settings/mmd.ts",
]
REMOVED_WAVE3 = [
 "packages/stage-ui/src/stores/cadence-delivery.ts",
 "packages/stage-ui/src/stores/cadence-delivery.test.ts",
 "packages/stage-ui/src/stores/startup-resources.ts",
 "packages/stage-ui/src/stores/startup-resources.test.ts",
]
REMOVED_ALL = REMOVED4 + REMOVED_WAVE3
REMOVED_NONTETS = [f for f in REMOVED_ALL if '.test.' not in f]

stores_dir = ROOT/'packages/stage-ui/src/stores'
all_nontest_tree = sorted(p.relative_to(ROOT).as_posix() for p in stores_dir.rglob('*.ts')
                if '.test.' not in p.name and not p.name.endswith('.spec.ts'))
targets = [t for t in all_nontest_tree if t not in REMOVED_ALL]
for f in REMOVED_ALL:
    assert not (ROOT/f).exists(), f"expected absent {f}"
historical_count = 169  # literal: wave2 historical (tree166 + 3 batch1 non-test); preserved for schema continuity
print(f"tree_nontest={len(all_nontest_tree)} targets={len(targets)} historical169={historical_count} expected_brief=164")

def sanitize(p): return re.sub(r'[^A-Za-z0-9._-]+','_',p)
def strip_ext_str(p):
    for ext in ('.tsx','.ts','.vue','.js'):
        if p.endswith(ext): return p[:-len(ext)]
    return p

# ---------- 1. Verb registry ----------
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

# ---------- Flutter wrapper map ----------
dc_path=ROOT/'apps/flutter/lib/daemon_client/daemon_client.dart'
dc_file="apps/flutter/lib/daemon_client/daemon_client.dart"
dc_lines=dc_path.read_text(errors='ignore').splitlines()
decls=[]  # (line_idx0, method)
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
print("wrapper-only:",wrapper_only)
for v in sorted(summary):
    if v.startswith(("dating_sim.","echo.")) or v=="speech.synthesize": print(v,summary[v])

# ---------- 2. Importer resolver ----------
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

core_lines=(ROOT/'crates/anima-daemon/src/core.rs').read_text(errors='ignore').splitlines()
settings_sections={}
for i,l in enumerate(core_lines,1):
    m=re.search(r'\(\s*"([^"]+)"\s*,\s*anima_core::settings::(\w+)', l)
    if m: settings_sections[m.group(1)]={"daemon":f"crates/anima-daemon/src/core.rs:{i}","type":m.group(2)}
flutter_settings={}
for p in flutter_lib+flutter_test:
    rel=p.relative_to(ROOT).as_posix()
    for idx,line in enumerate(p.read_text(errors='ignore').splitlines(),1):
        for m in re.finditer(r"(?:settingsGet|settingsSet)\s*\(\s*'([a-z0-9_-]+)'", line):
            flutter_settings.setdefault(m.group(1),[]).append(f"{rel}:{idx}")
for sec,info in settings_sections.items(): info["flutter"]=flutter_settings.get(sec,[])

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

blob={
 "wave_id":"wave3","git_sha":HEAD,"built_at":NOW,"builder_id":"wave3-phase0","resolver_version":"multiline-v3",
 "target_count":len(targets),"historical_count_169":historical_count,"expected_brief":164,
 "census_note":f"actual targets={len(targets)} (tree non-test stores={len(all_nontest_tree)} minus removed present=0); wave3 delta vs wave2 blob (166 targets at 9a65acc4): exactly 2 deleted targets (cadence-delivery, startup-resources per 2d71bb44) + 4 trimmed targets' records updated (chat/constants, chat/intrusion-staging, modules/artistry-template, modules/consciousness) plus entailed importer-edge losses from the commit's import-line removals (stores/index barrel line, consciousness/artistry-template import removals, deleted test files); historical 169 = wave2 tree 166 + 3 batch1 removed non-test, preserved verbatim. Proceeding with actual {len(targets)}.",
 "removed_batch1":REMOVED_ALL,"targets":targets,"verbs":verbs,"verb_summary":summary,"wrapper_only_verbs":sorted(wrapper_only),
 "flutter_callers":flutter_callers,"flutter_extra_literals":dict(extra_literals.most_common(50)),
 "importers":importers,"barrels":barrels,"settings_sections":settings_sections,"clusters":clusters,"cluster_of":cluster_of,
 "dynamic_risk_global":dynamic_risk_global,"universe_count":len(universe),"flutter_lib_count":len(flutter_lib),"flutter_test_count":len(flutter_test),
}
OUT.write_text(json.dumps(blob,indent=1,sort_keys=True))
sha=hashlib.sha256(OUT.read_bytes()).hexdigest()
pathlib.Path(str(OUT)+".sha256").write_text(f"{sha}  wave3-frozen-evidence.json\n")
print(f"blob sha256={sha}")
SLICES.mkdir(exist_ok=True)
for old in SLICES.glob("*.json"):
    if old.is_symlink() or old.is_file(): old.unlink()
def relevant_verbs(t):
    rel=t.removeprefix('packages/stage-ui/src/stores/'); vs=[]
    for v in verb_set:
        pref=v.split('.')[0]
        if pref in rel or pref.replace('_','-') in rel.replace('_','-'): vs.append(v)
    if rel.startswith('settings/') and rel!='settings/index.ts':
        if pathlib.Path(rel).stem in settings_sections:
            for v in ('settings.get','settings.set'):
                if v not in vs: vs.append(v)
    return sorted(set(vs))
for t in targets:
    rv=relevant_verbs(t)
    sl={"file":t,"importers":importers[t],"barrel":barrels.get(t),"reexports":barrel_reexports.get(t,[]),
        "cluster":clusters[cluster_of[t]],"cluster_id":cluster_of[t],
        "relevant_verbs":[{"verb":v, **summary.get(v,{})} for v in rv],
        "flutter_callers_for_relevant":{v:flutter_callers.get(v,[]) for v in rv},
        "evidence_ref":f"frozen:{sha}#{t}","git_sha":HEAD}
    (SLICES/(sanitize(t)+".json")).write_text(json.dumps(sl,indent=1,sort_keys=True))

fixtures={}
do="packages/stage-ui/src/stores/modules/discord-outbound.ts"
fixtures["F1_multiline_discord_outbound_importer"] = any(e["file"]=="packages/stage-ui/src/stores/modules/discord.ts" for e in importers.get(do,{}).get("prod",[]))
fixtures["F2_dating_sim_feature0"] = all(summary.get(f"dating_sim.{s}",{}).get("feature",-1)==0 for s in ["get","set","evaluate","generate_choices"])
fixtures["F2_echo_feature0"] = all(summary.get(f"echo.{s}",{}).get("feature",-1)==0 for s in ["upsert","list","delete"])
speech=[v for v in verbs if v["verb"]=="speech.synthesize"][0]
fixtures["F3_speech_allowlist_exact6_kokoro_absent"] = (speech.get("allowlist")==["airi-audio-server","openai-audio-speech","openai-compatible-audio-speech","xai-audio-speech","index-tts-vllm","comet-api-speech"])
OLD_ZERO="packages/stage-ui/src/stores/cadence-delivery.ts"
fixtures["F4_cadence_deleted_absent"] = (OLD_ZERO not in targets) and not (ROOT/OLD_ZERO).exists()
zero_prod=[t for t in targets if len(importers[t].get("prod",[]))==0]
fixtures["F4b_no_surviving_zero_prod_targets"] = (zero_prod==[])
fixtures["F5_census_importer_keys_eq_targets"] = (set(importers.keys())==set(targets))
fixtures["F5_counts"] = f"{len(importers)}/{len(targets)} (expected 164, historical169={historical_count})"
fixtures["F6_removed_not_in_targets"] = all(f not in targets for f in REMOVED_NONTETS)
print(json.dumps(fixtures,indent=1)); print("HEAD",HEAD); print("slices",len(list(SLICES.glob('*.json'))))
pathlib.Path('/tmp/wave3-gate.json').write_text(json.dumps({"fixtures":fixtures,"git_sha":HEAD,"blob_sha256":sha,"targets":len(targets),"historical":historical_count,"expected_brief":164},indent=1))
