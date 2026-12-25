//! FTS5 and a page cache in safe Rust through Level 1 (`capi`):
//! the library's own function pointers called from Rust (a table's
//! function, `tbl->xF(...)`: `Library::TABLE_xF`; one a callback is given,
//! a tokenizer's `xToken`: `Library::TABLE_xF_N`), objects of opaque types
//! made by `Library::opaque`, `fts5_api` reached as C reaches it (`SELECT
//! fts5(?1)` with a place in the library's memory). Safe code only.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;
use std::collections::HashMap;
use std::ffi::CStr;
use std::sync::{Arc, Mutex};

const OK: i32 = SQLITE_OK;

fn open(l: &mut Library) -> Handle<sqlite3> {
    l.sqlite3_open(c":memory:").expect("a connection")
}

fn prepare(l: &mut Library, db: Handle<sqlite3>, sql: &str) -> Handle<sqlite3_stmt> {
    l.sqlite3_prepare_v2(db, Some(sql.as_bytes())).expect(sql).0.expect("a statement")
}

fn exec(l: &mut Library, db: Handle<sqlite3>, sql: &CStr) {
    let rc = l.sqlite3_exec(db, sql, None);
    let err = rc.as_ref().err().and_then(|e| e.message.clone());
    assert_eq!(rc, Ok(()), "{sql:?}: {err:?}");
}

/// Every row's first column, as text.
fn column(l: &mut Library, db: Handle<sqlite3>, sql: &str) -> Vec<String> {
    let s = prepare(l, db, sql);
    let mut out = Vec::new();
    while l.sqlite3_step(s) == Ok(Step::Row) {
        out.push(l.sqlite3_column_text(s, 0).map(|t| t.to_str().unwrap().to_owned()).unwrap_or_default());
    }
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    out
}

/// FTS5's API, as C gets it: `SELECT fts5(?1)` writes it into the place bound.
fn fts5_api_of(l: &mut Library, db: Handle<sqlite3>) -> Handle<fts5_api> {
    let place = l.sqlite3_malloc64(8).unwrap();
    l.alloc_bytes(place, 8).fill(0);
    let s = prepare(l, db, "SELECT fts5(?1)");
    assert_eq!(l.sqlite3_bind_pointer(s, 1, Some(Box::new(place)), c"fts5_api_ptr"), Ok(()));
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    let api = l.handle_at::<fts5_api>(place.cast(), 0).expect("fts5_api");
    l.sqlite3_free(place);
    api
}

/// A tokenizer: words of letters and digits, lower case; "colour" is "color".
fn words_tokenizer() -> fts5_tokenizer {
    fts5_tokenizer {
        xCreate: Some(Arc::new(|l: &mut Library, _args: &[Option<&CStr>], out: &mut Option<Handle<Fts5Tokenizer>>| {
            *out = Some(l.opaque());
            OK
        })),
        xDelete: Some(Arc::new(|l: &mut Library, t: Option<Handle<Fts5Tokenizer>>| l.free_opaque(t.unwrap()))),
        xTokenize: Some(Arc::new(|l: &mut Library, _t: Option<Handle<Fts5Tokenizer>>, ctx: Option<Handle<Void>>, _flags: i32, text: &[u8], x_token: Option<Handle<Func>>| {
            let text = text.to_vec();
            let mut start = None;
            for (i, &b) in text.iter().chain(std::iter::once(&b' ')).enumerate() {
                if b.is_ascii_alphanumeric() {
                    start.get_or_insert(i);
                } else if let Some(s) = start.take() {
                    let mut w = text[s..i].to_ascii_lowercase();
                    if w == b"colour" {
                        w = b"color".to_vec();
                    }
                    // the library's xToken, called through its pointer
                    let rc = l.fts5_tokenizer_xTokenize_5(x_token.unwrap(), ctx, 0, &w, s as i32, i as i32);
                    if rc != OK {
                        return rc;
                    }
                }
            }
            OK
        })),
    }
}

