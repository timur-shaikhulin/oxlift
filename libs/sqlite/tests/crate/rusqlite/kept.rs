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
