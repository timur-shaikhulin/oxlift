//! What a statement keeps between its runs, and in the statement cache: its
//! columns are always those of the schema it runs on.
#![forbid(unsafe_code)]

use ::ox_rusqlite::types::{Type, Value, ValueRef};
use ::ox_rusqlite::{Connection, Error, Result, StatementStatus, params};

fn table() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT); INSERT INTO t VALUES (1, 'one'), (2, 'two')").unwrap();
    db
}

const ALL: &str = "SELECT * FROM t WHERE a = ?1";

fn names(st: &::ox_rusqlite::Statement<'_>) -> Vec<String> {
    st.column_names().map(str::to_owned).collect()
}

/// Uses all a cached statement may keep.
fn use_all(db: &Connection) -> Result<()> {
    let mut st = db.prepare_cached(ALL)?;
    assert_eq!(st.query_row([1], |r| r.get::<_, String>("b"))?, "one");
    assert_eq!(names(&st), ["a", "b"]);
    assert_eq!(st.columns().map(|c| c.decl_type().map(str::to_owned)).collect::<Vec<_>>(), [Some("INTEGER".to_owned()), Some("TEXT".to_owned())]);
    assert_eq!(st.columns_with_metadata().map(|c| c.origin_name().map(str::to_owned)).collect::<Vec<_>>(), [Some("a".to_owned()), Some("b".to_owned())]);
    Ok(())
}

#[test]
fn cached_statement_after_a_column_is_added() -> Result<()> {
    let db = table();
    use_all(&db)?;
    db.execute_batch("ALTER TABLE t ADD COLUMN c REAL DEFAULT 1.5")?;
    {
        let mut st = db.prepare_cached(ALL)?;
        // (it is prepared again when it is run)
        assert_eq!(names(&st), ["a", "b"]);
        let mut rows = st.query([2])?;
        let row = rows.next()?.unwrap();
        assert_eq!(row.as_ref().column_count(), 3);
        assert_eq!(row.get::<_, f64>("c")?, 1.5);
        assert_eq!(row.get::<_, f64>(2)?, 1.5);
        assert_eq!(row.get::<_, String>(1)?, "two");
        drop(rows);
        assert_eq!(names(&st), ["a", "b", "c"]);
    }
    let st = db.prepare_cached(ALL)?;
    assert_eq!(st.column_count(), 3);
    assert_eq!(names(&st), ["a", "b", "c"]);
    assert_eq!(st.columns().map(|c| c.decl_type().map(str::to_owned)).collect::<Vec<_>>()[2], Some("REAL".to_owned()));
    assert_eq!(st.columns_with_metadata().map(|c| c.origin_name().map(str::to_owned)).collect::<Vec<_>>()[2], Some("c".to_owned()));
    Ok(())
}

#[test]
fn cached_statement_after_a_column_is_renamed() -> Result<()> {
    let db = table();
    // (twice, the second time with what the first one kept)
    for (from, to) in [("b", "x"), ("x", "y")] {
        assert_eq!(db.prepare_cached(ALL)?.query_row([1], |r| r.get::<_, String>(from))?, "one");
        db.execute_batch(&format!("ALTER TABLE t RENAME COLUMN {from} TO {to}"))?;
        let mut st = db.prepare_cached(ALL)?;
        assert_eq!(st.query_row([1], |r| r.get::<_, String>(to))?, "one");
        assert!(matches!(st.query_row([1], |r| r.get::<_, String>(from)), Err(Error::InvalidColumnName(n)) if n == from));
        assert_eq!(names(&st), ["a", to]);
    }
    Ok(())
}

#[test]
fn cached_statement_after_a_column_is_dropped() -> Result<()> {
    let db = table();
    use_all(&db)?;
    db.execute_batch("ALTER TABLE t DROP COLUMN b")?;
    let mut st = db.prepare_cached(ALL)?;
    let mut rows = st.query([2])?;
    let row = rows.next()?.unwrap();
    assert_eq!(row.get::<_, i64>(0)?, 2);
    assert!(matches!(row.get::<_, String>(1), Err(Error::InvalidColumnIndex(1))));
    assert!(matches!(row.get::<_, String>("b"), Err(Error::InvalidColumnName(_))));
    Ok(())
}

