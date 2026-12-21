//! A virtual table in safe Rust through Level 1 (`capi`): C's
//! `sqlite3_module` is a struct of closures the library calls; the table
//! and cursor structs are the library's allocations, their fields read and
//! written through their views; `sqlite3_index_info` likewise. Safe code
//! only.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;
use std::collections::HashMap;
use std::ffi::CStr;
use std::sync::{Arc, Mutex};

const OK: i32 = SQLITE_OK;

fn open(l: &mut Library) -> Handle<sqlite3> {
    l.sqlite3_open(c":memory:").expect("a connection")
}

fn rows(l: &mut Library, db: Handle<sqlite3>, sql: &CStr) -> Vec<Vec<Option<String>>> {
    let out = Arc::new(Mutex::new(Vec::new()));
    let o = out.clone();
    let rc = l.sqlite3_exec(
        db,
        sql,
        Some(Box::new(move |_l: &mut Library, v: &[Option<&CStr>], _n: &[Option<&CStr>]| {
            o.lock().unwrap().push(v.iter().map(|x| x.map(|s| s.to_str().unwrap().to_owned())).collect());
            0
        })),
    );
    assert_eq!(rc, Ok(()), "{sql:?}");
    Arc::try_unwrap(out).unwrap().into_inner().unwrap()
}

/// `series(N)`: the numbers 1 to N; its state in Rust, by table and cursor.
fn series_module(calls: Arc<Mutex<Vec<&'static str>>>) -> sqlite3_module {
    let tables: Arc<Mutex<HashMap<Handle<sqlite3_vtab>, i64>>> = Default::default();
    let cursors: Arc<Mutex<HashMap<Handle<sqlite3_vtab_cursor>, (i64, i64)>>> = Default::default();
    let connect = {
        let tables = tables.clone();
        move |l: &mut Library, db: Option<Handle<sqlite3>>, args: &[Option<&CStr>], vt: &mut Option<Handle<sqlite3_vtab>>, err: &mut Option<std::ffi::CString>| -> i32 {
            // args: module, database, table, then the arguments
            let Some(n) = args.get(3).and_then(|a| a.and_then(|s| s.to_str().ok()?.trim().parse::<i64>().ok())) else {
                *err = Some(c"series: one number, please".to_owned());
                return SQLITE_ERROR;
            };
            if let Err(e) = l.sqlite3_declare_vtab(db.unwrap(), c"CREATE TABLE x(value INTEGER)") {
                return e.code;
            }
            *vt = l.alloc_record::<sqlite3_vtab>();
            tables.lock().unwrap().insert(vt.unwrap(), n);
            OK
        }
    };
    let c1 = calls.clone();
    let cursors_open = cursors.clone();
    let cursors_filter = cursors.clone();
    let cursors_next = cursors.clone();
    let cursors_eof = cursors.clone();
    let cursors_col = cursors.clone();
    let cursors_rowid = cursors.clone();
    let cursors_close = cursors.clone();
    let tables_open = tables.clone();
    let tables_gone = tables.clone();
    sqlite3_module {
        iVersion: 1,
        xCreate: Some(Arc::new(connect.clone())),
        xConnect: Some(Arc::new(connect)),
        xBestIndex: Some(Arc::new(move |l: &mut Library, _vt: Option<Handle<sqlite3_vtab>>, info: Option<Handle<sqlite3_index_info>>| {
            c1.lock().unwrap().push("best_index");
            let info = info.unwrap();
            let n = l.view(info).nConstraint();
            assert!(n >= 0);
            let mut v = l.view_mut(info);
            v.set_estimatedCost(10.0);
            v.set_estimatedRows(10);
            OK
        })),
        xDisconnect: Some(Arc::new({
            let t = tables_gone.clone();
            move |l: &mut Library, vt: Option<Handle<sqlite3_vtab>>| {
                t.lock().unwrap().remove(&vt.unwrap());
                l.free_record(vt.unwrap());
                OK
            }
        })),
        xDestroy: Some(Arc::new(move |l: &mut Library, vt: Option<Handle<sqlite3_vtab>>| {
            tables_gone.lock().unwrap().remove(&vt.unwrap());
            l.free_record(vt.unwrap());
            OK
        })),
        xOpen: Some(Arc::new(move |l: &mut Library, vt: Option<Handle<sqlite3_vtab>>, cur: &mut Option<Handle<sqlite3_vtab_cursor>>| {
            let n = tables_open.lock().unwrap()[&vt.unwrap()];
            *cur = l.alloc_record::<sqlite3_vtab_cursor>();
            cursors_open.lock().unwrap().insert(cur.unwrap(), (0, n));
            OK
        })),
        xClose: Some(Arc::new(move |l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>| {
            cursors_close.lock().unwrap().remove(&cur.unwrap());
            l.free_record(cur.unwrap());
            OK
        })),
        xFilter: Some(Arc::new(move |_l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>, _idx: i32, _s: Option<&CStr>, _a: &[Handle<sqlite3_value>]| {
            cursors_filter.lock().unwrap().get_mut(&cur.unwrap()).unwrap().0 = 1;
            OK
        })),
        xNext: Some(Arc::new(move |_l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>| {
            cursors_next.lock().unwrap().get_mut(&cur.unwrap()).unwrap().0 += 1;
            OK
        })),
        xEof: Some(Arc::new(move |_l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>| {
            let (i, n) = cursors_eof.lock().unwrap()[&cur.unwrap()];
            (i > n) as i32
        })),
        xColumn: Some(Arc::new(move |l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>, ctx: Option<Handle<sqlite3_context>>, _col: i32| {
            let (i, _) = cursors_col.lock().unwrap()[&cur.unwrap()];
            l.sqlite3_result_int64(ctx.unwrap(), i);
            OK
        })),
        xRowid: Some(Arc::new(move |_l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>, rowid: &mut i64| {
            *rowid = cursors_rowid.lock().unwrap()[&cur.unwrap()].0;
            OK
        })),
        ..Default::default()
    }
}

