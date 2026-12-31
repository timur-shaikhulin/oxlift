//! What rusqlite repaired after 0.44.0 and this crate has too: an error that
//! comes when a statement ends is reported, a batch runs its statements to
//! their end, `generate_series` goes the way of its step, and a foreign key
//! conflict of a changeset is no change. Also panics of the program's own
//! `Display` and `Drop`, which end a statement and not the engine.
#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::ffi::CStr;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use ::ox_rusqlite::functions::{Aggregate, Context, FunctionFlags};
use ::ox_rusqlite::hooks::Action;
use ::ox_rusqlite::types::ValueRef;
use ::ox_rusqlite::vtab::{
    self, CreateVTab, Filters, IndexInfo, Inserts, Module, TransactionVTab, UpdateVTab, Updates, VTab, VTabConnection, VTabCursor, VTabKind,
};
use ::ox_rusqlite::{Connection, DropBehavior, Error, Result, ffi};

/// A row of `child` without its `parent` is refused at the commit.
fn with_a_deferred_key() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "PRAGMA foreign_keys = ON; CREATE TABLE parent(id INTEGER PRIMARY KEY);
         CREATE TABLE child(id REFERENCES parent DEFERRABLE INITIALLY DEFERRED)",
    )
    .unwrap();
    c
}

const ORPHAN: &str = "INSERT INTO child VALUES (1) RETURNING id";

#[track_caller]
fn is_refused_at_the_commit<T: fmt::Debug>(c: &Connection, r: Result<T>) {
    let e = r.expect_err("the row was not saved");
    assert_eq!(e.sqlite_extended_error_code(), Some(ffi::SQLITE_CONSTRAINT_FOREIGNKEY), "{e}");
    assert_eq!(count(c, "child"), 0);
    assert!(c.is_autocommit());
}

