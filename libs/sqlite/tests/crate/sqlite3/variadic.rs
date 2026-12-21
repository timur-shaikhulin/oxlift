//! SQLite's variadic functions in Level 1 (`capi`): C's `...` and
//! `va_list` are `&mut [Arg]` (integers, doubles, text copied in, pointers,
//! places the function writes). Safe code only.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;


fn open(l: &mut Library) -> Handle<sqlite3> {
    l.sqlite3_open(c":memory:").expect("a connection")
}

#[test]
fn printf_family() {
    let mut l = Library::new();
    let s = l.sqlite3_mprintf(
        c"%d|%lld|%s|%.2f|%q|%Q|%x",
        &mut [Arg::Int(-7), Arg::Int(1 << 40), Arg::Text(c"txt"), Arg::Double(2.5), Arg::Text(c"it's"), Arg::Ptr(None), Arg::Int(255)],
    );
    assert_eq!(s.as_deref(), Some(c"-7|1099511627776|txt|2.50|it''s|NULL|ff"));
    let s = l.sqlite3_vmprintf(c"%s and %s", &mut [Arg::Text(c"one"), Arg::Text(c"two")]);
    assert_eq!(s.as_deref(), Some(c"one and two"));
    // into a buffer: as much as fits, always terminated
    let mut buf = [0xffu8; 8];
    l.sqlite3_snprintf(Some(&mut buf), c"%s-%d", &mut [Arg::Text(c"abcdef"), Arg::Int(42)]);
    assert_eq!(&buf, b"abcdef-\0");
    let mut buf = [0u8; 16];
    l.sqlite3_vsnprintf(Some(&mut buf), c"[%5d]", &mut [Arg::Int(3)]);
    assert_eq!(&buf[..8], b"[    3]\0");
    // a dynamic string, appended to (NULL and db-bound limits)
    let s = l.sqlite3_str_new(None).unwrap();
    l.sqlite3_str_appendf(s, c"%d,", &mut [Arg::Int(1)]);
    l.sqlite3_str_vappendf(s, c"%s", &mut [Arg::Text(c"two")]);
    assert_eq!(l.sqlite3_str_finish(s).as_deref(), Some(c"1,two"));
    let db = open(&mut l);
    let old_limit = l.sqlite3_limit(db, Limit::SQLITE_LIMIT_LENGTH, 16);
    let eff_limit = l.sqlite3_limit(db, Limit::SQLITE_LIMIT_LENGTH, -1);
    assert!(old_limit > eff_limit && eff_limit >= 16);
    let s2 = l.sqlite3_str_new(Some(db)).unwrap();
    let too_long = std::ffi::CString::new(vec![b'x'; eff_limit as usize + 32]).unwrap();
    l.sqlite3_str_appendf(s2, c"%s", &mut [Arg::Text(&too_long)]);
    assert_eq!(l.sqlite3_str_errcode(s2), SQLITE_TOOBIG);
    assert!(l.sqlite3_str_finish(s2).is_none());
    assert_eq!(l.sqlite3_close(db), Ok(()));
    // the log, with no logger: nothing happens
    l.sqlite3_log(SQLITE_NOTICE, c"%s", &mut [Arg::Text(c"a message")]);
}

#[test]
fn configuration() {
    // before the library is initialized: global options
    let mut l = Library::new();
    assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_MEMSTATUS, &mut [Arg::Int(0)]), Ok(()));
    assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_URI, &mut [Arg::Int(1)]), Ok(()));
    assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_LOG, &mut [Arg::Ptr(None), Arg::Ptr(None)]), Ok(()));
    let db = open(&mut l);
    // after initialization: init-time options return SQLITE_MISUSE; anytime LOG stays OK
    assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_MEMSTATUS, &mut [Arg::Int(1)]).map_err(|e| e.code), Err(SQLITE_MISUSE));
    assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_URI, &mut [Arg::Int(0)]).map_err(|e| e.code), Err(SQLITE_MISUSE));
    assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_LOG, &mut [Arg::Ptr(None), Arg::Ptr(None)]), Ok(()));
    // a connection's on/off option: set, and read back through an int *
    let (mut was, mut now) = (-1, -1);
    assert_eq!(l.sqlite3_db_config(db, DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, &mut [Arg::Int(-1), Arg::OutInt(&mut was)]), Ok(()));
    assert_eq!(l.sqlite3_db_config(db, DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, &mut [Arg::Int(1 - was as i64), Arg::OutInt(&mut now)]), Ok(()));
    assert_eq!(now, 1 - was);
    // an option of a virtual table's constructor, outside one: misuse
    assert_eq!(l.sqlite3_vtab_config(db, VtabConfig::SQLITE_VTAB_INNOCUOUS, &mut []).map_err(|e| e.code), Err(SQLITE_MISUSE));
    // a test control that returns its argument
    assert_eq!(l.sqlite3_test_control(TestControl::SQLITE_TESTCTRL_ALWAYS, &mut [Arg::Int(7)]), 7);
    // a connection's name for the main database, as a handle argument
    assert_eq!(l.sqlite3_db_config(db, DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, &mut [Arg::Int(0), Arg::Ptr(None)]), Ok(()));
    assert_eq!(l.sqlite3_close(db), Ok(()));
}
