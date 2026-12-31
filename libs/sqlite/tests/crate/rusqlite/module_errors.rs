//! What SQL makes of the errors of a virtual table's methods: conflict
//! clauses where the table supports them, and a column's error.
//! Also the text of a plan.
#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::ffi::{CStr, CString};
use std::sync::{Arc, Mutex};

use ::ox_rusqlite::types::ValueRef;
use ::ox_rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexInfo, Inserts, Module, UpdateVTab, Updates, VTab, VTabConfig, VTabConnection, VTabCursor, VTabKind,
};
use ::ox_rusqlite::{Connection, Error, Result, ffi};

/// Rows 1 to 5, whose number is the value; writes to an odd one fail.
struct Odd;
struct Rows(i64);

/// An error with this code and a text.
fn fail<T>(code: i32) -> Result<T> {
    Err(Error::SqliteFailure(ffi::Error::new(code), Some(format!("text of {code}"))))
}

impl VTab for Odd {
    type Aux = bool;
    type Cursor<'a> = Rows;
    fn connect(db: &mut VTabConnection<'_>, aux: Option<&bool>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Odd)> {
        if aux == Some(&true) {
            db.config(VTabConfig::ConstraintSupport)?;
        }
        db.config(VTabConfig::Innocuous)?;
        Ok((c"CREATE TABLE x(a, code HIDDEN)".into(), Odd))
    }
    fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
        Ok(true)
    }
    fn open(&self) -> Result<Rows> {
        Ok(Rows(1))
    }
}
impl CreateVTab for Odd {
    const KIND: VTabKind = VTabKind::Default;
}
impl UpdateVTab for Odd {
    fn delete(&mut self, _: ValueRef<'_>) -> Result<()> {
        Ok(())
    }
    fn insert(&mut self, args: &Inserts<'_>) -> Result<i64> {
        let a: i64 = args.get(2)?;
        if a % 2 == 1 { fail(19) } else { Ok(a) }
    }
    fn update(&mut self, args: &Updates<'_>) -> Result<()> {
        let id: i64 = args.get(0)?;
        if id % 2 == 1 { fail(19) } else { Ok(()) }
    }
}
impl VTabCursor for Rows {
    fn filter(&mut self, _: i32, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
        self.0 = 1;
        Ok(())
    }
    fn next(&mut self) -> Result<()> {
        self.0 += 1;
        Ok(())
    }
    fn eof(&self) -> bool {
        self.0 > 5
    }
    fn column(&self, ctx: &mut Context<'_>, i: i32) -> Result<()> {
        match (i, self.0) {
            (0, n) => ctx.set_result(&n),
            _ if ctx.no_change() => Ok(()),
            (_, 1) => fail(19),
            (_, 2) => fail(18),
            // (a value set before the error)
            (_, 4 | 5) => {
                ctx.set_result(&"already set")?;
                fail(if self.0 == 4 { 18 } else { 7 })
            }
            _ => Err(Error::SqliteFailure(ffi::Error::new(19), None)),
        }
    }
    fn rowid(&self) -> Result<i64> {
        Ok(self.0)
    }
}

fn table(supports: bool) -> Result<Connection> {
    let c = Connection::open_in_memory()?;
    c.create_module(c"odd", const { &Module::<Odd>::update_module() }, Some(supports))?;
    c.execute_batch("CREATE VIRTUAL TABLE v USING odd")?;
    Ok(c)
}

fn code(e: &Error) -> (i32, &str) {
    match e {
        Error::SqliteFailure(e, m) => (e.extended_code.get(), m.as_deref().unwrap_or_default()),
        e => panic!("{e:?}"),
    }
}

/// OR IGNORE goes on after a row the table refuses, if the table said that it
/// supports it.
#[test]
fn a_table_that_supports_conflict_clauses() -> Result<()> {
    let c = table(true)?;
    c.execute("INSERT OR IGNORE INTO v(a) VALUES(1), (2)", [])?;
    c.execute("UPDATE OR IGNORE v SET a = 7", [])?;
    assert_eq!(code(&c.execute("INSERT INTO v(a) VALUES(1)", []).unwrap_err()), (19, "text of 19"));

    let c = table(false)?;
    assert_eq!(code(&c.execute("INSERT OR IGNORE INTO v(a) VALUES(1), (2)", []).unwrap_err()), (19, "text of 19"));
    Ok(())
}

/// A column's error: its text makes it a plain error, as in rusqlite; without
/// a text it keeps its code, and the library's own texts keep theirs.
#[test]
fn the_error_of_a_column() -> Result<()> {
    let c = table(true)?;
    let at = |row: i64| c.query_row("SELECT code FROM v WHERE a = ?", [row], |_| Ok(())).unwrap_err();
    assert_eq!(code(&at(1)), (1, "text of 19"));
    assert_eq!(code(&at(2)), (18, "string or blob too big"));
    assert_eq!(code(&at(3)), (19, "constraint failed"));
    assert_eq!(code(&at(4)), (18, "string or blob too big"));
    assert_eq!(code(&at(5)), (7, "out of memory"));
    Ok(())
}

