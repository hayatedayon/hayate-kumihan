#!/usr/bin/env python3
"""rustdoc の JSON から、公開 API の一覧を標準出力へ出す（`tools/public-api.sh` が呼ぶ）。

使い方: python3 -I tools/public_api.py <rustdoc の JSON> [--serde]
一覧は 1 行が 1 項目で、`パス | 種類 | 形` の順に並べ、パスで整列する。
型には、`Send`・`Sync`・`Unpin` を持つかも出す（持たないものは `!` を付ける）。
再エクスポートで届く項目も、公開されるパスで 1 回ずつ出す。

根から出した項目の欄・バリアント・メソッドの引数と戻りに出てくるこのクレートの型が、根から出ていなければ、
一覧を出した後で名前を挙げて失敗する。

`--serde` は、`Serialize`・`Deserialize` を実装する型の名前と実装だけを出す（`serde` の機能を入れて作った
JSON を渡す）。
"""
import json,sys
d=json.load(open(sys.argv[1]))
idx=d['index']; paths=d['paths']
# このクレートの型と同じ名前の外の型（`std::io::ErrorKind` など）は、名前だけだと取り違えるので、書かれたパスで出す。
local_names={v['path'][-1] for v in paths.values() if v['crate_id']==0}
def ty(t):
    if t is None: return '()'
    if 'primitive' in t: return t['primitive']
    if 'generic' in t: return t['generic']
    if 'resolved_path' in t:
        r=t['resolved_path']; n=r['path'].split('::')[-1]
        p=paths.get(str(r['id']))
        if p and p['crate_id']!=0 and n in local_names: n=r['path']
        a=r.get('args')
        if a and 'angle_bracketed' in a:
            xs=[]
            for x in a['angle_bracketed']['args']:
                if 'type' in x: xs.append(ty(x['type']))
                elif 'lifetime' in x: xs.append(x['lifetime'])
                elif 'const' in x: xs.append('N')
            if xs: n+='<'+', '.join(xs)+'>'
        return n
    if 'borrowed_ref' in t:
        b=t['borrowed_ref']; return '&'+(b['lifetime']+' ' if b.get('lifetime') else '')+('mut ' if b['is_mutable'] else '')+ty(b['type'])
    if 'slice' in t: return '['+ty(t['slice'])+']'
    if 'array' in t: return '['+ty(t['array']['type'])+'; '+str(t['array']['len'])+']'
    if 'tuple' in t: return '('+', '.join(ty(x) for x in t['tuple'])+')'
    if 'impl_trait' in t: return 'impl '+'+'.join(b['trait_bound']['trait']['path'].split('::')[-1] if 'trait_bound' in b else '?' for b in t['impl_trait'])
    if 'raw_pointer' in t: return '*'+ty(t['raw_pointer']['type'])
    if 'dyn_trait' in t: return 'dyn '+'+'.join(x['trait']['path'].split('::')[-1] for x in t['dyn_trait']['traits'])
    if 'qualified_path' in t: return ty(t['qualified_path']['self_type'])+'::'+t['qualified_path']['name']
    if 'function_pointer' in t: return 'fn(..)'
    return str(list(t.keys()))
def sig(f):
    s=f['sig']
    ins=', '.join(f"{n}: {ty(t)}" for n,t in s['inputs'])
    out=s.get('output')
    g=f['generics']['params']
    gs=''
    if g:
        gs='<'+', '.join(p['name'] for p in g if p['kind']!={'lifetime':{'outlives':[]}} )+'>'
    return f"fn{gs}({ins})"+(f" -> {ty(out)}" if out else '')
out=[]
seen=set()
def walk(mid,prefix):
    m=idx[str(mid)]
    for cid in m['inner']['module']['items']:
        handle(cid,prefix)
