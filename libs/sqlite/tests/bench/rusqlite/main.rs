//! A Rust application's SQLite work through rusqlite, timed per phase
//!: the same program on rusqlite's bundled C build and on
//! ox-rusqlite. Data are
//! generated deterministically; each phase prints a checksum of its results,
//! so both builds are seen to do the same work. Output, one line a phase:
//! `phase<TAB>seconds<TAB>checksum`.
use rusqlite::{Connection, params};
use std::time::Instant;

const ROWS: i64 = 200_000;
const LOOKUPS: i64 = 50_000;
const DOCS: i64 = 20_000;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn word(&mut self) -> String {
        const SYL: [&str; 16] = ["ka", "lo", "mi", "ne", "ru", "sa", "to", "vi", "zo", "pe", "qu", "ha", "ji", "fu", "de", "bo"];
        (0..2 + self.next() % 3).map(|_| SYL[(self.next() % 16) as usize]).collect()
    }
}

fn phase(name: &str, f: impl FnOnce() -> rusqlite::Result<i64>) {
    let t = Instant::now();
    let sum = f().expect(name);
    println!("{name}\t{:.4}\t{sum}", t.elapsed().as_secs_f64());
}

fn main() -> rusqlite::Result<()> {
    let path = std::env::args().nth(1).expect("usage: bench DBFILE");
    let _ = std::fs::remove_file(&path);
    for ext in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path}{ext}"));
    }
    let db = Connection::open(&path)?;
    db.pragma_update(None, "journal_mode", "wal")?;
    db.pragma_update(None, "synchronous", "normal")?;
    db.execute_batch(
        "CREATE TABLE item(id INTEGER PRIMARY KEY, name TEXT, price REAL, qty INTEGER, tags TEXT);
         CREATE VIRTUAL TABLE doc USING fts5(title, body);",
    )?;
    let mut rng = Lcg(42);
    phase("insert", || {
        let tx = db.unchecked_transaction()?;
        {
            let mut st = tx.prepare_cached("INSERT INTO item(name, price, qty, tags) VALUES (?1, ?2, ?3, ?4)")?;
            for i in 0..ROWS {
                let name = format!("{}-{}", rng.word(), i % 5000);
                let tags = format!(r#"{{"color":"{}","size":{},"new":{}}}"#, rng.word(), rng.next() % 50, i % 3 == 0);
                st.execute(params![name, (rng.next() % 100_000) as f64 / 100.0, (rng.next() % 1000) as i64, tags])?;
            }
        }
        tx.commit()?;
        db.query_row("SELECT count(*) FROM item", [], |r| r.get(0))
    });
    phase("index", || {
        db.execute_batch("CREATE INDEX item_name ON item(name); CREATE INDEX item_price ON item(price);")?;
        db.query_row("SELECT count(*) FROM item WHERE price < 100", [], |r| r.get(0))
    });
    phase("lookup", || {
        let mut st = db.prepare_cached("SELECT id, qty FROM item WHERE name = ?1")?;
        let mut sum = 0i64;
        let mut rng = Lcg(7);
        for i in 0..LOOKUPS {
            let name = format!("{}-{}", rng.word(), i % 5000);
            let mut rows = st.query([name])?;
            while let Some(r) = rows.next()? {
                sum += r.get::<_, i64>(0)? + r.get::<_, i64>(1)?;
            }
        }
        Ok(sum)
    });
    phase("aggregate", || {
        let mut st = db.prepare(
            "SELECT substr(name, 1, 2) AS k, count(*), sum(qty), avg(price) FROM item GROUP BY k ORDER BY k",
        )?;
        let mut sum = 0i64;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            sum += r.get::<_, i64>(1)? * 3 + r.get::<_, i64>(2)? + r.get::<_, f64>(3)? as i64;
        }
        Ok(sum)
    });
    phase("json", || {
        db.query_row(
            "SELECT sum(json_extract(tags, '$.size')) + count(*) FROM item
             WHERE json_extract(tags, '$.new') AND json_extract(tags, '$.color') LIKE 'k%'",
            [],
            |r| r.get(0),
        )
    });
    phase("update", || {
        let tx = db.unchecked_transaction()?;
        let n = tx.execute("UPDATE item SET qty = qty + 1, price = price * 1.01 WHERE id % 4 = 0", [])?;
        tx.execute("DELETE FROM item WHERE id % 10 = 0", [])?;
        tx.commit()?;
        Ok(n as i64)
    });
    phase("fts", || {
        let tx = db.unchecked_transaction()?;
        {
            let mut st = tx.prepare_cached("INSERT INTO doc(title, body) VALUES (?1, ?2)")?;
            let mut rng = Lcg(99);
            for _ in 0..DOCS {
                let title: Vec<String> = (0..4).map(|_| rng.word()).collect();
                let body: Vec<String> = (0..60).map(|_| rng.word()).collect();
                st.execute(params![title.join(" "), body.join(" ")])?;
            }
        }
        tx.commit()?;
        let mut st = db.prepare_cached("SELECT count(*) FROM doc WHERE doc MATCH ?1")?;
        let mut sum = 0i64;
        let mut rng = Lcg(5);
        for _ in 0..2000 {
            let q = format!("{} AND {}", rng.word(), rng.word());
            sum += st.query_row([q], |r| r.get::<_, i64>(0))?;
        }
        Ok(sum)
    });
    phase("integrity", || {
        let ok: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        Ok((ok == "ok") as i64)
    });
    Ok(())
}
