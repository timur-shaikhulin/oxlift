//! What the library holds of the program's (closures, their data, tables,
//! cursors) it lets go of in the middle of its calls. Each may own a connection
//! to the same file, which is closed then: no thread waits for itself, whether
//! the two share an instance of the library or not (ox-sqlite issue 135).
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::functions::{Aggregate, Context, FunctionFlags, WindowAggregate};
use ::ox_rusqlite::vtab::{Context as TableContext, CreateVTab, Filters, IndexInfo, Module, VTab, VTabConnection, VTabCursor, VTabKind};
use ::ox_rusqlite::{Connection, Error, Result};
use std::borrow::Cow;
use std::ffi::{CStr, c_int};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex, mpsc::channel};
use std::time::Duration;

/// A connection in use, which counts itself when it is dropped.
struct Owned(Mutex<Option<Connection>>, Arc<AtomicU32>);

impl Drop for Owned {
    fn drop(&mut self) {
        self.0.get_mut().unwrap().take();
        self.1.fetch_add(1, SeqCst);
    }
}

impl std::fmt::Debug for Owned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("owned")
    }
}

impl std::fmt::Display for Owned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("owned")
    }
}

impl std::error::Error for Owned {}

/// To be taken where it is needed, once.
type Once = Arc<Mutex<Option<Owned>>>;

fn once(o: Owned) -> Once {
    Arc::new(Mutex::new(Some(o)))
}

fn run(c: &Connection, sql: &str) -> Result<i64> {
    c.query_row(sql, [], |r| r.get(0))
}

/// Has the accumulator own it.
struct Sum(Once);

impl Aggregate<AssertUnwindSafe<Option<Owned>>, i64> for Sum {
    fn init(&self, _: &mut Context<'_>) -> Result<AssertUnwindSafe<Option<Owned>>> {
        Ok(AssertUnwindSafe(self.0.lock().unwrap().take()))
    }
    fn step(&self, _: &mut Context<'_>, _: &mut AssertUnwindSafe<Option<Owned>>) -> Result<()> {
        Ok(())
    }
    fn finalize(&self, _: &mut Context<'_>, acc: Option<AssertUnwindSafe<Option<Owned>>>) -> Result<i64> {
        drop(acc);
        Ok(1)
    }
}

impl WindowAggregate<AssertUnwindSafe<Option<Owned>>, i64> for Sum {
    fn value(&self, _: Option<&mut AssertUnwindSafe<Option<Owned>>>) -> Result<i64> {
        Ok(1)
    }
    fn inverse(&self, _: &mut Context<'_>, _: &mut AssertUnwindSafe<Option<Owned>>) -> Result<()> {
        Ok(())
    }
}

/// A table of one row. `TABLE`: it owns the connection of its module's data,
/// else its cursor does.
struct Table<const TABLE: bool>(Option<Owned>, Once);

struct Cursor(#[expect(dead_code)] Option<Owned>, bool);

impl<const TABLE: bool> VTab for Table<TABLE> {
    type Aux = Once;
    type Cursor = Cursor;
    fn connect(_: &mut VTabConnection<'_>, aux: Option<&Once>, _: &[u8], _: &[u8], _: &[u8], _: &[&[u8]]) -> Result<(Cow<'static, CStr>, Self)> {
        let aux = aux.unwrap();
        let own = if TABLE { aux.lock().unwrap().take() } else { None };
        Ok((c"CREATE TABLE v(x)".into(), Table(own, aux.clone())))
    }
    fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
        Ok(true)
    }
    fn open(&mut self) -> Result<Cursor> {
        assert_eq!(self.0.is_some(), TABLE);
        Ok(Cursor(self.1.lock().unwrap().take(), false))
    }
}

impl<const TABLE: bool> CreateVTab for Table<TABLE> {
    const KIND: VTabKind = VTabKind::Default;
}

impl VTabCursor for Cursor {
    fn filter(&mut self, _: c_int, _: Option<&str>, _: &Filters<'_>) -> Result<()> {
        self.1 = false;
        Ok(())
    }
    fn next(&mut self) -> Result<()> {
        self.1 = true;
        Ok(())
    }
    fn eof(&self) -> bool {
        self.1
    }
    fn column(&self, ctx: &mut TableContext<'_>, _: c_int) -> Result<()> {
        ctx.set_result(&1i64)
    }
    fn rowid(&self) -> Result<i64> {
        Ok(1)
    }
}

static BY_TABLE: Module<Table<true>> = Module::<Table<true>>::read_only_module();
static BY_CURSOR: Module<Table<false>> = Module::<Table<false>>::read_only_module();

/// Gives it to the library, and uses it. The next one takes its place.
type Give = fn(&mut Connection, Owned) -> Result<()>;