def handle(cid,prefix):
    it=idx.get(str(cid))
    if it is None: return
    if it['visibility']!='public' and 'use' not in it['inner'] : return
    k=list(it['inner'].keys())[0]
    name=it['name']
    if k=='use':
        u=it['inner']['use']
        tid=u['id']
        if u['is_glob']:
            t=idx.get(str(tid))
            if t and 'module' in t['inner']:
                walk(tid,prefix)
            return
        t=idx.get(str(tid))
        nm=u['name']
        if t is None:
            out.append((prefix+nm,'extern-reexport',u['source'],'')); return
        emit(t,prefix+nm,reexport=True); return
    if it['visibility']!='public': return
    emit(it,prefix+name)
def attrs(it):
    a=[x if isinstance(x,str) else json.dumps(x) for x in it.get('attrs',[])]
    return a
def emit(it,path,reexport=False):
    key=(it['id'],path)
    if key in seen: return
    seen.add(key)
    k=list(it['inner'].keys())[0]
    inn=it['inner'][k]
    info=''
    at=attrs(it)
    ne='non_exhaustive' in ' '.join(at)
    if k=='module':
        out.append((path,'mod','',''))
        walk(it['id'],path+'::'); return
    if k=='function':
        info=sig(inn)
    elif k=='struct':
        kind=inn['kind']
        if 'plain' in kind:
            fs=[]
            for f in kind['plain']['fields']:
                fi=idx[str(f)]
                if fi['visibility']=='public': fs.append(fi['name']+': '+ty(fi['inner']['struct_field']))
            hidden=kind['plain'].get('has_stripped_fields')
            info='{ '+', '.join(fs)+(' ..private' if hidden else '')+' }'
        elif 'tuple' in kind:
            fs=[]
            for f in kind['tuple']:
                if f is None: fs.append('_'); continue
                fi=idx[str(f)]
                fs.append(('pub ' if fi['visibility']=='public' else '')+ty(fi['inner']['struct_field']))
            info='('+', '.join(fs)+')'
        else: info='unit'
        info+=impls(inn['impls'],path)
    elif k=='enum':
        vs=[]
        for v in inn['variants']:
            vi=idx[str(v)]; vk=vi['inner']['variant']['kind']
            if vk=='plain': vs.append(vi['name'])
            elif 'tuple' in vk: vs.append(vi['name']+'('+', '.join(ty(idx[str(f)]['inner']['struct_field']) if f else '_' for f in vk['tuple'])+')')
            else: vs.append(vi['name']+'{'+', '.join(idx[str(f)]['name']+': '+ty(idx[str(f)]['inner']['struct_field']) for f in vk['struct']['fields'])+'}')
        info='{ '+', '.join(vs)+' }'+impls(inn['impls'],path)
    elif k=='trait':
        ms=[idx[str(i)]['name'] for i in inn['items']]
        info='methods: '+', '.join(ms)+impls(inn['implementations'] if False else [],path)
    elif k in('constant','static'):
        info=ty(inn.get('type') or inn.get('const',{}).get('type'))
    elif k=='type_alias':
        info='= '+ty(inn['type'])
    out.append((path,k+(' [non_exhaustive]' if ne else ''),info,'re' if reexport else ''))
def impls(ids,path):
    ms=[];tr=[];auto=[]
    for i in ids:
        im=idx[str(i)]['inner']['impl']
        if im['is_synthetic']:
            n=im['trait']['path'].split('::')[-1]
            if n in ('Send','Sync','Unpin'): auto.append(('!' if im['is_negative'] else '')+n)
        if im['trait'] is None:
            for mi in im['items']:
                m=idx[str(mi)]
                if m['visibility']=='public' and 'function' in m['inner']:
                    ms.append(m['name']+':'+sig(m['inner']['function']))
                elif m['visibility']=='public' and 'assoc_const' in m['inner']:
                    ms.append(m['name']+': const '+ty(m['inner']['assoc_const']['type']))
        else:
            if not im['is_synthetic'] and not im.get('blanket_impl'):
                tr.append(im['trait']['path'].split('::')[-1])
    r=''
    if tr: r+=f"\n    traits: {', '.join(sorted(set(tr)))}"
    if auto: r+=f"\n    auto: {', '.join(sorted(set(auto), key=lambda n: n.lstrip('!')))}"
    for m in ms: r+=f"\n    .{m}"
    return r
