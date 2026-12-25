//! What SQL makes of the errors of a virtual table's methods: conflict
//! clauses where the table supports them, and a column's error.
#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::ffi::CStr;

use ::ox_rusqlite::types::ValueRef;
use ::ox_rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexInfo, Inserts, Module, UpdateVTab, Updates, VTab, VTabConfig, VTabConnection, VTabCursor, VTabKind,
};
use ::ox_rusqlite::{Connection, Error, Result, ffi};

/// Rows 1 to 5, whose number is the value; writes to an odd one fail.
struct Odd;
struct Rows(i64);

/// An error with this code and a text.
fn fail<T>(code: i32) -> Result<T> {
    Err(Error::SqliteFailure(ffi::Error::new(code), Some(format!("text of {code}"))))
}

impl VTab for Odd {
    type Aux = bool;
    type Cursor = Rows;
    fn connect(db: &mut VTabConnection<'_>, aux: Option<&bool>, _: &[u8], _: &[u8], _: &[u8], _: &[&[u8]]) -> Result<(Cow<'static, CStr>, Odd)> {
        if aux == Some(&true) {
            db.config(VTabConfig::ConstraintSupport)?;
        }
        db.config(VTabConfig::Innocuous)?;
        Ok((c"CREATE TABLE x(a, code HIDDEN)".into(), Odd))
    }
    fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
        Ok(true)
    }
    fn open(&mut self) -> Result<Rows> {
        Ok(Rows(1))
    }
}
impl CreateVTab for Odd {
    const KIND: VTabKind = VTabKind::Default;
}
impl UpdateVTab for Odd {
    fn delete(&mut self, _: ValueRef<'_>) -> Result<()> {
        Ok(())
    }
    fn insert(&mut self, args: &Inserts<'_>) -> Result<i64> {
        let a: i64 = args.get(2)?;
        if a % 2 == 1 { fail(19) } else { Ok(a) }
    }
    fn update(&mut self, args: &Updates<'_>) -> Result<()> {
        let id: i64 = args.get(0)?;
        if id % 2 == 1 { fail(19) } else { Ok(()) }
    }
}
impl VTabCursor for Rows {
    fn filter(&mut self, _: i32, _: Option<&str>, _: &Filters<'_>) -> Result<()> {
        self.0 = 1;
        Ok(())
    }
    fn next(&mut self) -> Result<()> {
        self.0 += 1;
        Ok(())
    }
    fn eof(&self) -> bool {
        self.0 > 5
    }
    fn column(&self, ctx: &mut Context<'_>, i: i32) -> Result<()> {
        match (i, self.0) {
            (0, n) => ctx.set_result(&n),
            _ if ctx.no_change() => Ok(()),
            (_, 1) => fail(19),
            (_, 2) => fail(18),
            // (a value set before the error)
            (_, 4 | 5) => {
                ctx.set_result(&"already set")?;
                fail(if self.0 == 4 { 18 } else { 7 })
            }
            _ => Err(Error::SqliteFailure(ffi::Error::new(19), None)),
        }
    }
    fn rowid(&self) -> Result<i64> {
        Ok(self.0)
    }
}

fn table(supports: bool) -> Result<Connection> {
    let c = Connection::open_in_memory()?;
    c.create_module(c"odd", const { &Module::<Odd>::update_module() }, Some(supports))?;
    c.execute_batch("CREATE VIRTUAL TABLE v USING odd")?;
    Ok(c)
}

fn code(e: &Error) -> (i32, &str) {
    match e {
        Error::SqliteFailure(e, m) => (e.extended_code, m.as_deref().unwrap_or_default()),
        e => panic!("{e:?}"),
    }
}

/// OR IGNORE goes on after a row the table refuses, if the table said that it
/// supports it.
#[test]
fn a_table_that_supports_conflict_clauses() -> Result<()> {
    let c = table(true)?;
    c.execute("INSERT OR IGNORE INTO v(a) VALUES(1), (2)", [])?;
    c.execute("UPDATE OR IGNORE v SET a = 7", [])?;
    assert_eq!(code(&c.execute("INSERT INTO v(a) VALUES(1)", []).unwrap_err()), (19, "text of 19"));

    let c = table(false)?;
    assert_eq!(code(&c.execute("INSERT OR IGNORE INTO v(a) VALUES(1), (2)", []).unwrap_err()), (19, "text of 19"));
    Ok(())
}

/// A column's error: its text makes it a plain error, as in rusqlite; without
/// a text it keeps its code, and the library's own texts keep theirs.
#[test]
fn the_error_of_a_column() -> Result<()> {
    let c = table(true)?;
    let at = |row: i64| c.query_row("SELECT code FROM v WHERE a = ?", [row], |_| Ok(())).unwrap_err();
    assert_eq!(code(&at(1)), (1, "text of 19"));
    assert_eq!(code(&at(2)), (18, "string or blob too big"));
    assert_eq!(code(&at(3)), (19, "constraint failed"));
    assert_eq!(code(&at(4)), (18, "string or blob too big"));
    assert_eq!(code(&at(5)), (7, "out of memory"));
    Ok(())
}

/// Cursors of one table that run at the same time end each for itself, also
/// after one that was left before its end.
#[test]
fn cursors_end_each_for_itself() -> Result<()> {
    let c = table(false)?;
    let sums = |sql: &str| c.query_row(sql, [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)));
    assert_eq!(sums("SELECT count(*), sum(x.a * y.a) FROM v x, v y")?, (25, 225));
    assert_eq!(sums("SELECT count(*), sum(x.a) FROM v x WHERE EXISTS (SELECT 1 FROM v y WHERE y.a = x.a - 3)")?, (2, 9));

    let mut half = c.prepare("SELECT a FROM v")?;
    let mut rows = half.query([])?;
    for expected in 1..=5 {
        assert_eq!(rows.next()?.expect("a row").get::<_, i64>(0)?, expected);
        assert_eq!(sums("SELECT count(*), sum(a) FROM v")?, (5, 15));
        assert_eq!(c.query_row("SELECT a FROM v", [], |r| r.get::<_, i64>(0))?, 1);
    }
    assert!(rows.next()?.is_none());
    Ok(())
}
