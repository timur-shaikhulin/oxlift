#![forbid(unsafe_code)]

//! Rust objects the program holds as pointers: a closure the
//! library calls through a function pointer, or a value it keeps for its
//! caller (user data, `sqlite3_bind_pointer`'s object). The program sees
//! `Ptr::object(k)`: never dereferenced, compared and passed on as C passes
//! user data; called, it reaches the closure in slot k through the dispatch
//! of its C function type (`call_object` / `call_object_any`, the last arm
//! of every `call_N`). Each slot has a generation: a pointer to a freed slot
//! is caught.

use super::{Runtime, Ptr};
use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The tag of object pointers (the high 4 bits): the slot's generation is
/// in bits 52 to 59, the slot in bits 32 to 51, and the low 32 bits are
/// zero, so one used as an address is null.
const OBJ_TAG: u64 = 0xe;
/// The most slots there are.
const MAX_SLOTS: usize = 1 << 20;

enum Slot {
    Free,
    /// its closure is running (taken out for the call)
    Taken,
    /// freed while its closure ran: dropped when the call returns
    Freed,
    Full(Box<dyn Any + Send>),
    /// shared callback (`Fn + Send + Sync`): may be entered recursively
    Shared {
        obj: Arc<dyn Any + Send + Sync>,
        active: usize,
        freed: bool,
        /// `obj` again, for the next call: a count that threads share is
        /// not touched for each
        spare: Option<Arc<dyn Any + Send + Sync>>,
    },
}

/// The objects of a memory.
#[derive(Default)]
pub struct Objects {
    slots: Vec<(u8, Slot)>,
    free: Vec<u32>,
    /// objects held for a registration that has no destructor of its own
    /// (a busy handler, a hook): `(owner, objs)` by a key, replaced by the next with the key
    held: HashMap<String, (Ptr, Vec<Ptr>)>,
    /// bytes an object of the program reads as long as it lives (a
    /// changeset, by its iterator): `(owner, block)`
    kept: Vec<(Ptr, Ptr)>,
    /// texts the program holds as C's static strings, one block for each
    texts: HashMap<Vec<u8>, Ptr>,
    /// owners that were closed, but live on until something else is closed
    /// (`sqlite3_close_v2` with an open statement)
    closing: Vec<Ptr>,
}

impl Drop for Objects {
    fn drop(&mut self) {
        for (_, s) in self.slots.drain(..) {
            drop_given(s);
        }
    }
}

/// Drops what the program gave. A panic of its `Drop` ends here: it is not the
/// engine's, which is in the middle of a call, and C's destructors do not fail.
fn drop_given<T>(v: T) {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    if let Err(thrown) = catch_unwind(AssertUnwindSafe(|| drop(v))) {
        // (what the panic threw may panic in its own `Drop`)
        if let Err(another) = catch_unwind(AssertUnwindSafe(|| drop(thrown))) {
            std::mem::forget(another);
        }
    }
}

/// Makes the keys of long names differ (`name_key`).
static LONG_NAMES: AtomicU64 = AtomicU64::new(0);

/// A name in the key of a held registration. A very long one is not copied:
/// it gets a key of its own, so what is registered under it is held until
/// its owner is closed, not until it is replaced.
pub fn name_key<T: std::fmt::Debug>(name: &[T]) -> String {
    if name.len() <= 1000 {
        format!("{name:?}")
    } else {
        format!("long {}", LONG_NAMES.fetch_add(1, Ordering::Relaxed))
    }
}

impl Ptr {
    /// The pointer of object slot `k`, generation `g`.
    #[inline]
    pub const fn object(k: u32, g: u8) -> Ptr {
        Ptr((OBJ_TAG << 60) | ((g as u64) << 52) | ((k as u64 & 0xf_ffff) << 32))
    }
    /// The slot and generation of an object pointer.
    #[inline]
    pub fn object_index(self) -> Option<(u32, u8)> {
        if (self.0 >> 60) == OBJ_TAG && self.0 as u32 == 0 {
            Some(((self.0 >> 32) as u32 & 0xf_ffff, (self.0 >> 52) as u8))
        } else {
            None
        }
    }
}