/// Cursors of one table that run at the same time end each for itself, also
/// after one that was left before its end.
#[test]
fn cursors_end_each_for_itself() -> Result<()> {
    let c = table(false)?;
    let sums = |sql: &str| c.query_row(sql, [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)));
    assert_eq!(sums("SELECT count(*), sum(x.a * y.a) FROM v x, v y")?, (25, 225));
    assert_eq!(sums("SELECT count(*), sum(x.a) FROM v x WHERE EXISTS (SELECT 1 FROM v y WHERE y.a = x.a - 3)")?, (2, 9));

    let mut half = c.prepare("SELECT a FROM v")?;
    let mut rows = half.query([])?;
    for expected in 1..=5 {
        assert_eq!(rows.next()?.expect("a row").get::<_, i64>(0)?, expected);
        assert_eq!(sums("SELECT count(*), sum(a) FROM v")?, (5, 15));
        assert_eq!(c.query_row("SELECT a FROM v", [], |r| r.get::<_, i64>(0))?, 1);
    }
    assert!(rows.next()?.is_none());
    Ok(())
}

/// A table without rows, whose `best_index` gives its plan a text by `Plan::0`
/// and whose `filter` notes what it gets.
struct Planned(Plan);
#[derive(Clone)]
struct Plan(fn(&mut IndexInfo) -> Result<()>, Arc<Mutex<Vec<Option<CString>>>>);
struct Noted(Plan);

impl VTab for Planned {
    type Aux = Plan;
    type Cursor<'a> = Noted;
    fn connect(_: &mut VTabConnection<'_>, aux: Option<&Plan>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Planned)> {
        Ok((c"CREATE TABLE x(a)".into(), Planned(aux.expect("the plan").clone())))
    }
    fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
        (self.0.0)(info).map(|()| true)
    }
    fn open(&self) -> Result<Noted> {
        Ok(Noted(self.0.clone()))
    }
}
impl CreateVTab for Planned {
    const KIND: VTabKind = VTabKind::Default;
}
impl VTabCursor for Noted {
    fn filter(&mut self, _: i32, idx_str: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
        self.0.1.lock().unwrap().push(idx_str.map(CStr::to_owned));
        Ok(())
    }
    fn next(&mut self) -> Result<()> {
        Ok(())
    }
    fn eof(&self) -> bool {
        true
    }
    fn column(&self, _: &mut Context<'_>, _: i32) -> Result<()> {
        Ok(())
    }
    fn rowid(&self) -> Result<i64> {
        Ok(0)
    }
}

/// The plan's text as `filter` gets it, as in rusqlite 0.44
/// (`IndexInfo::set_idx_str` in src/vtab/mod.rs, `alloc` in
/// src/util/sqlite3_str.rs): an empty one is none, one with a NUL is an error
/// that leaves the text of `set_idx_cstr`, but none of its own. That of
/// `set_idx_cstr` comes as it is.
#[test]
fn the_text_of_a_plan() -> Result<()> {
    const NUL: &str = "data provided contains an interior nul byte at pos 1";
    fn refused(i: &mut IndexInfo) -> Result<()> {
        assert_eq!(code(&i.set_idx_str("a\0b").unwrap_err()), (ffi::SQLITE_MISUSE, NUL));
        Ok(())
    }
    let run = |set: fn(&mut IndexInfo) -> Result<()>| -> Result<_> {
        let noted = Arc::new(Mutex::new(Vec::new()));
        let c = Connection::open_in_memory()?;
        c.create_module(c"planned", const { &Module::<Planned>::read_only_module() }, Some(Plan(set, noted.clone())))?;
        let r = c.execute_batch("CREATE VIRTUAL TABLE v USING planned; SELECT a FROM v");
        assert_eq!(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?, 1);
        let noted = std::mem::take(&mut *noted.lock().unwrap());
        r.map(|()| noted)
    };
    type Set = fn(&mut IndexInfo) -> Result<()>;
    let texts: [(Set, Option<&CStr>); 9] = [
        (|_| Ok(()), None),
        (|i| i.set_idx_str("plain"), Some(c"plain")),
        (|i| i.set_idx_str(""), None),
        (|i| i.set_idx_str("first").and_then(|()| i.set_idx_str("")), None),
        (|i| i.set_idx_str("first").and_then(|()| refused(i)), None),
        (|i| Ok(i.set_idx_cstr(c"")), Some(c"")),
        (|i| Ok(i.set_idx_cstr(c"x\xffy")), Some(c"x\xffy")),
        (
            |i| {
                i.set_idx_cstr(c"first");
                refused(i)
            },
            Some(c"first"),
        ),
        (
            |i| {
                i.set_idx_cstr(c"first");
                i.set_idx_str("second")
            },
            Some(c"second"),
        ),
    ];
    for (n, (set, expected)) in texts.into_iter().enumerate() {
        assert_eq!(run(set)?, [expected.map(CStr::to_owned)], "text {n}");
    }
    // (the error of `best_index`, a plain one with this text)
    assert_eq!(code(&run(|i| i.set_idx_str("a\0b")).unwrap_err()), (1, NUL));
    Ok(())
}

