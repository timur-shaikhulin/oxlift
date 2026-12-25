//! Ordinary SQL runs on a small thread stack, in a debug build too
//! (ox-sqlite#67): a test's thread has 2 MB, a program's main thread on
//! Windows 1 MB.
//!
//! "has overflowed its stack" and an abort here: the frames of a debug build
//! have grown. (Release frames are small, so only a debug build tests
//! this: safe_ext's feature_matrix and core/platform_gates.py make one.)
//! `bt` in gdb at the overflow shows the calls; a function's frame is what its
//! first instructions take from the stack pointer (`objdump -d`; `sub`
//! from rsp or r11 on x86-64). The usual cause is a small function marked
//! `#[inline(always)]`: a debug build gives each inlined copy stack of its
//! own (lang/c/crt/src/lib.rs, at the top). The statements below took 226 KB
//! at most on x86-64 Linux when this was written, 5.5 MB before the fix.
//!
//! In a release build SQL as deep as SQLite's limits allow fits a thread's 2 MB
//! too: it took 640 KB at most on x86-64 Linux. Not so LIKE and GLOB, which call
//! themselves for each `%` or `*`, 240 bytes each time: a pattern may be 50,000
//! bytes long (SQLITE_LIMIT_LIKE_PATTERN_LENGTH), and one of 24,000 wildcards
//! took 5.6 MB (SQLite's C 2.7 MB). Here they have 4,000.
#![forbid(unsafe_code)]

use ::ox_rusqlite::fallible_iterator::FallibleIterator;
use ::ox_rusqlite::{Batch, Connection};

const STACK: usize = 512 << 10;

const SQL: &str = "
SELECT 1;
CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT);
CREATE INDEX i ON t(b);
CREATE TABLE u(a REFERENCES t, v REAL);
CREATE TABLE l(a);
CREATE TRIGGER tr AFTER INSERT ON u BEGIN INSERT INTO l VALUES(new.a); END;
INSERT INTO t VALUES(1, 'x'), (2, 'y');
INSERT INTO u VALUES(1, 2.5), (1, 3.5), (2, 1.0);
UPDATE t SET b = 'z' WHERE a = 2;
DELETE FROM l WHERE a = 2;
SELECT t.b, count(*), sum(v) s FROM t JOIN u ON u.a = t.a GROUP BY t.b HAVING s > 0 ORDER BY s DESC;
SELECT a, sum(v) OVER (ORDER BY v) FROM u;
SELECT * FROM (SELECT * FROM (SELECT * FROM (SELECT * FROM (SELECT * FROM (SELECT * FROM
  (SELECT * FROM (SELECT * FROM (SELECT * FROM (SELECT * FROM (SELECT 1))))))))));
WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 100) SELECT sum(x) FROM c;
CREATE VIRTUAL TABLE f USING fts5(x);
INSERT INTO f VALUES('hello world');
SELECT * FROM f WHERE f MATCH 'hello OR wor*' ORDER BY rank;
ALTER TABLE t RENAME COLUMN b TO c;
ALTER TABLE t ADD COLUMN d;
ALTER TABLE t DROP COLUMN d;
VACUUM";

#[test]
fn ordinary_sql_on_a_small_stack() {
    let run = || {
        let db = Connection::open_in_memory().unwrap();
        let mut batch = Batch::new(&db, SQL);
        let mut n = 0;
        while let Some(mut st) = batch.next().unwrap() {
            let mut rows = st.query([]).unwrap();
            while rows.next().unwrap().is_some() {}
            n += 1;
        }
        assert_eq!(n, 21);
    };
    std::thread::Builder::new().stack_size(STACK).spawn(run).unwrap().join().unwrap();
}

