//! Long scripts (ox-sqlite issue 131): the library is given one statement of
//! them at a time, and what it answers is what it says of the whole script.
#![forbid(unsafe_code)]

use ::ox_rusqlite::fallible_iterator::FallibleIterator;
use ::ox_rusqlite::{Batch, Connection, Error, Result};

/// A comment that makes a script a long one.
fn filler() -> String {
    format!("-- {}\n", "x;'".repeat(20_000))
}

/// The library copies what it is given, so a script given whole for each
/// statement takes a time that grows with its square. Seen by the memory: the
/// script does not fit in what the library may use, each statement does.
#[test]
fn a_statement_is_given_without_the_rest() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE t(a, b); INSERT INTO t VALUES (0, ''); PRAGMA hard_heap_limit = 1000000")?;
    let script: String = (0..8_000).map(|i| format!("UPDATE t SET a = a + {i}, b = 'text; {i:200}';\n")).collect();
    assert!(script.len() > 1_600_000);
    db.execute_batch(&script)?;
    assert_eq!(db.query_row("SELECT a, length(b) FROM t", [], |r| Ok((r.get(0)?, r.get(1)?)))?, (31_996_000, 206));
    Ok(())
}

/// The words that may begin a statement which a `;` does not end make no
/// difference in other statements, nor does a trigger to what follows it
/// (ox-sqlite issue 176).
#[test]
fn a_statement_with_the_word_trigger_is_given_without_the_rest() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE trigger_log(a, b); INSERT INTO trigger_log VALUES (0, ''); PRAGMA hard_heap_limit = 1000000")?;
    let trigger = "CREATE TRIGGER IF NOT EXISTS trigger_1 AFTER DELETE ON trigger_log BEGIN SELECT 1; SELECT CASE 1 WHEN 1 THEN 2 END; END;\n";
    let update = |i| format!("UPDATE trigger_log AS virtual SET a = a + {i}, b = 'text; {i:200}';\n");
    let script: String = (0..8_000).map(|i| if i % 100 == 0 { trigger.to_owned() } else { update(i) }).collect();
    assert!(script.len() > 1_600_000);
    db.execute_batch(&script)?;
    assert_eq!(db.query_row("SELECT a, length(b) FROM trigger_log", [], |r| Ok((r.get(0)?, r.get(1)?)))?, (31_680_000, 206));
    Ok(())
}

