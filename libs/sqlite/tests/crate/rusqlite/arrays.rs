//! Array parameters of `rarray`, bound again and again.
#![forbid(unsafe_code)]
#![cfg(feature = "array")]

use std::rc::Rc;

use ::ox_rusqlite::types::Value;
use ::ox_rusqlite::{Connection, Statement};

/// An array bound again to a statement that holds it is not copied again;
/// one the program has changed is, and gives its new values.
#[test]
fn an_array_bound_again_is_copied_once() {
    let c = Connection::open_in_memory().unwrap();
    ::ox_rusqlite::vtab::array::load_module(&c).unwrap();
    let first = |s: &mut Statement<'_>, a: &Rc<Vec<Value>>| s.query_row([a], |r| r.get::<_, String>(0)).unwrap();
    let mut values = Rc::new((0..20_000).map(|i| Value::from(format!("text {i}"))).collect::<Vec<_>>());
    let mut s = c.prepare("SELECT value FROM rarray(?1) LIMIT 1").unwrap();
    assert_eq!(first(&mut s, &values), "text 0");

    // (the least of a few: the machine may be busy)
    let least = |f: &mut dyn FnMut()| {
        let time = |_| {
            let start = std::time::Instant::now();
            f();
            start.elapsed()
        };
        (0..20).map(time).min().unwrap()
    };
    let copied = least(&mut || drop(std::hint::black_box(values.as_ref().clone())));
    let bound = least(&mut || assert_eq!(first(&mut s, &values), "text 0"));
    assert!(bound < copied / 2, "a bind and a row: {bound:?}, a copy: {copied:?}");

    // (the statement holds the array: changed, it is another one)
    let old = values.clone();
    Rc::make_mut(&mut values)[0] = Value::from("new".to_owned());
    assert_eq!(first(&mut s, &values), "new");
    assert_eq!(first(&mut s, &old), "text 0");
    assert_eq!(Rc::strong_count(&values), 1);
    s.clear_bindings();
    assert_eq!(Rc::strong_count(&old), 1);
    let mut old = old;
    Rc::get_mut(&mut old).unwrap()[0] = Value::from("again".to_owned());
    assert_eq!(first(&mut s, &old), "again");
    drop(s);

    // (two parameters: the one bound again does not change the other)
    let mut s = c.prepare("SELECT (SELECT value FROM rarray(?1) LIMIT 1) || (SELECT value FROM rarray(?2) LIMIT 1)").unwrap();
    for (a, b, r) in [(&old, &values, "againnew"), (&values, &old, "newagain"), (&old, &old, "againagain")] {
        assert_eq!(s.query_row([a, b], |r| r.get::<_, String>(0)).unwrap(), r);
    }
    drop(s);
    assert_eq!((Rc::strong_count(&old), Rc::strong_count(&values)), (1, 1));
}
