//! The text a function reads from its arguments, whatever the database's
//! encoding is.
#![forbid(unsafe_code)]
#![cfg(feature = "functions")]

use ::ox_rusqlite::Connection;
use ::ox_rusqlite::functions::FunctionFlags;
use ::ox_rusqlite::types::ValueRef;

#[test]
fn a_function_reads_text_as_utf8() {
    for encoding in ["UTF-8", "UTF-16le", "UTF-16be"] {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(&format!("PRAGMA encoding = '{encoding}'; CREATE TABLE t(a)")).unwrap();
        // (each argument as its type and bytes; read twice, by two functions)
        for name in ["f", "g"] {
            c.create_scalar_function(name, 1, FunctionFlags::SQLITE_UTF8, |x| {
                Ok(match x.get_raw(0) {
                    ValueRef::Text(b) => format!("t{b:?}"),
                    ValueRef::Blob(b) => format!("b{b:?}"),
                    v => format!("{v:?}"),
                })
            })
            .unwrap();
        }
        for text in ["", "a", "\u{e4}\u{20ac}\u{1f600}", "nul\0in it", "\0"] {
            c.execute("DELETE FROM t", []).unwrap();
            c.execute("INSERT INTO t VALUES(?1)", [text]).unwrap();
            let want = format!("t{:?}", text.as_bytes());
            let sql = "SELECT f(a), g(a), f(?1) FROM t";
            let got = c.query_row(sql, [text], |r| Ok([r.get::<_, String>(0)?, r.get(1)?, r.get(2)?])).unwrap();
            assert_eq!(got, [want.clone(), want.clone(), want], "{encoding}: {text:?}");
        }
        let got = |sql: &str| c.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(got("SELECT f(substr('abcdef', 2, 3))"), "t[98, 99, 100]");
        assert_eq!(got("SELECT f(CAST(12 AS TEXT))"), "t[49, 50]");
        assert_eq!(got("SELECT f(x'')"), "b[]");
        assert_eq!(got("SELECT f(x'6100')"), "b[97, 0]");
    }
}
