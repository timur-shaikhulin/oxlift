//! Calls that differed from rusqlite's: what a pragma's helper asks of the
//! database, statements run by `execute`, the texts of errors, savepoints'
//! names, parameters from an iterator, a source of `restore` left by a crash,
//! streams of a session; transactions that panic, statements put in a cached
//! one's place, sizes nothing can have.
#![forbid(unsafe_code)]

use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use ::ox_rusqlite::backup::{Backup, NO_PROGRESS};
use ::ox_rusqlite::session::{ConflictAction, Session};
use ::ox_rusqlite::{Connection, DropBehavior, Error, ErrorCode, StatementStatus, params, params_from_iter};

fn memory() -> Connection {
    Connection::open_in_memory().unwrap()
}

/// A folder of this test's own, removed at its end.
struct Folder(std::path::PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let d = std::env::temp_dir().join(format!("ox-as-rusqlite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Folder(d)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn failure(e: &Error) -> (ErrorCode, i32, Option<&str>) {
    match e {
        Error::SqliteFailure(e, m) => (e.code, e.extended_code.get(), m.as_deref()),
        e => panic!("{e:?}"),
    }
}

/// A pragma's helper runs the pragma and nothing else.
#[test]
#[cfg(not(feature = "extra_check"))]
fn a_pragma_reads_nothing_else() {
    let d = Folder::new("pragma");
    let file = d.0.join("a.db");
    let mut x = Connection::open(&file).unwrap();
    x.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(())).unwrap();
    x.execute_batch("CREATE TABLE t(a)").unwrap();
    let y = Connection::open(&file).unwrap();
    for (name, value) in [("defer_foreign_keys", 1), ("foreign_keys", 1), ("cache_size", 100), ("busy_timeout", 50)] {
        let tx = x.transaction().unwrap();
        tx.pragma_update(None, name, value).unwrap();
        assert_eq!(tx.transaction_state(None::<&str>).unwrap(), ::ox_rusqlite::TransactionState::None, "{name}");
        y.execute("INSERT INTO t VALUES(1)", []).unwrap();
        tx.execute("INSERT INTO t VALUES(2)", []).unwrap();
        tx.commit().unwrap();
    }

    // a pragma that needs no file is set though the file cannot be read
    let b = d.0.join("b.db");
    let x = Connection::open(&b).unwrap();
    x.execute_batch("CREATE TABLE t(a); BEGIN EXCLUSIVE").unwrap();
    let y = Connection::open(&b).unwrap();
    y.busy_timeout(std::time::Duration::ZERO).unwrap();
    y.pragma_update(None, "foreign_keys", true).unwrap();
    y.pragma_update(None, "busy_timeout", 5000).unwrap();

    // SQLite ignores a pragma it does not know
    let c = memory();
    c.pragma_update(None, "nope", 1).unwrap();
    assert!(matches!(c.pragma_query_value(None, "nope", |r| r.get::<_, i64>(0)), Err(Error::QueryReturnedNoRows)));
    for bad in ["", "a b", "a;b", "a\0"] {
        let e = c.pragma_update(None, bad, 1).unwrap_err();
        assert_eq!(failure(&e), (ErrorCode::ApiMisuse, 21, Some(&*format!("Invalid pragma \"{bad}\""))));
    }
}

/// With `extra_check` a pragma must be one of the library's, and a query is
/// not executed.
#[test]
#[cfg(feature = "extra_check")]
fn extra_check_checks() {
    let c = memory();
    let e = c.pragma_update(None, "nope", 1).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::ApiMisuse, 21, Some("Invalid pragma \"nope\"")));
    assert_eq!(c.execute("SELECT 1 WHERE 0", []).unwrap_err(), Error::ExecuteReturnedResults);
}

