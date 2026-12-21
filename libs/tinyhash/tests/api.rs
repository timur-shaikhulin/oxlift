//! tinyhash's Level 1 API from the safe translation (the second library of
//! the gates): every function, checked against what the C does.
#![forbid(unsafe_code)]

use ::ox_tinyhash::*;

/// A key as the library's text: its bytes and a NUL in the library's memory.
fn key(l: &mut Library, s: &str) -> Option<Handle<Text>> {
    let h = l.place::<u8>(s.len() + 1);
    for (i, b) in s.bytes().enumerate() {
        l.set(h, i, b);
    }
    l.set(h, s.len(), 0u8);
    Some(h.cast())
}

#[test]
fn put_get_delete() {
    let mut l = Library::new();
    let t = l.th_open(2).expect("a table");
    for i in 0..200i64 {
        let k = key(&mut l, &format!("key {i}"));
        assert_eq!(l.th_put(t, k, i * 3), 1);
    }
    assert_eq!(l.th_count(t), 200);
    let k = key(&mut l, "key 7");
    assert_eq!(l.th_put(t, k, -1), 0);
    assert_eq!(l.th_get(t, k), (1, -1));
    for i in (0..200i64).step_by(2) {
        let k = key(&mut l, &format!("key {i}"));
        assert_eq!(l.th_del(t, k), 1);
        assert_eq!(l.th_del(t, k), 0);
    }
    assert_eq!(l.th_count(t), 100);
    let k = key(&mut l, "key 9");
    assert_eq!(l.th_get(t, k), (1, 27));
    let k = key(&mut l, "key 8");
    assert_eq!(l.th_get(t, k).0, 0);
    l.th_close(Some(t));
}

#[test]
fn fnv1a() {
    let mut l = Library::new();
    let k = key(&mut l, "");
    assert_eq!(l.th_hash(k), 2166136261);
    let k = key(&mut l, "a");
    assert_eq!(l.th_hash(k), 0xe40c292c);
    let k = key(&mut l, "foobar");
    assert_eq!(l.th_hash(k), 0xbf9cf968);
}