impl Runtime {
    /// A slot for an object (filled by `set_object`): a closure that frees
    /// itself knows its own pointer before it exists.
    pub fn reserve_object(&mut self) -> Ptr {
        let o = &mut self.objects;
        let k = match o.free.pop() {
            Some(k) => k,
            None => {
                assert!(o.slots.len() < MAX_SLOTS, "too many objects held as pointers ({MAX_SLOTS})");
                o.slots.push((0, Slot::Free));
                (o.slots.len() - 1) as u32
            }
        };
        o.slots[k as usize].1 = Slot::Taken;
        Ptr::object(k, o.slots[k as usize].0)
    }

    /// Fills a reserved slot.
    pub fn set_object(&mut self, p: Ptr, v: Box<dyn Any + Send>) {
        let k = self.slot(p);
        let s = &mut self.objects.slots[k].1;
        assert!(matches!(s, Slot::Taken), "object {p:?} is not reserved");
        *s = Slot::Full(v);
    }

    /// A new object.
    pub fn new_object(&mut self, v: Box<dyn Any + Send>) -> Ptr {
        let p = self.reserve_object();
        self.set_object(p, v);
        p
    }

    /// A new shared object (`Fn + Send + Sync`): safe to enter recursively.
    pub fn new_shared_object(&mut self, v: Arc<dyn Any + Send + Sync>) -> Ptr {
        let p = self.reserve_object();
        let k = self.slot(p);
        let s = &mut self.objects.slots[k].1;
        assert!(matches!(s, Slot::Taken), "object {p:?} is not reserved");
        *s = Slot::Shared { obj: v, active: 0, freed: false, spare: None };
        p
    }

    /// The live slot of p (a freed or foreign pointer panics).
    fn slot(&self, p: Ptr) -> usize {
        let (k, g) = p.object_index().unwrap_or_else(|| panic!("{p:?} is not an object"));
        let s = self.objects.slots.get(k as usize).unwrap_or_else(|| panic!("{p:?}: no such object"));
        assert!(
            s.0 == g && !matches!(s.1, Slot::Free | Slot::Freed | Slot::Shared { freed: true, .. }),
            "{p:?}: the object was freed"
        );
        k as usize
    }

    /// Frees an object (its value dropped; a closure that is running is
    /// dropped when its outermost call returns).
    pub fn free_object(&mut self, p: Ptr) {
        let k = self.slot(p);
        let o = &mut self.objects;
        match &mut o.slots[k].1 {
            Slot::Taken => {
                o.slots[k].1 = Slot::Freed;
                return;
            }
            Slot::Shared { active, freed, .. } if *active > 0 => {
                *freed = true;
                return;
            }
            _ => {}
        }
        let s = std::mem::replace(&mut o.slots[k].1, Slot::Free);
        o.slots[k].0 = o.slots[k].0.wrapping_add(1);
        o.free.push(k as u32);
        drop_given(s);
    }

    /// The value of an object (None: a closure that is running).
    pub fn object_mut(&mut self, p: Ptr) -> Option<&mut (dyn Any + Send)> {
        let k = self.slot(p);
        match &mut self.objects.slots[k].1 {
            Slot::Full(b) => Some(&mut **b),
            _ => None,
        }
    }

    /// The object held under `key`, made by `make` the first time (a Rust
    /// `fn` given as a C function pointer: the same `fn`, the same
    /// pointer, as C compares them); held until the memory is dropped.
    pub fn interned(&mut self, key: String, make: impl FnOnce() -> Box<dyn Any + Send>) -> Ptr {
        if let Some(p) = self.objects.held.get(&key).and_then(|(_, v)| v.first()) {
            return *p;
        }
        let p = self.new_object(make());
        self.objects.held.insert(key, (Ptr::NULL, vec![p]));
        p
    }

    /// Like `interned`, storing a shared re-entrant callback (`Fn + Send + Sync`).
    pub fn interned_shared(&mut self, key: String, make: impl FnOnce() -> Arc<dyn Any + Send + Sync>) -> Ptr {
        if let Some(p) = self.objects.held.get(&key).and_then(|(_, v)| v.first()) {
            return *p;
        }
        let p = self.new_shared_object(make());
        self.objects.held.insert(key, (Ptr::NULL, vec![p]));
        p
    }