#[test]
fn an_fts5_tokenizer_in_safe_rust() {
    let mut l = Library::new();
    let db = open(&mut l);
    let api = fts5_api_of(&mut l, db);
    assert_eq!(l.view(api).iVersion(), 3);
    assert_eq!(l.fts5_api_xCreateTokenizer(api, api, c"words", words_tokenizer()), OK);
    exec(&mut l, db, c"CREATE VIRTUAL TABLE d USING fts5(body, tokenize = 'words')");
    exec(&mut l, db, c"INSERT INTO d VALUES ('The Colour red'), ('color blind'), ('Other words')");
    assert_eq!(column(&mut l, db, "SELECT body FROM d WHERE d MATCH 'color' ORDER BY rowid"), vec!["The Colour red", "color blind"]);
    assert_eq!(column(&mut l, db, "SELECT count(*) FROM d WHERE d MATCH 'WORDS'"), vec!["1"]);
    // the tokenizer's closures are dropped with the connection
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn an_auxiliary_function_in_safe_rust() {
    let mut l = Library::new();
    let db = open(&mut l);
    let api = fts5_api_of(&mut l, db);
    let rc = l.fts5_api_xCreateFunction(
        api,
        api,
        c"hits",
        Some(Box::new(
            |l: &mut Library, x: Option<Handle<Fts5ExtensionApi>>, f: Option<Handle<Fts5Context>>, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
                let (x, f) = (x.unwrap(), f.unwrap());
                let (rc, n) = l.Fts5ExtensionApi_xInstCount(x, f);
                assert_eq!(rc, OK);
                let (rowid, cols, phrases) = (l.Fts5ExtensionApi_xRowid(x, f), l.Fts5ExtensionApi_xColumnCount(x, f), l.Fts5ExtensionApi_xPhraseCount(x, f));
                // the column's text: C's `const char **`, a place in the library's memory
                let place = l.sqlite3_malloc64(8).unwrap();
                let (rc, len) = l.Fts5ExtensionApi_xColumnText(x, f, 0, Some(place.cast()));
                assert_eq!(rc, OK);
                let text = l.handle_at::<Text>(place.cast(), 0).map(|t| l.text(t).to_str().unwrap().to_owned()).unwrap();
                l.sqlite3_free(place);
                assert_eq!(text.len(), len as usize);
                // the tokens of the text, through FTS5's own tokenizer
                let tokens = Arc::new(Mutex::new(0));
                let t = tokens.clone();
                let tb = text.clone();
                assert_eq!(
                    l.Fts5ExtensionApi_xTokenize(
                        x,
                        f,
                        tb.as_bytes(),
                        Some(Box::new(move |_l: &mut Library, _flags: i32, _tok: &[u8], _s: i32, _e: i32| {
                            *t.lock().unwrap() += 1;
                            OK
                        }))
                    ),
                    OK
                );
                let tokens = *tokens.lock().unwrap();
                let tag = args.first().map_or(String::new(), |&v| l.sqlite3_value_text(v).unwrap().to_str().unwrap().to_owned());
                l.sqlite3_result_text(ctx.unwrap(), Some(format!("{tag}{rowid}:{n}:{cols}:{phrases}:{tokens}").as_bytes()));
            },
        )),
    );
    assert_eq!(rc, OK);
    exec(&mut l, db, c"CREATE VIRTUAL TABLE d USING fts5(a, b); INSERT INTO d VALUES ('one two one', 'x'), ('two', 'y')");
    assert_eq!(column(&mut l, db, "SELECT hits(d, '#') FROM d WHERE d MATCH 'one OR two' ORDER BY rowid"), vec!["#1:3:2:2:3", "#2:1:2:2:1"]);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

/// The loops of SQLite's documentation over a phrase's hits: a call goes on
/// from the column and offset of the one before (ox-sqlite issue 205).
#[test]
fn the_hits_of_a_phrase() {
    let mut l = Library::new();
    let db = open(&mut l);
    let api = fts5_api_of(&mut l, db);
    type Aux = Box<dyn Fn(&mut Library, Option<Handle<Fts5ExtensionApi>>, Option<Handle<Fts5Context>>, Option<Handle<sqlite3_context>>, &[Handle<sqlite3_value>]) + Send + Sync>;
    let hits: Aux = Box::new(|l, x, f, ctx, _| {
        let (x, f, it) = (x.unwrap(), f.unwrap(), l.alloc_record::<Fts5PhraseIter>().unwrap());
        let mut got = vec![];
        let (_, mut col, mut off) = l.Fts5ExtensionApi_xPhraseFirst(x, f, 0, it);
        while col >= 0 {
            got.push(format!("{col}.{off}"));
            l.Fts5ExtensionApi_xPhraseNext(x, f, it, &mut col, &mut off);
        }
        l.sqlite3_result_text(ctx.unwrap(), Some(got.join(" ").as_bytes()));
    });
    let columns: Aux = Box::new(|l, x, f, ctx, _| {
        let (x, f, it) = (x.unwrap(), f.unwrap(), l.alloc_record::<Fts5PhraseIter>().unwrap());
        let mut got = vec![];
        let (_, mut col) = l.Fts5ExtensionApi_xPhraseFirstColumn(x, f, 0, it);
        while col >= 0 {
            got.push(col.to_string());
            l.Fts5ExtensionApi_xPhraseNextColumn(x, f, it, &mut col);
        }
        l.sqlite3_result_text(ctx.unwrap(), Some(got.join(" ").as_bytes()));
    });
    assert_eq!(l.fts5_api_xCreateFunction(api, api, c"hits", Some(hits)), OK);
    assert_eq!(l.fts5_api_xCreateFunction(api, api, c"columns", Some(columns)), OK);
    exec(&mut l, db, c"CREATE VIRTUAL TABLE d USING fts5(p, q, r, s); CREATE VIRTUAL TABLE e USING fts5(p, q, r, s, detail = column)");
    for t in [c"INSERT INTO d VALUES ('no', 'x a b x c x', 'd x x', 'x')", c"INSERT INTO e SELECT * FROM d"] {
        exec(&mut l, db, t);
    }
    assert_eq!(column(&mut l, db, "SELECT hits(d) FROM d WHERE d MATCH 'x'"), vec!["1.0 1.3 1.5 2.1 2.2 3.0"]);
    assert_eq!(column(&mut l, db, "SELECT columns(d) FROM d WHERE d MATCH 'x'"), vec!["1 2 3"]);
    assert_eq!(column(&mut l, db, "SELECT columns(e) FROM e WHERE e MATCH 'x'"), vec!["1 2 3"]);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn a_builtin_tokenizer_called_from_rust() {
    let mut l = Library::new();
    let db = open(&mut l);
    let api = fts5_api_of(&mut l, db);
    // found: the table FTS5 fills, its user data written to a place
    let found = l.alloc_record::<fts5_tokenizer>().unwrap();
    let ud = l.sqlite3_malloc64(8).unwrap();
    assert_eq!(l.fts5_api_xFindTokenizer(api, api, c"porter", Some(ud.cast()), found), OK);
    let user = l.handle_at::<Void>(ud.cast(), 0);
    let (rc, tok) = l.fts5_tokenizer_xCreate(found, user, &[], 0);
    assert_eq!(rc, OK);
    let tok = tok.unwrap();
    let out: Arc<Mutex<Vec<(String, i32, i32)>>> = Default::default();
    let o = out.clone();
    let rc = l.fts5_tokenizer_xTokenize(
        found,
        tok,
        None,
        4, // FTS5_TOKENIZE_DOCUMENT
        b"Running runners",
        Some(Box::new(move |_l: &mut Library, _ctx: Option<Handle<Void>>, _flags: i32, t: &[u8], s: i32, e: i32| {
            o.lock().unwrap().push((String::from_utf8(t.to_vec()).unwrap(), s, e));
            OK
        })),
    );
    assert_eq!(rc, OK);
    assert_eq!(*out.lock().unwrap(), vec![("run".to_owned(), 0, 7), ("runner".to_owned(), 8, 15)]);
    l.fts5_tokenizer_xDelete(found, tok);
    l.sqlite3_free(ud);
    l.free_record(found);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

// ---- a page cache (sqlite3_pcache_methods2, given to sqlite3_config)

/// A cache's pages by key: each page's record and its two buffers.
#[derive(Default)]
struct Cache {
    sz_page: i32,
    sz_extra: i32,
    pages: HashMap<u32, (Handle<sqlite3_pcache_page>, Handle<Alloc>, Handle<Alloc>)>,
}

type Caches = Arc<Mutex<HashMap<Handle<sqlite3_pcache>, Cache>>>;

fn free_page(l: &mut Library, (page, buf, extra): (Handle<sqlite3_pcache_page>, Handle<Alloc>, Handle<Alloc>)) {
    l.sqlite3_free(buf);
    l.sqlite3_free(extra);
    l.free_record(page);
}

fn page_cache(caches: &Caches, fetches: &Arc<Mutex<u32>>) -> sqlite3_pcache_methods2 {
    let c = || caches.clone();
    let (c1, c2, c3, c4, c5, c6, c7) = (c(), c(), c(), c(), c(), c(), c());
    let fetches = fetches.clone();
    sqlite3_pcache_methods2 {
        iVersion: 1,
        xInit: Some(Arc::new(|_l: &mut Library| OK)),
        xShutdown: Some(Arc::new(|_l: &mut Library| {})),
        xCreate: Some(Arc::new(move |l: &mut Library, sz_page: i32, sz_extra: i32, _purgeable: i32| {
            let h = l.opaque();
            c1.lock().unwrap().insert(h, Cache { sz_page, sz_extra, ..Default::default() });
            Some(h)
        })),
        xCachesize: Some(Arc::new(|_l: &mut Library, _c: Option<Handle<sqlite3_pcache>>, _n: i32| {})),
        xPagecount: Some(Arc::new(move |_l: &mut Library, c: Option<Handle<sqlite3_pcache>>| c2.lock().unwrap()[&c.unwrap()].pages.len() as i32)),
        xFetch: Some(Arc::new(move |l: &mut Library, c: Option<Handle<sqlite3_pcache>>, key: u32, create: i32| {
            *fetches.lock().unwrap() += 1;
            let mut g = c3.lock().unwrap();
            let cache = g.get_mut(&c.unwrap()).unwrap();
            if let Some(p) = cache.pages.get(&key) {
                return Some(p.0);
            }
            if create == 0 {
                return None;
            }
            let page = l.alloc_record::<sqlite3_pcache_page>()?;
            let buf = l.sqlite3_malloc64(cache.sz_page as u64)?;
            let extra = l.sqlite3_malloc64(cache.sz_extra as u64)?;
            l.alloc_bytes(extra, cache.sz_extra as usize).fill(0);
            let mut v = l.view_mut(page);
            v.set_pBuf(Some(buf.cast()));
            v.set_pExtra(Some(extra.cast()));
            cache.pages.insert(key, (page, buf, extra));
            Some(page)
        })),
        xUnpin: Some(Arc::new(move |l: &mut Library, c: Option<Handle<sqlite3_pcache>>, page: Option<Handle<sqlite3_pcache_page>>, discard: i32| {
            if discard != 0 {
                let mut g = c4.lock().unwrap();
                let cache = g.get_mut(&c.unwrap()).unwrap();
                let key = *cache.pages.iter().find(|(_, p)| Some(p.0) == page).unwrap().0;
                let p = cache.pages.remove(&key).unwrap();
                drop(g);
                free_page(l, p);
            }
        })),
        xRekey: Some(Arc::new(move |_l: &mut Library, c: Option<Handle<sqlite3_pcache>>, _page: Option<Handle<sqlite3_pcache_page>>, old: u32, new: u32| {
            let mut g = c5.lock().unwrap();
            let cache = g.get_mut(&c.unwrap()).unwrap();
            let p = cache.pages.remove(&old).unwrap();
            cache.pages.insert(new, p);
        })),
        xTruncate: Some(Arc::new(move |l: &mut Library, c: Option<Handle<sqlite3_pcache>>, limit: u32| {
            let gone: Vec<_> = {
                let mut g = c6.lock().unwrap();
                let cache = g.get_mut(&c.unwrap()).unwrap();
                let keys: Vec<u32> = cache.pages.keys().copied().filter(|&k| k >= limit).collect();
                keys.iter().map(|k| cache.pages.remove(k).unwrap()).collect()
            };
            for p in gone {
                free_page(l, p);
            }
        })),
        xDestroy: Some(Arc::new(move |l: &mut Library, c: Option<Handle<sqlite3_pcache>>| {
            let cache = c7.lock().unwrap().remove(&c.unwrap()).unwrap();
            for (_, p) in cache.pages {
                free_page(l, p);
            }
            l.free_opaque(c.unwrap());
        })),
        xShrink: Some(Arc::new(|_l: &mut Library, _c: Option<Handle<sqlite3_pcache>>| {})),
    }
}

#[test]
fn a_page_cache_in_safe_rust() {
    let mut l = Library::new();
    let caches: Caches = Default::default();
    let fetches = Arc::new(Mutex::new(0));
    let methods = l.table(page_cache(&caches, &fetches));
    // (building the table allocated, which initialized the library: a
    // configuration comes before, as in C)
    assert_eq!(l.sqlite3_shutdown(), Ok(()));
    assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_PCACHE2, &mut [Arg::from(methods)]), Ok(()));
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)");
    exec(&mut l, db, c"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) INSERT INTO t(b) SELECT printf('%0200d', i) FROM n");
    exec(&mut l, db, c"DELETE FROM t WHERE a % 2 = 0; VACUUM");
    assert_eq!(column(&mut l, db, "SELECT count(*), sum(length(b)) FROM t"), vec!["1000"]);
    assert!(*fetches.lock().unwrap() > 100);
    assert!(caches.lock().unwrap().values().map(|c| c.pages.len()).sum::<usize>() > 10);
    assert_eq!(l.sqlite3_close(db), Ok(()));
    // every cache destroyed with the connection
    assert!(caches.lock().unwrap().is_empty());
}

