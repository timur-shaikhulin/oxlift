//! Virtual tables by rusqlite 0.44's traits: a cursor shares what it reads
//! with its table, several are open at once, and a module's arguments are text.
#![forbid(unsafe_code)]
#![cfg(feature = "vtab")]

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::{CStr, c_int};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use ::ox_rusqlite::types::ValueRef;
use ::ox_rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexInfo, Inserts, Module, UpdateVTab, Updates, VTab, VTabConnection, VTabCursor, VTabKind, parameter,
};
use ::ox_rusqlite::{Connection, Error, Result};

/// The cursors of a table: open now, and the most at once.
#[derive(Default)]
struct Opened(AtomicI64, AtomicI64);

/// What a module's constructor was called with: the module, the database and
/// the table, then the arguments.
type Calls = Mutex<Vec<Vec<String>>>;

#[derive(Default)]
struct Seen {
    opened: Opened,
    calls: Calls,
}

/// Rows of one column, `NAME=` values given as `rows=1,2,3`. Each cursor reads
/// the rows there were when it started, and names itself.
struct Shared {
    rows: Arc<Mutex<Arc<Vec<i64>>>>,
    seen: Arc<Seen>,
    // (`open` has a shared reference)
    cursors: Cell<i64>,
}

struct Reader {
    from: Arc<Mutex<Arc<Vec<i64>>>>,
    rows: Arc<Vec<i64>>,
    at: usize,
    number: i64,
    seen: Arc<Seen>,
}

impl VTab for Shared {
    type Aux = Arc<Seen>;
    type Cursor<'a>
        = Reader
    where
        Self: 'a;

    fn connect(
        _: &mut VTabConnection<'_>,
        aux: Option<&Self::Aux>,
        module_name: &str,
        database_name: &str,
        table_name: &str,
        args: &[&str],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        let seen = aux.expect("the module's data").clone();
        let call = [module_name, database_name, table_name].iter().chain(args).map(|s| (*s).to_owned()).collect();
        seen.calls.lock().unwrap().push(call);
        let mut rows = Vec::new();
        for arg in args {
            let (name, value) = parameter(arg)?;
            assert!(matches!(name, "rows" | "größe"), "{name}");
            rows.extend(value.split(',').filter_map(|v| v.trim().parse::<i64>().ok()));
        }
        let rows = Arc::new(Mutex::new(Arc::new(rows)));
        Ok((c"CREATE TABLE x(a, cursor HIDDEN)".into(), Shared { rows, seen, cursors: Cell::new(0) }))
    }

    fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
        Ok(true)
    }

    fn open<'a>(&'a self) -> Result<Self::Cursor<'a>> {
        self.cursors.set(self.cursors.get() + 1);
        let now = self.seen.opened.0.fetch_add(1, Relaxed) + 1;
        self.seen.opened.1.fetch_max(now, Relaxed);
        Ok(Reader { from: self.rows.clone(), rows: Arc::default(), at: 0, number: self.cursors.get(), seen: self.seen.clone() })
    }
}

impl CreateVTab for Shared {
    const KIND: VTabKind = VTabKind::Default;
}

impl UpdateVTab for Shared {
    fn delete(&mut self, id: ValueRef<'_>) -> Result<()> {
        let id = id.as_i64()? as usize;
        Arc::make_mut(&mut self.rows.lock().unwrap()).remove(id);
        Ok(())
    }
    fn insert(&mut self, args: &Inserts<'_>) -> Result<i64> {
        let mut rows = self.rows.lock().unwrap();
        Arc::make_mut(&mut rows).push(args.get(2)?);
        Ok(rows.len() as i64 - 1)
    }
    fn update(&mut self, args: &Updates<'_>) -> Result<()> {
        let id = args.get::<i64>(0)? as usize;
        Arc::make_mut(&mut self.rows.lock().unwrap())[id] = args.get(2)?;
        Ok(())
    }
}

impl VTabCursor for Reader {
    fn filter(&mut self, _: c_int, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
        self.rows = self.from.lock().unwrap().clone();
        self.at = 0;
        Ok(())
    }
    fn next(&mut self) -> Result<()> {
        self.at += 1;
        Ok(())
    }
    fn eof(&self) -> bool {
        self.at >= self.rows.len()
    }
    fn column(&self, ctx: &mut Context<'_>, i: c_int) -> Result<()> {
        ctx.set_result(if i == 0 { self.rows[self.at] } else { self.number })
    }
    fn rowid(&self) -> Result<i64> {
        Ok(self.at as i64)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.seen.opened.0.fetch_sub(1, Relaxed);
    }
}

fn shared() -> Result<(Connection, Arc<Seen>)> {
    let c = Connection::open_in_memory()?;
    let seen = Arc::new(Seen::default());
    c.create_module(c"shared", const { &Module::<Shared>::update_module() }, Some(seen.clone()))?;
    Ok((c, seen))
}