/// A statement that could give rows and gives none is executed.
#[test]
#[cfg(not(feature = "extra_check"))]
fn execute_runs_what_gives_no_row() {
    let c = memory();
    c.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES(1), (2)").unwrap();
    for sql in ["PRAGMA optimize", "PRAGMA foreign_key_check", "SELECT 1 WHERE 0"] {
        assert_eq!(c.execute(sql, []).unwrap(), 2, "{sql}");
    }
    assert_eq!(c.execute("SELECT a FROM t", []).unwrap_err(), Error::ExecuteReturnedResults);
    let e = c.execute("SELECT abs(-9223372036854775808)", []).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::Unknown, 1, Some("integer overflow")));
}

/// A failed open tells the library's reason.
#[test]
fn an_opens_error_tells_why() {
    let d = Folder::new("open");
    let file = d.0.join("no").join("a.db");
    let e = Connection::open(&file).unwrap_err();
    let text = format!("unable to open database file: {}", file.display());
    assert_eq!(failure(&e), (ErrorCode::CannotOpen, 14, Some(&*text)));
    let e = Connection::open("file:x?vfs=nope").unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::Unknown, 1, Some("no such vfs: nope")));
    let e = Connection::open("file:x?mode=nope").unwrap_err();
    assert_eq!(failure(&e).2, Some("no such access mode: nope"));
}

/// Parameters are bound one at a time, up to the first one too many.
#[test]
fn an_iterator_is_not_read_past_the_parameters() {
    let c = memory();
    let mut s = c.prepare("SELECT ?1, ?2").unwrap();
    let mut asked = 0;
    let r = s.query(params_from_iter((1i64..).inspect(|_| asked += 1))).map(|_| ());
    assert_eq!(r.unwrap_err(), Error::InvalidParameterCount(3, 2));
    assert_eq!(asked, 3);
    assert!(matches!(s.query(params![u64::MAX]), Err(Error::ToSqlConversionFailure(_))));
    // too few: those there are, are bound
    let mut s = c.prepare("SELECT ?1, ?2").unwrap();
    assert_eq!(s.query([1]).map(|_| ()).unwrap_err(), Error::InvalidParameterCount(1, 2));
    assert_eq!(s.expanded_sql().unwrap(), "SELECT 1, NULL");
    let e = s.raw_bind_parameter(1usize << 40, 1).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::ParameterOutOfRange, 25, Some("column index out of range")));
}

/// Every savepoint without a name has the same one.
#[test]
fn savepoints_are_named_as_rusqlite_names_them() {
    let mut c = memory();
    c.execute_batch("CREATE TABLE t(a)").unwrap();
    {
        let s = c.savepoint().unwrap();
        s.execute("INSERT INTO t VALUES(0)", []).unwrap();
        s.execute_batch("ROLLBACK TO _rusqlite_sp").unwrap();
        s.commit().unwrap();
    }
    {
        let mut outer = c.savepoint().unwrap();
        {
            let mut inner = outer.savepoint().unwrap();
            inner.set_drop_behavior(DropBehavior::Ignore);
            inner.execute("INSERT INTO t VALUES(1)", []).unwrap();
        }
        // (it releases the inner one, the last of that name)
        outer.commit().unwrap();
    }
    assert!(!c.is_autocommit());
    c.execute_batch("ROLLBACK").unwrap();
    assert_eq!(c.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 0);

    // nested ones still end one by one
    {
        let mut tx = c.transaction().unwrap();
        let mut a = tx.savepoint().unwrap();
        a.execute("INSERT INTO t VALUES(1)", []).unwrap();
        {
            let b = a.savepoint().unwrap();
            b.execute("INSERT INTO t VALUES(2)", []).unwrap();
        }
        {
            let b = a.savepoint_with_name("a \"b\"").unwrap();
            b.execute("INSERT INTO t VALUES(3)", []).unwrap();
            b.commit().unwrap();
        }
        a.commit().unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(c.query_row("SELECT group_concat(a) FROM t", [], |r| r.get::<_, String>(0)).unwrap(), "1,3");
    assert!(matches!(c.savepoint_with_name("select"), Err(Error::SqlInputError { .. })));
    assert!(c.savepoint_with_name("").is_err());
    assert!(c.is_autocommit());
}

/// Only a `SqliteFailure` has a library's error.
#[test]
fn a_syntax_error_has_no_sqlite_error() {
    let c = memory();
    let e = c.prepare("SELEC 1").unwrap_err();
    assert!(matches!(e, Error::SqlInputError { .. }));
    assert_eq!((e.sqlite_error(), e.sqlite_error_code(), e.sqlite_extended_error_code()), (None, None, None));
}

/// Errors with rusqlite's codes and texts.
#[test]
fn errors_say_what_rusqlites_say() {
    let mut c = memory();
    let e = c.serialize("nope").map(|_| ()).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::OutOfMemory, 7, Some("out of memory")));
    // (a debug build's of SQLite)
    let traced = ::ox_rusqlite::config::DbConfig::SQLITE_DBCONFIG_VDBE_TRACE;
    for r in [c.db_config(traced), c.set_db_config(traced, true)] {
        assert_eq!(failure(&r.unwrap_err()), (ErrorCode::Unknown, 1, None));
    }
}