/// A tokenizer FTS5 refuses (a version it does not know) is dropped; one it
/// takes lives as long as its connection.
#[test]
fn a_refused_tokenizer_is_dropped() {
    let mut l = Library::new();
    let db = open(&mut l);
    let api = fts5_api_of(&mut l, db);
    let held = Arc::new(());
    for (version, code, left) in [(3, SQLITE_ERROR, 1), (2, OK, 2)] {
        let h = held.clone();
        let delete = move |_: &mut Library, _: Option<Handle<Fts5Tokenizer>>| {
            let _ = &h;
        };
        let t = fts5_tokenizer_v2 { iVersion: version, xDelete: Some(Arc::new(delete)), ..Default::default() };
        assert_eq!(l.fts5_api_xCreateTokenizer_v2(api, api, c"t", t), code);
        assert_eq!(Arc::strong_count(&held), left);
    }
    l.sqlite3_close(db).unwrap();
    assert_eq!(Arc::strong_count(&held), 1);
}

/// A tokenizer there is no memory for: SQLITE_NOMEM, its closures dropped
/// (ox-sqlite issue 125).
#[test]
fn no_memory_for_a_tokenizer() {
    for v2 in [false, true] {
        let mut l = Library::new();
        let db = open(&mut l);
        let api = fts5_api_of(&mut l, db);
        let held = Arc::new(());
        let mut failed = 0;
        // (8 bytes more each time, until the call succeeds)
        for k in 0.. {
            let h = held.clone();
            let delete = move |_: &mut Library, _: Option<Handle<Fts5Tokenizer>>| {
                let _ = &h;
            };
            let used = l.sqlite3_memory_used();
            l.sqlite3_hard_heap_limit64(used + 8 * k);
            let r = if v2 {
                let t = fts5_tokenizer_v2 { iVersion: 2, xDelete: Some(Arc::new(delete)), ..Default::default() };
                l.fts5_api_xCreateTokenizer_v2(api, api, c"t", t)
            } else {
                let t = fts5_tokenizer { xDelete: Some(Arc::new(delete)), ..words_tokenizer() };
                l.fts5_api_xCreateTokenizer(api, api, c"t", t)
            };
            l.sqlite3_hard_heap_limit64(0);
            if r == OK {
                break;
            }
            assert_eq!(r, SQLITE_NOMEM, "{k}");
            assert_eq!(Arc::strong_count(&held), 1, "{k}");
            assert_eq!(l.sqlite3_memory_used(), used, "{k}");
            failed += 1;
        }
        assert!(failed > 0);
        assert_eq!(Arc::strong_count(&held), 2);
        l.sqlite3_close(db).unwrap();
        assert_eq!(Arc::strong_count(&held), 1);
    }
}