    /// Holds objects under `key`: the objects held under it before are
    /// freed (a registration replaced). An empty list only frees.
    pub fn hold(&mut self, key: String, objs: Vec<Ptr>) {
        self.hold_for(key, Ptr::NULL, objs);
    }

    /// Like `hold`, also associating the entry with `owner` so `release_held_for(owner)`
    /// frees all registrations owned by that C handle on close/finalize.
    pub fn hold_for(&mut self, key: String, owner: Ptr, objs: Vec<Ptr>) {
        let old = if objs.is_empty() {
            self.objects.held.remove(&key)
        } else {
            self.objects.held.insert(key, (owner, objs))
        };
        if let Some((_, prev)) = old {
            for p in prev {
                self.free_object(p);
            }
        }
    }

    /// Like `hold_for`, for a registration that failed when a part of it was
    /// made: the program calls these objects, and in the part not made those
    /// held before (ox-sqlite issue 124).
    pub fn hold_more(&mut self, key: String, owner: Ptr, objs: Vec<Ptr>) {
        self.objects.held.entry(key).or_insert_with(|| (owner, Vec::new())).1.extend(objs);
    }

    /// Keeps the block p (`new_bytes`) until `release_held_for(owner)`.
    pub fn keep_for(&mut self, owner: Ptr, p: Ptr) {
        self.objects.kept.push((owner, p));
    }

    /// The bytes b as C's static string: the same block for the same
    /// bytes, until the memory is dropped. NULL: no memory for it.
    pub fn static_bytes(&mut self, mem: &mut [u8], b: &[u8]) -> Ptr {
        if let Some(p) = self.objects.texts.get(b) {
            return *p;
        }
        let p = self.new_bytes(mem, b);
        if !p.is_null() {
            self.objects.texts.insert(b.to_vec(), p);
        }
        p
    }

    /// `owner` was closed: what is held for it is freed, at once or, if it
    /// lives on until something else is closed, by `release_closed`.
    pub fn owner_closed(&mut self, mem: &mut [u8], owner: Ptr) {
        if !self.is_live(mem, owner) {
            self.release_held_for(mem, owner);
        } else if !self.objects.closing.contains(&owner) {
            self.objects.closing.push(owner);
        }
    }

    /// Frees what is held for the closed owners that are gone by now.
    #[inline]
    pub fn release_closed(&mut self, mem: &mut [u8]) {
        if !self.objects.closing.is_empty() {
            self.release_gone(mem);
        }
    }

    #[cold]
    fn release_gone(&mut self, mem: &mut [u8]) {
        for owner in std::mem::take(&mut self.objects.closing) {
            self.owner_closed(mem, owner);
        }
    }

    /// Calls the destructor `d` (NULL: none) for `p`, where the library was
    /// not called or does not call it.
    pub fn destroy(&mut self, mem: &mut [u8], d: Ptr, p: Ptr) {
        if !d.is_null() {
            call_object::<dyn FnMut(&mut [u8], &mut Runtime, Ptr) + Send, _>(self, d, |m, c| c(mem, m, p));
        }
    }

    /// Frees every held registration associated with `owner`, and the bytes
    /// kept for it.
    pub fn release_held_for(&mut self, mem: &mut [u8], owner: Ptr) {
        if owner.is_null() {
            return;
        }
        while let Some(i) = self.objects.kept.iter().position(|(o, _)| *o == owner) {
            let (_, p) = self.objects.kept.swap_remove(i);
            self.free(mem, p);
        }
        let keys: Vec<String> = self
            .objects
            .held
            .iter()
            .filter_map(|(k, (o, _))| if *o == owner { Some(k.clone()) } else { None })
            .collect();
        for k in keys {
            if let Some((_, objs)) = self.objects.held.remove(&k) {
                for p in objs {
                    self.free_object(p);
                }
            }
        }
    }
}