/// An error of `std::io` is one of the library's, with its text; one that
/// wraps an error of this crate is that error.
#[test]
fn an_io_error_becomes_an_error() {
    use std::io;
    let converted = |e: io::Error| -> Error { (|| -> Result<(), Error> { Err(e)? })().unwrap_err() };
    let e = converted(io::Error::other("boom"));
    assert_eq!(failure(&e), (ErrorCode::SystemIoFailure, 10, Some("boom")));
    let e = converted(io::ErrorKind::UnexpectedEof.into());
    assert_eq!(failure(&e), (ErrorCode::SystemIoFailure, 10, Some("unexpected end of file")));
    assert_eq!(converted(io::Error::other(Error::InvalidQuery)), Error::InvalidQuery);
}

/// `SQLITE_OK` is no error: a function that makes one panics, and that is the
/// statement's error.
#[test]
fn an_error_has_a_code() {
    use ::ox_rusqlite::ffi;
    assert!(std::panic::catch_unwind(|| ffi::Error::new(ffi::SQLITE_OK)).is_err());
    let c = memory();
    c.create_scalar_function("ok", 0, Default::default(), |_| -> Result<i64, Error> {
        Err(Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_OK), None))
    })
    .unwrap();
    assert_eq!(c.query_row("SELECT ok()", [], |_| Ok(())).unwrap_err().to_string(), "unwinding panic");
    assert_eq!(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)), Ok(1));
}

/// A function keeps data with its own arguments only: below 0 SQLite's
/// functions keep theirs (its JSON's, at -429938).
#[test]
fn auxiliary_data_is_an_arguments() {
    let c = memory();
    c.create_scalar_function("put", 2, Default::default(), |x| x.set_aux(x.get(0)?, 5_i64).map(|v| *v)).unwrap();
    c.create_scalar_function("got", 2, Default::default(), |x| x.get_aux::<i64>(x.get(0)?).map(|v| v.is_some())).unwrap();
    c.create_scalar_function("made", 2, Default::default(), |x| {
        x.get_or_create_aux(x.get(0)?, |v| v.as_i64()).map(|v: Arc<i64>| *v)
    })
    .unwrap();
    for at in [-429_938, -1, i32::MIN, 2, i32::MAX] {
        for f in ["put", "got", "made"] {
            let sql = format!("SELECT {f}(?1, 1), json_extract('{{\"a\": 1}}', '$.a')");
            let e = c.query_row(&sql, [at], |_| Ok(())).unwrap_err();
            assert_eq!(e.to_string(), "unwinding panic", "{f} {at}");
        }
    }
    assert_eq!(c.query_row("SELECT put(1, 1) + made(1, 2)", [], |r| r.get::<_, i64>(0)), Ok(7));
}

/// Where the journal of a database is now: on Linux, while the database is
/// used, its name is a folder that keeps other programs out, and the journal is
/// in that, if there is one.
#[cfg(any(not(windows), feature = "byte_range_locks"))]
fn journal_of(db: &std::path::Path) -> std::path::PathBuf {
    let at = std::path::PathBuf::from(format!("{}-journal", db.display()));
    match std::fs::read_dir(&at) {
        Ok(mut all) => all.next().map_or(at.join("none"), |e| e.unwrap().path()),
        Err(_) => at,
    }
}