/// `SQL` nested up to a limit of SQLite's (an expression 1,000 deep, 500
/// SELECTs in a compound one, 1,000 triggers in one another), each on a thread
/// that has the case's name: the message of an overflow gives it.
#[cfg(not(debug_assertions))]
#[test]
fn sql_at_the_limits_on_a_threads_stack() {
    // (`n` times `open`, `middle`, `n` times `close`)
    let nest = |n: usize, open: &str, middle: &str, close: &str| open.repeat(n) + middle + &close.repeat(n);
    let select = |sql: String| format!("SELECT {sql}");
    let views: String = (1..200).map(|i| format!("CREATE VIEW v{i} AS SELECT a FROM v{} WHERE a > {i};", i - 1)).collect();
    let ors: String = (0..990).map(|i| format!(" OR (a = {i} AND b = 1)")).collect();
    let wildcards = 4_000;
    let long = |what: &str| format!("replace(hex(zeroblob({wildcards})), '00', '{what}')");
    // (name, what comes first, the query, its value)
    let cases = [
        ("additions", String::new(), select(nest(998, "", "1", "+1")), 999),
        ("AND", String::new(), select(nest(990, "", "1", " AND 1=1")), 1),
        ("OR of columns", "CREATE TABLE t(a, b); CREATE INDEX i ON t(a)".into(), format!("SELECT count(*) FROM t WHERE a = 0{ors}"), 0),
        ("parentheses", String::new(), select(nest(900, "(", "1", ")")), 1),
        ("NOT", String::new(), select(nest(900, "NOT ", "1", "")), 1),
        ("minus", String::new(), select(nest(450, "-(", "1", ")")), 1),
        ("CASE", String::new(), select(nest(300, "CASE WHEN 1 THEN ", "1", " END")), 1),
        ("functions", String::new(), select(nest(450, "abs(", "1", ")")), 1),
        ("scalar subqueries", String::new(), select(nest(42, "(SELECT ", "1", ")")), 1),
        ("EXISTS", String::new(), select(nest(42, "EXISTS(SELECT ", "1", ")")), 1),
        ("subqueries in FROM", String::new(), nest(120, "SELECT * FROM (", "SELECT 1", ")"), 1),
        ("UNION ALL", String::new(), nest(499, "", "SELECT 1", " UNION ALL SELECT 1"), 1),
        ("EXCEPT", String::new(), nest(499, "", "SELECT 1", " EXCEPT SELECT 2"), 1),
        ("views", format!("CREATE TABLE t(a); CREATE VIEW v0 AS SELECT a FROM t;{views}"), "SELECT count(*) FROM v199".into(), 0),
        ("json", String::new(), format!("SELECT length(json('{}'))", nest(1000, "[", "", "]")), 2000),
        ("jsonb", String::new(), format!("SELECT length(json(jsonb('{}')))", nest(999, "{\"a\":", "1", "}")), 5995),
        (
            "json_patch",
            String::new(),
            format!("SELECT length(json_patch('{}', '{}'))", nest(990, "{\"a\":", "1", "}"), nest(990, "{\"a\":", "2", "}")),
            5941,
        ),
        ("json_tree", String::new(), format!("SELECT count(*) FROM json_tree('{}')", nest(990, "[", "", "]")), 990),
        (
            "triggers",
            "PRAGMA recursive_triggers = ON; CREATE TABLE t(a);
             CREATE TRIGGER r AFTER INSERT ON t WHEN new.a < 990 BEGIN INSERT INTO t VALUES (new.a + 1); END;
             INSERT INTO t VALUES (1)"
                .into(),
            "SELECT count(*) FROM t".into(),
            990,
        ),
        (
            "fts5",
            "CREATE VIRTUAL TABLE f USING fts5(x); INSERT INTO f VALUES ('a b')".into(),
            format!("SELECT count(*) FROM f('{}')", nest(97, "(", "a", ")")),
            1,
        ),
        (
            "joins",
            "CREATE TABLE t(a)".into(),
            format!("SELECT count(*) FROM t{}", " NATURAL JOIN (SELECT a FROM t)".repeat(63)),
            0,
        ),
        ("LIKE", String::new(), format!("SELECT {} LIKE {} || 'b'", long("aa"), long("%a")), 0),
        ("GLOB", String::new(), format!("SELECT {} GLOB {} || 'b'", long("aa"), long("*a")), 0),
    ];
    for (name, first, query, value) in cases {
        let run = move || {
            let db = Connection::open_in_memory().unwrap();
            db.execute_batch(&first).unwrap();
            assert_eq!(db.query_row(&query, [], |r| r.get::<_, i64>(0)).unwrap(), value, "{name}");
        };
        std::thread::Builder::new().name(name.into()).stack_size(2 << 20).spawn(run).unwrap().join().unwrap();
    }
}