/// Whether object f holds a closure of type F (exclusive) or S (shared):
/// where two C function types are one signature in the optimized engine
/// (`int` and `unsigned` parameters), its dispatch asks before it calls.
/// A closure that is running, or no object: false (the call then panics
/// with its own message).
pub fn object_is<F: ?Sized + 'static, S: ?Sized + Send + Sync + 'static>(m: &mut Runtime, f: Ptr) -> bool {
    let k = m.slot(f);
    match &m.objects.slots[k].1 {
        Slot::Full(b) => b.downcast_ref::<Box<F>>().is_some(),
        Slot::Shared { obj, .. } => obj.downcast_ref::<Box<S>>().is_some(),
        _ => false,
    }
}

/// Calls object f as a closure of type F (the C function type's dispatch,
/// `call_N`): taken out of its slot for the call, so it gets the memory; a
/// call of a closure that is running panics (C would recurse into it), as
/// does one of another type. Restores slot state on panic unwind.
pub fn call_object<F: ?Sized + 'static, R>(m: &mut Runtime, f: Ptr, call: impl FnOnce(&mut Runtime, &mut F) -> R) -> R {
    let k = m.slot(f);
    let mut b = match std::mem::replace(&mut m.objects.slots[k].1, Slot::Taken) {
        Slot::Full(b) => b,
        s => {
            m.objects.slots[k].1 = s;
            panic!("{f:?}: a closure called while it runs");
        }
    };
    let Some(c) = b.downcast_mut::<Box<F>>() else {
        m.objects.slots[k].1 = Slot::Full(b);
        panic!("{f:?}: an object called as a function of another type")
    };
    let mem_id = m.id();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(m, &mut **c)));
    if m.id() == mem_id {
        let o = &mut m.objects;
        if matches!(o.slots[k].1, Slot::Freed) {
            o.slots[k] = (o.slots[k].0.wrapping_add(1), Slot::Free);
            o.free.push(k as u32);
            drop_given(b);
        } else {
            o.slots[k].1 = Slot::Full(b);
        }
    }
    match r {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// Calls object `f`, supporting both shared re-entrant (`Fn + Send + Sync`)
/// and exclusive (`FnMut + Send`) closures.
pub fn call_object_any<F: ?Sized + 'static, S: ?Sized + Send + Sync + 'static, R>(
    mem: &mut [u8],
    m: &mut Runtime,
    f: Ptr,
    call_mut: impl FnOnce(&mut [u8], &mut Runtime, &mut F) -> R,
    call_shared: impl FnOnce(&mut [u8], &mut Runtime, &S) -> R,
) -> R {
    let k = m.slot(f);
    let arc = if let Slot::Shared { obj, freed: false, spare, .. } = &mut m.objects.slots[k].1 {
        spare.take().unwrap_or_else(|| Arc::clone(obj))
    } else {
        return call_object::<F, R>(m, f, |m, c| call_mut(mem, m, c));
    };
    let Some(c) = arc.downcast_ref::<Box<S>>() else {
        panic!("{f:?}: an object called as a function of another type");
    };
    if let Slot::Shared { active, .. } = &mut m.objects.slots[k].1 {
        *active += 1;
    }
    let mem_id = m.id();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call_shared(mem, m, &**c)));
    if m.id() == mem_id {
        let mut to_drop = None;
        {
            let o = &mut m.objects;
            if let Slot::Shared { active, freed, spare, .. } = &mut o.slots[k].1 {
                *active = active.saturating_sub(1);
                *spare = Some(arc);
                if *active == 0 && *freed {
                    to_drop = Some(std::mem::replace(&mut o.slots[k].1, Slot::Free));
                    o.slots[k].0 = o.slots[k].0.wrapping_add(1);
                    o.free.push(k as u32);
                }
            }
        }
        drop_given(to_drop);
    }
    match r {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type F = dyn FnMut(&mut Runtime, i32) -> i32 + Send;

    #[test]
    fn bytes_kept_for_an_owner_and_static_ones() {
        let (mut mem_, mut state_) = Runtime::new(&[]);
        let (mem, m) = (&mut mem_[..], &mut state_);
        let (a, b) = (m.new_bytes(mem, b"a"), m.new_bytes(mem, b"b"));
        let kept: Vec<Ptr> = [a, b, a].iter().map(|o| { let p = m.new_bytes(mem, b"bytes"); m.keep_for(*o, p); p }).collect();
        m.release_held_for(mem, a);
        assert_eq!(kept.iter().map(|p| m.is_live(mem, *p)).collect::<Vec<_>>(), [false, true, false]);
        m.release_held_for(mem, a);   // (nothing of it is left)
        m.release_held_for(mem, b);
        assert!(!m.is_live(mem, kept[1]));
        let t = m.static_bytes(mem, b"text\0");
        assert_eq!(m.static_bytes(mem, b"text\0"), t);
        assert_ne!(m.static_bytes(mem, b"other\0"), t);
        assert_eq!(super::super::Memory::c_str(mem, t), c"text");
    }

    #[test]
    fn closures_and_values() {
        let (mut mem_, mut state_) = Runtime::new(&[]);
        let (_mem, m) = (&mut mem_[..], &mut state_);
        let mut n = 0;
        let f = m.new_object(Box::new(Box::new(move |_: &mut Runtime, x: i32| {
            n += x;
            n
        }) as Box<F>));
        assert_eq!(call_object::<F, _>(m, f, |m, c| c(m, 2)), 2);
        assert_eq!(call_object::<F, _>(m, f, |m, c| c(m, 3)), 5);
        // a closure that frees itself (a destructor): dropped after its call
        let d = m.reserve_object();
        m.set_object(d, Box::new(Box::new(move |m: &mut Runtime, _: i32| {
            m.free_object(d);
            0
        }) as Box<F>));
        call_object::<F, _>(m, d, |m, c| c(m, 0));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.object_mut(d).is_none())).is_err());
        // interned: the same key, the same object (made once)
        let a = m.interned("fn 1".into(), || Box::new(1u8));
        assert_eq!(m.interned("fn 1".into(), || unreachable!()), a);
        assert_ne!(m.interned("fn 2".into(), || Box::new(2u8)), a);
        // a value; held objects replaced
        let v = m.new_object(Box::new(7u32));
        assert_eq!(m.object_mut(v).unwrap().downcast_mut::<u32>(), Some(&mut 7));
        m.hold("k".into(), vec![v]);
        let w = m.new_object(Box::new(8u32));
        m.hold("k".into(), vec![w]);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.object_mut(v).is_none())).is_err());
        // another type, or a recursive call, panics
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call_object::<dyn FnMut(&mut Runtime) + Send, _>(m, f, |m, c| c(m))
        }));
        assert!(r.is_err());
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call_object::<F, _>(m, f, |m, _| call_object::<F, _>(m, f, |m, c| c(m, 1)))
        }));
        assert!(r.is_err());
    }

    /// A panic of an object's `Drop` ends where it is dropped: at once, after
    /// its last call, or with all the objects.
    #[test]
    fn an_object_whose_drop_panics() {
        struct Loud;
        impl Drop for Loud {
            fn drop(&mut self) {
                panic!("mine")
            }
        }
        let (_mem, mut state_) = Runtime::new(&[]);
        let m = &mut state_;
        let p = m.new_object(Box::new(Loud));
        m.free_object(p);
        let loud = Loud;
        let d = m.reserve_object();
        let frees_itself = move |m: &mut Runtime, x: i32| {
            let _ = &loud;
            m.free_object(d);
            x
        };
        m.set_object(d, Box::new(Box::new(frees_itself) as Box<F>));
        assert_eq!(call_object::<F, _>(m, d, |m, c| c(m, 7)), 7);
        m.new_object(Box::new(Loud));
        m.new_shared_object(Arc::new(Loud));
        let q = m.new_object(Box::new(1u8));
        m.free_object(q);
        drop(state_);
    }

    #[test]
    fn shared_objects_support_recursion_deferred_free_and_unwind() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        type MutF = dyn FnMut(&mut Runtime, i32) -> i32 + Send;
        type SharedF = dyn Fn(&mut Runtime, i32) -> i32 + Send + Sync;

        #[derive(Clone)]
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let (mut mem_, mut state_) = Runtime::new(&[]);
        let (_mem, m) = (&mut mem_[..], &mut state_);
        // 1. 3-level recursive re-entry via call_object_any.
        let calls = Arc::new(AtomicUsize::new(0));
        let c1 = calls.clone();
        let slot = m.reserve_object();
        let shared: Arc<dyn Any + Send + Sync> = Arc::new(Box::new(move |m: &mut Runtime, depth: i32| {
            c1.fetch_add(1, Ordering::SeqCst);
            if depth <= 0 {
                return 0;
            }
            depth + call_object_any::<MutF, SharedF, _>(&mut [], m,
                slot,
                |_, _, _| unreachable!(),
                |_, m, c| c(m, depth - 1),
            )
        }) as Box<SharedF>);
        let s = &mut m.objects.slots[slot.object_index().unwrap().0 as usize].1;
        *s = Slot::Shared { obj: shared, active: 0, freed: false, spare: None };
        let res = call_object_any::<MutF, SharedF, _>(&mut [], m, slot, |_, _, _| unreachable!(), |_, m, c| c(m, 3));
        assert_eq!(res, 6);
        assert_eq!(calls.load(Ordering::SeqCst), 4);

        // 2. Wrong-type call panics without leaking active count; subsequent call succeeds.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call_object_any::<dyn FnMut(&mut Runtime) + Send, dyn Fn(&mut Runtime) + Send + Sync, _>(&mut [], m,
                slot,
                |_, _, _| unreachable!(),
                |_, m, c| c(m),
            )
        }));
        assert!(r.is_err());
        assert_eq!(
            call_object_any::<MutF, SharedF, _>(&mut [], m, slot, |_, _, _| unreachable!(), |_, m, c| c(m, 1)),
            1
        );

        // 3. Panic unwind from depth 2 restores active count to 0 cleanly.
        let s2 = m.reserve_object();
        let panic_fn: Arc<dyn Any + Send + Sync> = Arc::new(Box::new(move |m: &mut Runtime, depth: i32| {
            if depth < 0 {
                return depth;
            }
            if depth == 0 {
                panic!("boom at depth 2");
            }
            call_object_any::<MutF, SharedF, _>(&mut [], m, s2, |_, _, _| unreachable!(), |_, m, c| c(m, depth - 1))
        }) as Box<SharedF>);
        m.objects.slots[s2.object_index().unwrap().0 as usize].1 = Slot::Shared { obj: panic_fn, active: 0, freed: false, spare: None };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call_object_any::<MutF, SharedF, _>(&mut [], m, s2, |_, _, _| unreachable!(), |_, m, c| c(m, 2))
        }));
        assert!(r.is_err());
        // If active leaked, free_object wouldn't immediately free it and later calls would fail or miss drop.
        assert_eq!(
            call_object_any::<MutF, SharedF, _>(&mut [], m, s2, |_, _, _| unreachable!(), |_, m, c| c(m, -1)),
            -1
        );
        m.free_object(s2);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.free_object(s2))).is_err());

        // 4. Self-free from depth 2: drop deferred until outermost call finishes, then freed.
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = DropFlag(dropped.clone());
        let d_still_alive_at_depth1 = Arc::new(AtomicBool::new(false));
        let d_check = d_still_alive_at_depth1.clone();
        let d_flag = dropped.clone();
        let s3 = m.reserve_object();
        let f3: Arc<dyn Any + Send + Sync> = Arc::new(Box::new(move |m: &mut Runtime, depth: i32| {
            let _keep = &flag;
            if depth == 2 {
                m.free_object(s3);
                return 2;
            }
            let r = call_object_any::<MutF, SharedF, _>(&mut [], m, s3, |_, _, _| unreachable!(), |_, m, c| c(m, depth + 1));
            d_check.store(!d_flag.load(Ordering::SeqCst), Ordering::SeqCst);
            r + 10
        }) as Box<SharedF>);
        m.objects.slots[s3.object_index().unwrap().0 as usize].1 = Slot::Shared { obj: f3, active: 0, freed: false, spare: None };
        let out = call_object_any::<MutF, SharedF, _>(&mut [], m, s3, |_, _, _| unreachable!(), |_, m, c| c(m, 0));
        assert_eq!(out, 22);
        assert!(d_still_alive_at_depth1.load(Ordering::SeqCst));
        assert!(dropped.load(Ordering::SeqCst));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call_object_any::<MutF, SharedF, _>(&mut [], m, s3, |_, _, _| unreachable!(), |_, m, c| c(m, 0))
        }))
        .is_err());
    }
}