/// `restore` reads a file whose last transaction a crash cut off, as `open`
/// does, and one whose address asks for more than reading.
// (Windows lets nobody copy a file that is locked whole)
#[cfg(any(not(windows), feature = "byte_range_locks"))]
#[test]
fn restore_from_a_file_a_crash_left() {
    let d = Folder::new("restore");
    let at = |s: &str| d.0.join(s);
    let c = Connection::open(at("a")).unwrap();
    c.execute_batch(
        "CREATE TABLE t(a, b);
         WITH RECURSIVE r(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM r WHERE i < 500) INSERT INTO t SELECT 1, hex(zeroblob(400)) FROM r;
         PRAGMA cache_size = 5; BEGIN; UPDATE t SET a = 2",
    )
    .unwrap();
    // (the file and its journal in the middle of the transaction, the
    // journal's count of pages "all there are")
    std::fs::copy(at("a"), at("b")).unwrap();
    let mut journal = std::fs::read(journal_of(&at("a"))).unwrap();
    assert!(journal.len() > 1000);
    if journal[8..12] == [0; 4] {
        journal[8..12].copy_from_slice(&[255; 4]);
    }
    std::fs::write(at("b-journal"), journal).unwrap();
    c.execute_batch("ROLLBACK").unwrap();

    let ones = |c: &Connection| c.query_row("SELECT count(*) FROM t WHERE a = 1", [], |r| r.get::<_, i64>(0)).unwrap();
    let mut m = memory();
    m.restore("main", at("b"), NO_PROGRESS).unwrap();
    assert_eq!(ones(&m), 500);

    if cfg!(unix) {
        for mode in ["ro", "rw", "rwc"] {
            let mut m = memory();
            m.restore("main", format!("file:{}?mode={mode}", at("a").display()), NO_PROGRESS).unwrap();
            assert_eq!(ones(&m), 500);
        }
    }
}

/// A backup to a file another connection writes says what is wrong.
#[test]
fn a_busy_backup_has_a_message() {
    let d = Folder::new("busy");
    let other = Connection::open(d.0.join("a")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let c = memory();
    c.execute_batch("CREATE TABLE t(a)").unwrap();
    let e = c.backup("main", d.0.join("a"), NO_PROGRESS).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::DatabaseBusy, 5, Some("database is locked")));
}

/// A backup between two names that are not there names the source.
#[test]
fn a_backup_names_the_source_first() {
    let (from, mut to) = (memory(), memory());
    let e = Backup::new_with_names(&from, "nofrom", &mut to, "noto").map(|_| ()).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::Unknown, 1, Some("unknown database nofrom")));
}

struct Bad;
impl Read for Bad {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("bad read"))
    }
}
impl Write for Bad {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("bad write"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A stream of a session that fails is an I/O error of the library's; a
/// changeset that is not applied calls the hook of the (empty) commit.
#[test]
fn sessions_streams_and_hooks() {
    let table = || {
        let c = memory();
        c.execute_batch("CREATE TABLE t(a PRIMARY KEY, b)").unwrap();
        c
    };
    let from = table();
    let mut session = Session::new(&from).unwrap();
    session.attach(None::<&str>).unwrap();
    from.execute_batch("INSERT INTO t VALUES(1, 1)").unwrap();
    let changes = session.changeset().unwrap();
    let e = session.changeset_strm(&mut Bad).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::SystemIoFailure, 778, None));