/// A table whose method of this name fails with this text.
struct Fails(&'static str, &'static str);
/// (or with an error that has no code)
const NO_CODE: &str = "no code";
impl Fails {
    fn at(&self, method: &str) -> Result<()> {
        match self.1 {
            _ if self.0 != method => Ok(()),
            NO_CODE => fail(ffi::SQLITE_OK),
            text => Err(Error::ModuleError(text.to_owned())),
        }
    }
}
impl VTab for Fails {
    type Aux = (&'static str, &'static str);
    type Cursor<'a> = Fails;
    fn connect(_: &mut VTabConnection<'_>, aux: Option<&Self::Aux>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Fails)> {
        let &(method, text) = aux.expect("the method and the text");
        let t = Fails(method, text);
        t.at("connect")?;
        Ok((c"CREATE TABLE x(a)".into(), t))
    }
    fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
        self.at("best_index").map(|()| true)
    }
    fn open(&self) -> Result<Fails> {
        self.at("open").map(|()| Fails(self.0, self.1))
    }
}
impl CreateVTab for Fails {
    const KIND: VTabKind = VTabKind::Default;
}
impl VTabCursor for Fails {
    fn filter(&mut self, _: i32, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
        self.at("filter")
    }
    fn next(&mut self) -> Result<()> {
        self.at("next")
    }
    fn eof(&self) -> bool {
        false
    }
    fn column(&self, _: &mut Context<'_>, _: i32) -> Result<()> {
        self.at("column")
    }
    fn rowid(&self) -> Result<i64> {
        Ok(1)
    }
}

/// The text of a method's error, as in rusqlite 0.44 (`to_sqlite_error` in
/// src/error.rs, `set_err_msg` in src/vtab/mod.rs): one that is empty or has a
/// NUL is none, and SQLite gives its own; a column's empty one stays.
#[test]
fn the_text_of_an_error() -> Result<()> {
    for method in ["connect", "best_index", "open", "filter", "next", "column"] {
        let own = if method == "connect" { "vtable constructor failed: v" } else { "SQL logic error" };
        for (text, expected) in [("plain", "plain"), ("", if method == "column" { "" } else { own }), ("a\0b", own)] {
            let c = Connection::open_in_memory()?;
            c.create_module(c"fails", const { &Module::<Fails>::read_only_module() }, Some((method, text)))?;
            let e = c.execute_batch("CREATE VIRTUAL TABLE v USING fails; SELECT sum(a) FROM v").unwrap_err();
            assert_eq!(code(&e), (1, expected), "{method} {text:?}");
        }
    }
    Ok(())
}

/// A constructor's text that the connection does not take
/// (`SQLITE_LIMIT_LENGTH`, which counts its NUL) is none either, as in
/// rusqlite 0.44 (`alloc` in src/util/sqlite3_str.rs, given the connection).
#[cfg(feature = "limits")]
#[test]
fn the_text_of_an_error_over_the_limit() -> Result<()> {
    let text: &'static str = "long".repeat(100).leak();
    for (limit, expected) in [(401, text), (400, "vtable constructor failed: v")] {
        let c = Connection::open_in_memory()?;
        c.set_limit(::ox_rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, limit)?;
        c.create_module(c"fails", const { &Module::<Fails>::read_only_module() }, Some(("connect", text)))?;
        let e = c.execute_batch("CREATE VIRTUAL TABLE v USING fails").unwrap_err();
        assert_eq!(code(&e), (1, expected), "limit {limit}");
    }
    Ok(())
}

/// An error whose code says that there is none cannot be made: the method
/// panics, which is the statement's error, and SQLite goes on with no table or
/// cursor it was not given.
#[test]
fn an_error_without_a_code() -> Result<()> {
    for method in ["connect", "best_index", "open", "filter", "next", "column"] {
        let c = Connection::open_in_memory()?;
        c.create_module(c"fails", const { &Module::<Fails>::read_only_module() }, Some((method, NO_CODE)))?;
        for _ in 0..2 {
            let e = c.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS v USING fails; SELECT sum(a) FROM v").unwrap_err();
            assert_eq!(code(&e), (1, "unwinding panic"), "{method}");
        }
        assert_eq!(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?, 1);
    }
    Ok(())
}
