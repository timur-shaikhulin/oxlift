# docs/api.md section 3 (libs/sqlite/suites/survey.sh runs it): what sqlite3.h tells a
# generator. Input: DIR/ast.json (clang's AST of the header), DIR/header.path.
import json, re, sys, collections
S = sys.argv[1]
hdr = open(open(S + '/header.path').read().strip()).read()
ast = json.load(open(S + '/ast.json'))

# --- declarations from clang's AST
fns, records, typedefs = {}, {}, {}
line = [0]
def loc_line(n):
    l = n.get('loc', {})
    l = l.get('expansionLoc', l)
    if 'line' in l: line[0] = l['line']
    return line[0]
for n in ast['inner']:
    k = n.get('kind'); ln = loc_line(n)
    if n.get('isImplicit'): continue
    if k == 'FunctionDecl' and n['name'].startswith('sqlite3'):
        ps = [(p.get('name', ''), p['type']['qualType']) for p in n.get('inner', []) if p['kind'] == 'ParmVarDecl']
        t = n['type']['qualType']
        ret = t[:t.index('(')].strip()
        fns[n['name']] = dict(ret=ret, params=ps, variadic=n.get('variadic', False) or '...' in t, line=ln,
                              deprecated=any(a.get('kind') == 'DeprecatedAttr' for a in n.get('inner', [])))
    elif k == 'RecordDecl':
        nm = n.get('name')
        if nm:
            records.setdefault(nm, False)
            if n.get('completeDefinition'): records[nm] = [f for f in n.get('inner', []) if f['kind'] == 'FieldDecl']
    elif k == 'TypedefDecl':
        typedefs[n['name']] = n['type']['qualType']

opaque = sorted(r for r, d in records.items() if d is False)
public = sorted(r for r, d in records.items() if d is not False)
print('functions', len(fns), ' opaque records', len(opaque), ' public structs', len(public))
print('opaque:', ' '.join(opaque))
print('public:', ' '.join(public))

# --- the header's documentation blocks
lines = hdr.split('\n')
blocks = []  # (start line, end line, title, tags, text)
i = 0
starts = [k for k, l in enumerate(lines) if l.startswith('** CAPI3REF:')]
for a, s in enumerate(starts):
    e = starts[a + 1] - 1 if a + 1 < len(starts) else len(lines)
    txt = '\n'.join(lines[s:e])
    tags = re.findall(r'^\*\* (CONSTRUCTOR|DESTRUCTOR|METHOD|KEYWORDS|EXPERIMENTAL): ?(.*)$', txt, re.M)
    blocks.append((s + 1, e, lines[s][len('** CAPI3REF:'):].strip(), tags, txt))
def block_of(ln):
    b = None
    for x in blocks:
        if x[0] <= ln: b = x
    return b
print('CAPI3REF blocks', len(blocks))

deprecated = set(re.findall(r'SQLITE_DEPRECATED[^;(]*?\b(sqlite3\w*)\s*\(', hdr))
experimental = set(re.findall(r'SQLITE_EXPERIMENTAL[^;(]*?\b(sqlite3\w*)\s*\(', hdr))

def strip(t): return re.sub(r'\b(const|struct|volatile)\b', '', t).replace(' ', '')
def base(t): return strip(t).rstrip('*')
def canon(t):
    b = base(t)
    seen = 0
    while b in typedefs and seen < 5:
        tt = typedefs[b]
        if '(' in tt: return tt
        b = base(tt); seen += 1
    return b
def is_fnptr(t): return '(*)' in t or '(*)' in typedefs.get(base(t), '')
objs = set(opaque) | set(public)
def obj_of(t):
    s = strip(t)
    if s.count('*') == 1 and canon(t) in objs: return canon(t)
def out_obj_of(t):
    s = strip(t)
    if s.count('*') == 2 and canon(t) in objs: return canon(t)