    let mut to = table();
    to.execute_batch("INSERT INTO t VALUES(1, 2)").unwrap();
    let e = to.apply_strm(&mut Bad, None::<fn(&str) -> bool>, |_, _| ConflictAction::SQLITE_CHANGESET_OMIT).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::SystemIoFailure, 266, None));

    let said = Arc::new(Mutex::new(Vec::new()));
    let (commits, rollbacks) = (said.clone(), said.clone());
    to.commit_hook(Some(move || {
        commits.lock().unwrap().push("commit");
        false
    }))
    .unwrap();
    to.rollback_hook(Some(move || rollbacks.lock().unwrap().push("rollback"))).unwrap();
    let before = to.total_changes();
    let e = to.apply(&changes, None::<fn(&str) -> bool>, |_, _| ConflictAction::SQLITE_CHANGESET_ABORT).unwrap_err();
    assert_eq!(failure(&e).1, 4);
    assert_eq!(*said.lock().unwrap(), ["commit"]);
    assert!(to.is_autocommit());
    assert_eq!(to.total_changes(), before);
    assert_eq!(to.query_row("SELECT b FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
}

/// After a `reopen` that failed, a blob gives an error, not its end.
#[test]
fn a_blob_not_reopened_is_an_error() {
    let c = memory();
    c.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES(x'0102030405'), (5)").unwrap();
    let mut b = c.blob_open("main", "t", "a", 1, false).unwrap();
    b.seek(SeekFrom::Start(3)).unwrap();
    b.reopen(2).unwrap_err();
    b.read(&mut [0; 4]).unwrap_err();
    b.write(&[1]).unwrap_err();
    assert_eq!(b.read(&mut []).unwrap(), 0);
}

/// The cache keeps one statement of a text.
#[test]
fn the_cache_keeps_a_text_once() {
    let c = memory();
    c.execute_batch("CREATE TABLE t(a)").unwrap();
    c.set_prepared_statement_cache_capacity(2);
    let runs = || {
        let mut s = c.prepare_cached("SELECT 1").unwrap();
        s.query_row([], |r| r.get::<_, i64>(0)).unwrap();
        s.get_status(StatementStatus::Run)
    };
    assert_eq!(runs(), 1);
    let (a, b) = (c.prepare_cached("SELECT a FROM t").unwrap(), c.prepare_cached("SELECT a FROM t").unwrap());
    drop((a, b));
    assert_eq!(runs(), 2);
}

/// A transaction whose drop is to panic does so in a `commit` that fails too,
/// and stays open; one that is committed has nothing left to end.
#[test]
fn a_commit_that_fails_panics_if_the_drop_is_to() {
    let mut c = memory();
    c.execute_batch(
        "PRAGMA foreign_keys = ON; CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES (1);
         CREATE TABLE k(p REFERENCES t(id) DEFERRABLE INITIALLY DEFERRED)",
    )
    .unwrap();
    for (parent, savepoint) in [(1, false), (1, true), (9, false), (9, true)] {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if savepoint {
                let mut s = c.savepoint().unwrap();
                s.set_drop_behavior(DropBehavior::Panic);
                s.execute("INSERT INTO k VALUES (?1)", [parent]).unwrap();
                s.commit()
            } else {
                let mut t = c.transaction().unwrap();
                t.set_drop_behavior(DropBehavior::Panic);
                t.execute("INSERT INTO k VALUES (?1)", [parent]).unwrap();
                t.commit()
            }
        }));
        assert_eq!((r.is_err(), c.is_autocommit()), (parent == 9, parent == 1), "{savepoint}");
        if parent == 9 {
            c.execute_batch("ROLLBACK").unwrap();
        }
    }
    let mut t = c.transaction().unwrap();
    t.set_drop_behavior(DropBehavior::Panic);
    t.rollback().unwrap();
}

/// Another statement can be put in a cached one's place.
#[test]
fn a_statement_in_a_cached_ones_place() {
    let c = memory();
    let mut cached = c.prepare_cached("SELECT 1").unwrap();
    let was = std::mem::replace(&mut *cached, c.prepare("SELECT 2").unwrap());
    assert_eq!(cached.query_row([], |r| r.get::<_, i64>(0)).unwrap(), 2);
    drop(was);
    drop(cached);
    assert_eq!(c.prepare_cached("SELECT 1").unwrap().query_row([], |r| r.get::<_, i64>(0)).unwrap(), 1);
}