/// Every `;` that does not end a statement.
#[test]
fn statements_end_where_the_library_ends_them() -> Result<()> {
    let statements = [
        "CREATE TABLE t(a, b DEFAULT ';', \"c;\"\"d\", [e;f], `g;h`);",
        ";; /* ; */ ; -- ;\n INSERT INTO t(a) VALUES ('it''s; ''');",
        "INSERT /* ; ' */ INTO t(a) VALUES (x'3b' -- ; \"\n);",
        "CREATE TRIGGER r AFTER INSERT ON t BEGIN UPDATE t SET b = ';' WHERE a = 1; DELETE FROM t WHERE a = 2; END;",
        "CREATE TEMP TRIGGER q AFTER DELETE ON t BEGIN SELECT 1; SELECT 2; END;",
        "\u{feff}/**/ \u{feff}create/**/trigger s AFTER INSERT ON t BEGIN SELECT CASE 1 WHEN 1 THEN 2 END; SELECT 'x' end; /*;*/ -- ;\n \u{feff}eNd /**/ ;",
        "CREATE TRIGGER end AFTER INSERT ON t BEGIN SELECT 1 AS [end;], 2 AS \"; END;\", ';' AS end; SELECT end FROM (SELECT 1 AS end); END;",
        "EXPLAIN CREATE TRIGGER e AFTER INSERT ON t BEGIN SELECT 1; END;",
        "EXPLAIN QUERY PLAN CREATE TRIGGER e AFTER INSERT ON t BEGIN SELECT 1; END;",
        "CREATE TRIGGER e AFTER INSERT ON t BEGIN SELECT 1; END SELECT 2; END;",
        "CREATE TABLE trigger(end, virtual);",
        "INSERT INTO trigger(end) VALUES (1);",
        "SELECT virtual, end AS trigger$ FROM trigger;",
        "INSERT INTO t(a) VALUES (1), (2);",
        "SELECT $a(;), ?4;",
        "SELECT @b(;);",
        "SELECT :c(;);",
        "SELECT #d(;);",
        "EXPLAIN SELECT 1;",
        "SELECT 4/2*3, 5- -1, '{\"k\":[1;2]}' ->> '$.k';",
    ];
    let db = Connection::open_in_memory()?;
    let short = Connection::open_in_memory()?;
    let script = statements.concat() + &filler() + "SELECT 'the last'";
    let mut batch = Batch::new(&db, &script);
    for sql in statements {
        // (what the library says of the statement alone)
        let alone = short.prepare(sql).map(|mut s| s.raw_query().next().map(|_| ()).err());
        let here = batch.next().map(|s| s.map(|mut s| s.raw_query().next().map(|_| ()).err()));
        match (alone, here) {
            (Ok(alone), Ok(Some(here))) => assert_eq!(here, alone, "{sql}"),
            (Err(Error::SqlInputError { msg, offset, .. }), Err(Error::SqlInputError { msg: m, offset: o, sql: s, .. })) => {
                // (the error has the whole rest of the script)
                assert_eq!((m, o), (msg, offset), "{sql}");
                assert!(s.starts_with(sql) && s.ends_with("'the last'"), "{sql}");
                let after = script.find(sql).unwrap() + sql.len();
                batch = Batch::new(&db, &script[after..]);
            }
            (alone, here) => panic!("{sql}: {:?}, {:?}", alone.err(), here.map(|_| ()).err()),
        }
    }
    assert_eq!(batch.next()?.unwrap().query_row([], |r| r.get::<_, String>(0))?, "the last");
    assert!(batch.next()?.is_none());
    let rows = "SELECT group_concat(quote(a) || quote(b), ' ') FROM t";
    let row = |db: &Connection| db.query_row(rows, [], |r| r.get::<_, String>(0));
    assert_eq!(row(&db)?, row(&short)?);
    // (one before a statement ends none)
    let one = db.prepare(&(";/**/; SELECT 1;".to_owned() + &filler()))?.query_row([], |r| r.get::<_, i64>(0))?;
    assert_eq!(one, 1);
    Ok(())
}

/// A module's arguments can have a `;`: FTS5 refuses it itself.
#[test]
fn a_modules_arguments() {
    let db = Connection::open_in_memory().unwrap();
    let e = db.execute_batch(&("CREATE VIRTUAL TABLE v USING fts5(a; b);".to_owned() + &filler())).unwrap_err();
    assert_eq!(e.to_string(), "parse error in \"a; b\"");
}

/// An error is of the whole script that is left.
#[test]
fn errors_of_a_long_script() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let rest = "SELECT 1, nowhere; ".to_owned() + &filler();
    let Err(Error::SqlInputError { msg, sql, offset, .. }) = db.execute_batch(&("SELECT 2;".to_owned() + &rest)) else {
        panic!("no error of the input");
    };
    assert_eq!((&*msg, offset), ("no such column: nowhere", 10));
    assert!(sql == rest);
    Ok(())
}

/// A script longer than a statement may be is refused from its start.
#[cfg(feature = "limits")]
#[test]
fn a_script_over_the_limit() -> Result<()> {
    use ::ox_rusqlite::{ErrorCode, limits::Limit};
    let db = Connection::open_in_memory()?;
    db.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, 30_000)?;
    let e = db.execute_batch(&("CREATE TABLE t(a);".to_owned() + &filler())).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::TooBig));
    assert!(!db.table_exists(None, "t")?);
    Ok(())
}