/// Several cursors of one table, of one statement and of several, each at its
/// own place; all are closed with their statements.
#[test]
fn several_cursors_of_one_table() -> Result<()> {
    let (c, seen) = shared()?;
    c.execute_batch("CREATE VIRTUAL TABLE v USING shared(rows='1, 2, 3')")?;
    let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0));
    assert_eq!(one("SELECT sum(x.a * 100 + y.a * 10 + z.a) FROM v x, v y, v z")?, 27 * 222);
    assert_eq!(one("SELECT count(DISTINCT x.cursor) + count(DISTINCT y.cursor) FROM v x, v y WHERE x.cursor <> y.cursor")?, 2);
    assert_eq!(seen.opened.1.load(Relaxed), 3);
    assert_eq!(seen.opened.0.load(Relaxed), 0);

    let mut outer = c.prepare("SELECT a FROM v")?;
    let mut rows = outer.query([])?;
    let mut read = Vec::new();
    while let Some(row) = rows.next()? {
        read.push(row.get::<_, i64>(0)?);
        // (a cursor that is open keeps the rows it started with)
        assert_eq!(c.execute("INSERT INTO v(a) VALUES (?1)", [read[read.len() - 1] * 10])?, 1);
        assert_eq!(seen.opened.0.load(Relaxed), 1);
    }
    drop(rows);
    drop(outer);
    assert_eq!(read, [1, 2, 3]);
    assert_eq!(seen.opened.0.load(Relaxed), 0);
    assert_eq!(one("SELECT sum(a) FROM v")?, 66);

    // the table read and written by one statement
    assert_eq!(c.execute("INSERT INTO v(a) SELECT a FROM v", [])?, 6);
    assert_eq!(c.execute("UPDATE v SET a = a + 1", [])?, 12);
    assert_eq!(one("SELECT sum(a) FROM v")?, 2 * 66 + 12);
    assert_eq!(c.execute("DELETE FROM v WHERE rowid = 0", [])?, 1);
    assert_eq!(one("SELECT count(*) FROM v")?, 11);
    c.execute_batch("DROP TABLE v")?;
    assert_eq!(seen.opened.0.load(Relaxed), 0);
    Ok(())
}

/// The names and the arguments come as text, as they are written.
#[test]
fn arguments_are_text() -> Result<()> {
    let (c, seen) = shared()?;
    c.execute_batch("CREATE VIRTUAL TABLE \"täble\" USING shared( rows = \"4,5\" , größe='6 , 7')")?;
    assert_eq!(*seen.calls.lock().unwrap(), [["shared", "main", "täble", "rows = \"4,5\"", "größe='6 , 7'"]]);
    assert_eq!(c.query_row("SELECT sum(a) FROM \"täble\"", [], |r| r.get::<_, i64>(0))?, 22);
    let e = c.execute_batch("CREATE VIRTUAL TABLE temp.w USING shared(no value)").unwrap_err();
    assert_eq!(e.to_string(), "illegal argument: 'no value'");
    assert_eq!(seen.calls.lock().unwrap()[1], ["shared", "temp", "w", "no value"]);
    Ok(())
}

/// An argument that is not UTF-8, which only a schema can have: an error
/// before the module is called, as in rusqlite 0.44 (`args` in
/// src/vtab/mod.rs). The connection goes on, and so does the table once its
/// argument is text again.
#[test]
fn an_argument_that_is_not_utf8() -> Result<()> {
    let (c, seen) = shared()?;
    c.execute_batch("CREATE VIRTUAL TABLE v USING shared(rows=8); CREATE TABLE t AS SELECT 5 AS a")?;
    seen.calls.lock().unwrap().clear();
    let write = |sql: &str| c.execute_batch(&format!("PRAGMA writable_schema=ON; UPDATE sqlite_schema SET sql = {sql} WHERE name = 'v'; PRAGMA writable_schema=RESET"));
    write("CAST('CREATE VIRTUAL TABLE v USING shared(rows=' || CAST(x'ff' AS TEXT) || ')' AS TEXT)")?;
    for _ in 0..2 {
        match c.query_row("SELECT sum(a) FROM v", [], |r| r.get::<_, i64>(0)).unwrap_err() {
            Error::SqliteFailure(e, m) => assert_eq!((e.extended_code.get(), m.as_deref()), (1, Some("invalid utf-8 sequence of 1 bytes from index 5"))),
            e => panic!("{e:?}"),
        }
        assert_eq!(c.query_row("SELECT sum(a) FROM t", [], |r| r.get::<_, i64>(0))?, 5);
    }
    assert!(seen.calls.lock().unwrap().is_empty());
    write("'CREATE VIRTUAL TABLE v USING shared(rows=9)'")?;
    assert_eq!(c.query_row("SELECT sum(a) FROM v", [], |r| r.get::<_, i64>(0))?, 9);
    assert_eq!(*seen.calls.lock().unwrap(), [["shared", "main", "v", "rows=9"]]);
    Ok(())
}
