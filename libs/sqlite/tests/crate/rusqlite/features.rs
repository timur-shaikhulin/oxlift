//! Optional Cargo feature tests for `ox-rusqlite` (SAFE-2B): exercises all
//! 8 optional features (`i128_blob`, `uuid`, `url`, `serde_json`, `chrono`,
//! `time`, `jiff`, `csvtab`) under `#![forbid(unsafe_code)]`.
#![forbid(unsafe_code)]

use ::ox_rusqlite::Connection;

#[test]
fn feature_harness_compiles() {
    let conn = Connection::open_in_memory().unwrap();
    let v: i64 = conn.query_row("SELECT 1 + 1", [], |r| r.get(0)).unwrap();
    assert_eq!(v, 2);
}

#[cfg(feature = "i128_blob")]
#[test]
fn feature_i128_blob_roundtrip() {
    use std::num::NonZeroI128;

    let conn = Connection::open_in_memory().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, v BLOB NOT NULL)", []).unwrap();
    let vals = [i128::MIN, -1_i128 << 100, -1, 0, 1, 1_i128 << 100, i128::MAX];
    for (idx, v) in vals.iter().enumerate() {
        conn.execute("INSERT INTO t VALUES (?1, ?2)", (idx as i64, v)).unwrap();
    }
    let mut stmt = conn.prepare("SELECT v FROM t ORDER BY v ASC").unwrap();
    let got: Vec<i128> = stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(got, vals);

    let nz = NonZeroI128::new(-42_i128).unwrap();
    let back: NonZeroI128 = conn.query_row("SELECT ?1", [nz], |r| r.get(0)).unwrap();
    assert_eq!(back, nz);
    assert!(conn.query_row::<NonZeroI128, _, _>("SELECT ?1", [0_i128], |r| r.get(0)).is_err());
    assert!(conn.query_row::<i128, _, _>("SELECT x'0102'", [], |r| r.get(0)).is_err());
}

#[cfg(feature = "uuid")]
#[test]
fn feature_uuid_roundtrip() {
    use uuid::Uuid;

    let conn = Connection::open_in_memory().unwrap();
    let cases = [
        Uuid::nil(),
        Uuid::from_bytes([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0x4c, 0xde, 0x8f, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd]),
        Uuid::max(),
    ];
    for id in cases {
        let got: Uuid = conn.query_row("SELECT ?1", [id], |r| r.get(0)).unwrap();
        assert_eq!(got, id);
    }
    assert!(conn.query_row::<Uuid, _, _>("SELECT x'deadbeef'", [], |r| r.get(0)).is_err());
}

#[cfg(feature = "url")]
#[test]
fn feature_url_roundtrip() {
    use url::Url;

    let conn = Connection::open_in_memory().unwrap();
    let u = Url::parse("https://example.org:8443/a/b?k=v#frag").unwrap();
    let got: Url = conn.query_row("SELECT ?1", [&u], |r| r.get(0)).unwrap();
    assert_eq!(got, u);
    assert!(conn.query_row::<Url, _, _>("SELECT 'not a valid url'", [], |r| r.get(0)).is_err());
    assert!(conn.query_row::<Url, _, _>("SELECT 123", [], |r| r.get(0)).is_err());
}

#[cfg(feature = "serde_json")]
#[test]
fn feature_serde_json_roundtrip() {
    use serde_json::{json, Value as Json};

    let conn = Connection::open_in_memory().unwrap();
    let samples = [
        json!({"ok": true, "n": [1, 2.5, null, "hi"]}),
        json!(42),
        json!(-3.25),
        json!("hello"),
        json!(false),
        Json::Null,
    ];
    for sample in samples {
        let got: Json = conn.query_row("SELECT ?1", [&sample], |r| r.get(0)).unwrap();
        assert_eq!(got, sample);
    }
    assert!(conn.query_row::<Json, _, _>("SELECT '{invalid'", [], |r| r.get(0)).is_err());
    // serde_json's own error, by `?`
    let parsed = |s: &str| -> ox_rusqlite::Result<Json> { Ok(serde_json::from_str(s)?) };
    assert!(matches!(parsed("nope"), Err(ox_rusqlite::Error::ToSqlConversionFailure(e)) if e.is::<serde_json::Error>()));
}

/// rusqlite's error for a pointer bound by reference has its name and text
/// (nothing returns it: `arrays.rs` binds an array so).
#[cfg(feature = "array")]
#[test]
fn feature_array_has_the_error_of_a_pointer() {
    use ox_rusqlite::Error;
    let e = Error::PointerMustBePassedByValue;
    assert_eq!(e.to_string(), "Pointer must be passed by value");
    assert_eq!(e, Error::PointerMustBePassedByValue);
    assert!(std::error::Error::source(&e).is_none());
}

#[cfg(feature = "chrono")]
#[test]
fn feature_chrono_roundtrip() {
    use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};

    let conn = Connection::open_in_memory().unwrap();
    let d = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
    let t = NaiveTime::from_hms_nano_opt(14, 15, 16, 123_456_789).unwrap();
    let dt = NaiveDateTime::new(d, t);
    let utc = Utc.from_utc_datetime(&dt);
    let fixed = FixedOffset::east_opt(3600).unwrap().from_utc_datetime(&dt);
    let local: DateTime<Local> = utc.with_timezone(&Local);

    assert_eq!(conn.query_row::<NaiveDate, _, _>("SELECT ?1", [d], |r| r.get(0)).unwrap(), d);
    assert_eq!(conn.query_row::<NaiveTime, _, _>("SELECT ?1", [t], |r| r.get(0)).unwrap(), t);
    assert_eq!(conn.query_row::<NaiveDateTime, _, _>("SELECT ?1", [dt], |r| r.get(0)).unwrap(), dt);
    assert_eq!(conn.query_row::<DateTime<Utc>, _, _>("SELECT ?1", [utc], |r| r.get(0)).unwrap(), utc);
    assert_eq!(conn.query_row::<DateTime<FixedOffset>, _, _>("SELECT ?1", [fixed], |r| r.get(0)).unwrap(), fixed);
    assert_eq!(conn.query_row::<DateTime<Local>, _, _>("SELECT ?1", [local], |r| r.get(0)).unwrap(), local);
    assert!(conn.query_row::<NaiveDate, _, _>("SELECT 'bad-date'", [], |r| r.get(0)).is_err());
}