/// The cache drops the statement put back longest ago.
#[test]
fn the_cache_drops_the_oldest() {
    let c = memory();
    c.set_prepared_statement_cache_capacity(3);
    let runs = |sql: &str| {
        let mut s = c.prepare_cached(sql).unwrap();
        s.query_row([], |r| r.get::<_, i64>(0)).unwrap();
        s.get_status(StatementStatus::Run)
    };
    let all = ["SELECT 1", "SELECT 2", "SELECT 3"];
    assert_eq!(all.map(runs), [1, 1, 1]);
    assert_eq!(runs("SELECT 1"), 2);
    assert_eq!(runs("SELECT 4"), 1); // (2 goes)
    assert_eq!(["SELECT 1", "SELECT 3", "SELECT 4"].map(runs), [3, 2, 2]);
    assert_eq!(runs("SELECT 2"), 1); // (1 goes)
    c.set_prepared_statement_cache_capacity(1);
    assert_eq!(runs("SELECT 2"), 2);
    assert_eq!(runs("SELECT 4"), 1);
    c.flush_prepared_statement_cache();
    assert_eq!(runs("SELECT 4"), 1);
}

/// A database of a size that SQLite has no memory for.
#[test]
fn deserialize_a_size_nothing_has() {
    let mut c = memory();
    for size in [0, 1 << 31, usize::MAX / 4] {
        let mut read = 0;
        struct Counted<'a>(&'a mut u32);
        impl Read for Counted<'_> {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                *self.0 += 1;
                Ok(0)
            }
        }
        let e = c.deserialize_read_exact("main", Counted(&mut read), size, false).unwrap_err();
        assert_eq!((failure(&e).0, failure(&e).1, read), (ErrorCode::OutOfMemory, 7, 0), "{size}");
    }
    let e = c.deserialize_read_exact("main", &b""[..], 100, false).unwrap_err();
    assert_eq!(failure(&e).1, 10);
}

/// The rows of an array are the parameter's, however often it is scanned.
#[cfg(feature = "array")]
#[test]
fn an_array_scanned_again() {
    use ::ox_rusqlite::types::Value;
    let c = memory();
    ::ox_rusqlite::vtab::array::load_module(&c).unwrap();
    let values = std::rc::Rc::new((0..50i64).map(Value::from).collect::<Vec<_>>());
    let mut s = c.prepare("SELECT count(*), sum(a.value * b.value) FROM rarray(?1) a, rarray(?1) b WHERE a.value <> b.value").unwrap();
    for _ in 0..2 {
        let r = s.query_row([&values], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).unwrap();
        assert_eq!(r, (2450, 1225 * 1225 - 40425));
    }
    drop(s);
    assert_eq!(std::rc::Rc::strong_count(&values), 1);
}

/// A commit refused after `OR FAIL` stopped the statement: the message is
/// still the first error's, also with a program's own busy handler.
#[cfg(feature = "hooks")]
#[test]
fn a_refused_commit_keeps_the_first_message() {
    let d = Folder::new("refused");
    let mut c = Connection::open(d.0.join("a.db")).unwrap();
    c.execute_batch("CREATE TABLE t(a UNIQUE); INSERT INTO t VALUES(1)").unwrap();
    c.busy_handler(Some(|_| false)).unwrap();
    c.commit_hook(Some(|| true)).unwrap();
    let sql = "INSERT OR FAIL INTO t VALUES(2), (1)";
    let message = Some("UNIQUE constraint failed: t.a");
    let e = c.execute(sql, []).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::ConstraintViolation, 531, message));
    let e = c.prepare(sql).unwrap().execute([]).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::ConstraintViolation, 531, message));
    c.commit_hook(None::<fn() -> bool>).unwrap();
    assert_eq!(c.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 1);

    // (a foreign key the commit finds broken has a message of its own)
    c.execute_batch("PRAGMA foreign_keys = 1; CREATE TABLE p(a PRIMARY KEY); CREATE TABLE u(a UNIQUE, b REFERENCES p)").unwrap();
    c.execute("INSERT INTO u VALUES(1, NULL)", []).unwrap();
    let e = c.execute("INSERT OR FAIL INTO u VALUES(2, 9), (1, NULL)", []).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::ConstraintViolation, 787, Some("FOREIGN KEY constraint failed")));
}