#[test]
fn columns_are_right_after_the_counter_is_reset() -> Result<()> {
    let db = table();
    let mut st = db.prepare_cached(ALL)?;
    for (from, to) in [("b", "x"), ("x", "y"), ("y", "z")] {
        db.execute_batch(&format!("ALTER TABLE t RENAME COLUMN {from} TO {to}"))?;
        assert_eq!(st.query_row([1], |r| r.get::<_, String>(to))?, "one");
        assert_eq!(st.reset_status(StatementStatus::RePrepare), 1);
        assert_eq!(st.get_status(StatementStatus::RePrepare), 0);
    }
    // (the same when the cache kept it meanwhile)
    drop(st);
    db.execute_batch("ALTER TABLE t RENAME COLUMN z TO b")?;
    assert_eq!(db.prepare_cached(ALL)?.query_row([1], |r| r.get::<_, String>("b"))?, "one");
    Ok(())
}

#[test]
fn cached_write_with_rows_after_a_column_is_added() -> Result<()> {
    let db = table();
    let sql = "INSERT INTO t(a) VALUES (?1), (?1 + 1) RETURNING *";
    let run = |a: i64| -> Result<Vec<(i64, usize)>> {
        let mut st = db.prepare_cached(sql)?;
        st.query_map([a], |r| Ok((r.get(0)?, r.as_ref().column_count())))?.collect()
    };
    assert_eq!(run(10)?, [(10, 2), (11, 2)]);
    db.execute_batch("ALTER TABLE t ADD COLUMN c")?;
    assert_eq!(run(20)?, [(20, 3), (21, 3)]);
    assert_eq!(run(30)?, [(30, 3), (31, 3)]);
    Ok(())
}

#[test]
fn parameters_of_a_cached_statement() -> Result<()> {
    let db = table();
    for _ in 0..2 {
        let mut st = db.prepare_cached("SELECT b FROM t WHERE a = :id OR a = ?3")?;
        assert_eq!(st.parameter_count(), 3);
        assert_eq!((1..=4).map(|i| st.parameter_name(i)).collect::<Vec<_>>(), [Some(":id"), None, Some("?3"), None]);
        assert!(matches!(st.query([1]).map(|_| ()), Err(Error::InvalidParameterCount(1, 3))));
        assert_eq!(st.query_row(&[(":id", &2)], |r| r.get::<_, String>(0))?, "two");
    }
    Ok(())
}

/// A name's index is the library's own, however often it is asked for.
#[test]
fn names_of_parameters() -> Result<()> {
    let db = table();
    let mut st = db.prepare("SELECT :id, @id, $id, ?7, :id, ?, :idx, $a::b(c)")?;
    for _ in 0..5 {
        for (name, i) in [(":id", 1), ("@id", 2), ("$id", 3), ("?7", 7), (":idx", 9), ("$a::b(c)", 10)] {
            assert_eq!(st.parameter_index(name)?, Some(i), "{name}");
        }
        // (one without a name, and what only looks like one of them)
        for name in ["", ":", "id", ":i", ":ID", ":idxx", "?", "?1", "?8", "$a::b(d)"] {
            assert_eq!(st.parameter_index(name)?, None, "{name}");
        }
        for name in [":id\0", "\0", ":id\0x"] {
            assert!(matches!(st.parameter_index(name), Err(Error::NulError(_))), "{name:?}");
        }
        assert_eq!(
            st.query_row(&[(":id", &1), (":nope", &2)], |_| Ok(())).unwrap_err(),
            Error::InvalidParameterName(":nope".to_owned())
        );
        let r = st.query_row(&[(":idx", &9), (":id", &1), ("@id", &2), (":id", &3)], |r| Ok((r.get(0)?, r.get(1)?, r.get(4)?, r.get(6)?)))?;
        assert_eq!(r, (3, 2, 3, 9));
        // (as a `CStr`, too)
        st.raw_bind_parameter(c"$id", 5)?;
        assert_eq!(st.raw_query().next()?.unwrap().get::<_, i64>(2)?, 5);
        st.clear_bindings();
        assert_eq!(st.query_row(&[("$id", &4)], |r| Ok((r.get::<_, Value>(0)?, r.get::<_, i64>(2)?)))?, (Value::Null, 4));
    }
    Ok(())
}

