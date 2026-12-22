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
