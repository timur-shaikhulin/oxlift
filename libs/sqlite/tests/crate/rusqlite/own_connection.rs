//! A connection that shares its library with no other holds it itself, without
//! a mutex: what a program sees is the same, and the count of the processor's
//! locked instructions says it stays so. (A connection that an automatic
//! extension keeps: auto_ext.rs.)
#![forbid(unsafe_code)]

use ox_rusqlite::functions::FunctionFlags;
use ox_rusqlite::{Connection, ErrorCode, InterruptHandle, LibraryGuard, Result, Statement};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, RefUnwindSafe, UnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Mutex;

fn one(c: &Connection, sql: &str) -> Result<i64> {
    c.query_row(sql, [], |r| r.get(0))
}

/// What a panic said.
fn panic_of<T>(f: impl FnOnce() -> T) -> String {
    let Err(e) = catch_unwind(AssertUnwindSafe(f)) else { return "none".into() };
    match e.downcast::<String>() {
        Ok(s) => *s,
        Err(e) => e.downcast_ref::<&str>().map_or("another", |s| s).into(),
    }
}

const IN_ITS_CALL: &str = "a connection was called while this thread was in a call of its library";

thread_local! {
    static ME: RefCell<Option<Rc<Connection>>> = const { RefCell::new(None) };
}

fn me() -> Rc<Connection> {
    ME.with(|m| m.borrow().clone()).unwrap()
}

/// A function that uses the connection that runs it, or panics: an error of the
/// statement, and the connection goes on.
#[test]
fn a_function_that_calls_its_own_connection() {
    let c = Rc::new(Connection::open_in_memory().unwrap());
    ME.with(|m| *m.borrow_mut() = Some(c.clone()));
    let flags = FunctionFlags::SQLITE_UTF8;
    c.create_scalar_function("me", 0, flags, |_| one(&me(), "SELECT 7")).unwrap();
    c.create_scalar_function("auto", 0, flags, |_| Ok(me().is_autocommit())).unwrap();
    c.create_scalar_function("boom", 0, flags, |_| -> Result<i64> { panic!("mine") }).unwrap();
    c.create_scalar_function("said", 0, flags, |_| Ok(panic_of(|| me().execute_batch("SELECT 1")))).unwrap();
    for sql in ["SELECT me()", "SELECT auto()", "SELECT boom()"] {
        let e = one(&c, sql).unwrap_err();
        assert!(e.to_string().contains("unwinding panic"), "{sql}: {e}");
        assert_eq!(one(&c, "SELECT 5"), Ok(5), "after {sql}");
    }
    let said: String = c.query_row("SELECT said()", [], |r| r.get(0)).unwrap();
    assert!(said.starts_with(IN_ITS_CALL), "{said}");
    ME.with(|m| m.borrow_mut().take());
}

/// Between two rows nothing is held: the connection can be used, and a panic
/// leaves it whole.
#[test]
fn a_row_holds_nothing() {
    let c = Connection::open_in_memory().unwrap();
    assert_eq!(c.query_row("SELECT 1", [], |_| one(&c, "SELECT 2")), Ok(2));
    assert_eq!(panic_of(|| c.query_row("SELECT 1", [], |_| -> Result<i64> { panic!("the row's") })), "the row's");
    assert_eq!(one(&c, "SELECT 3"), Ok(3));
}

/// The library held by `capi`: the connection says so, and is free after it. If
/// the guard is forgotten, the connection can still be dropped or closed.
#[test]
fn a_library_held_by_hand() {
    let c = Connection::open_in_memory().unwrap();
    let held = c.capi();
    assert!(panic_of(|| one(&c, "SELECT 1")).starts_with(IN_ITS_CALL));
    assert!(panic_of(|| c.is_autocommit()).starts_with(IN_ITS_CALL));
    drop(held);
    assert_eq!(one(&c, "SELECT 1"), Ok(1));

    for close in [false, true] {
        let c = Connection::open_in_memory().unwrap();
        std::mem::forget(c.capi());
        assert!(panic_of(|| one(&c, "SELECT 1")).starts_with(IN_ITS_CALL));
        assert_eq!(panic_of(|| if close { c.close().unwrap() } else { drop(c) }), "none");
    }
}

