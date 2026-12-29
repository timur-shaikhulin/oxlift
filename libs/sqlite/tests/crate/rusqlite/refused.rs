//! A connection to a file starts with little memory: a statement that needs more is
//! refused and leaves everything as it was, and all others give the answers they
//! give with more memory from the start.
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::types::Value;
use ::ox_rusqlite::{Connection, Error, Result};
use std::path::{Path, PathBuf};

const NOMEM: i32 = 7;

fn code(e: &Error) -> i32 {
    match e {
        Error::SqliteFailure(e, _) => e.extended_code.get(),
        Error::SqlInputError { error, .. } => error.extended_code.get(),
        _ => -1,
    }
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ox-refused-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn remove(p: &Path) {
    for end in ["", "-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(format!("{}{end}", p.display()));
    }
}

/// Every row of `sql`, or its error, and what the connection says after it.
fn answer(c: &Connection, sql: &str) -> (Result<String, i32>, String) {
    let all = || -> Result<String> {
        let mut s = c.prepare(sql)?;
        let n = s.column_count();
        let (mut rows, mut out) = (s.query([])?, String::new());
        while let Some(r) = rows.next()? {
            for i in 0..n {
                out += &format!("{:.60}|", match r.get::<_, Value>(i)? {
                    Value::Text(t) => t,
                    v => format!("{v:?}"),
                });
            }
        }
        Ok(out)
    };
    let r = all().map_err(|e| code(&e));
    (r, format!("{} {} {} {}", c.changes(), c.total_changes(), c.last_insert_rowid(), c.is_autocommit()))
}

const TABLES: [(&str, &str); 6] = [("a", "id || '-' || n || '-' || length(b)"), ("u", "k || w || length(v)"), ("l", "x || '-' || c"), ("w", "k || length(b)"), ("f", "length(t)"), ("tt", "length(x)")];

fn content(c: &Connection) -> String {
    TABLES.map(|(t, row)| answer(c, &format!("SELECT count(*), sum(length(q)), max(q), min(q) FROM (SELECT {row} q FROM {t})")).0.unwrap()).join("; ")
}

/// Statements at random, some of which need more memory than there is, on a
/// connection that starts with little and one that had more before: the same
/// answers and counts; or the first is told that there was none, and has all the
/// rows that it had, or those of the last commit where its transaction is gone.
#[test]
fn a_connection_with_little_memory_is_one_with_much() {
    let runs = std::env::var("OX_REFUSED_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(2u64);
    let first = std::env::var("OX_REFUSED_SEED").ok().and_then(|n| n.parse().ok()).unwrap_or(1u64);
    let d = dir("same");
    let mut refused = 0;
    for seed in first..first + runs {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rnd = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) % n
        };
        let paths = [0, 1].map(|k| d.join(format!("{k}.db")));
        paths.iter().for_each(|p| remove(p));
        let mode = ["WAL", "DELETE", "TRUNCATE"][rnd(3) as usize];
        let [small, large] = [0, 1].map(|k| {
            let c = Connection::open(&paths[k]).unwrap();
            // (a query that needs much, whose rows are then given back)
            while k == 1 && c.query_row("SELECT zeroblob(900000000)", [], |r| r.get::<_, Vec<u8>>(0)).is_err() {}
            for sql in [
                &format!("PRAGMA journal_mode = {mode}"),
                "PRAGMA synchronous = OFF",
                "PRAGMA cache_size = -4000000",
                "CREATE TABLE a(id INTEGER PRIMARY KEY, n, b)",
                "CREATE TABLE u(k TEXT, v, w UNIQUE)",
                "CREATE TABLE l(x, c)",
                "CREATE TABLE w(k PRIMARY KEY, b) WITHOUT ROWID",
                "CREATE VIRTUAL TABLE f USING fts5(t)",
                "CREATE TRIGGER t1 AFTER INSERT ON u BEGIN INSERT INTO l VALUES (new.rowid, changes()); END",
                "CREATE TRIGGER t2 AFTER DELETE ON a WHEN old.id % 5 = 0 BEGIN UPDATE l SET c = c + 1 WHERE rowid = 1; END",
                "CREATE TEMP TABLE tt(x)",
            ] {
                answer(&c, sql).0.unwrap();
            }
            c
        });
        let heavy = 1 + rnd(4);
        let (mut before, mut committed) = (content(&small), content(&small));
        for k in 0..7 {
            let (many, size) = if k == heavy { (140 + rnd(110), 1 << 20) } else { (1 + rnd(5), 100_000) };
            let bytes = many << 20;
            let i = |n: u64| format!("WITH RECURSIVE i(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM i WHERE x < {n})");
            let sql = match if k == 0 { 0 } else { rnd(17) } {
                0 => format!("{} INSERT INTO a(n, b) SELECT x, zeroblob(1000000) FROM i", i(if k == 0 { 20 + rnd(90) } else { many })),
                1 => format!("INSERT INTO a(n, b) VALUES (changes(), zeroblob({bytes}))"),
                2 => format!("INSERT INTO a(n, b) VALUES (last_insert_rowid(), zeroblob({bytes}))"),
                3 => format!("INSERT INTO a(n, b) VALUES (total_changes(), zeroblob({bytes}))"),
                4 => format!("{} INSERT INTO u SELECT x, zeroblob({size}), {k} * 1000 + x FROM i", i(many)),
                5 => format!("{} INSERT INTO u SELECT x, zeroblob({size}), x FROM i WHERE 1 ON CONFLICT(w) DO UPDATE SET k = k + 1, v = zeroblob({size} + 1)", i(many)),
                6 => format!("{} INSERT OR REPLACE INTO w SELECT x, zeroblob({size}) FROM i", i(many)),
                7 => format!("{} INSERT INTO f SELECT printf('w%d ', x) || replace(hex(zeroblob({size} / 8)), '00', 'q{k} ') FROM i", i(1 + many / 6)),
                8 => format!("UPDATE a SET b = zeroblob({size} + 7), n = n + 1 WHERE id % {} = 1", 2 + rnd(9)),
                9 => format!("DELETE FROM a WHERE id % {} = 0", 3 + rnd(9)),
                10 => format!("SELECT count(*), max(length(b)) FROM (SELECT n, b FROM a ORDER BY b, n LIMIT {})", 100 + many),
                11 => format!("INSERT INTO a(n, b) VALUES ({k}, zeroblob({bytes})) RETURNING id"),
                12 => format!("{} INSERT INTO tt SELECT zeroblob({size}) FROM i", i(many)),
                13 => format!("CREATE TABLE c{k} AS SELECT * FROM a LIMIT {many}"),
                _ => ["BEGIN", "COMMIT", "SAVEPOINT s", "ROLLBACK TO s", "RELEASE s", "ROLLBACK"][rnd(6) as usize].to_owned(),
            };
            let (a, b) = (answer(&small, &sql), answer(&large, &sql));
            let what = format!("seed {seed}, {mode}, {sql:.200}: {:?}, {:?}", (&a.0, &a.1), (&b.0, &b.1));
            let now = content(&small);
            if a.0 == Err(NOMEM) && a != b {
                refused += 1;
                assert!(now == if small.is_autocommit() { &committed[..] } else { &before[..] }, "{what}\n{before}\n{committed}\n{now}");
                break;
            }
            assert_eq!(a, b, "{what}");
            assert_eq!(now, content(&large), "{what}");
            before = now;
            if small.is_autocommit() {
                committed = before.clone();
            }
        }
        if !small.is_autocommit() {
            small.execute_batch("ROLLBACK").unwrap();
        }
        answer(&small, "INSERT INTO f(f) VALUES ('integrity-check')").0.unwrap();
        assert!(answer(&small, "PRAGMA integrity_check").0.unwrap().starts_with("ok"), "seed {seed}");
    }
    assert!(refused > 0 || cfg!(windows) || runs < 9);
    if runs > 2 {
        println!("{refused} of {runs} runs ended with a refusal");
    }
    let _ = std::fs::remove_dir_all(&d);
}
