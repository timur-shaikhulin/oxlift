//! `types::Assign`: how a program's `ToSql` gives its value to a parameter,
//! to a function's or a virtual table's result, and to a pragma.
#![forbid(unsafe_code)]
#![cfg(all(feature = "functions", feature = "limits", feature = "vtab"))]

use std::borrow::Cow;
use std::ffi::{CStr, CString};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use ::ox_rusqlite::blob::ZeroBlob;
use ::ox_rusqlite::functions::{Aggregate, FunctionFlags, WindowAggregate};
use ::ox_rusqlite::limits::Limit;
use ::ox_rusqlite::types::{Assign, Null, Value, ValueRef};
use ::ox_rusqlite::vtab::{Context, Filters, IndexInfo, Module, VTab, VTabConnection, VTabCursor};
use ::ox_rusqlite::{Connection, Error, Result, ToSql, ffi, named_params, params, params_from_iter};

type Give = dyn Fn(Assign<'_>) -> Result<()> + Send + Sync;

/// A value given by a closure.
#[derive(Clone)]
struct By(Arc<Give>);

impl ToSql for By {
    fn to_sql(&self, a: Assign<'_>) -> Result<()> {
        (self.0)(a)
    }
}

fn by(f: impl Fn(Assign<'_>) -> Result<()> + Send + Sync + 'static) -> By {
    By(Arc::new(f))
}

fn conn() -> Connection {
    Connection::open_in_memory().unwrap()
}

/// SQLite's extended code and the text of an error.
fn failure<T: std::fmt::Debug>(r: Result<T>) -> (i32, String) {
    match r.unwrap_err() {
        Error::SqliteFailure(e, s) => (e.extended_code.get(), s.unwrap_or_default()),
        e => panic!("{e:?}"),
    }
}

/// The error a result (of a function, of a table) gives of the same text: SQLite's code for a text is
/// SQLITE_ERROR, as in rusqlite.
fn of_a_result((_, text): (i32, String)) -> (i32, String) {
    (ffi::SQLITE_ERROR, text)
}

/// `x` as a parameter, read back.
fn bound(c: &Connection, x: impl ToSql) -> Result<Value> {
    c.query_row("SELECT ?1", [x], |r| r.get(0))
}

/// `x` as the result of a scalar function called with (10, 'b').
fn returned(c: &Connection, x: By) -> Result<Value> {
    c.create_scalar_function("give", 2, FunctionFlags::SQLITE_UTF8, move |_| Ok(x.clone()))?;
    c.query_row("SELECT give(10, 'b')", [], |r| r.get(0))
}

/// Sums its arguments; its result is what the closure makes of the sum.
struct Sum(fn(i64, Assign<'_>) -> Result<()>);
struct Summed(i64, fn(i64, Assign<'_>) -> Result<()>);
impl ToSql for Summed {
    fn to_sql(&self, a: Assign<'_>) -> Result<()> {
        (self.1)(self.0, a)
    }
}
impl Aggregate<i64, Summed> for Sum {
    fn init(&self, _: &mut ::ox_rusqlite::functions::Context<'_>) -> Result<i64> {
        Ok(0)
    }
    fn step(&self, ctx: &mut ::ox_rusqlite::functions::Context<'_>, acc: &mut i64) -> Result<()> {
        *acc += ctx.get::<i64>(0)?;
        Ok(())
    }
    fn finalize(&self, _: &mut ::ox_rusqlite::functions::Context<'_>, acc: Option<i64>) -> Result<Summed> {
        Ok(Summed(acc.unwrap_or(0), self.0))
    }
}
impl WindowAggregate<i64, Summed> for Sum {
    fn value(&self, acc: Option<&mut i64>) -> Result<Summed> {
        Ok(Summed(acc.copied().unwrap_or(0), self.0))
    }
    fn inverse(&self, ctx: &mut ::ox_rusqlite::functions::Context<'_>, acc: &mut i64) -> Result<()> {
        *acc -= ctx.get::<i64>(0)?;
        Ok(())
    }
}

/// A table of one row and one column, the value it was made with.
struct One(By);
struct OneRow(By, bool);
impl VTab for One {
    type Aux = AssertUnwindSafe<By>;
    type Cursor<'a> = OneRow;
    fn connect(
        _: &mut VTabConnection<'_>,
        aux: Option<&Self::Aux>,
        _: &str,
        _: &str,
        _: &str,
        _: &[&str],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        Ok((Cow::Borrowed(c"CREATE TABLE x(a)"), One(aux.unwrap().0.clone())))
    }
    fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
        Ok(true)
    }
    fn open(&self) -> Result<OneRow> {
        Ok(OneRow(self.0.clone(), false))
    }
}
impl VTabCursor for OneRow {
    fn filter(&mut self, _: std::ffi::c_int, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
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
    fn column(&self, ctx: &mut Context<'_>, _: std::ffi::c_int) -> Result<()> {
        ctx.set_result(&self.0)
    }
    fn rowid(&self) -> Result<i64> {
        Ok(1)
    }
}

/// `x` as the column of a virtual table.
fn in_a_table(x: By) -> Result<Value> {
    const MODULE: Module<One> = Module::eponymous_only_module();
    let c = conn();
    c.create_module("one", &MODULE, Some(AssertUnwindSafe(x)))?;
    let r = c.query_row("SELECT a FROM one", [], |r| r.get(0));
    assert_eq!(bound(&c, 1)?, Value::Integer(1), "the connection after {r:?}");
    r
}

/// Each method gives its value, the same to a parameter, to a function's
/// result and to a virtual table's.
#[test]
fn each_method_gives_its_value() {
    let c = conn();
    for (x, want) in [
        (by(|a| a.assign_null()), Value::Null),
        (by(|a| a.assign_int(i64::MIN)), Value::Integer(i64::MIN)),
        (by(|a| a.assign_real(2.5)), Value::Real(2.5)),
        (by(|a| a.assign_real(f64::NAN)), Value::Null),
        (by(|a| a.assign_empty_text()), Value::Text(String::new())),
        (by(|a| a.assign_transient_text("")), Value::Text(String::new())),
        (by(|a| a.assign_transient_text("a\0b".to_owned())), Value::Text("a\0b".to_owned())),
        (by(|a| a.assign_transient_blob([])), Value::Blob(vec![])),
        (by(|a| a.assign_transient_blob(vec![0, 255])), Value::Blob(vec![0, 255])),
        (by(|a| a.assign_zeroblob(0)), Value::Blob(vec![])),
        (by(|a| a.assign_zeroblob(3)), Value::Blob(vec![0; 3])),
        (by(|a| a.write_text(|_| Ok(()))), Value::Text(String::new())),
        (
            by(|a| {
                a.write_text(|w| {
                    write!(w, "{}-{}", 1, "\u{e4}")?;
                    Ok(w.write_all(b"!")?)
                })
            }),
            Value::Text("1-\u{e4}!".to_owned()),
        ),
    ] {
        assert_eq!(bound(&c, &x).unwrap(), want);
        assert_eq!(returned(&c, x.clone()).unwrap(), want);
        assert_eq!(in_a_table(x).unwrap(), want);
    }
    // (text's bytes as they are)
    let bytes: String = c.query_row("SELECT hex(?1)", [ValueRef::Text(b"\xffa\0b")], |r| r.get(0)).unwrap();
    assert_eq!(bytes, "FF610062");
}

/// An argument is a value of a function's result only.
#[test]
fn an_argument_is_the_result_of_its_function() {
    let c = conn();
    assert_eq!(returned(&c, by(|a| a.assign_arg(0))).unwrap(), Value::Integer(10));
    assert_eq!(returned(&c, by(|a| a.assign_arg(1))).unwrap(), Value::Text("b".to_owned()));
    let none = (ffi::SQLITE_MISUSE, "there is no argument 2 to return".to_owned());
    assert_eq!(failure(returned(&c, by(|a| a.assign_arg(2)))), of_a_result(none.clone()));
    assert_eq!(failure(in_a_table(by(|a| a.assign_arg(2)))), of_a_result(none));
    c.create_aggregate_function("s", 1, FunctionFlags::SQLITE_UTF8, Sum(|_, a| a.assign_arg(0))).unwrap();
    assert_eq!(failure(c.query_row("SELECT s(1)", [], |r| r.get::<_, i64>(0))).1, "there is no argument 0 to return");
    assert_eq!(failure(bound(&c, by(|a| a.assign_arg(0)))), (ffi::SQLITE_MISUSE, "Unsupported value".to_owned()));
    assert_eq!(bound(&c, 1).unwrap(), Value::Integer(1));
}

/// Nothing assigned: a parameter keeps the value it had, a result is NULL, a
/// pragma has no value. An error: the same parameter, and the error.
#[test]
fn nothing_assigned() {
    let c = conn();
    let nothing = by(|_| Ok(()));
    let error = by(|_| Err(Error::InvalidQuery));
    let mut s = c.prepare("SELECT ?1").unwrap();
    s.raw_bind_parameter(1, 5).unwrap();
    s.raw_bind_parameter(1, &nothing).unwrap();
    assert!(matches!(s.raw_bind_parameter(1, &error), Err(Error::InvalidQuery)));
    // (nor does a blob too long, which SQLite refuses before it looks)
    assert_eq!(failure(s.raw_bind_parameter(1, ZeroBlob(u64::MAX))).0, ffi::SQLITE_TOOBIG);
    assert_eq!(s.raw_query().next().unwrap().unwrap().get::<_, i64>(0).unwrap(), 5);
    drop(s);

    assert_eq!(returned(&c, nothing.clone()).unwrap(), Value::Null);
    assert_eq!(in_a_table(nothing.clone()).unwrap(), Value::Null);
    let e = c.pragma_update(None, "user_version", &nothing).unwrap_err();
    assert!(e.to_string().contains("incomplete input"), "{e}");

    let text = Error::InvalidQuery.to_string();
    assert_eq!(failure(returned(&c, error.clone())), (ffi::SQLITE_ERROR, text.clone()));
    assert_eq!(failure(in_a_table(error.clone())).1, text);
    assert!(matches!(c.pragma_update(None, "user_version", &error), Err(Error::InvalidQuery)));
    assert_eq!(bound(&c, 1).unwrap(), Value::Integer(1));
}

/// `decode_result` is the connection's error of a code.
#[test]
fn a_code_decoded() {
    let c = conn();
    let ok = by(|a| a.decode_result(ffi::SQLITE_OK));
    let full = by(|a| a.decode_result(ffi::SQLITE_FULL));
    let full_error = (ffi::SQLITE_FULL, "database or disk is full".to_owned());
    assert_eq!(bound(&c, &ok).unwrap(), Value::Null);
    assert_eq!(failure(bound(&c, &full)), full_error);
    assert_eq!(returned(&c, ok.clone()).unwrap(), Value::Null);
    assert_eq!(failure(returned(&c, full.clone())), of_a_result(full_error.clone()));
    assert_eq!(failure(in_a_table(full.clone())), of_a_result(full_error));
    assert_eq!(failure(c.pragma_update(None, "user_version", &full)).0, ffi::SQLITE_FULL);
}

/// A panic in a parameter's or a pragma's `to_sql` is the program's, and the
/// connection goes on; in a result's it is the statement's error.
#[test]
fn a_panic_in_to_sql() {
    let c = conn();
    let boom = by(|_| panic!("boom"));
    let in_text = by(|a| a.write_text(|_| panic!("boom")));
    for x in [&boom, &in_text] {
        assert!(catch_unwind(AssertUnwindSafe(|| bound(&c, x))).is_err());
        assert_eq!(bound(&c, 1).unwrap(), Value::Integer(1));
        assert!(catch_unwind(AssertUnwindSafe(|| c.pragma_update(None, "user_version", x))).is_err());
        assert_eq!(bound(&c, 2).unwrap(), Value::Integer(2));
        assert_eq!(failure(returned(&c, x.clone())).1, "unwinding panic");
        assert_eq!(bound(&c, 3).unwrap(), Value::Integer(3));
        assert_eq!(failure(in_a_table(x.clone())).1, "unwinding panic");
    }

    // an aggregate's result, and a window's at a row
    let sum = |a| c.create_window_function("s", 1, FunctionFlags::SQLITE_UTF8, Sum(a));
    let all = |sql| c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<Result<Vec<i64>>>();
    let one = "SELECT s(column1) FROM (VALUES (1), (2), (3))";
    let rows = "SELECT s(column1) OVER (ORDER BY column1 ROWS 1 PRECEDING) FROM (VALUES (1), (2), (3))";
    for sql in [one, rows] {
        sum(|n, a| if n > 2 { panic!("boom") } else { a.assign_int(n) }).unwrap();
        assert_eq!(failure(all(sql)).1, "unwinding panic", "{sql}");
        assert_eq!(bound(&c, 4).unwrap(), Value::Integer(4));
    }
    sum(|n, a| a.assign_int(n)).unwrap();
    assert_eq!((all(one).unwrap(), all(rows).unwrap()), (vec![6], vec![1, 3, 5]));

    // the text of an error, which is asked for in the same call
    #[derive(Debug)]
    struct Speechless;
    impl std::fmt::Display for Speechless {
        fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            panic!("no text")
        }
    }
    impl std::error::Error for Speechless {}
    let e = failure(returned(&c, by(|_| Err(Error::ToSqlConversionFailure(Box::new(Speechless))))));
    assert_eq!(e, (ffi::SQLITE_ERROR, "unwinding panic".to_owned()));
    assert_eq!(bound(&c, 5).unwrap(), Value::Integer(5));
}

/// A parameter that asks its own connection for its value, before it assigns
/// and while it writes.
#[test]
fn a_parameter_uses_its_connection() {
    struct Next<'c>(&'c Connection, bool);
    impl ToSql for Next<'_> {
        fn to_sql(&self, a: Assign<'_>) -> Result<()> {
            let next = || self.0.query_row("SELECT coalesce(max(a), 0) + ?1 FROM t", [1], |r| r.get::<_, i64>(0));
            if self.1 { a.write_text(|w| Ok(write!(w, "{}", next()?)?)) } else { a.assign_int(next()?) }
        }
    }
    let c = conn();
    c.execute_batch("CREATE TABLE t(a INTEGER)").unwrap();
    let mut s = c.prepare("INSERT INTO t VALUES (?1)").unwrap();
    for written in [false, true, false] {
        s.execute([Next(&c, written)]).unwrap();
        s.execute([&Next(&c, written)]).unwrap();
    }
    s.execute(params![Next(&c, false)]).unwrap();
    s.execute(named_params! { "?1": Next(&c, true) }).unwrap();
    let all: String = c.query_row("SELECT group_concat(a) FROM t", [], |r| r.get(0)).unwrap();
    assert_eq!(all, "1,2,3,4,5,6,7,8");
    c.pragma_update(None, "user_version", Next(&c, false)).unwrap();
    assert_eq!(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), 9);
}

/// What `write_text` refuses: a NUL, an error of the closure, more than
/// SQLITE_LIMIT_LENGTH, in one piece or in many, and also if the closure does
/// not mind. (rusqlite 0.44.0 panics for a pragma and at the later pieces)
#[test]
fn text_that_is_written() {
    let c = conn();
    let nul = by(|a| a.write_text(|w| Ok(w.write_all(b"ab\0c")?)));
    let want = (ffi::SQLITE_MISUSE, "data provided contains an interior nul byte at pos 2".to_owned());
    assert_eq!(failure(bound(&c, &nul)), want);
    assert_eq!(failure(returned(&c, nul.clone())), of_a_result(want.clone()));
    assert_eq!(failure(c.pragma_update(None, "user_version", &nul)), want);
    let gives_up = by(|a| a.write_text(|w| w.write_all(b"begun").map_err(Error::from).and(Err(Error::InvalidQuery))));
    assert!(matches!(bound(&c, &gives_up), Err(Error::InvalidQuery)));

    c.set_limit(Limit::SQLITE_LIMIT_LENGTH, 40).unwrap();
    let too_big = (ffi::SQLITE_TOOBIG, "string or blob too big".to_owned());
    for (n, size) in [(40, 1), (1, 40), (4, 10), (41, 1), (1, 41), (5, 10), (1000, 1), (1, 1 << 20)] {
        let pieces = by(move |a| a.write_text(|w| (0..n).try_for_each(|_| Ok(w.write_all(&vec![b'x'; size])?))));
        let careless = by(move |a| a.write_text(|w| Ok((0..n).for_each(|_| drop(w.write_all(&vec![b'x'; size]))))));
        for x in [pieces, careless] {
            let (b, r) = (bound(&c, &x), returned(&c, x));
            if n * size <= 40 {
                let all = Value::Text("x".repeat(40));
                assert_eq!((b.unwrap(), r.unwrap()), (all.clone(), all));
            } else {
                assert_eq!((failure(b), failure(r)), (too_big.clone(), of_a_result(too_big.clone())), "{n} of {size}");
            }
        }
    }
}

/// A pragma takes numbers and text.
#[test]
fn a_pragma_takes_numbers_and_text() {
    let c = conn();
    let version = || c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap();
    c.pragma_update(None, "user_version", by(|a| a.assign_int(-7))).unwrap();
    assert_eq!(version(), -7);
    c.pragma_update(None, "user_version", by(|a| a.assign_real(8.5))).unwrap();
    assert_eq!(version(), 8);
    c.pragma_update(None, "user_version", by(|a| a.assign_transient_text("9"))).unwrap();
    assert_eq!(version(), 9);
    c.pragma_update(None, "user_version", by(|a| a.write_text(|w| Ok(write!(w, "{}", 10)?)))).unwrap();
    assert_eq!(version(), 10);
    c.pragma_update(None, "user_version", c"11").unwrap();
    assert_eq!(version(), 11);
    // (a quote is text)
    c.execute_batch("CREATE TABLE \"it's\"(col)").unwrap();
    let col = |x: By| {
        let mut name = String::new();
        c.pragma(None, "table_info", x, |r| r.get("name").map(|n| name = n)).map(|()| name)
    };
    assert_eq!(col(by(|a| a.assign_transient_text("it's"))).unwrap(), "col");
    assert_eq!(col(by(|a| a.write_text(|w| Ok(w.write_all(b"it's")?)))).unwrap(), "col");

    let refused = |name: &str| (ffi::SQLITE_MISUSE, format!("Unsupported value \"{name}\""));
    for (x, name) in [
        (by(|a| a.assign_null()), "NULL"),
        (by(|a| None::<i32>.to_sql(a)), "NULL"),
        (by(|a| a.assign_transient_blob([1, 2])), "BLOB"),
        (by(|a| a.assign_transient_blob([])), "BLOB"),
        (by(|a| ZeroBlob(3).to_sql(a)), "BLOB"),
        (by(|a| a.assign_arg(0)), "ARG"),
    ] {
        assert_eq!(failure(c.pragma_update(None, "user_version", &x)), refused(name));
        assert_eq!(failure(c.pragma_update_and_check(None, "user_version", &x, |_| Ok(()))), refused(name));
        assert_eq!(failure(col(x)), refused(name));
    }
    let not_utf8 = by(|a| ValueRef::Text(b"\xff").to_sql(a));
    assert!(matches!(c.pragma_update(None, "user_version", &not_utf8), Err(Error::Utf8Error(..))));
    let not_utf8 = by(|a| a.write_text(|w| Ok(w.write_all(b"\xff")?)));
    assert!(matches!(c.pragma_update(None, "user_version", &not_utf8), Err(Error::Utf8Error(..))));
    assert_eq!(version(), 11);
}

/// Which of the two methods is called, where: by value what is given away.
#[test]
fn by_value_or_by_reference() {
    struct Which;
    impl ToSql for Which {
        fn to_sql(&self, a: Assign<'_>) -> Result<()> {
            a.assign_int(1)
        }
        fn into_sql(self, a: Assign<'_>) -> Result<()> {
            a.assign_int(2)
        }
    }
    const REFERENCE: i64 = 1;
    const VALUE: i64 = 2;
    let c = conn();
    let mut s = c.prepare("SELECT :a").unwrap();
    macro_rules! which {
        ($p:expr) => {
            s.query_row($p, |r| r.get::<_, i64>(0)).unwrap()
        };
    }
    assert_eq!(which!([Which]), VALUE);
    assert_eq!(which!((Which,)), VALUE);
    assert_eq!(which!(params_from_iter([Which])), VALUE);
    assert_eq!(which!([&Which]), REFERENCE);
    assert_eq!(which!(&[&Which]), REFERENCE);
    assert_eq!(which!(params![Which]), REFERENCE);
    assert_eq!(which!([Some(Which)]), REFERENCE);
    assert_eq!(which!([Box::new(Which)]), REFERENCE);
    assert_eq!(which!(&[(":a", Which)]), REFERENCE);
    assert_eq!(which!(&[(":a", Which)][..]), REFERENCE);
    assert_eq!(which!(named_params! { ":a": Which }), REFERENCE);
    s.raw_bind_parameter(1, Which).unwrap();
    assert_eq!(s.raw_query().next().unwrap().unwrap().get::<_, i64>(0).unwrap(), VALUE);
    s.raw_bind_parameter(1, &Which).unwrap();
    assert_eq!(s.raw_query().next().unwrap().unwrap().get::<_, i64>(0).unwrap(), REFERENCE);

    let version = |r: Result<()>| {
        r.unwrap();
        c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(version(c.pragma_update(None, "user_version", Which)), VALUE);
    assert_eq!(version(c.pragma_update(None, "user_version", &Which)), REFERENCE);
    assert_eq!(version(c.pragma(None, "user_version", Which, |_| Ok(()))), VALUE);

    let call = |sql| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    c.create_scalar_function("v", 0, FunctionFlags::SQLITE_UTF8, |_| Ok(Which)).unwrap();
    c.create_scalar_function("s", 0, FunctionFlags::SQLITE_UTF8, |_| Ok((Which, Some(3)))).unwrap();
    c.create_scalar_function("o", 0, FunctionFlags::SQLITE_UTF8, |_| Ok(Some(Which))).unwrap();
    assert_eq!((call("SELECT v()"), call("SELECT s()"), call("SELECT o()")), (VALUE, VALUE, REFERENCE));
}

/// A result of the program's own type, with a subtype.
#[test]
fn a_result_with_its_subtype() {
    use ::ox_rusqlite::functions::{SqlFnOutput, SubType};
    struct Json(&'static str);
    impl SqlFnOutput for Json {
        fn to_sql(&self, a: Assign<'_>) -> Result<SubType> {
            a.assign_transient_text(self.0).map(|()| Some(b'J'.into()))
        }
    }
    let c = conn();
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_RESULT_SUBTYPE;
    c.create_scalar_function("j", 0, flags, |_| Ok(Json("[1]"))).unwrap();
    c.create_scalar_function("t", 0, flags, |_| Ok(("[1]", None))).unwrap();
    let quoted = |sql| c.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
    assert_eq!(quoted("SELECT json_array(j())"), "[[1]]");
    assert_eq!(quoted("SELECT json_array(t())"), r#"["[1]"]"#);
}

/// A zeroblob too long is the error of the function that returns it.
#[test]
fn a_zeroblob_too_long() {
    let c = conn();
    let want = (ffi::SQLITE_TOOBIG, "string or blob too big".to_owned());
    assert_eq!(failure(bound(&c, ZeroBlob(1 << 40))), want);
    assert_eq!(failure(returned(&c, by(|a| a.assign_zeroblob(1 << 40)))), of_a_result(want.clone()));
    let told = Arc::new(Mutex::new(None));
    let tell = told.clone();
    let x = by(move |a| {
        let r = a.assign_zeroblob(1 << 40);
        *tell.lock().unwrap() = Some(r.is_err());
        r
    });
    assert_eq!(failure(in_a_table(x)), want);
    assert_eq!(*told.lock().unwrap(), Some(true));
}

/// C's strings are text without their NUL, stored as such.
#[test]
fn a_c_string_is_text() {
    for encoding in ["UTF-8", "UTF-16le"] {
        let c = conn();
        c.execute_batch(&format!("PRAGMA encoding = '{encoding}'; CREATE TABLE t(a)")).unwrap();
        for text in ["", "a", "hello", "\u{e4}\u{20ac}\u{1f600}"] {
            let owned = CString::new(text).unwrap();
            c.execute("DELETE FROM t", []).unwrap();
            c.execute("INSERT INTO t VALUES (?1)", [&owned]).unwrap();
            c.execute("INSERT INTO t VALUES (?1)", [owned.clone()]).unwrap();
            c.create_scalar_function("c", 0, FunctionFlags::SQLITE_UTF8, move |_| Ok(owned.clone())).unwrap();
            c.execute("INSERT INTO t VALUES (c())", []).unwrap();
            let sql = "SELECT count(*) FROM t WHERE typeof(a) = 'text' AND a = ?1 AND length(a) = ?2";
            let same: i64 = c.query_row(sql, (text, text.chars().count() as i64), |r| r.get(0)).unwrap();
            assert_eq!(same, 3, "{encoding}: {text:?}");
            let read: String = c.query_row("SELECT a FROM t LIMIT 1", [], |r| r.get(0)).unwrap();
            assert_eq!(read, text);
        }
        const LITERAL: &CStr = c"lit";
        assert_eq!(bound(&c, LITERAL).unwrap(), Value::Text("lit".to_owned()));
        c.create_scalar_function("l", 0, FunctionFlags::SQLITE_UTF8, |_| Ok(LITERAL)).unwrap();
        assert_eq!(c.query_row("SELECT l()", [], |r| r.get::<_, String>(0)).unwrap(), "lit");
    }
}

/// The owned, shared and dynamic values rusqlite's own tests give to an
/// `Assign` they make from inside (its src/types/to_sql.rs: `test_u8_array`,
/// `test_cow_str`, `test_box_*`, `test_cells`; src/blob/mod.rs: `zero_blob`),
/// here as parameters read back.
#[test]
fn boxes_and_shared_values() {
    use std::rc::Rc;
    let c = conn();
    let reads = |x: &dyn ToSql, want: Value| assert_eq!(c.query_row("SELECT ?1", params![x], |r| r.get::<_, Value>(0)).unwrap(), want);
    let text = || Value::Text("Hello world!".to_owned());
    let s: Box<str> = "Hello world!".into();
    reads(&Cow::Borrowed("str"), Value::Text("str".to_owned()));
    reads(&Cow::Owned::<str>("str".to_owned()), Value::Text("str".to_owned()));
    reads(&(Box::new("Hello world!") as Box<dyn ToSql>), text());
    reads(&s, text());
    reads(&Rc::new(s.clone()), text());
    reads(&Arc::new(s.clone()), text());
    reads(&(Rc::from(&*s) as Rc<str>), text());
    reads(&(Arc::from(&*s) as Arc<str>), text());
    reads(&(Rc::new(s.clone()) as Rc<dyn ToSql>), text());
    reads(&(Arc::new(s) as Arc<dyn ToSql>), text());
    reads(&[7u8; 99], Value::Blob(vec![7; 99]));
    reads(&ZeroBlob(1), Value::Blob(vec![0]));
}

/// Names with values, not only with references to them.
#[test]
fn named_values_in_an_array() {
    let c = conn();
    let mut s = c.prepare("SELECT :a || :b").unwrap();
    let both = |r: Result<String>| r.unwrap();
    assert_eq!(both(s.query_row(&[(":a", 1), (":b", 2)], |r| r.get(0))), "12");
    assert_eq!(both(s.query_row(&[(":a", "x".to_owned()), (":b", String::new())], |r| r.get(0))), "x");
    assert_eq!(both(s.query_row(&[(":b", &1 as &dyn ToSql), (":a", &"y")], |r| r.get(0))), "y1");
    assert!(s.query_row(&[(":a", Value::Null), (":b", Null.into())], |r| r.get::<_, Option<String>>(0)).unwrap().is_none());
}

/// The statement holds an array for as long as it is bound: until another
/// value takes its place, and not when none does.
#[cfg(feature = "array")]
#[test]
fn an_array_is_held_while_it_is_bound() {
    use std::rc::Rc;
    let c = conn();
    ::ox_rusqlite::vtab::array::load_module(&c).unwrap();
    let a = Rc::new([1, 2, 3].map(Value::from).to_vec());
    let mut s = c.prepare("SELECT total(value) FROM rarray(?1)").unwrap();
    let mut held = |x: &dyn ToSql, count: usize, sum: f64| {
        let r = s.raw_bind_parameter(1, x);
        assert_eq!(Rc::strong_count(&a), count);
        assert_eq!(s.raw_query().next().unwrap().unwrap().get::<_, f64>(0).unwrap(), sum);
        r
    };
    held(&a, 2, 6.0).unwrap();
    // nothing is bound in its place
    held(&by(|_| Ok(())), 2, 6.0).unwrap();
    held(&by(|_| Err(Error::InvalidQuery)), 2, 6.0).unwrap_err();
    held(&by(|a| a.assign_arg(0)), 2, 6.0).unwrap_err();
    held(&by(|a| a.write_text(|_| Err(Error::InvalidQuery))), 2, 6.0).unwrap_err();
    held(&ZeroBlob(u64::MAX), 2, 6.0).unwrap_err();
    // itself again, another, a number
    held(&a, 2, 6.0).unwrap();
    held(&Rc::new(vec![Value::from(7)]), 1, 7.0).unwrap();
    held(&a, 2, 6.0).unwrap();
    held(&5, 1, 0.0).unwrap();
    held(&a, 2, 6.0).unwrap();
    assert!(s.raw_bind_parameter(2, 5).is_err() && s.raw_bind_parameter(2, &a).is_err());
    assert_eq!(Rc::strong_count(&a), 2);
    drop(s);
    assert_eq!(Rc::strong_count(&a), 1);

    // by value, by reference (which rusqlite 0.44 refuses when it runs), and
    // as a function's result; a pragma takes none
    let sum = "SELECT total(value) FROM rarray(?1)";
    assert_eq!(c.query_row(sum, [a.clone()], |r| r.get::<_, f64>(0)).unwrap(), 6.0);
    assert_eq!(c.query_row(sum, (a.clone(),), |r| r.get::<_, f64>(0)).unwrap(), 6.0);
    assert_eq!(c.query_row(sum, params![a], |r| r.get::<_, f64>(0)).unwrap(), 6.0);
    assert_eq!(c.query_row(sum, [Some(&a)], |r| r.get::<_, f64>(0)).unwrap(), 6.0);
    c.create_scalar_function("three", 0, FunctionFlags::SQLITE_UTF8, |_| {
        Ok(Rc::new([1, 2, 3].map(Value::from).to_vec()))
    })
    .unwrap();
    assert_eq!(c.query_row("SELECT total(value) FROM rarray(three())", [], |r| r.get::<_, f64>(0)).unwrap(), 6.0);
    let refused = (ffi::SQLITE_MISUSE, "Unsupported value \"PTR\"".to_owned());
    assert_eq!(failure(c.pragma_update(None, "user_version", &a)), refused);
    assert_eq!(Rc::strong_count(&a), 1);
}