fn flags() -> FunctionFlags {
    FunctionFlags::default()
}

const KINDS: &[(&str, Give)] = &[
    ("a function", |c, o| {
        c.create_scalar_function("f", 0, flags(), move |_| Ok(o.0.lock().unwrap().is_some()))?;
        run(c, "SELECT f()").map(|_| ())
    }),
    ("its auxiliary data", |c, o| {
        let o = once(o);
        c.create_scalar_function("f", 1, flags(), move |x| {
            x.get_or_create_aux(0, |_| Ok::<_, Error>(o.lock().unwrap().take()))?;
            Ok(1i64)
        })?;
        run(c, "SELECT sum(f('a')) FROM t").map(|_| ())
    }),
    ("its error", |c, o| {
        let o = once(o);
        c.create_scalar_function("f", 0, flags(), move |_| -> Result<i64> {
            Err(Error::UserFunctionError(Box::new(o.lock().unwrap().take().unwrap())))
        })?;
        assert!(run(c, "SELECT f()").is_err());
        Ok(())
    }),
    ("its panic", |c, o| {
        let o = once(o);
        c.create_scalar_function("f", 0, flags(), move |_| -> Result<i64> {
            std::panic::resume_unwind(Box::new(o.lock().unwrap().take().unwrap()))
        })?;
        assert!(run(c, "SELECT f()").is_err());
        Ok(())
    }),
    ("an aggregate", |c, o| c.create_aggregate_function("g", 1, flags(), Sum(once(o)))),
    ("its accumulator", |c, o| {
        c.create_aggregate_function("g", 1, flags(), Sum(once(o)))?;
        run(c, "SELECT g(x) FROM t").map(|_| ())
    }),
    ("the accumulator of a query that ends early", |c, o| {
        c.create_aggregate_function("g", 1, flags(), Sum(once(o)))?;
        assert!(run(c, "SELECT g(x), sum(abs(-9223372036854775807 - x)) FROM t").is_err());
        Ok(())
    }),
    ("a window function's accumulator", |c, o| {
        c.create_window_function("w", 1, flags(), Sum(once(o)))?;
        run(c, "SELECT w(x) OVER (ORDER BY x ROWS 1 PRECEDING) FROM t").map(|_| ())
    }),
    ("a collation", |c, o| {
        c.create_collation("k", move |a, b| {
            let _o = &o;
            a.cmp(b)
        })?;
        run(c, "SELECT 'a' < 'b' COLLATE k").map(|_| ())
    }),
    ("a commit hook", |c, o| {
        c.commit_hook(Some(move || o.0.lock().unwrap().is_none()))?;
        c.execute("INSERT INTO t VALUES (2)", []).map(|_| ())
    }),
    ("a rollback hook", |c, o| {
        c.rollback_hook(Some(move || drop(o.0.lock().unwrap())))?;
        c.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (2); ROLLBACK")
    }),
    ("an update hook", |c, o| {
        c.update_hook(Some(move |_, _: &str, _: &str, _| drop(o.0.lock().unwrap())))?;
        c.execute("INSERT INTO t VALUES (2)", []).map(|_| ())
    }),
    #[cfg(feature = "preupdate_hook")]
    ("a hook before an update", |c, o| {
        c.preupdate_hook(Some(move |_, _: &str, _: &str, _: &::ox_rusqlite::hooks::PreUpdateCase| drop(o.0.lock().unwrap())))?;
        c.execute("INSERT INTO t VALUES (2)", []).map(|_| ())
    }),
    ("a log's hook", |c, o| {
        c.wal_hook(Some(move |_: &mut ::ox_rusqlite::hooks::Wal<'_>, _| {
            drop(o.0.lock().unwrap());
            Ok(())
        }))?;
        c.execute("INSERT INTO t VALUES (2)", []).map(|_| ())
    }),
    ("an authorizer", |c, o| {
        c.authorizer(Some(move |_: ::ox_rusqlite::hooks::AuthContext<'_>| {
            drop(o.0.lock().unwrap());
            ::ox_rusqlite::hooks::Authorization::Allow
        }))?;
        run(c, "SELECT count(*) FROM t").map(|_| ())
    }),
    ("a progress handler", |c, o| {
        c.progress_handler(1, Some(move || o.0.lock().unwrap().is_none()))?;
        run(c, "SELECT count(*) FROM t").map(|_| ())
    }),
    ("a trace function", |c, o| {
        c.trace_v2(::ox_rusqlite::trace::TraceEventCodes::all(), Some(move |_: ::ox_rusqlite::trace::TraceEvent<'_>| drop(o.0.lock().unwrap())))?;
        run(c, "SELECT count(*) FROM t").map(|_| ())
    }),
    ("a busy handler", |c, o| c.busy_handler(Some(move |_| o.0.lock().unwrap().is_none()))),
    ("a module's data", |c, o| c.create_module("m", &BY_CURSOR, Some(once(o)))),
    ("a table", |c, o| {
        c.create_module("m", &BY_TABLE, Some(once(o)))?;
        c.execute_batch("CREATE VIRTUAL TABLE temp.v USING m")?;
        run(c, "SELECT x FROM v")?;
        c.execute_batch("DROP TABLE v")
    }),
    ("a table that is there as the connection closes", |c, o| {
        c.create_module("m", &BY_TABLE, Some(once(o)))?;
        c.execute_batch("DROP TABLE IF EXISTS temp.v; CREATE VIRTUAL TABLE temp.v USING m")
    }),
    ("a cursor", |c, o| {
        c.create_module("m", &BY_CURSOR, Some(once(o)))?;
        c.execute_batch("CREATE VIRTUAL TABLE temp.v USING m")?;
        run(c, "SELECT x FROM v")?;
        c.execute_batch("DROP TABLE v")
    }),
    #[cfg(feature = "session")]
    ("a session's filter", |c, o| {
        let mut s = ::ox_rusqlite::session::Session::new(c)?;
        s.table_filter(Some(move |_: &str| o.0.lock().unwrap().is_some()));
        c.execute("INSERT INTO t VALUES (2)", [])?;
        s.changeset().map(|_| ())
    }),
    #[cfg(feature = "session")]
    ("a changeset's functions", |c, o| {
        use ::ox_rusqlite::session::{ConflictAction, Session};
        let changes = {
            let mut s = Session::new(c)?;
            s.attach(None::<&str>)?;
            c.execute_batch("CREATE TABLE IF NOT EXISTS k(x PRIMARY KEY); REPLACE INTO k VALUES (1)")?;
            s.changeset()?
        };
        c.apply(&changes, Some(move |_: &str| o.0.lock().unwrap().is_some()), |_, _| ConflictAction::SQLITE_CHANGESET_OMIT)
    }),
];

#[test]
fn what_the_library_drops_may_own_a_connection_to_the_file() {
    let d = std::env::temp_dir().join(format!("ox-sqlite-drops-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (n, (kind, give)) in KINDS.iter().enumerate() {
        for shared in [false, true] {
            let path = d.join(format!("{n}-{shared}.db"));
            let (done, ended) = channel();
            let p = path.clone();
            std::thread::spawn(move || done.send(drops(&p, shared, *give)));
            match ended.recv_timeout(Duration::from_secs(60)) {
                Ok(r) => r.unwrap_or_else(|e| panic!("{kind}, shared: {shared}: {e}")),
                Err(e) => panic!("{kind}, shared: {shared}: no end ({e})"),
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

fn drops(path: &Path, shared: bool, give: Give) -> Result<()> {
    // (`shared`: they have a page cache in common, and so an instance)
    let slash = path.to_str().unwrap().replace('\\', "/");
    let name = if shared { PathBuf::from(format!("file:/{}?cache=shared", slash.trim_start_matches('/'))) } else { path.to_path_buf() };
    let mut c = Connection::open(&name)?;
    c.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
    c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (1), (1)")?;
    let gone = Arc::new(AtomicU32::new(0));
    let owned = || -> Result<Owned> {
        let o = Connection::open(&name)?;
        o.prepare_cached("SELECT count(*) FROM t")?.query_row([], |r| r.get::<_, i64>(0))?;
        if !shared {
            // (it is in the middle of reading)
            o.execute_batch("BEGIN; SELECT * FROM t")?;
        }
        Ok(Owned(Mutex::new(Some(o)), gone.clone()))
    };
    let first = owned()?;
    give(&mut c, first)?;
    let second = owned()?;
    give(&mut c, second)?;
    // the first is gone, and the connection goes on
    assert!(gone.load(SeqCst) >= 1);
    assert!(run(&c, "SELECT count(*) FROM t")? >= 3);
    c.close().map_err(|(_, e)| e)?;
    assert_eq!(gone.load(SeqCst), 2);
    // each was closed: the last of them has removed the log
    assert!(!path.with_extension("db-wal").exists());
    Ok(())
}

/// A connection called while its own library is held is told so at once.
#[test]
fn a_connection_called_while_its_library_is_held() -> Result<()> {
    let c = Connection::open_in_memory()?;
    let (done, ended) = channel();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _held = c.capi();
            c.is_autocommit()
        }));
        done.send((r.is_err(), run(&c, "SELECT 1")))
    });
    let (refused, after) = ended.recv_timeout(Duration::from_secs(60)).expect("it waits for itself");
    assert!(refused);
    assert_eq!(after?, 1);
    Ok(())
}
