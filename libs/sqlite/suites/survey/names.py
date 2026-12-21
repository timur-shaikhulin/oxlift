# docs/api.md section 6, prototype (libs/sqlite/suites/survey.sh runs it): the naming
# and placement algorithm: every API function of
# sqlite3.h -> a Rust path, from the header's tags, the first parameter and
# the name alone. Then compared with the names rusqlite's authors chose.
import json, re, sys, os, collections
S = sys.argv[1]
d = json.load(open(S + '/survey.json')); rows = d['rows']; flow = json.load(open(S + '/flow.json'))
objs = set(d['opaque']) | {'sqlite3_snapshot', 'sqlite3_index_info', 'sqlite3_vfs'}
RENAME = {'sqlite3': 'Connection', 'sqlite3_stmt': 'Statement'}          # the only type renames (rules)
STEM = {'sqlite3': ['db_'], 'sqlite3_changeset_iter': ['changeset_']}     # stems the name does not give (rules)
ALLOC = {'sqlite3_malloc', 'sqlite3_malloc64', 'sqlite3_realloc', 'sqlite3_realloc64', 'sqlite3_free', 'sqlite3_msize'}  # the rules' allocator family
def camel(s): return ''.join(w.capitalize() for w in s.split('_') if w)
def tyname(o):
    if o in RENAME: return RENAME[o]
    return camel(re.sub(r'^sqlite3_?', '', o)) if o.startswith('sqlite3') else o
def stems(o):
    return STEM.get(o, []) + [re.sub(r'^sqlite3_?', '', o) + '_']
def short(n):
    n = re.sub(r'^sqlite3_?', '', n)
    return n
out, hidden = {}, collections.defaultdict(list)
groups = collections.defaultdict(list)
for n in rows: groups[re.sub(r'(_v[0-9]|64|16(le|be)?)$', '', n)].append(n)
def canonical(base):
    g = groups[base]
    g8 = [x for x in g if not re.search(r'16(le|be)?$', x)]
    vs = sorted([x for x in g8 if re.search(r'_v[0-9]$', x)])
    if vs: return vs[-1]
    w = [x for x in g8 if x.endswith('64')]
    return w[0] if w else (g8[0] if g8 else g[0])
for n, r in sorted(rows.items()):
    base = re.sub(r'(_v[0-9]|64|16(le|be)?)$', '', n)
    if r['deprecated']: hidden['deprecated in the header'].append(n); continue
    if n in ALLOC: hidden['C memory management (the allocator family)'].append(n); continue
    if re.search(r'16(le|be)?$', n) and len(groups[base]) > 1: hidden['UTF-16 variant of a UTF-8 function'].append(n); continue
    if n != canonical(base): hidden['older variant (_vN / 32-bit length)'].append(n); continue
    if 'win32' in n: hidden['other platform'].append(n); continue
    tag = r['tag']
    owner = None; role = 'method'
    for k, v in tag:
        if k in ('CONSTRUCTOR', 'DESTRUCTOR') : role = k.lower(); made = v
    if r['self'] in objs: owner = r['self']
    for k, v in tag:
        if k == 'METHOD' and v in objs and not owner: owner = v
    nm = short(base)
    if role == 'destructor':
        o = made; nm2 = nm
        for s in stems(o):
            if nm2.startswith(s): nm2 = nm2[len(s):]
        out[n] = (tyname(o), nm2, 'Drop + ' + nm2 + '(self)'); continue
    if role == 'constructor':
        st = [s for s in stems(made) if nm.startswith(s)]
        if st: out[n] = (tyname(made), nm[len(st[0]):], 'constructor'); continue
        if owner and owner != made: out[n] = (tyname(owner), nm, 'constructor of ' + tyname(made)); continue
        out[n] = (tyname(made), nm, 'constructor'); continue
    if owner:
        for s in stems(owner):
            if nm.startswith(s) and len(nm) > len(s): nm = nm[len(s):]; break
        out[n] = (tyname(owner), nm, 'method'); continue
    out[n] = ('', nm, 'function')
print('in the idiomatic layer:', len(out), ' not in it:', sum(len(v) for v in hidden.values()))
for k, v in hidden.items(): print(f'  {len(v):3d} {k}')
# name clashes inside one type
cl = collections.Counter((t, m) for t, m, _ in out.values())
print('name clashes:', [(k, [n for n, v in out.items() if v[:2] == k]) for k, c in cl.items() if c > 1])
by = collections.defaultdict(list)
for n, (t, m, k) in out.items(): by[t].append((m, n, k))
print('\ntypes and item counts:', {t or '(module)': len(v) for t, v in sorted(by.items(), key=lambda x: -len(x[1]))})
json.dump(out, open(S + '/names.json', 'w'), indent=1)
with open(S + '/names.txt', 'w') as f:
    for t in sorted(by):
        f.write(f'\n## {t or "(module functions)"}\n')
        for m, n, k in sorted(by[t]): f.write(f'{n:38s} {t + "::" if t else ""}{m:28s} {k}\n')

# --- rusqlite: fns whose body calls exactly one ffi function
if len(sys.argv) < 3: sys.exit(0)   # no rusqlite source given: no comparison
R = sys.argv[2]; pairs = collections.defaultdict(set)
for dd, _, fs in os.walk(R):
    for fn in fs:
        if not fn.endswith('.rs'): continue
        t = open(os.path.join(dd, fn), encoding='utf-8').read()
        for m in re.finditer(r'\bfn (\w+)\s*(?:<[^{;]*?>)?\s*\(', t):
            i = t.find('{', m.end()); j = t.find(';', m.end())
            if i < 0 or (0 <= j < i): continue
            k = i + 1; dep = 1
            while dep and k < len(t):
                c = t[k]; dep += (c == '{') - (c == '}'); k += 1
            calls = set(re.findall(r'ffi::(sqlite3\w*)\s*\(', t[i:k]))
            if len(calls) == 1: pairs[next(iter(calls))].add(m.group(1))
same = near = diff = 0; rep = []
for c, rs in sorted(pairs.items()):
    key = c if c in out else None
    if not key:
        b = re.sub(r'(_v[0-9]|64|16(le|be)?)$', '', c)
        key = canonical(b) if b in groups and canonical(b) in out else None
    if not key: continue
    g = out[key][1]
    rs2 = {re.sub(r'^(raw_|get_|set_|is_)', '', x) for x in rs} | rs
    if g in rs: same += 1; rep.append((c, g, sorted(rs), '='))
    elif g in rs2 or any(g in x or x in g for x in rs): near += 1; rep.append((c, g, sorted(rs), '~'))
    else: diff += 1; rep.append((c, g, sorted(rs), 'x'))
print(f'\nrusqlite functions wrapping exactly one C function, C function in our layer: {same + near + diff}')
print(f'  same name: {same}   same up to a prefix/part (raw_, get_, is_): {near}   different: {diff}')
for c, g, rs, k in rep:
    if k != '=': print(f'   {k} {c:34s} ours: {g:24s} rusqlite: {", ".join(rs)}')