def named(node):
    """型の書き方の中に出てくる、このクレートの型と trait の番号。"""
    if isinstance(node,dict):
        if 'path' in node and 'id' in node and paths.get(str(node['id']),{}).get('crate_id')==0:
            yield node['id']
        for v in node.values(): yield from named(v)
    elif isinstance(node,list):
        for v in node: yield from named(v)
def public_parts(it):
    """項目の形のうち、使う側が書くことになる所。"""
    k,inn=next(iter(it['inner'].items()))
    field=lambda f: idx[str(f)]
    if k=='struct':
        kind=inn['kind']
        ids=kind['plain']['fields'] if 'plain' in kind else kind.get('tuple',[])
        yield from (field(f)['inner'] for f in ids if f is not None and field(f)['visibility']=='public')
    elif k=='enum':
        for v in inn['variants']:
            vk=field(v)['inner']['variant']['kind']
            if vk=='plain': continue
            ids=vk['tuple'] if 'tuple' in vk else vk['struct']['fields']
            yield from (field(f)['inner'] for f in ids if f is not None)
    elif k=='trait':
        yield from (field(i)['inner'] for i in inn['items'])
    else:
        yield inn
    for i in inn.get('impls',[]) if k in ('struct','enum') else []:
        im=field(i)['inner']['impl']
        if im['trait'] is None:
            yield from (field(m)['inner'] for m in im['items'] if field(m)['visibility']=='public')
        elif not im['is_synthetic'] and not im.get('blanket_impl'):
            # trait の型引数（`From<…>` の相手など）と、関連型。
            yield {'args':im['trait'].get('args')}
            yield from (field(m)['inner'] for m in im['items'] if 'assoc_type' in field(m)['inner'])
def root_items(module,root):
    """モジュールの直下で名前を挙げられる項目（モジュールは除く）を `root` に足す。"""
    for cid in idx[str(module)]['inner']['module']['items']:
        it=idx.get(str(cid))
        if it is None: continue
        if 'use' in it['inner']:
            u=it['inner']['use']
            target=idx.get(str(u['id']))
            if u['is_glob']:
                # まとめての再エクスポートは、相手のモジュールの中身をたどる。
                if target and 'module' in target['inner']: root_items(u['id'],root)
            elif target: root[u['id']]=u['name']
        elif it['visibility']=='public' and 'module' not in it['inner']:
            root[it['id']]=it['name']
def check_root():
    root={}
    root_items(d['root'],root)
    missing=set()
    for item,name in root.items():
        for part in public_parts(idx[str(item)]):
            for used in named(part):
                if used not in root:
                    missing.add(('::'.join(paths[str(used)]['path'][1:]),name))
    for path,name in sorted(missing):
        print(f"{path}: {name} の形に出てくるが、根から出していない",file=sys.stderr)
    return not missing
walk(d['root'],'')
def serde_traits(info):
    """型の形に添えた実装の行から、serde の物を返す。"""
    for line in info.split('\n'):
        if line.startswith('    traits: '):
            return [t for t in line[len('    traits: '):].split(', ') if t in ('Deserialize','Serialize')]
    return []
serde_only='--serde' in sys.argv[2:]
listed=0
for p,k,i,r in sorted(out):
    if not serde_only:
        print(f"{p} | {k} | {i}")
    elif serde_traits(i):
        listed+=1
        print(f"{p} | {', '.join(serde_traits(i))}")
if serde_only and not listed:
    # serde の機能を入れずに作った JSON では、何も出ない。空の一覧にしない。
    print("serde の実装が 1 つも無い。serde の機能を入れて作った JSON を渡す",file=sys.stderr)
    sys.exit(1)
if not check_root(): sys.exit(1)
