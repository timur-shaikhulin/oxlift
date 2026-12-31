//! What a pre-update hook is told of the row before and after the change.
#![forbid(unsafe_code)]
#![cfg(feature = "preupdate_hook")]

use ::ox_rusqlite::hooks::{Action, PreUpdateCase};
use ::ox_rusqlite::types::{Value, ValueRef};
use ::ox_rusqlite::{Connection, Result};
use std::sync::{Arc, Mutex};

/// A column's value, or the code of the error.
fn told(v: Result<ValueRef<'_>>) -> std::result::Result<Value, i32> {
    v.map(|v| v.try_into().unwrap()).map_err(|e| e.sqlite_error().unwrap().extended_code.get())
}

type Told = Vec<std::result::Result<Value, i32>>;

/// The columns `which` of the row before and after each change `sql` makes.
fn changes(sql: &str, which: &'static [i32]) -> Result<Vec<(Told, Told)>> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b, c); INSERT INTO t VALUES (1, 'one', x'01'), (2, NULL, 2.5)")?;
    let all = Arc::new(Mutex::new(vec![]));
    let list = all.clone();
    db.preupdate_hook(Some(move |_: Action, _: &str, _: &str, case: &PreUpdateCase| {
        let (old, new) = match case {
            PreUpdateCase::Insert(n) => (None, Some(n)),
            PreUpdateCase::Delete(o) => (Some(o), None),
            PreUpdateCase::Update { old_value_accessor: o, new_value_accessor: n } => (Some(o), Some(n)),
            PreUpdateCase::Unknown => panic!("another change"),
        };
        let old = old.map_or(vec![], |o| which.iter().map(|&i| told(o.get_old_column_value(i))).collect());
        let new = new.map_or(vec![], |n| which.iter().map(|&i| told(n.get_new_column_value(i))).collect());
        list.lock().unwrap().push((old, new));
    }))?;
    db.execute_batch(sql)?;
    db.preupdate_hook(None::<fn(Action, &str, &str, &PreUpdateCase)>)?;
    Ok(Arc::try_unwrap(all).unwrap().into_inner().unwrap())
}

#[test]
fn values_in_any_order_and_more_than_once() -> Result<()> {
    let (one, blob) = (Value::Text("one".into()), Value::Blob(vec![1]));
    let got = changes("UPDATE t SET b = a WHERE a = 1; INSERT INTO t(a) VALUES (7); DELETE FROM t WHERE a = 2", &[2, 0, 1, 1, 0])?;
    let row = |c: &Value, a: i64, b: &Value| -> Told {
        [c, &Value::Integer(a), b, b, &Value::Integer(a)].into_iter().map(|v| Ok(v.clone())).collect()
    };
    assert_eq!(got, [
        (row(&blob, 1, &one), row(&blob, 1, &Value::Integer(1))),
        (vec![], row(&Value::Null, 7, &Value::Null)),
        (row(&Value::Real(2.5), 2, &Value::Null), vec![]),
    ]);
    Ok(())
}

/// (SQLite: undefined; here always an error, and the row's own columns stay
/// right.)
#[test]
fn a_column_that_is_not_there() -> Result<()> {
    let got = changes("UPDATE t SET b = 0 WHERE a = 1", &[3, 0, -1])?;
    for row in [&got[0].0, &got[0].1] {
        assert!(matches!(row[..], [Err(_), Ok(Value::Integer(1)), Err(_)]), "{row:?}");
    }
    Ok(())
}

#[test]
fn a_hook_that_panics_leaves_the_connection_good() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE t(a, b); INSERT INTO t VALUES (1, 'one')")?;
    db.preupdate_hook(Some(|_: Action, _: &str, _: &str, case: &PreUpdateCase| {
        if let PreUpdateCase::Update { old_value_accessor: o, .. } = case {
            panic!("{:?}", o.get_old_column_value(1).unwrap());
        }
    }))?;
    assert_eq!(db.execute("UPDATE t SET b = 'two'", [])?, 1);
    assert_eq!(db.query_row("SELECT b FROM t", [], |r| r.get::<_, String>(0))?, "two");
    Ok(())
}
