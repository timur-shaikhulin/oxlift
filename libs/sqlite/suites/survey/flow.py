# docs/api.md section 3, prototype (libs/sqlite/suites/survey.sh runs it; after
# survey.py) of a whole-program fact: which result codes can an API
# function return? (fixpoint over "return f(..)" / "rc = f(..)"; text-level,
# the translator would do it on ClangIR)
import json, re, sys, collections
S = sys.argv[1]; src = open(sys.argv[2]).read(); hdr = open(open(S + '/header.path').read().strip()).read()
rows = json.load(open(S + '/survey.json'))['rows']
src = re.sub(r'/\*.*?\*/', lambda m: '\n' * m.group(0).count('\n'), src, flags=re.S)
# primary result codes from the header
m = re.search(r'CAPI3REF: Result Codes(.*?)CAPI3REF: Extended Result Codes', hdr, re.S)
prim = dict(re.findall(r'#define (SQLITE_[A-Z_]+)\s+(\d+)', m.group(1)))
m = re.search(r'CAPI3REF: Extended Result Codes(.*?)CAPI3REF:', hdr, re.S)
ext = {n: re.match(r'\((SQLITE_[A-Z]+)', v).group(1) for n, v in re.findall(r'#define (SQLITE_[A-Z_0-9]+)\s+(\(SQLITE_[A-Z]+[^\n]*)', m.group(1))}
codes = set(prim) | set(ext)
bk = {c + '_BKPT': c for c in prim} | {c + '_PGNO': c for c in prim}
# all function definitions
defs = {}
for m in re.finditer(r'^(?:SQLITE_API|SQLITE_PRIVATE|static)\b([^;{}()=]*?)\b(\w+)\s*\(([^;{}]*?)\)\s*\{', src, re.M | re.S):
    i = m.end(); d = 1
    while d and i < len(src):
        c = src[i]; d += (c == '{') - (c == '}'); i += 1
    defs.setdefault(m.group(2), (m.group(1), src[m.end():i]))
print('function definitions:', len(defs), ' primary codes:', len(prim), ' extended:', len(ext))
def primary(c): return ext.get(c, bk.get(c, c)) if (c in codes or c in bk) else None
direct, calls = {}, {}
for n, (rt, b) in defs.items():
    if not re.search(r'\bint\b', rt): continue
    cs, fs = set(), set()
    exprs = re.findall(r'\breturn\b([^;]*);', b)
    rcvars = set(re.findall(r'\b(rc\w*)\b', ' '.join(exprs)))
    for v in rcvars:
        exprs += re.findall(r'\b' + v + r'\s*=\s*([^;]*);', b)
    for e in exprs:
        for t in re.findall(r'\bSQLITE_[A-Z_0-9]+\b', e):
            p = primary(t)
            if p: cs.add(p)
        mm = re.match(r'\s*\(?\s*(\w+)\s*\(', e)
        if mm and mm.group(1) in defs: fs.add(mm.group(1))
    direct[n], calls[n] = cs, fs
val = {n: set(c) for n, c in direct.items()}
changed = True
while changed:
    changed = False
    for n in val:
        for f in calls[n]:
            add = val.get(f, set()) - val[n]
            if add: val[n] |= add; changed = True
succ = {'SQLITE_OK', 'SQLITE_ROW', 'SQLITE_DONE'}
res = {}
for n, r in sorted(rows.items()):
    if r['retkind'] != 'int': continue
    v = val.get(n)
    res[n] = sorted(v) if v is not None else None
code = [n for n, v in res.items() if v and (set(v) - {'SQLITE_OK'} or v == ['SQLITE_OK'])]
none = [n for n, v in res.items() if not v]
print('int-returning API functions:', len(res), ' result-code sets found:', len(code), ' none:', len(none))
print('only SQLITE_OK:', ' '.join(n for n in code if res[n] == ['SQLITE_OK']))
print('success codes besides OK:')
for n in code:
    s = set(res[n]) & (succ - {'SQLITE_OK'})
    if s: print('  ', n, sorted(s), 'errors:', len(set(res[n]) - succ))
print('no code reaches the result (plain values):'); print(' '.join(none))
print('docs name codes, flow finds none:', ' '.join(n for n in none if rows[n]['rc_doc']))
json.dump(res, open(S + '/flow.json', 'w'), indent=1)
for n in ('sqlite3_bind_int', 'sqlite3_open', 'sqlite3_step', 'sqlite3_close', 'sqlite3_column_int', 'sqlite3_busy_timeout', 'sqlite3_blob_read'):
    print(n, res.get(n))