C = collections.Counter()
by_self, tagged_self, free, ret_kinds = collections.Counter(), {}, [], collections.Counter()
rows = {}
for name, f in sorted(fns.items()):
    r = {}
    b = block_of(f['line'])
    tags = b[3] if b else []
    r['title'] = b[2] if b else ''
    r['tag'] = [(k, v.strip()) for k, v in tags if k in ('CONSTRUCTOR', 'DESTRUCTOR', 'METHOD')]
    ps = f['params']
    r['self'] = obj_of(ps[0][1]) if ps else None
    r['params'] = ps
    r['variadic'] = f['variadic']
    r['deprecated'] = name in deprecated or f['deprecated']
    r['experimental'] = name in experimental or any(k == 'EXPERIMENTAL' for k, _ in tags)
    r['callbacks'] = [p for p in ps if is_fnptr(p[1])]
    # a destructor callback: void(*)(void*)
    r['destructors'] = [p for p in r['callbacks'] if re.sub(r'\s', '', p[1]) in ('void(*)(void*)',) or base(p[1]) == 'sqlite3_destructor_type']
    r['outs'] = [p for p in ps if strip(p[1]).count('*') >= 2 or (strip(p[1]).endswith('*') and 'const' not in p[1] and canon(p[1]) in ('int', 'sqlite3_int64', 'longlong', 'sqlite_int64', 'double', 'unsigned', 'sqlite3_uint64', 'unsignedint') )]
    r['out_obj'] = [p for p in ps if out_obj_of(p[1])]
    r['cstr_in'] = [p for p in ps if strip(p[1]) == 'char*' and 'const' in p[1]]
    r['void_in'] = [p for p in ps if strip(p[1]) == 'void*']
    r['ret'] = f['ret']
    rs = strip(f['ret'])
    if rs == 'int': rk = 'int'
    elif rs == 'void': rk = 'void'
    elif rs in ('char*', 'unsignedchar*'): rk = 'const text' if 'const' in f['ret'] else 'owned text'
    elif rs == 'void*': rk = 'void*'
    elif obj_of(f['ret']): rk = 'object*'
    elif rs in ('sqlite3_int64', 'sqlite3_uint64', 'double', 'unsigned', 'sqlite_int64', 'unsignedint','sqlite3_value*'): rk = 'number'
    else: rk = rs
    r['retkind'] = rk
    ret_kinds[rk] += 1
    # does the doc say the int is a result code?
    txt = b[4] if b else ''
    r['rc_doc'] = rk == 'int' and bool(re.search(r'SQLITE_OK|error code|result code|SQLITE_ERROR|SQLITE_NOMEM|SQLITE_MISUSE', txt))
    r['suffix'] = next((s for s in ('16le', '16be', '16', '64', '_v2', '_v3') if name.endswith(s)), '')
    rows[name] = r
    C['variadic'] += r['variadic']; C['deprecated'] += r['deprecated']; C['experimental'] += r['experimental']
    C['takes callback'] += bool(r['callbacks']); C['takes destructor callback'] += bool(r['destructors'])
    C['has out-parameter'] += bool(r['outs']); C['object out-parameter (T**)'] += bool(r['out_obj'])
    C['const char* in'] += bool(r['cstr_in']); C['void* in'] += bool(r['void_in'])
    C['int result, docs name result codes'] += r['rc_doc']
    C['int result, docs do not'] += (rk == 'int' and not r['rc_doc'])
    C['first parameter an object'] += bool(r['self'])
    C['tagged in header'] += bool(r['tag'])
    C['tagged or first-parameter object'] += bool(r['tag'] or r['self'])
    C['suffix 16 (UTF-16 variant)'] += r['suffix'] in ('16', '16le', '16be')
    C['suffix 64'] += r['suffix'] == '64'
    C['suffix _v2/_v3'] += r['suffix'] in ('_v2', '_v3')
    if r['self']: by_self[r['self']] += 1
    else: free.append(name)
    # does the header's tag agree with the first parameter?
    for k, v in r['tag']:
        if k == 'METHOD' and r['self'] and v != r['self']: C['METHOD tag differs from first parameter'] += 1
print()
for k, v in C.most_common(): print(f'{v:4d}  {k}')
print('\nreturn kinds:', dict(ret_kinds.most_common()))
print('\nmethods by first-parameter object:')
for k, v in by_self.most_common(): print(f'  {v:3d} {k}')
print('\nno object first parameter (%d):' % len(free)); print(' '.join(free))
json.dump(dict(rows=rows, opaque=opaque, public=public), open(S + '/survey.json', 'w'), indent=1, default=str)