fn count(c: &Connection, table: &str) -> i64 {
    c.query_one(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

/// (rusqlite #2058)
#[test]
fn finish_reports_the_commits_error() {
    let mut c = with_a_deferred_key();
    for finish in [true, false] {
        let mut t = c.transaction().unwrap();
        t.set_drop_behavior(DropBehavior::Commit);
        t.execute("INSERT INTO child VALUES (1)", []).unwrap();
        // (dropped, it is rolled back and says nothing)
        let r = if finish { Some(t.finish()) } else { drop(t); None };
        if let Some(r) = r {
            is_refused_at_the_commit(&c, r);
        }
        assert_eq!((count(&c, "child"), c.is_autocommit()), (0, true));

        let mut s = c.savepoint().unwrap();
        s.set_drop_behavior(DropBehavior::Commit);
        s.execute("INSERT INTO child VALUES (1)", []).unwrap();
        let r = if finish { Some(s.finish()) } else { drop(s); None };
        if let Some(r) = r {
            is_refused_at_the_commit(&c, r);
        }
        assert_eq!((count(&c, "child"), c.is_autocommit()), (0, true));
    }
    // (one that can commit does)
    let mut t = c.transaction().unwrap();
    t.set_drop_behavior(DropBehavior::Commit);
    t.execute_batch("INSERT INTO child VALUES (1); INSERT INTO parent VALUES (1)").unwrap();
    t.finish().unwrap();
    assert_eq!(count(&c, "child"), 1);
}

/// (rusqlite #2059)
#[test]
fn a_query_for_a_row_reports_the_error_of_its_end() {
    let c = with_a_deferred_key();
    let id = |r: &::ox_rusqlite::Row<'_>| r.get::<_, i64>(0);
    is_refused_at_the_commit(&c, c.query_row(ORPHAN, [], id));
    is_refused_at_the_commit(&c, c.query_row_and_then(ORPHAN, [], id));
    is_refused_at_the_commit(&c, c.query_one(ORPHAN, [], id));
    is_refused_at_the_commit(&c, c.prepare(ORPHAN).unwrap().query_row([], id));
    is_refused_at_the_commit(&c, c.prepare(ORPHAN).unwrap().exists([]));
    for _ in 0..2 {
        is_refused_at_the_commit(&c, c.prepare_cached(ORPHAN).unwrap().query_row([], id));
        is_refused_at_the_commit(&c, c.prepare_cached(ORPHAN).unwrap().exists([]));
    }
    // the closure's own error stays the one reported
    let own = c.query_row(ORPHAN, [], |_| Err::<(), _>(Error::InvalidQuery));
    assert!(matches!(own, Err(Error::InvalidQuery)), "{own:?}");
    #[derive(Debug, PartialEq)]
    struct Mine;
    impl From<Error> for Mine {
        fn from(e: Error) -> Mine {
            panic!("{e}")
        }
    }
    assert_eq!(c.query_row_and_then(ORPHAN, [], |_| Err::<(), _>(Mine)), Err(Mine));
    assert_eq!(count(&c, "child"), 0);
    // (a statement in a transaction ends without a commit)
    c.execute_batch("BEGIN").unwrap();
    assert_eq!(c.query_row(ORPHAN, [], id).unwrap(), 1);
    c.execute_batch("ROLLBACK").unwrap();
}

/// (rusqlite #2061)
#[test]
fn a_batch_runs_its_statements_to_their_end() {
    let c = with_a_deferred_key();
    is_refused_at_the_commit(&c, c.execute_batch(ORPHAN));
    let r = c.execute_batch(&format!("{ORPHAN}; CREATE TABLE after(x)"));
    is_refused_at_the_commit(&c, r);
    assert!(!c.table_exists(None::<&str>, "after").unwrap());
    // (of a query the first row is enough, as in rusqlite: this one has no end)
    c.execute_batch("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n").unwrap();

    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "PRAGMA auto_vacuum = INCREMENTAL; CREATE TABLE t(a); INSERT INTO t VALUES (zeroblob(100000)); DELETE FROM t",
    )
    .unwrap();
    let free = || c.pragma_query_value(None, "freelist_count", |r| r.get::<_, i64>(0)).unwrap();
    let before = free();
    c.pragma_update(None, "incremental_vacuum", 10).unwrap();
    assert_eq!(free(), before - 10);
    c.execute_batch("PRAGMA incremental_vacuum").unwrap();
    assert_eq!(free(), 0);
}

/// (rusqlite #2026, but not its rows for a start or stop that is missing)
#[cfg(feature = "series")]
#[test]
fn a_series_goes_the_way_of_its_step() {
    const MIN: i64 = i64::MIN;
    const MAX: i64 = i64::MAX;
    let c = Connection::open_in_memory().unwrap();
    vtab::series::load_module(&c).unwrap();
    let all = |sql: &str| {
        let mut s = c.prepare(&format!("SELECT value FROM generate_series{sql} LIMIT 9")).unwrap();
        s.query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<i64>>>().unwrap()
    };
    for (sql, rows) in [
        ("(10, 1, -3)", &[10, 7, 4, 1][..]),
        ("(10, 2, -3)", &[10, 7, 4]),
        ("(10, 2, -3) ORDER BY value", &[4, 7, 10]),
        ("(10, 2, -3) ORDER BY value DESC", &[10, 7, 4]),
        ("(1, 10, -3)", &[]),
        ("(1, 10, -3) ORDER BY value", &[]),
        ("(10, 1, 3)", &[]),
        ("(10, 1, 3) ORDER BY value DESC", &[]),
        ("(1, 9, 3)", &[1, 4, 7]),
        ("(1, 9, 3) ORDER BY value DESC", &[7, 4, 1]),
        ("(5, 5, -1)", &[5]),
        ("(1, 3, 0)", &[1, 2, 3]),
        ("(5, NULL, -1)", &[]),
        ("(5, 1, NULL)", &[]),
        // the ends of i64
        ("(9223372036854775806, 9223372036854775807)", &[MAX - 1, MAX]),
        ("(9223372036854775806, 9223372036854775807) ORDER BY value DESC", &[MAX, MAX - 1]),
        ("(-9223372036854775807, -9223372036854775808, -1)", &[MIN + 1, MIN]),
        ("(-9223372036854775808, 9223372036854775807, 4611686018427387904)", &[MIN, MIN / 2, 0, -(MIN / 2)]),
        ("(-9223372036854775808, 9223372036854775807, 9223372036854775807) ORDER BY value DESC", &[MAX - 1, -1, MIN]),
        ("(9223372036854775807, -9223372036854775808, -9223372036854775808)", &[MAX, -1]),
        ("(9223372036854775807, -9223372036854775808, -9223372036854775808) ORDER BY value", &[-1, MAX]),
        // as in 0.44.0
        ("", &[0, 1, 2, 3, 4, 5, 6, 7, 8]),
        (" WHERE stop = 2", &[0, 1, 2]),
        (" WHERE stop = 10 AND step = -3", &[9, 6, 3, 0]),
        ("(4294967294)", &[4294967294, 4294967295]),
        (" WHERE start = 4294967290 AND step = -2", &[4294967294, 4294967292, 4294967290]),
    ] {
        assert_eq!(all(sql), rows, "{sql}");
    }
    let hidden = c.query_row("SELECT start, stop, step FROM generate_series(10, 1, -3)", [], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
    });
    assert_eq!(hidden.unwrap(), (10, 1, -3));
}