/// The names stay when the library prepares the statement anew, and each
/// statement has its own.
#[test]
fn names_of_parameters_after_the_schema_changed() -> Result<()> {
    let db = table();
    let run = |x: i64| -> Result<()> {
        for (sql, n) in [("SELECT *, :x, :a FROM t WHERE a = :a", 0), ("SELECT *, :a, :x FROM t WHERE a = :a", 1)] {
            let mut st = db.prepare_cached(sql)?;
            for _ in 0..4 {
                assert_eq!(st.parameter_index(":x")?, Some(n + 1));
                let row = st.query_row(&[(":a", &2), (":x", &x)], |r| {
                    let k = r.as_ref().column_count() - 2;
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(k + n)?, r.get::<_, i64>(k + 1 - n)?, k))
                })?;
                assert_eq!((row.0, row.1, row.2), (2, x, 2));
                db.execute_batch(&format!("ALTER TABLE t ADD COLUMN c{}_{n}_{x}", row.3))?;
            }
        }
        Ok(())
    };
    (10..13).try_for_each(run)
}

#[test]
fn values_of_a_row_in_any_order() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let blob: &[u8] = &[0, 1, 255];
    let mut st = db.prepare("SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7")?;
    let mut rows = st.query(params![7, 2.5, "a\0b", blob, None::<i64>, "", &[] as &[u8]])?;
    let row = rows.next()?.unwrap();
    // (what was given stays while the others are read)
    let text = row.get_ref(2)?;
    let bytes = row.get_ref(3)?;
    assert_eq!(row.get_ref(4)?, ValueRef::Null);
    assert_eq!(row.get_ref(6)?, ValueRef::Blob(b""));
    assert_eq!(row.get_ref(5)?, ValueRef::Text(b""));
    assert_eq!(row.get_ref(1)?, ValueRef::Real(2.5));
    for _ in 0..2 {
        assert_eq!(row.get_ref(0)?, ValueRef::Integer(7));
        assert_eq!(row.get::<_, Value>(2)?, Value::Text("a\0b".to_owned()));
        assert!(matches!(row.get::<_, i64>(2), Err(Error::InvalidColumnType(2, _, Type::Text))));
    }
    assert_eq!(text, ValueRef::Text(b"a\0b"));
    assert_eq!(bytes, ValueRef::Blob(blob));
    assert!(matches!(row.get_ref(7), Err(Error::InvalidColumnIndex(7))));
    Ok(())
}

#[test]
fn values_of_a_row_after_other_statements() -> Result<()> {
    let db = table();
    db.execute_batch("BEGIN; INSERT INTO t VALUES (3, 'three')")?;
    let mut st = db.prepare("SELECT a, b, b || '!' FROM t WHERE a = 3")?;
    let mut rows = st.query([])?;
    let row = rows.next()?.unwrap();
    assert_eq!(row.get::<_, i64>(0)?, 3);
    db.execute("UPDATE t SET b = 'other' WHERE a = 3", [])?;
    assert_eq!(row.get::<_, String>(1)?, "three");
    db.execute_batch("ROLLBACK")?;
    assert_eq!(row.get::<_, String>(2)?, "three!");
    Ok(())
}

#[test]
fn another_connection_changes_the_schema_and_the_row() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-rusqlite-kept-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.db");
    let _ = std::fs::remove_file(&path);
    let a = Connection::open(&path)?;
    a.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    a.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT); INSERT INTO t VALUES (1, 'one'), (2, 'two')")?;
    use_all(&a)?;
    let change = |sql: &'static str| {
        let path = path.clone();
        std::thread::spawn(move || Connection::open(path)?.execute_batch(sql)).join().unwrap()
    };
    change("ALTER TABLE t ADD COLUMN c DEFAULT 'new'")?;
    {
        let mut st = a.prepare_cached(ALL)?;
        let mut rows = st.query([1])?;
        let row = rows.next()?.unwrap();
        assert_eq!(row.get::<_, String>("c")?, "new");
        change("UPDATE t SET b = 'other'")?;
        assert_eq!(row.get::<_, String>("b")?, "one");
    }
    assert_eq!(a.prepare_cached(ALL)?.query_row([1], |r| r.get::<_, String>("b"))?, "other");
    drop(a);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}