#[cfg(feature = "time")]
#[test]
fn feature_time_roundtrip() {
    use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcDateTime, UtcOffset};

    let conn = Connection::open_in_memory().unwrap();
    let d = Date::from_calendar_date(2026, Month::December, 13).unwrap();
    let t = Time::from_hms_nano(9, 8, 7, 654_321_000).unwrap();
    let pdt = PrimitiveDateTime::new(d, t);
    let udt = UtcDateTime::new(d, t);
    let odt = OffsetDateTime::new_in_offset(d, t, UtcOffset::from_hms(2, 0, 0).unwrap());

    assert_eq!(conn.query_row::<Date, _, _>("SELECT ?1", [d], |r| r.get(0)).unwrap(), d);
    assert_eq!(conn.query_row::<Time, _, _>("SELECT ?1", [t], |r| r.get(0)).unwrap(), t);
    assert_eq!(conn.query_row::<PrimitiveDateTime, _, _>("SELECT ?1", [pdt], |r| r.get(0)).unwrap(), pdt);
    assert_eq!(conn.query_row::<UtcDateTime, _, _>("SELECT ?1", [udt], |r| r.get(0)).unwrap(), udt);
    assert_eq!(conn.query_row::<OffsetDateTime, _, _>("SELECT ?1", [odt], |r| r.get(0)).unwrap(), odt);
    // Regression guard (SAFE-1): non-ASCII malformed text returns Err, never panics
    assert!(conn.query_row::<OffsetDateTime, _, _>("SELECT 'ééééééé'", [], |r| r.get(0)).is_err());
}

#[cfg(feature = "jiff")]
#[test]
fn feature_jiff_roundtrip() {
    use jiff::civil::{date, datetime, time, Date, DateTime, Time};
    use jiff::Timestamp;

    let conn = Connection::open_in_memory().unwrap();
    let d = date(2026, 12, 13);
    let t = time(18, 5, 42, 123_456_000);
    let dt = datetime(2026, 12, 13, 18, 5, 42, 123_456_000);
    let ts = Timestamp::from_second(1_797_185_142).unwrap();

    assert_eq!(conn.query_row::<Date, _, _>("SELECT ?1", [d], |r| r.get(0)).unwrap(), d);
    assert_eq!(conn.query_row::<Time, _, _>("SELECT ?1", [t], |r| r.get(0)).unwrap(), t);
    assert_eq!(conn.query_row::<DateTime, _, _>("SELECT ?1", [dt], |r| r.get(0)).unwrap(), dt);
    assert_eq!(conn.query_row::<Timestamp, _, _>("SELECT ?1", [ts], |r| r.get(0)).unwrap(), ts);
    assert_eq!(conn.query_row::<Timestamp, _, _>("SELECT 1797185142", [], |r| r.get(0)).unwrap(), ts);
    assert!(conn.query_row::<Timestamp, _, _>("SELECT 'invalid-ts'", [], |r| r.get(0)).is_err());
}

#[cfg(feature = "csvtab")]
#[test]
fn feature_csvtab_virtual_table() {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-csvtab-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let csv_path = dir.join("people.csv");
    std::fs::write(&csv_path, "id,name,score\n1,alice,10\n2,\"bob, jr\",20\n3,carol,30\n").unwrap();

    let conn = Connection::open_in_memory().unwrap();
    ::ox_rusqlite::vtab::csvtab::load_module(&conn).unwrap();
    let ddl = format!(
        "CREATE VIRTUAL TABLE people USING csv(filename='{}', header=yes)",
        csv_path.to_str().unwrap().replace('\'', "''")
    );
    conn.execute_batch(&ddl).unwrap();

    let mut stmt = conn
        .prepare("SELECT id, name, score FROM people WHERE id >= '2' ORDER BY id DESC")
        .unwrap();
    let rows: Vec<(String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("3".into(), "carol".into(), "30".into()),
            ("2".into(), "bob, jr".into(), "20".into()),
        ]
    );
    drop(stmt);
    conn.execute("DROP TABLE people", []).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(feature = "series")]
#[test]
fn feature_series_generate_series() {
    use ::ox_rusqlite::fallible_iterator::FallibleIterator;
    let db = Connection::open_in_memory().unwrap();
    ::ox_rusqlite::vtab::series::load_module(&db).unwrap();
    let all = |sql: &str| -> Vec<i32> { db.prepare(sql).unwrap().query([]).unwrap().map(|r| r.get(0)).collect().unwrap() };
    assert_eq!(all("SELECT * FROM generate_series(0,20,5)"), [0, 5, 10, 15, 20]);
    assert_eq!(all("SELECT * FROM generate_series WHERE start=1 AND stop=9 AND step=2"), [1, 3, 5, 7, 9]);
    assert_eq!(all("SELECT * FROM generate_series LIMIT 5"), [0, 1, 2, 3, 4]);
    assert_eq!(all("SELECT * FROM generate_series(0,32,5) ORDER BY value DESC"), [30, 25, 20, 15, 10, 5, 0]);
    assert!(all("SELECT * FROM generate_series(5,NULL,2)").is_empty());
}