/// (rusqlite #2073)
#[cfg(feature = "session")]
#[test]
fn a_foreign_key_conflict_is_no_change() {
    use ::ox_rusqlite::session::{ConflictAction, ConflictType, Session};
    const TABLES: &str = "PRAGMA foreign_keys = ON; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE c(id INTEGER PRIMARY KEY, p REFERENCES p)";
    let source = Connection::open_in_memory().unwrap();
    source.execute_batch(TABLES).unwrap();
    source.execute_batch("INSERT INTO p VALUES (1)").unwrap();
    let mut s = Session::new(&source).unwrap();
    s.attach(None::<&str>).unwrap();
    source.execute_batch("DELETE FROM p").unwrap();

    let other = Connection::open_in_memory().unwrap();
    other.execute_batch(TABLES).unwrap();
    other.execute_batch("INSERT INTO p VALUES (1); INSERT INTO c VALUES (1, 1)").unwrap();
    let said = Arc::new(Mutex::new(Vec::new()));
    let say = said.clone();
    let r = other.apply(&s.changeset().unwrap(), None::<fn(&str) -> bool>, move |kind, item| {
        let code = |e: Error| e.sqlite_extended_error_code();
        let errors = [
            item.op().err().and_then(code),
            item.pk().err().and_then(code),
            item.conflict(0).err().and_then(code),
            item.old_value(0).err().and_then(code),
            item.new_value(0).err().and_then(code),
        ];
        say.lock().unwrap().push((kind, errors, item.fk_conflicts().ok()));
        ConflictAction::SQLITE_CHANGESET_ABORT
    });
    assert!(r.is_err());
    let misuse = Some(ffi::SQLITE_MISUSE);
    assert_eq!(*said.lock().unwrap(), [(ConflictType::SQLITE_CHANGESET_FOREIGN_KEY, [misuse; 5], Some(1))]);
}

// ---- panics of the program's own, in the middle of what the engine does

/// An error whose `Display` panics, or whose `Drop` does.
#[derive(Debug)]
struct Bad {
    display: bool,
}

impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.display { panic!("Display") } else { f.write_str("its text") }
    }
}

impl std::error::Error for Bad {}

impl Drop for Bad {
    fn drop(&mut self) {
        if !self.display && !std::thread::panicking() {
            panic!("Drop of an error")
        }
    }
}

/// What a panic throws, whose `Drop` panics.
struct Bomb;

impl Drop for Bomb {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            panic!("Drop of a panic's value")
        }
    }
}