/// Another thread has the connection next, and a third interrupts it.
#[test]
fn a_connection_goes_to_another_thread() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES(1)").unwrap();
    let add = move || c.execute("INSERT INTO t VALUES(2)", []).map(|_| c);
    let c = std::thread::spawn(add).join().unwrap().unwrap();
    assert_eq!(one(&c, "SELECT sum(a) FROM t"), Ok(3));

    let (handle, done) = (c.get_interrupt_handle(), Mutex::new(false));
    std::thread::scope(|s| {
        // (again and again: one before the statement began is not seen)
        s.spawn(|| {
            while !*done.lock().unwrap() {
                handle.interrupt();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
        let e = one(&c, "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n) SELECT count(*) FROM n");
        *done.lock().unwrap() = true;
        assert_eq!(e.unwrap_err().sqlite_error_code(), Some(ErrorCode::OperationInterrupted));
    });
    assert_eq!(one(&c, "SELECT sum(a) FROM t"), Ok(3));
}

/// Whether a type has an auto trait (the method of `&T` is found only where
/// that of `T`, with the bound, is not).
macro_rules! has {
    ($t:ty: $bound:path) => {{
        struct Of<T>(std::marker::PhantomData<fn() -> T>);
        #[allow(dead_code)]
        trait No {
            fn has(&self) -> bool {
                false
            }
        }
        impl<T> No for &Of<T> {}
        #[allow(dead_code)]
        impl<T: $bound> Of<T> {
            fn has(&self) -> bool {
                true
            }
        }
        (&Of::<$t>(std::marker::PhantomData)).has()
    }};
}

/// What a program may do with the public types is part of the API, and how the
/// library is held decides it.
#[test]
fn the_types_go_where_they_went() {
    macro_rules! traits {
        ($t:ty) => {
            [has!($t: Send), has!($t: Sync), has!($t: Unpin), has!($t: UnwindSafe), has!($t: RefUnwindSafe)]
        };
    }
    assert_eq!(traits!(Connection), [true, false, true, false, false], "Connection");
    assert_eq!(traits!(LibraryGuard<'static>), [false, false, true, true, true], "LibraryGuard");
    assert_eq!(traits!(Statement<'static>), [false, false, true, false, false], "Statement");
    assert_eq!(traits!(InterruptHandle), [true, true, true, true, true], "InterruptHandle");
}

/// The work of the count: `COUNTED` is its kind, the number of times, and the
/// database.
#[test]
#[ignore = "run by a_connection_alone_takes_no_mutex"]
fn counted_work() {
    let of = std::env::var("COUNTED").unwrap();
    let [kind, n, db] = of.splitn(3, ' ').collect::<Vec<_>>()[..] else { panic!("{of}") };
    let n: i64 = n.parse().unwrap();
    let c = Connection::open(db).unwrap();
    c.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, a)").unwrap();
    c.execute("INSERT INTO t WITH n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n LIMIT 6000) SELECT i, i FROM n", []).unwrap();
    match kind {
        "row" => {
            let mut s = c.prepare("SELECT a FROM t LIMIT ?1").unwrap();
            let mut rows = s.query([n]).unwrap();
            let mut sum = 0;
            while let Some(r) = rows.next().unwrap() {
                sum += r.get::<_, i64>(0).unwrap();
            }
            assert_eq!(sum, n * (n + 1) / 2);
        }
        "lookup" => {
            let mut s = c.prepare("SELECT a FROM t WHERE id = ?1").unwrap();
            for i in 1..=n {
                assert_eq!(s.query_row([i], |r| r.get(0)), Ok(i));
            }
        }
        "insert" => {
            c.execute_batch("BEGIN").unwrap();
            let mut s = c.prepare("INSERT INTO t(a) VALUES (?1)").unwrap();
            for i in 1..=n {
                assert_eq!(s.execute([i]), Ok(1));
            }
        }
        _ => panic!("{of}"),
    }
}

/// A row, a lookup and an insert of a connection alone are without one locked
/// instruction: an uncontended mutex has two each time, a good part of a row's
/// time. Counted by valgrind, where it is installed (`LOCKS_COUNTED=1`: it must
/// be). Of a shared instance they are counted too: the counter sees them.
#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn a_connection_alone_takes_no_mutex() {
    use std::process::Command;
    if !Command::new("valgrind").arg("--version").output().is_ok_and(|o| o.status.success()) {
        assert!(std::env::var_os("LOCKS_COUNTED").is_none(), "there is no valgrind to count with");
        return;
    }
    let count = |kind: &str, n: i64, db: &str| -> i64 {
        let out = std::env::temp_dir().join(format!("ox-locks-{}-{kind}-{n}", std::process::id()));
        let of = Command::new("valgrind")
            .args(["--tool=callgrind", "--collect-bus=yes"])
            .arg(format!("--callgrind-out-file={}", out.display()))
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "counted_work", "--ignored", "--test-threads=1"])
            .env("COUNTED", format!("{kind} {n} {db}"))
            .output()
            .unwrap();
        assert!(of.status.success(), "{}{}", String::from_utf8_lossy(&of.stdout), String::from_utf8_lossy(&of.stderr));
        let counts = std::fs::read_to_string(&out).unwrap();
        std::fs::remove_file(&out).unwrap();
        assert!(counts.contains("\nevents: Ir Ge\n"), "global bus events are not counted");
        let line = counts.lines().find_map(|l| l.strip_prefix("summary: ")).unwrap();
        line.split(' ').nth(1).unwrap().parse().unwrap()
    };
    for kind in ["row", "lookup", "insert"] {
        // (5,000 more of them; what starting takes is in both, give or take)
        let more = |db| count(kind, 5_200, db) - count(kind, 200, db);
        let (alone, shared) = (more(":memory:"), more("file:counted?mode=memory&cache=shared"));
        println!("{kind}: {alone} locked instructions in 5,000, of a shared instance {shared}");
        assert!(alone < 1_000, "{kind}: {alone} locked instructions in 5,000");
        assert!(shared >= 10_000, "{kind}: a shared instance has only {shared}: are they counted?");
    }
}