#[test]
fn a_virtual_table_in_safe_rust() {
    let mut l = Library::new();
    let db = open(&mut l);
    let calls = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(l.sqlite3_create_module_v2(db, c"series", series_module(calls.clone())), Ok(()));
    let r = rows(&mut l, db, c"CREATE VIRTUAL TABLE s USING series(4); SELECT value, rowid FROM s WHERE value > 1");
    assert_eq!(r, vec![
        vec![Some("2".into()), Some("2".into())],
        vec![Some("3".into()), Some("3".into())],
        vec![Some("4".into()), Some("4".into())]
    ]);
    assert!(calls.lock().unwrap().contains(&"best_index"));
    assert_eq!(rows(&mut l, db, c"SELECT sum(value) FROM s")[0][0].as_deref(), Some("10"));
    // the module's error
    let rc = l.sqlite3_exec(db, c"CREATE VIRTUAL TABLE bad USING series(x)", None);
    let err = rc.as_ref().err().and_then(|e| e.message.clone());
    assert_eq!(rc.map_err(|e| e.code), Err(SQLITE_ERROR));
    assert_eq!(err.as_deref(), Some("series: one number, please"));
    rows(&mut l, db, c"DROP TABLE s");
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn index_info_fields() {
    // sqlite3_index_info's fields through its views, in xBestIndex
    let mut l = Library::new();
    let db = open(&mut l);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    let mut module = series_module(Arc::default());
    module.xBestIndex = Some(Arc::new(move |l: &mut Library, _vt: Option<Handle<sqlite3_vtab>>, info: Option<Handle<sqlite3_index_info>>| {
        let info = info.unwrap();
        let (n, cons) = { let v = l.view(info); (v.nConstraint(), v.aConstraint()) };
        for i in 0..n as usize {
            let c: Handle<sqlite3_index_constraint> = l.element(cons.unwrap(), i);
            let v = l.view(c);
            s.lock().unwrap().push((v.iColumn(), v.op(), v.usable()));
        }
        l.view_mut(info).set_estimatedCost(1.0);
        OK
    }));
    assert_eq!(l.sqlite3_create_module_v2(db, c"series", module), Ok(()));
    rows(&mut l, db, c"CREATE VIRTUAL TABLE s USING series(3); SELECT * FROM s WHERE value = 2");
    assert_eq!(*seen.lock().unwrap(), vec![(0, SQLITE_INDEX_CONSTRAINT_EQ as u8, 1)]);
}

#[test]
fn a_module_as_a_table_handle() {
    // sqlite3_create_module (no destructor): the table built by
    // Library::table, its closures held until the Library is dropped
    let mut l = Library::new();
    let db = open(&mut l);
    let module = l.table(series_module(Arc::default()));
    assert_eq!(l.sqlite3_create_module(db, c"series", Some(module)), Ok(()));
    assert_eq!(l.view(module).iVersion(), 1);
    assert_eq!(rows(&mut l, db, c"CREATE VIRTUAL TABLE s USING series(5); SELECT sum(value) FROM s")[0][0].as_deref(), Some("15"));
    assert_eq!(l.sqlite3_close(db), Ok(()));
}