/// How a call fails, and the statement's error then.
const FAILURES: [(fn() -> Error, &str); 3] = [
    (|| Error::UserFunctionError(Box::new(Bad { display: true })), "unwinding panic"),
    (|| Error::UserFunctionError(Box::new(Bad { display: false })), "its text"),
    (|| std::panic::panic_any(Bomb), "unwinding panic"),
];

/// The method that fails, and how.
type Plan = Arc<Mutex<(&'static str, usize)>>;

fn at(plan: &Plan, method: &str) -> Result<()> {
    let (which, how) = *plan.lock().unwrap();
    if which == method { Err(FAILURES[how].0()) } else { Ok(()) }
}

struct Table(Plan);
struct Cursor(Plan, i64);

impl VTab for Table {
    type Aux = Plan;
    type Cursor<'a> = Cursor;
    fn connect(_: &mut VTabConnection<'_>, aux: Option<&Plan>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Table)> {
        at(aux.unwrap(), "connect")?;
        Ok((c"CREATE TABLE x(a)".into(), Table(aux.unwrap().clone())))
    }
    fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
        at(&self.0, "best_index").map(|()| true)
    }
    fn open(&self) -> Result<Cursor> {
        at(&self.0, "open").map(|()| Cursor(self.0.clone(), 0))
    }
}

impl CreateVTab for Table {
    const KIND: VTabKind = VTabKind::Default;
    fn destroy(&self) -> Result<()> {
        at(&self.0, "destroy")
    }
}

impl UpdateVTab for Table {
    fn delete(&mut self, _: ValueRef<'_>) -> Result<()> {
        at(&self.0, "delete")
    }
    fn insert(&mut self, _: &Inserts<'_>) -> Result<i64> {
        at(&self.0, "insert").map(|()| 1)
    }
    fn update(&mut self, _: &Updates<'_>) -> Result<()> {
        at(&self.0, "update")
    }
}

impl TransactionVTab for Table {
    fn begin(&mut self) -> Result<()> {
        at(&self.0, "begin")
    }
    fn sync(&mut self) -> Result<()> {
        at(&self.0, "sync")
    }
}

impl VTabCursor for Cursor {
    fn filter(&mut self, _: i32, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
        self.1 = 0;
        at(&self.0, "filter")
    }
    fn next(&mut self) -> Result<()> {
        self.1 += 1;
        at(&self.0, "next")
    }
    fn eof(&self) -> bool {
        self.1 >= 3
    }
    fn column(&self, c: &mut vtab::Context<'_>, _: i32) -> Result<()> {
        at(&self.0, "column")?;
        c.set_result(self.1)
    }
    fn rowid(&self) -> Result<i64> {
        at(&self.0, "rowid").map(|()| self.1)
    }
}

#[test]
fn a_tables_error_that_panics_fails_the_statement() {
    let c = Connection::open_in_memory().unwrap();
    let plan = Plan::default();
    c.create_module(c"m", const { &Module::<Table>::update_module_with_tx() }, Some(plan.clone())).unwrap();
    for (method, sql) in [
        ("connect", "CREATE VIRTUAL TABLE w USING m"),
        ("best_index", "SELECT sum(a) FROM v"),
        ("open", "SELECT sum(a) FROM v"),
        ("filter", "SELECT sum(a) FROM v"),
        ("next", "SELECT sum(a) FROM v"),
        ("column", "SELECT sum(a) FROM v"),
        ("rowid", "SELECT sum(rowid) FROM v"),
        ("begin", "INSERT INTO v VALUES (1)"),
        ("insert", "INSERT INTO v VALUES (1)"),
        ("sync", "INSERT INTO v VALUES (1)"),
        ("update", "UPDATE v SET a = 7"),
        ("delete", "DELETE FROM v"),
        ("destroy", "DROP TABLE v"),
    ] {
        for (how, (_, text)) in FAILURES.iter().enumerate() {
            c.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS v USING m").unwrap();
            *plan.lock().unwrap() = (method, how);
            let e = c.execute_batch(sql).expect_err(method);
            *plan.lock().unwrap() = ("", 0);
            // (SQLite does not ask a table that is destroyed for its text)
            let text = if method == "destroy" { "SQL logic error" } else { text };
            assert!(e.to_string().contains(text), "{method}: {e}");
            assert_eq!(c.query_row("SELECT count(a) FROM v", [], |r| r.get::<_, i64>(0)).unwrap(), 3, "{method}");
        }
    }
}

#[test]
fn a_functions_error_that_panics_fails_the_statement() {
    struct Agg(&'static str, usize);
    impl Aggregate<i64, i64> for Agg {
        fn init(&self, _: &mut Context<'_>) -> Result<i64> {
            if self.0 == "init" { Err(FAILURES[self.1].0()) } else { Ok(0) }
        }
        fn step(&self, _: &mut Context<'_>, _: &mut i64) -> Result<()> {
            if self.0 == "step" { Err(FAILURES[self.1].0()) } else { Ok(()) }
        }
        fn finalize(&self, _: &mut Context<'_>, _: Option<i64>) -> Result<i64> {
            if self.0 == "finalize" { Err(FAILURES[self.1].0()) } else { Ok(0) }
        }
    }
    let c = Connection::open_in_memory().unwrap();
    let fails = |sql: &str, text: &str| {
        let e = c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_err();
        assert!(e.to_string().contains(text), "{sql}: {e}");
        assert_eq!(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    };
    for (how, (fail, text)) in FAILURES.into_iter().enumerate() {
        c.create_scalar_function("f", 0, FunctionFlags::SQLITE_UTF8, move |_| Err::<i64, _>(fail())).unwrap();
        fails("SELECT f()", text);
        for at in ["init", "step", "finalize"] {
            c.create_aggregate_function("g", 1, FunctionFlags::SQLITE_UTF8, Agg(at, how)).unwrap();
            fails("SELECT g(1)", text);
        }
    }
}

#[test]
fn a_hooks_panic_whose_value_panics_is_none_of_the_engines() {
    let mut c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE t(x)").unwrap();
    c.update_hook(Some(|_: Action, _: &str, _: &str, _| std::panic::panic_any(Bomb))).unwrap();
    c.commit_hook(Some(|| std::panic::panic_any(Bomb))).unwrap();
    c.rollback_hook(Some(|| std::panic::panic_any(Bomb))).unwrap();
    c.progress_handler(1, Some(|| std::panic::panic_any(Bomb))).unwrap();
    c.create_collation("bomb", |_, _| std::panic::panic_any(Bomb)).unwrap();
    c.execute_batch("INSERT INTO t VALUES (1), (2); BEGIN; DELETE FROM t; ROLLBACK").unwrap();
    assert_eq!(c.execute_batch("SELECT x FROM t ORDER BY x || '' COLLATE bomb").unwrap_err(), Error::UnwindingPanic);
    c.authorizer(Some(|_: ::ox_rusqlite::hooks::AuthContext<'_>| std::panic::panic_any(Bomb))).unwrap();
    assert!(c.prepare("SELECT 1").is_err());
    c.authorizer(None::<fn(::ox_rusqlite::hooks::AuthContext<'_>) -> ::ox_rusqlite::hooks::Authorization>).unwrap();
    assert_eq!(count(&c, "t"), 2);
}

/// What the engine drops of the program's: a panic of its `Drop` ends there.
#[test]
fn a_drop_that_panics_does_not_stop_the_engine() {
    /// Panics when it is dropped, and says that it was.
    struct Loud(Arc<AtomicBool>);
    impl Drop for Loud {
        fn drop(&mut self) {
            self.0.store(true, Relaxed);
            if !std::thread::panicking() {
                panic!("Drop")
            }
        }
    }
    struct Refused(#[allow(dead_code)] Loud);
    struct NoCursor;
    impl VTab for Refused {
        type Aux = Arc<AtomicBool>;
        type Cursor<'a> = NoCursor;
        fn connect(_: &mut VTabConnection<'_>, aux: Option<&Self::Aux>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Refused)> {
            Ok((c"nonsense".into(), Refused(Loud(aux.unwrap().clone()))))
        }
        fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
            Ok(true)
        }
        fn open(&self) -> Result<NoCursor> {
            Ok(NoCursor)
        }
    }
    impl CreateVTab for Refused {
        const KIND: VTabKind = VTabKind::Default;
    }
    impl VTabCursor for NoCursor {
        fn filter(&mut self, _: i32, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
            Ok(())
        }
        fn next(&mut self) -> Result<()> {
            Ok(())
        }
        fn eof(&self) -> bool {
            true
        }
        fn column(&self, _: &mut vtab::Context<'_>, _: i32) -> Result<()> {
            Ok(())
        }
        fn rowid(&self) -> Result<i64> {
            Ok(1)
        }
    }

    let flags = FunctionFlags::SQLITE_UTF8;
    let mut c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)").unwrap();
    let loud = || {
        let gone = Arc::new(AtomicBool::new(false));
        (Loud(gone.clone()), gone)
    };
    let check = |c: &Connection, gone: &AtomicBool, what: &str| {
        assert!(gone.load(Relaxed), "{what}");
        assert_eq!(count(c, "t"), 2, "{what}");
    };

    let (l, gone) = loud();
    c.create_scalar_function("f", 0, flags, move |_| Ok((&l, 1).1)).unwrap();
    c.create_scalar_function("f", 0, flags, |_| Ok(2)).unwrap();
    check(&c, &gone, "a function that is replaced");

    let (l, gone) = loud();
    let l = Mutex::new(Some(l));
    c.create_scalar_function("aux", 1, flags, move |x| {
        if let Some(l) = l.lock().unwrap().take() {
            x.set_aux(0, l)?;
        }
        Ok(1)
    })
    .unwrap();
    c.execute_batch("INSERT INTO t SELECT aux(5) FROM t; DELETE FROM t WHERE rowid > 2").unwrap();
    check(&c, &gone, "auxiliary data");

    let (l, gone) = loud();
    c.update_hook(Some(move |_: Action, _: &str, _: &str, _| _ = (&l, 1))).unwrap();
    c.update_hook(None::<fn(Action, &str, &str, i64)>).unwrap();
    check(&c, &gone, "a hook that is removed");

    let gone = Arc::new(AtomicBool::new(false));
    c.create_module(c"refused", const { &Module::<Refused>::read_only_module() }, Some(gone.clone())).unwrap();
    assert!(c.execute_batch("CREATE VIRTUAL TABLE r USING refused").is_err());
    check(&c, &gone, "a table whose declaration is refused");

    let (l, gone) = loud();
    c.create_scalar_function("f", 0, flags, move |_| Ok((&l, 1).1)).unwrap();
    c.close().unwrap();
    assert!(gone.load(Relaxed), "a function at the close");
}

/// `Attach`'s documentation: a name that is an expression is not known when
/// the authorizer is asked.
#[test]
fn attach_and_detach_by_an_expression() {
    use ::ox_rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let mut c = Connection::open_in_memory().unwrap();
    c.authorizer(Some(|x: AuthContext<'_>| match x.action {
        AuthAction::Attach { .. } | AuthAction::Detach { .. } | AuthAction::Unknown { code: 24 | 25, .. } => Authorization::Deny,
        _ => Authorization::Allow,
    }))
    .unwrap();
    for sql in ["ATTACH ':memory:' AS a", "ATTACH ?1 AS a", "ATTACH ':mem' || 'ory:' AS a", "DETACH a", "DETACH ?1"] {
        let e = c.prepare(sql).map(|_| ()).unwrap_err();
        assert_eq!(e.sqlite_error_code(), Some(::ox_rusqlite::ErrorCode::AuthorizationForStatementDenied), "{sql}: {e}");
    }
}
