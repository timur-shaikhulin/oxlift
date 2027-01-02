//! crt: the runtime of oxlift's translations (docs/safe.md). A translated C
//! program keeps every object whose address it uses in its `Runtime`: one
//! linear memory of bytes (D65), in which a C pointer (`Ptr`) is
//! an address, as in the C program; a record is reached through its
//! generated view (`Record`; D29). The memory is the instance's
//! own, and no access of the program reaches outside it: a bug of the C
//! program can spoil the C program's own data and nothing else. An access
//! through null or outside the memory, a `free` or `realloc` of what is
//! not a live block, and the stack's or the memory's exhaustion panic:
//! a deterministic stop. An access to another object inside the memory is
//! what the C program did, and is not detected.
//!
//! Safe Rust only: the operating system through `std` and a few crates
//! (`posix`); what only the programs call, with `unsafe`, in `host`.

#![deny(unsafe_code)]

pub mod c;
pub mod linux_abi;
pub mod posix;
pub mod zone;
pub mod objects;
// (a library may use only some of them)
#[allow(unused_imports)]
pub use objects::{call_object, call_object_any, name_key, object_is};
// (only the programs': the safe crate is made without it, and without these
// two lines: lang/c/translate.py)
#[cfg(feature = "host")]
pub mod host;
pub mod fmt;
pub mod ops;

use std::fmt as sfmt;

// `#[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions),
// inline(always))]` on the small functions here: always inlined, but not in
// a debug build. There rustc gives every inlined copy stack of its own, never
// shared: SQLite's interpreter, with 3,400 loads and stores, took 1.4 MB
// of stack for one call, and `SELECT 1` did not fit a test's 2 MB thread
// (ox-sqlite#67; libs/sqlite/tests/crate/rusqlite/stack.rs holds it).

/// A C pointer: an address in the program's memory in its low 32 bits (an
/// instance's memory is at most 4 GiB), and in its high 32 bits what tells
/// allocations apart: a heap block's serial number, so that `free`,
/// `realloc` and the API know a stale pointer from the block that now has
/// its address. An access uses the address alone. Address 0 is null, and
/// no address below `BASE` is in the memory. The integer a C program gets
/// from a pointer is this value.
///
/// Pointers order and subtract as these values: within one object by
/// address, as in C (a pointer a few bytes before an object is below its
/// start: SQLite's `accessPayload` tests `&pBuf[-4] >= pBufStart`);
/// across objects by serial number, then address:
/// deterministic, where C leaves it undefined.
///
/// A function pointer and an object's pointer (`objects`) carry a tag and
/// their number in the high 32 bits and zero in the low: used as an
/// address they are null.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Ptr(pub u64);

/// The largest object crt makes (2 GiB - 1). malloc and realloc of more
/// return null; SQLite asks for at most `SQLITE_MAX_ALLOCATION_SIZE`,
/// 2,147,483,391 bytes.
pub const MAX_OBJECT: u64 = 0x7fff_ffff;

/// The first address of the memory: below it nothing is, so a null
/// pointer and small offsets from one are caught by the access's one
/// compare.
const BASE: u32 = 4096;

/// The tag of function pointers (the high 4 bits); the function's index is
/// in bits 32 to 59.
const FN_TAG: u64 = 0xf;

impl Ptr {
    pub const NULL: Ptr = Ptr(0);

    /// The global at address `a` (the translation's `g::NAME`: it lays the
    /// globals out, `Global::addr`).
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    pub const fn global(a: u32) -> Ptr {
        Ptr(a as u64)
    }
    /// The address (the low 32 bits).
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    pub fn off(self) -> u32 {
        self.0 as u32
    }
    /// What tells its allocation from others at its address (the high 32
    /// bits): a heap block's serial number.
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    pub fn serial(self) -> u32 {
        (self.0 >> 32) as u32
    }
    #[inline]
    pub fn is_null(self) -> bool {
        self.0 == 0
    }
    /// p + n bytes (the address wraps within its 32 bits: out of range is
    /// caught at the access).
    #[inline]
    pub fn add(self, n: i64) -> Ptr {
        Ptr((self.0 & !0xffff_ffff) | (self.off() as i64).wrapping_add(n) as u32 as u64)
    }
    /// p + i elements of `size` bytes.
    #[inline]
    pub fn at(self, i: i64, size: i64) -> Ptr {
        self.add(i.wrapping_mul(size))
    }
    /// p - q in bytes. Across objects C leaves it undefined; the difference
    /// of the two values is deterministic, and no access is made (an
    /// access through a pointer built from it is checked like any other).
    /// SQLite computes one (sqlite3EndTable's addColOffset after a nested
    /// parse) and never uses it.
    #[inline]
    pub fn diff(self, q: Ptr) -> i64 {
        (self.0 as i64).wrapping_sub(q.0 as i64)
    }
    /// A function pointer: function `i` of the program's table.
    #[inline]
    pub const fn func(i: u32) -> Ptr {
        Ptr((FN_TAG << 60) | ((i as u64) << 32))
    }
    /// The function index of a function pointer.
    #[inline]
    pub fn func_index(self) -> Option<u32> {
        if (self.0 >> 60) == FN_TAG && self.off() == 0 {
            Some((self.0 >> 32) as u32 & 0x0fff_ffff)
        } else {
            None
        }
    }
    #[inline]
    pub fn addr(self) -> u64 {
        self.0
    }
    #[inline]
    pub fn from_addr(a: u64) -> Ptr {
        Ptr(a)
    }
}

/// p + n and p - n bytes, as C's pointer arithmetic on bytes: the whole
/// value moves (an address out of range is caught at the access).
impl std::ops::Add<i64> for Ptr {
    type Output = Ptr;
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn add(self, n: i64) -> Ptr {
        Ptr(self.0.wrapping_add(n as u64))
    }
}

impl std::ops::Sub<i64> for Ptr {
    type Output = Ptr;
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn sub(self, n: i64) -> Ptr {
        Ptr(self.0.wrapping_sub(n as u64))
    }
}

impl sfmt::Debug for Ptr {
    fn fmt(&self, f: &mut sfmt::Formatter<'_>) -> sfmt::Result {
        if Ptr::is_null(*self) {
            write!(f, "NULL")
        } else if let Some(i) = self.func_index() {
            write!(f, "fn#{i}")
        } else {
            write!(f, "#{}@{:#x}", self.serial(), self.off())
        }
    }
}

/// What a block holds (for messages and for free's checks).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Heap,
    Global,
    File,
    /// an emulated memory map (mmap)
    Map,
}

/// A block's header, in the 16 bytes before its bytes: its length (u32),
/// its serial number (u32), its kind, whether it is live, and a mark. A
/// pointer `free` is given is checked against it: one that is not a
/// block's start, one freed already, a stale one whose address another
/// block has now (its serial number differs), and a header the program
/// overwrote all fail there.
const HDR: usize = 16;
const HDR_MARK: u16 = 0xc3a5;

/// What a block's header says.
struct Block {
    len: usize,
    serial: u32,
    kind: Kind,
    live: bool,
}

/// The heap is made of chunks of this many bytes. Some chunks together
/// (`span`) hold the slots (a header and its block's capacity) of one size
/// class, or are one large block's. So the block that holds any address
/// is found from its chunk alone (`start_of`): what `free`, `realloc` and
/// the API's test of a handle need, with no table of blocks. (Small, for
/// what a large block leaves of its last chunk: a page of 16 KiB and its
/// header are just over 16 KiB.)
const CHUNK: u32 = 1 << 11;
/// A block whose slot is larger than this is a run of whole chunks.
const SLOT_MAX: usize = 1 << 14;
/// Size classes: 16 bytes apart up to `SMALL`, then eight for each
/// doubling (at most an eighth unused), up to `SLOT_MAX`.
const SMALL: usize = 1024;
const BINS: usize = SMALL / 16 + 1 + 4 * 8;

/// What a chunk holds (`Core::chunks`): nothing yet (0), slots of this
/// many bytes (and in the bits from `BACK`, how many chunks after the first
/// of its span it is), the first chunk of a large block of so many chunks
/// (`LARGE`), or a later one, so many chunks after its first (`LARGE_REST`).
const LARGE: u32 = 0x4000_0000;
const LARGE_REST: u32 = 0x8000_0000;
const BACK: u32 = 16;

/// How many chunks together hold slots of this many bytes: 16 KiB, or 64.
fn span(slot: u32) -> u32 {
    (if slot <= 1 << 11 { 1 << 14 } else { 1 << 16 }) / CHUNK
}

/// Where a block of n bytes goes: a slot of a size class, or chunks.
enum Slot {
    /// its bin and its capacity
    Small(usize, usize),
    /// how many chunks
    Large(u32),
}

fn slot_of(n: usize) -> Slot {
    let (bin, cap) = if n <= SMALL {
        let c = n.max(1).div_ceil(16);
        (c, c * 16)
    } else {
        let b = usize::BITS - 1 - n.leading_zeros();
        let step = 1usize << (b - 3);
        let cap = (n + step - 1) & !(step - 1);
        let b = usize::BITS - 1 - cap.leading_zeros();
        (SMALL / 16 + 1 + (b as usize - 10) * 8 + ((cap >> (b - 3)) - 8), cap)
    };
    if HDR + cap <= SLOT_MAX {
        Slot::Small(bin, cap)
    } else {
        Slot::Large((HDR + n).div_ceil(CHUNK as usize) as u32)
    }
}

/// The stack of locals: its first part, this many bytes of the memory after
/// the globals, is what nearly every program uses; one that needs more goes
/// on in a second part, this many bytes of the heap, made when it is needed
/// (`Core::more_stack`). So a small memory can hold an instance.
const STACK_FIRST: u32 = 256 << 10;
const STACK_SIZE: u32 = 8 << 20;
/// The heap's first bytes when a memory is made (at least: a new connection
/// with a small table needs a good third of them, and more than half of the
/// memory in use makes it larger), and how many bytes past
/// the heap's end the memory always has (so a record's view at any block
/// is inside the memory, however short the block: C allocates a record
/// shorter than its type, SQLite's reduced Expr).
const HEAP_FIRST: usize = 7 << 18;
/// So much an instance may keep from the system beside twice what it uses
/// (`Core::too_few`).
const LITTLE: usize = 4 << 20;
const SLACK: usize = 1 << 16;
/// The memory's end at most: addresses have 32 bits. (With `SLACK` past
/// it the memory still ends 64 KiB below 4 GiB: an index made from a null
/// pointer, or from one a few bytes below it, is past any memory.)
const MEM_MAX: usize = 0xfffe_0000;
/// The same as a length of the memory.
const LEN_MAX: usize = MEM_MAX - BASE as usize + SLACK;

/// n zero bytes, or None where the system refuses them (`vec!` aborts the
/// process then). std gives zero pages nobody has touched only where refusal
/// is an abort, so they are asked for twice: first with `SPARE` more, given
/// back at once, then for good. Where there is less, a small block is
/// written with zeros, which can only be refused but is all resident. So is
/// any where giving back costs as much (`wipes`).
fn zeroed(n: usize, _one: &OneAtATime) -> Option<Vec<u8>> {
    if !wipes() && gives(n + SPARE) {
        return Some(if n >= FRESH && gives_back() { apart(n) } else { vec![0; n] });
    }
    let mut v = Vec::new();
    if (n >= FRESH && !wipes()) || v.try_reserve_exact(n).is_err() {
        return None;
    }
    longer(&mut v, n);
    Some(v)
}

/// n zero bytes, n at least `FRESH`, with a hole in the addresses after them.
/// Linux takes memories that lie side by side for one, and refuses a process a
/// `fork` if one of its is larger than the machine's: six of 4 GiB on one with
/// 24 GiB, though nothing of them is used.
fn apart(n: usize) -> Vec<u8> {
    // (a page may have 64 KiB)
    let mut v = vec![0; n + (1 << 16)];
    v.truncate(n);
    v.shrink_to_fit();
    v
}

/// n zero bytes that can become as many as a memory has at most where they are
/// (`longer`), for an allocator that writes the zeros (`filled`): what is only set
/// aside is not written. The one more tells it from a memory that is whole.
fn set_aside(n: usize) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    if gives_back() {
        // (a hole after it, as `apart` leaves)
        v.try_reserve_exact(LEN_MAX + 1 + (1 << 16)).ok()?;
        v.shrink_to(LEN_MAX + 1);
    } else {
        v.try_reserve_exact(LEN_MAX + 1).ok()?;
    }
    longer(&mut v, n);
    Some(v)
}

/// Zeros added up to a length of n. (`resize` takes them one by one in a debug
/// build.)
fn longer(v: &mut Vec<u8>, n: usize) {
    static ZEROS: [u8; 1 << 16] = [0; 1 << 16];
    while v.len() < n {
        v.extend_from_slice(&ZEROS[..(n - v.len()).min(ZEROS.len())]);
    }
}

/// Whether all of a memory is real memory, or is when it is freed.
fn is_real(mem: &Vec<u8>) -> bool {
    is_set_aside(mem) || wipes()
}

/// Whether a memory is one of `set_aside`.
fn is_set_aside(mem: &Vec<u8>) -> bool {
    mem.capacity() > LEN_MAX
}

/// Whether a block that gets smaller stays where it is and gives the rest back,
/// as with the C library's allocator. (A program may have another one, which
/// copies.) Tried once.
fn gives_back() -> bool {
    static GIVES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(any(target_os = "linux", target_os = "android"))
        && *GIVES.get_or_init(|| {
            let mut v = vec![0u8; FRESH + (1 << 16)];
            let at = v.as_ptr();
            v.truncate(FRESH);
            v.shrink_to_fit();
            v.as_ptr() == at
        })
}

/// Held while an instance finds and takes its memory: what one thread found
/// is still there when it takes it.
type OneAtATime = std::sync::MutexGuard<'static, ()>;
fn one_at_a_time() -> OneAtATime {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the system would give n bytes now. (Where giving them back writes them,
/// only whether a limit leaves as many: it is not tried.)
fn gives(n: usize) -> bool {
    if wipes() {
        return limits().is_none_or(|left| left >= n as u64);
    }
    let mut v: Vec<u8> = Vec::new();
    let ok = v.try_reserve_exact(n).is_ok();
    std::hint::black_box(&v);
    ok
}

/// Whether the program's allocator writes a block when it is freed, as some do for
/// programs with keys and passwords (zeroizing-alloc): 4 GiB would all be real
/// memory then, for a question too, and take seconds. Tried once, before anything
/// large is freed, with a block nothing has touched. (Where a limit leaves little,
/// it is left to the program's other threads: memories are small there.)
fn wipes() -> bool {
    static WIPES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WIPES.get_or_init(|| {
        limits().is_none_or(|left| left > (FRESH + SPARE) as u64)
            && slow(|| {
                let mut v: Vec<u8> = Vec::new();
                v.try_reserve_exact(FRESH).ok()?;
                Some(std::hint::black_box(v))
            })
    })
}

/// Whether a block of `FRESH` bytes that `make` gives is written when it is freed: that
/// takes some milliseconds each time, not some microseconds, and this thread touches
/// new memory in it, of which twice is enough. The time alone does not say so, as other
/// threads that ask for memory or give it back hold this one up, perhaps many times in
/// a row. (A block the program has used before, or that was written here, is no new
/// memory: a few are held, for the next to be another.)
/// Only where the system does not tell what was touched the time has to do, over
/// many more tries.
fn slow<T>(make: impl Fn() -> Option<T>) -> bool {
    let (mut written, mut held) = (0, Vec::new());
    for _ in 0..16 * PROBES {
        let Some(block) = make() else { return false };
        let (before, start) = (faults(), std::time::Instant::now());
        drop(block);
        if start.elapsed() < std::time::Duration::from_micros(500) {
            return false;
        }
        match touches(before, faults()) {
            Some(true) if written > 0 => return true,
            Some(true) => written += 1,
            Some(false) if held.len() == PROBES || !unlimited() => return false,
            Some(false) => held.extend(make()),
            None => {}
        }
    }
    true
}

/// How often this thread has touched memory that was not there yet: on Linux.
/// (A system that only looks like it may always say 0, which is true of a new thread,
/// but never of a whole process.)
fn faults() -> Option<u64> {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return None;
    }
    let of = |who: &str| -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{who}/stat")).ok()?;
        // (after the program's name, which may hold anything)
        stat.rsplit(')').next()?.split_whitespace().nth(7)?.parse().ok()
    };
    of("thread-self").filter(|&n| n > 0 || of("self").is_some_and(|all| all > 0))
}

/// Whether most of a new `FRESH` was touched between two of `faults`: 8,448 pages,
/// or 15 and some where the system gives 2 MiB at a time. (A block that nobody
/// writes takes one or two, for what the allocator notes of it.)
fn touches(before: Option<u64>, now: Option<u64>) -> Option<bool> {
    Some(now?.saturating_sub(before?) >= (FRESH >> 22) as u64)
}

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGHS: u64 = 0x8080_8080_8080_8080;

/// Where r's first NUL is: eight bytes at a time (a word has a zero byte
/// where `(v - ONES) & !v & HIGHS` has its lowest bit set).
#[inline]
pub(crate) fn find_nul(r: &[u8]) -> Option<usize> {
    let mut i = 0;
    while let Some(c) = r.get(i..i + 8) {
        let v = u64::from_le_bytes(c.try_into().unwrap());
        let z = v.wrapping_sub(ONES) & !v & HIGHS;
        if z != 0 {
            return Some(i + (z.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    r[i..].iter().position(|&c| c == 0).map(|k| i + k)
}

/// Where r's first NUL or byte `c` or `d` is (strcspn of one byte or two,
/// strchr: `d` as `c`).
#[inline]
pub(crate) fn find_nul_or(r: &[u8], c: u8, d: u8) -> Option<usize> {
    let (pat, pad) = (ONES * c as u64, ONES * d as u64);
    let mut i = 0;
    while let Some(w) = r.get(i..i + 8) {
        let v = u64::from_le_bytes(w.try_into().unwrap());
        let (x, y) = (v ^ pat, v ^ pad);
        let z = (v.wrapping_sub(ONES) & !v | x.wrapping_sub(ONES) & !x | y.wrapping_sub(ONES) & !y) & HIGHS;
        if z != 0 {
            return Some(i + (z.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    r[i..].iter().position(|&b| b == 0 || b == c || b == d).map(|k| i + k)
}

/// A value that lives in memory as little-endian bytes.
pub trait Scalar: Copy {
    const SIZE: usize;
    fn read(b: &[u8]) -> Self;
    fn write(self, b: &mut [u8]);
}

macro_rules! scalar {
    ($($t:ty),*) => {$(
        impl Scalar for $t {
            const SIZE: usize = std::mem::size_of::<$t>();
            #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
            fn read(b: &[u8]) -> Self {
                <$t>::from_le_bytes(b[..Self::SIZE].try_into().unwrap())
            }
            #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
            fn write(self, b: &mut [u8]) {
                b[..Self::SIZE].copy_from_slice(&self.to_le_bytes());
            }
        }
    )*};
}
scalar!(u8, i8, u16, i16, u32, i32, u64, i64, u128, i128, f32, f64);

impl Scalar for bool {
    const SIZE: usize = 1;
    fn read(b: &[u8]) -> Self {
        b[0] != 0
    }
    fn write(self, b: &mut [u8]) {
        b[0] = self as u8;
    }
}

impl Scalar for Ptr {
    const SIZE: usize = 8;
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn read(b: &[u8]) -> Self {
        Ptr(u64::read(b))
    }
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn write(self, b: &mut [u8]) {
        self.0.write(b)
    }
}

/// A record of the program: its size and its views (generated;
/// D29: records are named views over C's bytes). A view holds the
/// record's bytes, as far as its block has them (C allocates a record
/// shorter than its type, SQLite's reduced Expr: the fields it reaches
/// are there; a field past them fails).
pub trait Record {
    const SIZE: usize;
    type View<'a>;
    type ViewMut<'a>;
    fn view(b: &[u8]) -> Self::View<'_>;
    fn view_mut(b: &mut [u8]) -> Self::ViewMut<'_>;
}

/// A field of a view: the T at offset o of its record's bytes.
#[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
pub fn get<T: Scalar>(b: &[u8], o: usize) -> T {
    match b.get(o..o + T::SIZE) {
        Some(f) => T::read(f),
        None => field_fail(b.len(), o, T::SIZE),
    }
}

#[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
pub fn set<T: Scalar>(b: &mut [u8], o: usize, v: T) {
    let n = b.len();
    match b.get_mut(o..o + T::SIZE) {
        Some(f) => v.write(f),
        None => field_fail(n, o, T::SIZE),
    }
}

/// A bit-field of a view: `size` bits from bit `at` of the unit of `w`
/// bits at offset o (little-endian), sign-extended when `signed`.
#[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
pub fn get_bits(b: &[u8], o: usize, w: u32, at: u32, size: u32, signed: bool) -> i128 {
    let n = w.div_ceil(8) as usize;
    let Some(u) = b.get(o..o + n) else { field_fail(b.len(), o, n) };
    let mut v = 0u128;
    for (i, x) in u.iter().enumerate() {
        v |= (*x as u128) << (8 * i);
    }
    let v = v << (128 - at - size);
    if signed { (v as i128) >> (128 - size) } else { (v >> (128 - size)) as i128 }
}

#[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
pub fn set_bits(b: &mut [u8], o: usize, w: u32, at: u32, size: u32, _signed: bool, v: i128) {
    let n = w.div_ceil(8) as usize;
    let have = b.len();
    let Some(u) = b.get_mut(o..o + n) else { field_fail(have, o, n) };
    let mut cur = 0u128;
    for (i, x) in u.iter().enumerate() {
        cur |= (*x as u128) << (8 * i);
    }
    let mask = if size == 128 { !0u128 } else { ((1u128 << size) - 1) << at };
    let nw = (cur & !mask) | (((v as u128) << at) & mask);
    for (i, x) in u.iter_mut().enumerate() {
        *x = (nw >> (8 * i)) as u8;
    }
}

#[cold]
#[inline(never)]
fn field_fail(have: usize, o: usize, n: usize) -> ! {
    panic!("a field of {n} bytes at offset {o} of a record: past the end of its object ({have} bytes of it there)")
}

/// The first global's address at least.
pub const G_BASE: u32 = 0x1_0000;

/// A global's definition: its address, its size, initial bytes (shorter: zeros after)
/// and the addresses written into it at start.
pub struct Global {
    /// its address: from `G_BASE` up, in the table's order, a multiple of 16
    pub addr: u32,
    pub size: u32,
    pub init: &'static [u8],
    pub relocs: &'static [Reloc],
}

/// At `off` in a global: the address of another global or a function, plus
/// `add` bytes.
pub struct Reloc {
    pub off: u32,
    pub to: Target,
    pub add: i64,
}

pub enum Target {
    /// a global's address
    Global(u32),
    Func(u32),
}

/// A variadic argument as the caller passes it (C's promotions done).
#[derive(Clone, Debug)]
pub enum Va {
    I(i64),
    U(u64),
    F(f64),
    P(Ptr),
    /// a record passed by value: its bytes
    R(Vec<u8>),
}

/// The program's state beside its memory (`Memory`): where the stack and
/// the heap are in it, and the C library's state.
pub struct Core {
    id: u64,
    /// the stack of locals: its top; the part it is in, as its start and its
    /// length; and its two parts, as start and end (the second is made when
    /// it is first needed)
    sp: u32,
    stack_start: u32,
    stack_len: u32,
    stack_parts: [(u32, u32); 2],
    /// the heap: its first address and its end (whole chunks from the first)
    heap_base: u32,
    brk: u32,
    /// what each chunk of the heap holds (`CHUNK`)
    chunks: Vec<u32>,
    /// the memory is made larger once more than this much of it is in use
    /// (`grown`)
    grow_at: usize,
    /// that, or 0 while the memory has something to give up: what is compared
    /// at every call
    look_at: usize,
    /// that there is this memory (none of an empty state)
    _live: Option<Live>,
    /// by size class: its freed blocks (their addresses), reused last freed
    /// first; and the unused rest of its newest chunk (next slot, end)
    bins: Vec<Vec<u32>>,
    fresh: Vec<(u32, u32)>,
    /// the runs of chunks no block has (freed large blocks, neighbours made
    /// one): their lengths by their first chunk, and the same by length; none
    /// ends at the heap's end, which moves down instead
    runs: std::collections::BTreeMap<u32, u32>,
    runs_by_len: std::collections::BTreeSet<(u32, u32)>,
    /// from this address the memory was never written: it is zero, up to
    /// `cleared`
    clean: u32,
    /// from this address an idle memory taken again is not known to be zero
    /// (`IDLE`); a new one is to its end
    cleared: u32,
    /// the highest the heap's end was: what this instance used is below
    top: u32,
    /// the next heap block's serial number
    serial: u32,
    globals: std::borrow::Cow<'static, [Ptr]>,
    pub(crate) errno: Ptr,
    pub(crate) files: c::Files,
    /// bytes allocated by malloc/realloc and not freed
    pub heap_bytes: usize,
    /// how many of the heap's chunks the system has given pages for, at most:
    /// those taken since the memory was made, or made anew (`give_up`)
    touched: u32,
    /// with fewer `heap_bytes` than this the rest of what is `touched` is
    /// given up at a next call (0 while that waits)
    few: usize,
    /// it waits: so many calls until the clock is read (again)
    giving_up: Option<u32>,
    /// the length the memory got when a call was refused a block: the call, or
    /// its like, is made again (`give_up` leaves as much)
    needed: usize,
    /// until then the program makes up for what that cost (`give_up`); not
    /// again while this is more than a second away
    owed: Option<std::time::Instant>,
    pub(crate) posix: posix::State,
    /// the program stopped in the middle of something (`stopped`)
    dead: bool,
    /// `live_handle` refused a handle: the program itself did not stop
    refused: bool,
    /// the two handles `live_handle` found live last, until their blocks are
    /// freed (`release`): the calls on a statement come one after the other,
    /// those of a function in turns on its context and its argument
    known: [Ptr; 2],
}

static NEXT_CORE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A program's globals as every memory of it starts with them: made once for
/// a library, whose instances are many (ox-sqlite issue 37).
struct Image {
    /// the table it is of (its address)
    table: usize,
    /// their bytes, from `G_BASE`
    bytes: Vec<u8>,
    ptrs: Vec<Ptr>,
}

impl Image {
    fn new(globals: &[Global]) -> Image {
        let mut end = G_BASE;
        for g in globals {
            assert!(g.addr >= end && g.addr % 16 == 0, "a global at {:#x}: not after the one before, or not aligned", g.addr);
            end = g.addr.checked_add(g.size.max(1)).and_then(|e| e.checked_next_multiple_of(16)).expect("the globals fit the memory");
        }
        let mut bytes = vec![0; (end - G_BASE) as usize];
        for g in globals {
            let at = (g.addr - G_BASE) as usize;
            let n = g.init.len().min(g.size as usize);
            bytes[at..at + n].copy_from_slice(&g.init[..n]);
            for r in g.relocs {
                let to = match r.to {
                    Target::Global(a) => Ptr::global(a),
                    Target::Func(f) => Ptr::func(f),
                }
                .add(r.add);
                to.write(&mut bytes[at + r.off as usize..]);
            }
        }
        Image { table: globals.as_ptr() as usize, bytes, ptrs: globals.iter().map(|g| Ptr::global(g.addr)).collect() }
    }
}

/// Calls into the translated program through a function pointer.
pub struct Hooks {
    /// int (*)(const void *, const void *): f, a, b
    pub cmp: Option<fn(&mut [u8], &mut Runtime, Ptr, Ptr, Ptr) -> i32>,
    /// void (*)(void)
    pub void0: Option<fn(&mut [u8], &mut Runtime, Ptr)>,
    /// void *(*)(void *)
    pub thread: Option<fn(&mut [u8], &mut Runtime, Ptr, Ptr) -> Ptr>,
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks { cmp: None, void0: None, thread: None }
    }
}

/// The program's state: its memory's and the C library's (Core,
/// which it derefs to) and the program's callbacks.
pub struct Runtime {
    pub core: Core,
    /// the program's dispatch functions, for C library functions that call
    /// back (qsort, atexit, pthread_create); set by the translated main
    pub hooks: Hooks,
    /// Rust objects the program holds as pointers: closures, values
    pub objects: objects::Objects,
    /// what Level 2 keeps of the statement being stepped (`Library::begun`)
    pub begun: bool,
    /// a call of the program's has failed the statement (`Library::fail_call`)
    pub failed: bool,
}

impl std::ops::Deref for Runtime {
    type Target = Core;
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn deref(&self) -> &Core {
        &self.core
    }
}

impl std::ops::DerefMut for Runtime {
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn deref_mut(&mut self) -> &mut Core {
        &mut self.core
    }
}

/// The index in the memory of p's address (below `BASE`: past any length).
#[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
fn at(p: Ptr) -> usize {
    p.off().wrapping_sub(BASE) as usize
}

/// Why an access failed (a panic: undefined behaviour in C).
#[cold]
#[inline(never)]
fn fail(p: Ptr, n: usize, what: &str) -> ! {
    if p.func_index().is_some() {
        panic!("{what} through a function pointer {p:?}");
    }
    if p.off() < BASE {
        panic!("{what} through a null pointer");
    }
    panic!("{what} of {n} bytes at {p:?}: outside the program's memory")
}

/// The program's memory as bytes: what reads and writes it. It is a slice
/// (`[u8]`, whose first byte is address `BASE`) that every translated
/// function is handed beside the program's state, so its address and
/// length are values of the function and a test of an address once made
/// holds after stores and calls. An access is inside
/// the slice: one compare (`bytes`).
pub trait Memory {
    /// The n bytes at p: inside the memory, or a panic.
    fn bytes(&self, p: Ptr, n: usize) -> &[u8];
    fn bytes_mut(&mut self, p: Ptr, n: usize) -> &mut [u8];
    /// The bytes from p to the memory's end.
    fn rest(&self, p: Ptr) -> &[u8];
    /// C's memmove of n bytes (they may overlap).
    fn memcpy(&mut self, d: Ptr, s: Ptr, n: u64) -> Ptr;

    /// A record's view at p, to read its fields (D29).
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn view<R: Record>(&self, p: Ptr) -> R::View<'_> {
        R::view(self.bytes(p, R::SIZE))
    }

    /// A record's view at p, to write its fields.
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn view_mut<R: Record>(&mut self, p: Ptr) -> R::ViewMut<'_> {
        R::view_mut(self.bytes_mut(p, R::SIZE))
    }

    /// Load a value.
    #[inline]
    fn ld<T: Scalar>(&self, p: Ptr) -> T {
        T::read(self.bytes(p, T::SIZE))
    }

    /// Store a value.
    #[inline]
    fn st<T: Scalar>(&mut self, p: Ptr, v: T) {
        v.write(self.bytes_mut(p, T::SIZE))
    }

    /// A record (or any N bytes) by value.
    #[inline]
    fn ld_rec<const N: usize>(&self, p: Ptr) -> [u8; N] {
        self.bytes(p, N).try_into().unwrap()
    }

    #[inline]
    fn st_rec<const N: usize>(&mut self, p: Ptr, v: &[u8; N]) {
        self.bytes_mut(p, N).copy_from_slice(v)
    }

    fn va_into(&mut self, p: Ptr, args: &[Va]) {
        let mut at = p;
        for a in args {
            match a {
                Va::I(v) => self.st(at, *v),
                Va::U(v) => self.st(at, *v),
                Va::F(v) => self.st(at, *v),
                Va::P(v) => self.st(at, *v),
                Va::R(b) => {
                    self.bytes_mut(at, b.len()).copy_from_slice(b);
                    at = at.add((b.len().div_ceil(8) * 8) as i64);
                    continue;
                }
            }
            at = at.add(8);
        }
    }

    /// va_start: the va_list object at ap (x86-64's: gp_offset, fp_offset,
    /// overflow_arg_area, reg_save_area) reads the arguments at args. The
    /// register areas are marked used, so ClangIR's expanded va_arg and this
    /// one both read every argument from the overflow area, 8 bytes each.
    fn va_start(&mut self, ap: Ptr, args: Ptr) {
        self.st(ap, 48u32);
        self.st(ap.add(4), 304u32);
        self.st(ap.add(8), args);
        self.st(ap.add(16), Ptr::NULL);
    }

    /// va_arg: the next argument, read as T (records: `va_arg_rec`).
    fn va_arg<T: Scalar>(&mut self, ap: Ptr) -> T {
        let at: Ptr = self.ld(ap.add(8));
        let v = self.ld::<T>(at);
        self.st(ap.add(8), at.add(8));
        v
    }

    fn va_arg_rec<const N: usize>(&mut self, ap: Ptr) -> [u8; N] {
        let at: Ptr = self.ld(ap.add(8));
        let v = self.ld_rec::<N>(at);
        self.st(ap.add(8), at.add((N.div_ceil(8) * 8) as i64));
        v
    }

    fn va_copy(&mut self, to: Ptr, from: Ptr) {
        let v = self.ld_rec::<24>(from);
        self.st_rec(to, &v);
    }

    #[inline]
    fn memset(&mut self, d: Ptr, c: i32, n: u64) -> Ptr {
        if n == 0 {
            return d;
        }
        self.bytes_mut(d, n as usize).fill(c as u8);
        d
    }

    /// The C string at p, without its NUL.
    fn cstr(&self, p: Ptr) -> &[u8] {
        let r = self.rest(p);
        match find_nul(r) {
            Some(n) => &r[..n],
            None => panic!("C string at {p:?} has no NUL in the memory"),
        }
    }

    /// The C string at p, with its NUL (the safe API's borrowed text).
    fn c_str(&self, p: Ptr) -> &std::ffi::CStr {
        let n = self.cstr(p).len();
        match std::ffi::CStr::from_bytes_with_nul(self.bytes(p, n + 1)) {
            Ok(c) => c,
            Err(_) => unreachable!(),
        }
    }

    fn cstr16_with(&self, p: Ptr, decode: fn([u8; 2]) -> u16) -> Vec<u16> {
        let r = self.rest(p);
        let mut out = Vec::new();
        for c in r.chunks_exact(2) {
            let u = decode([c[0], c[1]]);
            if u == 0 {
                return out;
            }
            out.push(u);
        }
        panic!("UTF-16 string at {p:?} has no 0 in its object")
    }

    /// The UTF-16 string at p (native byte order), without its 0.
    fn cstr16(&self, p: Ptr) -> Vec<u16> {
        self.cstr16_with(p, u16::from_ne_bytes)
    }

    /// The UTF-16LE string at p, without its 0.
    fn cstr16_le(&self, p: Ptr) -> Vec<u16> {
        self.cstr16_with(p, u16::from_le_bytes)
    }

    /// The UTF-16BE string at p, without its 0.
    fn cstr16_be(&self, p: Ptr) -> Vec<u16> {
        self.cstr16_with(p, u16::from_be_bytes)
    }

}

impl Memory for [u8] {
    /// The n bytes at p: inside the memory (one compare; a null pointer's
    /// address is below the memory's first), or `fail`.
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn bytes(&self, p: Ptr, n: usize) -> &[u8] {
        let i = at(p);
        match self.get(i..i.wrapping_add(n)) {
            Some(s) => s,
            None => fail(p, n, "read"),
        }
    }

    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn bytes_mut(&mut self, p: Ptr, n: usize) -> &mut [u8] {
        let i = at(p);
        if i.wrapping_add(n) > self.len() || i.wrapping_add(n) < i {
            fail(p, n, "write");
        }
        &mut self[i..i + n]
    }

    /// The bytes from p to the memory's end.
    #[inline]
    fn rest(&self, p: Ptr) -> &[u8] {
        match self.get(at(p)..) {
            Some(s) => s,
            None => fail(p, 1, "read"),
        }
    }

    #[inline]
    fn memcpy(&mut self, d: Ptr, s: Ptr, n: u64) -> Ptr {
        if n == 0 {
            return d;
        }
        let n = n as usize;
        // both inside the memory, then copied in place (they may overlap)
        self.bytes(s, n);
        self.bytes_mut(d, n);
        let (from, to) = (at(s), at(d));
        self.copy_within(from..from + n, to);
        d
    }

}

/// The memory and the state together: what crt's own functions work on
/// (the C library, the heap). Its state's fields and methods are reached
/// through it (`Deref`).
pub struct M<'a> {
    pub mem: &'a mut [u8],
    pub core: &'a mut Core,
}

impl std::ops::Deref for M<'_> {
    type Target = Core;
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn deref(&self) -> &Core {
        self.core
    }
}

impl std::ops::DerefMut for M<'_> {
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn deref_mut(&mut self) -> &mut Core {
        self.core
    }
}

impl Memory for M<'_> {
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn bytes(&self, p: Ptr, n: usize) -> &[u8] {
        self.mem.bytes(p, n)
    }
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn bytes_mut(&mut self, p: Ptr, n: usize) -> &mut [u8] {
        self.mem.bytes_mut(p, n)
    }
    #[inline]
    fn rest(&self, p: Ptr) -> &[u8] {
        self.mem.rest(p)
    }
    #[inline]
    fn memcpy(&mut self, d: Ptr, s: Ptr, n: u64) -> Ptr {
        self.mem.memcpy(d, s, n)
    }
}

impl M<'_> {
    /// Whether p is the start of a live block (a pointer freed since, also
    /// one whose address another block has now, is not).
    #[inline]
    pub fn is_live(&self, p: Ptr) -> bool {
        self.start_of(p).and_then(|a| self.hdr(a)).is_some_and(|b| b.live && b.serial == p.serial())
    }

    /// Whether p points into the block it was made from, still live: a
    /// pointer anywhere into a heap block freed since, also one whose
    /// address another block has now, does not. (What a library's handle
    /// is tested with: SQLite's allocator returns a pointer 8 bytes into
    /// its block.) A pointer that is not into the heap (a global, a
    /// local) has no serial number and passes.
    #[inline]
    pub fn is_live_in(&self, p: Ptr) -> bool {
        p.serial() == 0 || self.is_live(p)
    }

    /// A handle the API is given: it points into the block it was made
    /// from, still live (`is_live_in`), or this panics: the handle's
    /// object was freed, and the memory may be another object's now.
    #[inline]
    pub fn live_handle(&self, p: Ptr) {
        if !self.is_live_in(p) {
            panic!("access through a dangling pointer {p:?}: its block was freed");
        }
    }

    /// `k` chunks in a row for a new block, the first marked `first`: from
    /// the shortest free run that has them, else at the heap's end, else from
    /// the freed small blocks (`gather`); None when the memory cannot. The
    /// first `zero` bytes of them are zero.
    fn new_chunks(&mut self, k: u32, first: u32, zero: usize) -> Option<u32> {
        let grow_at = self.grow_at;
        let c = self.find_chunks(k).or_else(|| {
            if !self.gather(k) {
                return None;
            }
            self.set_grow_at(grow_at);
            self.find_chunks(k)
        })?;
        self.chunks[c as usize] = first;
        for back in 1..k {
            self.chunks[(c + back) as usize] = if first & LARGE != 0 { LARGE_REST | back } else { first | back << BACK };
        }
        let start = self.heap_base + c * CHUNK;
        self.zero(start, zero);
        self.clean = self.clean.max(self.brk);
        self.top = self.top.max(self.brk);
        self.touch(k);
        Some(start)
    }
    /// The first of `k` chunks in a row that no block has.
    fn find_chunks(&mut self, k: u32) -> Option<u32> {
        let run = self.runs_by_len.range((k, 0)..).next().copied();
        match run {
            Some((len, c)) => {
                self.runs_by_len.remove(&(len, c));
                self.runs.remove(&c);
                if len > k {
                    self.runs.insert(c + k, len - k);
                    self.runs_by_len.insert((len - k, c + k));
                }
                Some(c)
            }
            None => {
                let end = self.brk as usize + k as usize * CHUNK as usize;
                if !self.reach(end) {
                    return None;
                }
                self.brk = end as u32;
                let c = self.chunks.len();
                self.chunks.resize(c + k as usize, 0);
                Some(c as u32)
            }
        }
    }

    /// When there is no room for `k` chunks: the chunks whose slots are all
    /// free, of whatever size class, become free runs. (A freed small block
    /// waits for the next of its class, and its chunk with it: a large
    /// database in memory leaves gigabytes of them. Here only, so that `free`
    /// has nothing to count.) False: they are too few to help. Nothing is
    /// allocated for the search: the lists are sorted where they are.
    #[cold]
    #[inline(never)]
    fn gather(&mut self, k: u32) -> bool {
        let mark = |s: &Self, a: u32| s.chunks[((a - s.heap_base) / CHUNK) as usize];
        let slot = |s: &Self, bin: usize| s.bins[bin].first().map_or(0, |&a| mark(s, a) & ((1 << BACK) - 1));
        let free: usize = (0..BINS).map(|b| self.bins[b].len() * slot(self, b) as usize).sum();
        if free < k as usize * CHUNK as usize {
            return false;
        }
        let mut found = false;
        for bin in 0..BINS {
            let slot = slot(self, bin);
            if slot == 0 {
                continue;
            }
            let bytes = span(slot) * CHUNK;
            // (the lowest address last: it is reused first)
            let mut list = std::mem::take(&mut self.bins[bin]);
            list.sort_unstable_by(|a, b| b.cmp(a));
            let (mut from, mut kept) = (0, 0);
            while from < list.len() {
                let c = (list[from] - self.heap_base) / CHUNK - (mark(self, list[from]) >> BACK);
                let start = self.heap_base + c * CHUNK;
                let n = list[from..].iter().take_while(|&&a| a >= start).count();
                // (the newest ones of the class may have slots never used)
                let (next, end) = self.fresh[bin];
                let newest = end == start + bytes;
                let used = if newest { next - start } else { bytes } / slot;
                if n as u32 == used {
                    if newest {
                        self.fresh[bin] = (0, 0);
                    }
                    self.free_chunks(c, span(slot));
                    found = true;
                } else {
                    list.copy_within(from..from + n, kept);
                    kept += n;
                }
                from += n;
            }
            list.truncate(kept);
            self.bins[bin] = list;
        }
        found
    }

    /// Makes the n bytes at address `a` zero: those never used are.
    fn zero(&mut self, a: u32, n: usize) {
        let i = (a - BASE) as usize;
        if a < self.clean {
            let n = n.min((self.clean - a) as usize);
            self.mem[i..i + n].fill(0);
        }
        let end = a as usize + n;
        if end > self.cleared as usize {
            let from = a.max(self.clean).max(self.cleared) as usize;
            if from < end {
                self.mem[i + (from - a as usize)..i + n].fill(0);
            }
        }
    }

    /// Makes the large block of `k` chunks from chunk `c` one of `new_k`
    /// where it is: from the free run after it, or at the heap's end. False
    /// (and nothing changed) when there is no room.
    fn more_chunks(&mut self, c: u32, k: u32, new_k: u32) -> bool {
        let (next, more) = (c + k, new_k - k);
        if next as usize == self.chunks.len() {
            let end = self.brk as usize + more as usize * CHUNK as usize;
            if !self.reach(end) {
                return false;
            }
            self.brk = end as u32;
            self.chunks.resize((next + more) as usize, 0);
        } else {
            let Some(&len) = self.runs.get(&next).filter(|&&len| len >= more) else { return false };
            self.runs.remove(&next);
            self.runs_by_len.remove(&(len, next));
            if len > more {
                self.runs.insert(next + more, len - more);
                self.runs_by_len.insert((len - more, next + more));
            }
        }
        self.chunks[c as usize] = LARGE | new_k;
        for back in k..new_k {
            self.chunks[(c + back) as usize] = LARGE_REST | back;
        }
        self.top = self.top.max(self.brk);
        self.touch(more);
        true
    }

    /// The `k` chunks from chunk `c`, which no block has now: a free run, one
    /// with the free runs beside it, or the heap's end moved down.
    fn free_chunks(&mut self, mut c: u32, mut k: u32) {
        // (the first keeps its mark: a pointer to a large block finds its
        // header, which says it was freed)
        self.chunks[c as usize + 1..(c + k) as usize].fill(0);
        if let Some((&b, &len)) = self.runs.range(..c).next_back() {
            if b + len == c {
                self.runs.remove(&b);
                self.runs_by_len.remove(&(len, b));
                (c, k) = (b, len + k);
            }
        }
        if let Some(len) = self.runs.remove(&(c + k)) {
            self.runs_by_len.remove(&(len, c + k));
            k += len;
        }
        if (c + k) as usize == self.chunks.len() {
            self.chunks.truncate(c as usize);
            self.brk = self.heap_base + c * CHUNK;
        } else {
            self.runs.insert(c, k);
            self.runs_by_len.insert((k, c));
        }
    }

    /// The header before address `a`, if one is there.
    fn hdr(&self, a: u32) -> Option<Block> {
        let i = a.wrapping_sub(BASE) as usize;
        let h = self.mem.get(i.checked_sub(HDR)?..i)?;
        if u16::from_le_bytes([h[10], h[11]]) != HDR_MARK {
            return None;
        }
        let kind = match h[8] {
            0 => Kind::Heap,
            1 => Kind::Global,
            2 => Kind::File,
            3 => Kind::Map,
            _ => return None,
        };
        Some(Block {
            len: u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize,
            serial: u32::from_le_bytes([h[4], h[5], h[6], h[7]]),
            kind,
            live: h[9] == 1,
        })
    }

    fn set_hdr(&mut self, a: u32, b: &Block) {
        let i = (a - BASE) as usize;
        let h = &mut self.mem[i - HDR..i];
        h[0..4].copy_from_slice(&(b.len as u32).to_le_bytes());
        h[4..8].copy_from_slice(&b.serial.to_le_bytes());
        h[8] = b.kind as u8;
        h[9] = b.live as u8;
        h[10..12].copy_from_slice(&HDR_MARK.to_le_bytes());
    }

    /// Whether the memory reaches `end` (an address) and `SLACK` past it.
    /// The memory does not grow while it is lent as a slice; its owner
    /// grows it between calls (`Core::grown`).
    fn reach(&mut self, end: usize) -> bool {
        let fits = end - BASE as usize + SLACK <= self.mem.len();
        if !fits {
            // (the next call finds more, if the system has it)
            self.set_grow_at(0);
        }
        fits
    }

    /// A new block of n zero bytes, or null when the memory cannot hold it:
    /// the last freed block of its size class, or the next unused slot of
    /// the class's newest chunk, or a new chunk; a large one, chunks of its
    /// own (`new_chunks`).
    #[inline]
    pub(crate) fn try_block(&mut self, n: usize, kind: Kind) -> Ptr {
        if n as u64 > MAX_OBJECT || self.heap_base == 0 {
            return Ptr::NULL;
        }
        let a = match slot_of(n) {
            Slot::Small(bin, cap) => match self.bins[bin].pop() {
                Some(a) => {
                    let i = (a - BASE) as usize;
                    self.mem[i..i + n].fill(0);
                    a
                }
                None => match self.unused_slot(bin, cap) {
                    Some(a) => a,
                    None => return Ptr::NULL,
                },
            },
            Slot::Large(k) => match self.new_chunks(k, LARGE | k, HDR + n) {
                Some(a) => a + HDR as u32,
                None => return Ptr::NULL,
            },
        };
        let serial = self.serial;
        self.serial = if serial >= 0x0dff_ffff { 1 } else { serial + 1 };
        self.set_hdr(a, &Block { len: n, serial, kind, live: true });
        Ptr(((serial as u64) << 32) | a as u64)
    }

    /// A slot never used of a size class (its block's address): zero.
    fn unused_slot(&mut self, bin: usize, cap: usize) -> Option<u32> {
        let slot = (HDR + cap) as u32;
        let (next, end) = self.fresh[bin];
        let at = if next + slot <= end {
            next
        } else {
            let bytes = span(slot) * CHUNK;
            let c = self.new_chunks(span(slot), slot, bytes as usize)?;
            self.fresh[bin].1 = c + bytes;
            c
        };
        self.fresh[bin].0 = at + slot;
        Some(at + HDR as u32)
    }

    #[inline]
    fn block(&mut self, n: usize, kind: Kind) -> Ptr {
        let p = self.try_block(n, kind);
        if p.is_null() {
            panic!("out of memory: a block of {n} bytes does not fit the program's memory ({} bytes in use)", self.heap_bytes);
        }
        p
    }

    /// Frees the live block that starts at p (checked: `live`): a slot for
    /// the next block of its size class, chunks for any large block.
    #[inline]
    pub(crate) fn release(&mut self, p: Ptr) {
        let b = self.live(p, "free");
        self.set_hdr(p.off(), &Block { live: false, ..b });
        for k in &mut self.known {
            if b.serial == k.serial() {
                *k = Ptr::NULL;
            }
        }
        match slot_of(b.len) {
            Slot::Small(bin, _) => self.bins[bin].push(p.off()),
            Slot::Large(k) => self.free_chunks((p.off() - HDR as u32 - self.heap_base) / CHUNK, k),
        }
    }

    /// The live block that starts at p: its header. A null pointer, one
    /// that is not a block's start, a freed one and a stale one (its
    /// address has another block now) panic.
    #[inline]
    fn live(&self, p: Ptr, what: &str) -> Block {
        if p.is_null() {
            panic!("{what} through a null pointer");
        }
        match self.start_of(p).filter(|&a| a == p.off()).and_then(|a| self.hdr(a)) {
            Some(b) if b.live && b.serial == p.serial() => b,
            Some(b) if b.serial == p.serial() => panic!("{what} through a dangling pointer {p:?}: its block was freed"),
            _ => panic!("{what} through an invalid pointer {p:?}: not a live block's start"),
        }
    }

    /// The size of the block that starts at p.
    pub fn size_of(&self, p: Ptr) -> usize {
        self.live(p, "size").len
    }

    pub fn malloc(&mut self, n: u64) -> Ptr {
        if n > MAX_OBJECT {
            return Ptr::NULL;
        }
        let p = self.try_block(n as usize, Kind::Heap);
        if !p.is_null() {
            self.heap_bytes += n as usize;
        }
        p
    }

    pub fn calloc(&mut self, n: u64, size: u64) -> Ptr {
        match n.checked_mul(size) {
            Some(t) => self.malloc(t),
            None => Ptr::NULL,
        }
    }

    pub fn free(&mut self, p: Ptr) {
        if p.is_null() {
            return;
        }
        let b = self.live(p, "free");
        if b.kind != Kind::Heap {
            panic!("free of {p:?}: not a block malloc returned");
        }
        self.heap_bytes -= b.len;
        self.release(p);
        if self.heap_bytes < self.few {
            // (at the next call: the memory is lent now)
            (self.few, self.look_at, self.giving_up) = (0, 0, Some(0));
        }
    }

    /// C's realloc: in place when the new size has the block's size class
    /// or a large block finds the chunks after it free, or gives some back (the
    /// pointer stays), else a new block with the bytes copied and p freed.
    /// Bytes it adds are zero. To make a block smaller never fails.
    pub fn realloc(&mut self, p: Ptr, n: u64) -> Ptr {
        if p.is_null() {
            return self.malloc(n);
        }
        if n > MAX_OBJECT {
            return Ptr::NULL;
        }
        let b = self.live(p, "realloc");
        if b.kind != Kind::Heap {
            panic!("realloc of {p:?}: not a block malloc returned");
        }
        let (old, new_len) = (b.len, n as usize);
        let same = match (slot_of(old), slot_of(new_len)) {
            (Slot::Small(a, _), Slot::Small(b, _)) => a == b,
            (Slot::Large(a), Slot::Large(b)) => a == b,
            _ => false,
        };
        if same {
            self.set_hdr(p.off(), &Block { len: new_len, ..b });
            if new_len > old {
                self.bytes_mut(p.add(old as i64), new_len - old).fill(0);
            }
            self.heap_bytes = self.heap_bytes + new_len - old;
            return p;
        }
        if let (Slot::Large(k), Slot::Large(new_k)) = (slot_of(old), slot_of(new_len)) {
            let c = (p.off() - HDR as u32 - self.heap_base) / CHUNK;
            if new_k < k {
                self.set_hdr(p.off(), &Block { len: new_len, ..b });
                self.chunks[c as usize] = LARGE | new_k;
                // (no longer this block's)
                self.chunks[(c + new_k) as usize] = 0;
                self.free_chunks(c + new_k, k - new_k);
                self.heap_bytes = self.heap_bytes + new_len - old;
                return p;
            }
            if self.more_chunks(c, k, new_k) {
                self.set_hdr(p.off(), &Block { len: new_len, ..b });
                self.zero(p.off() + old as u32, new_len - old);
                self.clean = self.clean.max(self.brk);
                self.heap_bytes = self.heap_bytes + new_len - old;
                return p;
            }
        }
        let q = self.try_block(new_len, Kind::Heap);
        if q.is_null() {
            // (no place for a smaller one: the block stays as it is)
            return if new_len < old { p } else { Ptr::NULL };
        }
        let k = old.min(new_len);
        let (from, to) = (at(p), at(q));
        self.mem.copy_within(from..from + k, to);
        self.heap_bytes = self.heap_bytes + new_len - old;
        self.release(p);
        q
    }

    /// A local in memory, n zero bytes, freed when the enclosing `framed`
    /// returns: the stack's top moves up (inline; the translation passes
    /// a constant size).
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    pub fn alloca(&mut self, n: u64) -> Ptr {
        let mut a = self.sp;
        let size = n.max(1).next_multiple_of(16);
        // (also not in the part the top was in last: below its start)
        if a.wrapping_sub(self.stack_start) as u64 + size > self.stack_len as u64 {
            a = self.more_stack(n);
        }
        self.sp = a + size as u32;
        let i = (a - BASE) as usize;
        self.mem[i..i + n as usize].fill(0);
        Ptr(a as u64)
    }

    /// Where a local of n bytes goes that does not fit the part of the stack
    /// that was used last: the first part when the top is in it again, else
    /// the second.
    #[cold]
    #[inline(never)]
    fn more_stack(&mut self, n: u64) -> u32 {
        let (a, size) = (self.sp, n.max(1).next_multiple_of(16));
        let [first, mut second] = self.stack_parts;
        let in_first = first.0 <= a && a <= first.1;
        if in_first && a as u64 + size <= first.1 as u64 {
            (self.stack_start, self.stack_len) = (first.0, first.1 - first.0);
            return a;
        }
        if in_first && second.1 == 0 {
            // (a small memory may have less than all of it)
            let p = [STACK_SIZE, STACK_SIZE / 4, STACK_SIZE / 16].into_iter().map(|k| (self.try_block(k as usize, Kind::Map), k)).find(|p| !p.0.is_null());
            if let Some((p, k)) = p {
                second = (p.off(), p.off() + k);
                self.stack_parts[1] = second;
            }
        }
        if !in_first || size > (second.1 - second.0) as u64 {
            self.stack_overflow(n);
        }
        (self.stack_start, self.stack_len) = (second.0, second.1 - second.0);
        second.0
    }

    /// The variadic arguments of a call, in a stack block: 8 bytes each (a
    /// record: its bytes, rounded up to 8).
    pub fn va(&mut self, args: &[Va]) -> Ptr {
        let n: usize = args.iter().map(|a| if let Va::R(b) = a { b.len().div_ceil(8) * 8 } else { 8 }).sum();
        let p = self.alloca(n.max(8) as u64);
        self.va_into(p, args);
        p
    }

    /// A new heap block holding s's bytes (the safe API's copies in).
    pub fn new_bytes(&mut self, s: &[u8]) -> Ptr {
        let p = self.malloc(s.len() as u64);
        if !s.is_empty() && !p.is_null() {
            self.bytes_mut(p, s.len()).copy_from_slice(s);
        }
        p
    }

    /// A new heap C string with s's bytes and a NUL.
    pub fn new_cstr(&mut self, s: &[u8]) -> Ptr {
        let p = self.malloc(s.len() as u64 + 1);
        if !p.is_null() {
            self.bytes_mut(p, s.len()).copy_from_slice(s);
        }
        p
    }

    pub fn set_errno(&mut self, e: i32) {
        let p = self.errno;
        self.st(p, e);
    }

}

impl Core {
    /// No state of a memory (Runtime::empty): nothing can be allocated.
    fn empty() -> Core {
        Core {
            id: 0,
            sp: 0,
            stack_start: 0,
            stack_len: 0,
            stack_parts: [(0, 0); 2],
            heap_base: 0,
            brk: 0,
            chunks: Vec::new(),
            grow_at: 0,
            look_at: 0,
            _live: None,
            bins: Vec::new(),
            fresh: Vec::new(),
            runs: Default::default(),
            runs_by_len: Default::default(),
            clean: 0,
            cleared: u32::MAX,
            top: 0,
            serial: 1,
            globals: Default::default(),
            errno: Ptr::NULL,
            files: c::Files::default(),
            heap_bytes: 0,
            touched: 0,
            few: 0,
            giving_up: None,
            needed: 0,
            owed: None,
            posix: posix::State::default(),
            dead: false,
            refused: false,
            known: [Ptr::NULL; 2],
        }
    }

    /// Unique non-zero instance id (`0` for `Runtime::empty`).
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Global `i` of the table.
    #[inline]
    pub fn g(&self, i: u32) -> Ptr {
        self.globals[i as usize]
    }

    /// The start of the heap block (or freed slot) that holds p's address,
    /// from its chunk.
    #[inline]
    fn start_of(&self, p: Ptr) -> Option<u32> {
        // (inline for what nearly every pointer here is, one into a small block:
        // its start, or SQLite's handles, 8 bytes past it)
        let at = p.off().wrapping_sub(self.heap_base);
        if let Some(&k) = self.chunks.get((at / CHUNK) as usize).filter(|&&k| k != 0 && k < LARGE) {
            let (slot, i) = (k & ((1 << BACK) - 1), at % CHUNK + (k >> BACK) * CHUNK);
            let r = i % slot;
            if r >= HDR as u32 && i - r + slot <= span(slot) * CHUNK {
                return Some(p.off() - r + HDR as u32);
            }
        }
        self.start_of_any(p)
    }

    /// `start_of` for any address.
    #[cold]
    #[inline(never)]
    fn start_of_any(&self, p: Ptr) -> Option<u32> {
        let a = p.off();
        if a < self.heap_base || a >= self.brk {
            return None;
        }
        let c = ((a - self.heap_base) / CHUNK) as usize;
        let base = self.heap_base + c as u32 * CHUNK;
        let start = match self.chunks[c] {
            0 => return None,
            k if k & LARGE_REST != 0 => base - (k & !LARGE_REST) * CHUNK,
            k if k & LARGE != 0 => base,
            k => {
                let (base, slot) = (base - (k >> BACK) * CHUNK, k & ((1 << BACK) - 1));
                let s = base + (a - base) / slot * slot;
                if s + slot > base + span(slot) * CHUNK {
                    return None;
                }
                s
            }
        };
        (a >= start + HDR as u32).then_some(start + HDR as u32)
    }

    #[cold]
    #[inline(never)]
    fn stack_overflow(&self, n: u64) -> ! {
        panic!("stack overflow: a local of {n} bytes does not fit the stack of {STACK_SIZE} bytes")
    }

    /// stacksave: the stack's top (as a pointer-sized value).
    pub fn stack_mark(&mut self) -> Ptr {
        Ptr::from_addr(self.sp as u64)
    }

    /// stackrestore: frees what was allocated since the mark (a
    /// variable-length array's scope ends).
    pub fn stack_release(&mut self, mark: Ptr) {
        self.pop_to(mark.addr() as u32);
    }

    /// The locals above `mark` end (a frame's end).
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    fn pop_to(&mut self, mark: u32) {
        self.sp = mark;
    }

    /// Memory statistics (CRT_STATS=1 prints them at exit).
    pub fn stats(&self) -> String {
        format!(
            "crt: heap {} chunks, {} of them free, {} bytes in live blocks, {} blocks free",
            self.chunks.len(),
            self.runs.values().sum::<u32>(),
            self.heap_bytes,
            self.bins.iter().map(Vec::len).sum::<usize>()
        )
    }

    /// errno's address.
    pub fn errno(&self) -> Ptr {
        self.errno
    }

    /// Memory barrier (an instance's memory is its own: what it shares goes
    /// over by `posix`'s lock calls).
    #[inline]
    pub fn fence(&mut self, ord: std::sync::atomic::Ordering) {
        std::sync::atomic::fence(ord);
    }


    /// A memory of `size` bytes at least and its state (`Core::made`).
    pub fn new(globals: &[Global], size: usize) -> (Vec<u8>, Core) {
        let image = Image::new(globals);
        let memory = |least, _: &mut Core| {
            // (its own statement: `library_memory` waits for the same lock)
            let whole = zeroed(size.clamp(least, LEN_MAX), &one_at_a_time());
            whole.or_else(|| library_memory(least, false))
        };
        Core::made(&image, image.ptrs.clone().into(), false, memory)
            .unwrap_or_else(|| panic!("{NO_MEMORY}"))
    }

    /// The memory `memory` gives, which is told the least it can be, and its
    /// state, with the program's globals (`image`; global i of their table is
    /// `g(i)`), the stack after them and the heap after it.
    fn made(image: &Image, globals: std::borrow::Cow<'static, [Ptr]>, small: bool, memory: impl FnOnce(usize, &mut Core) -> Option<Vec<u8>>) -> Option<(Vec<u8>, Core)> {
        let mut core = Core { id: NEXT_CORE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed), globals, ..Core::empty() };
        core.sp = (G_BASE + image.bytes.len() as u32).next_multiple_of(4096);
        core.heap_base = (core.sp + STACK_FIRST).next_multiple_of(CHUNK);
        core.stack_parts[0] = (core.sp, core.heap_base);
        (core.stack_start, core.stack_len) = (core.sp, core.heap_base - core.sp);
        core.brk = core.heap_base;
        (core.clean, core.top) = (core.brk, core.brk);
        core.bins = vec![Vec::new(); BINS];
        core.fresh = vec![(0, 0); BINS];
        let mut mem = memory((core.brk - BASE) as usize + HEAP_FIRST + SLACK, &mut core)?;
        core.set_grow_at(mem.len() / 2);
        core._live = Some(Live::new(small));
        mem.bytes_mut(Ptr::global(G_BASE), image.bytes.len()).copy_from_slice(&image.bytes);
        let mut m = M { mem: &mut mem, core: &mut core };
        m.core.errno = m.block(4, Kind::Global);
        c::init(m.mem, m.core);
        Some((mem, core))
    }

    /// After a call that began with a memory of `had` bytes and was refused some:
    /// the memory grown for it to be made again, to four times that, if the
    /// system has it; whether it is larger. (Not if the program refused itself:
    /// a limit of its own.) Between calls, as `grown`.
    pub fn more_memory(&mut self, mem: &mut Vec<u8>, had: usize) -> bool {
        // (another call since may have grown it a little)
        if (mem.len() > had || self.grow_at == 0) && !self.dead {
            self.grow(mem, 4 * had);
        }
        mem.len() > had
    }

    /// The memory grown for the next call when more than half of it is
    /// in use (doubled, to at most 4 GiB; less where the system has less), so
    /// a call can use at least as much again as is in use. Only its owner can,
    /// between calls: a memory lent as a slice does not grow.
    #[inline]
    pub fn grown(&mut self, mem: &mut Vec<u8>) {
        if self.in_use() > self.look_at {
            self.resize(mem);
        }
        if self.posix.behind() {
            posix::catch_up(mem, self);
        }
    }

    fn set_grow_at(&mut self, at: usize) {
        self.grow_at = at;
        self.look_again();
    }

    /// Whether the next calls have more to look at than how much is in use.
    fn look_again(&mut self) {
        self.look_at = if self.giving_up.is_some() { 0 } else { self.grow_at };
    }

    #[cold]
    #[inline(never)]
    fn resize(&mut self, mem: &mut Vec<u8>) {
        self.look_again();
        if let Some(calls) = self.giving_up {
            let early = |t: std::time::Instant| t.saturating_duration_since(std::time::Instant::now()).as_secs() > 0;
            self.giving_up = if calls > 0 {
                Some(calls - 1)
            } else if self.heap_bytes >= self.too_few() {
                None
            } else if self.owed.is_some_and(early) {
                Some(64)
            } else {
                self.give_up(mem);
                None
            };
            if self.giving_up.is_none() {
                self.few = self.too_few();
            }
            self.set_grow_at(self.grow_at);
        }
        if self.in_use() > self.grow_at {
            self.grow(mem, 0);
        }
    }

    /// The memory grown, where the system has it, so that the next call can
    /// have `n` bytes at once and their like again: what is more than a call
    /// may find. Between calls, as `grown`.
    pub fn make_room(&mut self, mem: &mut Vec<u8>, n: usize) {
        let least = self.in_use().saturating_add(n.saturating_mul(5) / 2);
        if least > mem.len() - SLACK && !self.dead {
            // (or it would be given up again before the call; later then)
            if is_real(mem) && self.giving_up.take().is_some() {
                self.few = self.too_few();
            }
            self.grow(mem, least.saturating_add(SLACK));
        }
    }

    /// `k` more chunks are taken.
    fn touch(&mut self, k: u32) {
        self.touched = (self.touched + k).min((self.top - self.heap_base) / CHUNK);
        if self.giving_up.is_none() {
            self.few = self.too_few();
        }
    }

    /// Fewer bytes in use than this leave more unused of what the system has
    /// given pages for, and `LITTLE` more: then less is copied than given up.
    fn too_few(&self) -> usize {
        (self.touched as usize * CHUNK as usize).saturating_sub(LITTLE) / 2
    }

    /// The pages of freed blocks go back to the system (ox-sqlite issue 109):
    /// what the heap has in use moves to a new memory of the same size, at
    /// the same addresses, and the old one is freed. (A smaller one where all
    /// of it is real memory.) Between calls, as `grow`.
    /// Not where the process has a limit that two memories do not fit.
    fn give_up(&mut self, mem: &mut Vec<u8>) {
        let start = std::time::Instant::now();
        M { mem, core: self }.gather(0);
        self.bins.iter_mut().for_each(|b| b.shrink_to(2 * b.len()));
        let free: u32 = self.runs.values().sum();
        let used = self.chunks.len() as u32 - free;
        let fits = || limits().is_none_or(|left| left >= (mem.len() + 2 * KEEP) as u64);
        if !self.dead && (used as usize * CHUNK as usize) < self.too_few() && fits() {
            let one = one_at_a_time();
            let (end, real) = (self.in_use(), is_real(mem));
            let n = if real {
                // (up to the heap's end, however little is in use before it; not
                // smaller where a block was refused: `grow_at` is 0)
                let first = if self._live.as_ref().is_some_and(|l| l.0) { small_memory(live(true)) } else { FILLED_MEMORY };
                let used = used as usize * CHUNK as usize;
                let n = if self.grow_at > 0 { (end - used + room_around(used)).max(first).max(self.needed) } else { usize::MAX };
                n.min(mem.len())
            } else {
                mem.len()
            };
            if let Some(mut new) = if is_set_aside(mem) { set_aside(n) } else { zeroed(n, &one) } {
                let at = |c: u32| (self.heap_base - BASE + c * CHUNK) as usize;
                let mut from = 0;
                for (&c, &k) in &self.runs {
                    new[from..at(c)].copy_from_slice(&mem[from..at(c)]);
                    from = at(c + k);
                }
                new[from..end].copy_from_slice(&mem[from..end]);
                *mem = new;
                (self.clean, self.cleared, self.top) = (self.brk, u32::MAX, self.brk);
                self.touched = used;
                // (0: a block was refused, and the memory is to grow)
                if self.grow_at > 0 {
                    let half = mem.len() / 2;
                    self.grow_at = if real { half.max(end + (mem.len() - end) / 2) } else { half };
                }
            }
        }
        // (a program that needs as much again and again takes the pages anew
        // each time, which costs a few times what this did: a few hundredths
        // of its time at most, but the first ones at once)
        let now = std::time::Instant::now();
        self.owed = Some(self.owed.map_or(now, |t| t.max(now)) + 100 * (now - start));
    }

    /// Twice as large, or `least` if that is more. One that was set aside grows
    /// where it is: nothing is copied, so it can be by less at a time, as all of
    /// it is real memory.
    #[cold]
    #[inline(never)]
    fn grow(&mut self, mem: &mut Vec<u8>, least: usize) {
        let (used, len) = (self.in_use(), mem.len());
        if is_set_aside(mem) && len < LEN_MAX {
            // (0: a block was refused, whatever is in use)
            let refused = self.grow_at == 0;
            longer(mem, room_around(used).max(least).max(if refused { 2 * len } else { 0 }).clamp(len, LEN_MAX));
            if refused {
                self.needed = mem.len();
            }
            return self.set_grow_at(if mem.len() < LEN_MAX { mem.len() / 2 } else { usize::MAX });
        }
        let want = (2 * len).max(least).min(2 * LEN_MAX);
        // (the old memory is there until the new one has its bytes)
        let one = one_at_a_time();
        let r = room(want + 2 * KEEP, 2 << 20);
        let most = if r > 2 * KEEP { r - KEEP } else if r >= 2 * SPARE { r / 2 } else { (r / 2).min(FRESH - 1) };
        let to = want.max(if most >= 2 * FRESH && !cfg!(windows) { FRESH } else { 0 }).min(LEN_MAX).min(most);
        if to > len + len / 8
            && let Some(m) = zeroed(to, &one)
        {
            if self.grow_at == 0 {
                self.needed = to;
            }
            return self.move_to(mem, m);
        }
        // not now: again when half of what is left is used
        self.set_grow_at(if len < LEN_MAX { used + (len - used) / 2 } else { usize::MAX });
    }

    /// The memory is `new` from now on, zeros and larger.
    fn move_to(&mut self, mem: &mut Vec<u8>, mut new: Vec<u8>) {
        let used = self.in_use();
        new[..used].copy_from_slice(&mem[..used]);
        *mem = new;
        // (what is past the bytes in use was not copied: zero)
        (self.clean, self.cleared) = (self.brk, u32::MAX);
        self.touched = self.chunks.len() as u32;
        self.set_grow_at(mem.len() / 2);
    }

    /// Whether the system has room for more instances with a memory like this
    /// new one's, so that a program can have one for each of many connections. Not
    /// where what they set aside counts and little is left (a limit on the
    /// process, a system that promises no more than it has): the later ones would
    /// have next to nothing then, and none could grow. Nor on Windows where there
    /// are `MANY` already: it would be gigabytes.
    pub fn room_for_more(&self, mem: &[u8]) -> bool {
        if counted() {
            let _one = one_at_a_time();
            return live(true) <= MANY && gives(8 * mem.len().min(SMALL_MEMORY));
        }
        mem.len() >= FEW_MEMORY && limits().is_none_or(|left| left >= 2 * LEN_MAX as u64)
    }

    /// An instance that started small (`Runtime::for_library`) has the memory of
    /// one that did not, if the system has it. Between calls, as `grown`.
    pub fn start_large(&mut self, mem: &mut Vec<u8>) {
        if !counted() || self._live.as_ref().is_none_or(|l| !l.0) {
            return;
        }
        if let Some(m) = library_memory(self.in_use() + SLACK, false).filter(|m| m.len() > mem.len()) {
            self._live = Some(Live::new(false));
            self.move_to(mem, m);
        }
    }

    /// A copy of the memory for a while (`Library::detach`): of its length,
    /// or where the system refuses that, of what is in use and a part of
    /// what the system has.
    pub fn copied(&self, mem: &[u8]) -> Vec<u8> {
        let (used, one) = (self.in_use(), one_at_a_time());
        let mut m = zeroed(mem.len(), &one)
            .or_else(|| zeroed((room(mem.len(), used) / 2).clamp(used + SLACK, mem.len()), &one))
            .unwrap_or_else(|| panic!("out of memory: the system has no {used} bytes for a copy of the instance's memory"));
        m[..used].copy_from_slice(&mem[..used]);
        m
    }

    /// The bytes of the memory in use, from its start: the globals, the
    /// stack and the heap. What is past them is nobody's.
    pub fn in_use(&self) -> usize {
        (self.brk - BASE) as usize
    }

    // ---- with the memory: what the translation and the API call on the
    // state (crt's own code uses `M`)

    /// A local in memory, n zero bytes (`M::alloca`).
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    pub fn alloca(&mut self, mem: &mut [u8], n: u64) -> Ptr {
        M { mem, core: self }.alloca(n)
    }
    /// The address of a local of the frame on the stack's top, `below` bytes
    /// under that top: what `alloca` gave, plus the local's place. The
    /// translation counts from the frame's end, so wherever it writes this
    /// the top must be that end: what a call took of the stack is given back
    /// when it returns or panics (`framed`, the translation's `va_call`), and
    /// a function that takes more itself (an array of variable length) does
    /// not use this.
    #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
    pub fn local(&self, below: usize) -> Ptr {
        Ptr(self.sp as u64 - below as u64)
    }
    /// The variadic arguments of a call (`M::va`).
    pub fn va(&mut self, mem: &mut [u8], args: &[Va]) -> Ptr {
        M { mem, core: self }.va(args)
    }
    pub fn malloc(&mut self, mem: &mut [u8], n: u64) -> Ptr {
        M { mem, core: self }.malloc(n)
    }
    pub fn free(&mut self, mem: &mut [u8], p: Ptr) {
        M { mem, core: self }.free(p)
    }
    pub fn new_bytes(&mut self, mem: &mut [u8], s: &[u8]) -> Ptr {
        M { mem, core: self }.new_bytes(s)
    }
    pub fn new_cstr(&mut self, mem: &mut [u8], s: &[u8]) -> Ptr {
        M { mem, core: self }.new_cstr(s)
    }
    pub fn is_live(&mut self, mem: &mut [u8], p: Ptr) -> bool {
        M { mem, core: self }.is_live(p)
    }
    #[inline]
    pub fn live_handle(&mut self, mem: &mut [u8], p: Ptr) {
        if p != self.known[0] && p != self.known[1] {
            self.test_handle(mem, p);
        }
    }

    /// `live_handle` for another handle than the last two.
    #[inline(never)]
    fn test_handle(&mut self, mem: &mut [u8], p: Ptr) {
        self.refused = true;
        M { mem, core: self }.live_handle(p);
        self.refused = false;
        self.known = [p, self.known[0]];
    }

    /// The program panicked: what it was changing is half changed, in its
    /// memory and in its files, and nothing of it may go on. Its files are
    /// closed at once, as when a process is killed, so its locks are gone and
    /// what it left in them is as after a crash, and none is opened again. (Not
    /// when a handle was refused: nothing of the program had run.)
    #[cold]
    pub fn stopped(&mut self) {
        if !std::mem::take(&mut self.refused) {
            self.dead = true;
            self.posix.abandon();
        }
    }

    /// The end of a library's instance, whose memory is `mem`: it is left for the
    /// next one (`IDLE`), or freed.
    pub fn retire(&mut self, mut mem: Vec<u8>) {
        let used = self.top.saturating_sub(BASE) as usize;
        // (an empty state, the memory being another's, says nothing of `mem`)
        if self._live.is_none() || self.dead || used > IDLE_MAX || mem.len() < small_memory(usize::MAX - 1) {
            return;
        }
        // (where there is little, it is wanted elsewhere)
        if !cfg!(windows) && !gives(2 * LEN_MAX) {
            return;
        }
        mem[..used].fill(0);
        let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
        // (a small one can do less than a large one)
        if idle.as_ref().is_none_or(|(m, _)| m.len() <= mem.len()) {
            let before = idle.replace((mem, self.top));
            drop(idle);   // (first the lock)
            drop(before);
        }
    }
    /// Whether the program stopped so: it is not to be called again.
    #[inline]
    pub fn is_dead(&self) -> bool {
        self.dead
    }
}

/// A member of a record value that is itself bytes.
/// UTF-16 text as the bytes of a C string of it (native byte order, a 0
/// after it): what the library reads where it takes `const void *` text.
pub fn utf16_nul(s: &[u16]) -> Vec<u8> {
    s.iter().chain(std::iter::once(&0u16)).flat_map(|c| c.to_ne_bytes()).collect()
}

/// The memory a program's own run starts with (`Runtime::new`): zero pages
/// until used. A program runs as one call, so its memory is not grown.
const PROGRAM_MEMORY: usize = 1 << 31;

/// How many memories there are (`library_memory` asks), each with a `Live`:
/// those that did not start small, and those that did.
static LIVE: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];
struct Live(bool);
impl Live {
    fn new(small: bool) -> Live {
        LIVE[small as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Live(small)
    }
}
/// How many there are that started small, or did not.
fn live(small: bool) -> usize {
    LIVE[small as usize].load(std::sync::atomic::Ordering::Relaxed)
}
impl Drop for Live {
    fn drop(&mut self) {
        LIVE[self.0 as usize].fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether the system counts a memory as used when it is asked for, whether it
/// is touched or not: Windows does. Elsewhere it costs addresses only, of
/// which there are enough for thousands of whole memories, so an instance has
/// all of it at once: what a call is refused, in a transaction, ends the
/// transaction. Not where the program's allocator touches it all (`filled`,
/// `wipes`).
fn counted() -> bool {
    cfg!(windows) || COUNTED.load(std::sync::atomic::Ordering::Relaxed) || filled() || (wipes() && unlimited())
}

/// Whether the process had no limit on its addresses at first. Under one no memory
/// is a whole one, and connections share a library where there is little
/// (`Core::room_for_more`), whatever the program's allocator does.
fn unlimited() -> bool {
    static UNLIMITED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UNLIMITED.get_or_init(|| limits().is_none_or(|left| left == u64::MAX))
}

/// Whether the program's allocator writes the zeros of a large block itself,
/// instead of leaving the system's zero pages untouched: then all of a memory
/// is real memory, 4 GiB for each connection, and takes seconds to make. The
/// crate mimalloc does in some versions (0.1.48 with `v3`; 0.1.52 does not), and so
/// does an allocator that has no `alloc_zeroed` of its own. Tried once, on Linux
/// only: it tells what is real memory, and on Windows memories start small
/// anyway. (Not under a limit on the process: `unlimited`.)
fn filled() -> bool {
    static FILLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(target_os = "linux")
        && *FILLED.get_or_init(|| {
            let blocks = if gives(2 * LEN_MAX) { 2 * LEN_MAX / FRESH - 1 } else if gives(PROBES * FRESH + SPARE) { PROBES } else { 0 };
            blocks > 0 && unlimited() && fills(blocks, || vec![0; FRESH])
        })
}

/// Whether what makes `FRESH` zero bytes writes them even where the memory is new.
/// That it takes long does not say so: an allocator that writes nothing of new
/// memory writes what the program has used before and freed, hundreds of MiB
/// perhaps, and mimalloc takes as long with its `secure`. So each block is held
/// while the next is made, `blocks` at most, until it is clear:
/// - one took some microseconds: it was not written;
/// - they are twice the real memory there is: not all were written;
/// - with some this thread has touched new memory, most of a block each: they are
///   written. (Not how large the process has become: its other threads use memory
///   too. Only where the system does not tell what a thread touches it is asked
///   whether some in a row made the process larger than it ever was, or 1 GiB is
///   written; and where it does not say that either, that each took long has to do.)
fn fills(blocks: usize, make: impl Fn() -> Vec<u8>) -> bool {
    let (first, mut most) = resident().unwrap_or_default();
    let (mut held, mut written, mut before) = (Vec::new(), 0, faults());
    while held.len() < blocks && written < PROBES {
        let start = std::time::Instant::now();
        held.push(std::hint::black_box(make()));
        if start.elapsed() < std::time::Duration::from_micros(500) {
            return false;
        }
        let Some((now, peak)) = resident() else {
            written += 1;
            continue;
        };
        if held.len() * FRESH / 2 > now {
            return false;
        }
        let after = faults();
        match touches(before, after) {
            Some(touched) => written += usize::from(touched),
            None if now >= first + (1 << 30) => break,
            None => written = if peak >= most + FRESH / 2 { written + 1 } else { 0 },
        }
        (most, before) = (peak, after);
    }
    written > 0 || before.is_none()
}
const PROBES: usize = 4;

static COUNTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// For tests: memories start small from now on, as on Windows, or as they do here.
pub fn count_memory(on: bool) {
    COUNTED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Where it counts, the memory of a library's instance that starts small, one of
/// the many a program may have: enough for one large call.
const SMALL_MEMORY: usize = 256 << 20;
/// An instance that got less has not what others would need (`Core::room_for_more`).
const FEW_MEMORY: usize = 128 << 20;
/// The more there are the less, to this: enough for a sort, for a VACUUM, or to
/// store a value of some MiB. (A statement that writes and needs more fails,
/// `Core::more_memory`.)
const SMALLEST_MEMORY: usize = 32 << 20;

/// So many instances that start small a program has, some 1.4 GiB, before its
/// connections share them (`Core::room_for_more`).
const MANY: usize = 32;

/// What an instance that starts small starts with, beside `live` others.
fn small_memory(live: usize) -> usize {
    let most = if filled() || wipes() { FILLED_MEMORY } else { SMALL_MEMORY };
    (most / (live + 1)).max(SMALLEST_MEMORY)
}

/// What a memory has where all of it is real memory (`set_aside`) when `used`
/// bytes of it are in use: a call can use as much again, and some more, so that
/// it does not grow at each call.
fn room_around(used: usize) -> usize {
    used / 2 * 5 + SLACK
}

/// What an instance starts with at most where all of it is real memory from the
/// start (`filled`), or at the end (`wipes`): a program in a small container has room for it, and a
/// statement with values of some MiB too.
const FILLED_MEMORY: usize = 128 << 20;

/// The least memory a library's instance starts with on Windows, if the
/// system has it.
const LIBRARY_MEMORY: usize = 64 << 20;

/// The memory a library's instance starts with on Windows, beside `live`
/// others: the system counts all of it as used, for every program. So it is
/// enough for a call that needs much (ox-sqlite issue 177), and less the more
/// instances there are, or the less the system would give (`left`).
fn windows_memory(live: usize, left: usize) -> usize {
    ((8 * LIBRARY_MEMORY) / (live + 1)).min(left / 8).max(LIBRARY_MEMORY)
}

/// Where the system has a limit, this much of it is left alone: for the
/// program's own use, and so that many instances fit, small ones.
const KEEP: usize = 96 << 20;
/// What there must be beside a memory when it is asked for (`zeroed`): more
/// than another thread takes in that moment, even where glibc reserves
/// 64 MiB for the thread's first allocation.
const SPARE: usize = 66 << 20;
/// A block of this size is always fresh zero pages. A smaller one glibc
/// takes from its own heap once one like it was freed, and writes the zeros
/// (32 MiB is its `DEFAULT_MMAP_THRESHOLD_MAX`): all of it is resident then.
const FRESH: usize = 33 << 20;

/// How many bytes the system would give now, at most `most`; 0 when that is
/// less than `least`. A limit is read, not tried: trying takes the room from
/// the program's other threads for a moment, and their next allocation
/// would fail.
fn room(most: usize, least: usize) -> usize {
    let left = limits().unwrap_or(u64::MAX);
    let mut n = most;
    if left < most as u64 {
        n = left as usize;
    } else {
        while n >= least && !gives(n) {
            n -= n / 16;
        }
    }
    if n < least { 0 } else { n }
}

/// The number after a name at the start of a line, as in the files of /proc.
fn number(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix(name))?.split_whitespace().next()?.parse().ok()
}

/// How many bytes of real memory the process has (or had, before the system put
/// them on its disk), and the most it ever had: on Linux.
fn resident() -> Option<(usize, usize)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let bytes = |name| number(&status, name).map(|kib| (kib << 10) as usize);
    Some((bytes("VmRSS:")? + bytes("VmSwap:").unwrap_or(0), bytes("VmHWM:")?))
}

/// How many bytes of address space the limits of the process (`ulimit -v`,
/// `ulimit -d`) and of a system that promises no more than it has
/// (`vm.overcommit_memory` 2) leave now: on Linux, where they say so.
fn limits() -> Option<u64> {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return None;
    }
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let (limits, mut used) = (read("/proc/self/limits")?, None);
    let mut left = u64::MAX;
    for (limit, use_of) in [("Max address space", "VmSize:"), ("Max data size", "VmData:")] {
        // ("unlimited" is no number)
        if let Some(n) = number(&limits, limit) {
            // (the longer text, which most processes do without)
            let used = used.get_or_insert_with(|| read("/proc/self/status").unwrap_or_default());
            left = left.min(n.saturating_sub(number(used, use_of)? << 10));
        }
    }
    if read("/proc/sys/vm/overcommit_memory").is_some_and(|v| v.trim() == "2") {
        let all = read("/proc/meminfo")?;
        left = left.min(number(&all, "CommitLimit:")?.saturating_sub(number(&all, "Committed_AS:")?) << 10);
    }
    Some(left)
}

/// The memory a library's instance starts with. It cannot grow during a
/// call, so it is all the 4 GiB an address can name, of zero pages the
/// system gives when they are first touched: 64 MiB or 4 GiB cost the same
/// until used. Where the system would refuse twice 4 GiB (a limit on the
/// process's address space, a small machine), it is at most a good third of what there
/// is beyond `KEEP` (where that is little, half of all while there is no
/// other instance): enough for one large call, and there is still
/// room for others and for the host program; the least it can be (`least`) when there is no
/// more. `Core::grown` makes it larger between calls. On Windows, which sets
/// memory aside when it is asked for, it starts smaller (`windows_memory`), and
/// `small`, one of many, smaller yet (`small_memory`); so it does where the
/// program's allocator writes all of it (`filled`).
/// None when the system has not even the least.
fn library_memory(least: usize, small: bool) -> Option<Vec<u8>> {
    let one = one_at_a_time();
    let n = if small && counted() {
        small_memory(live(true))
    } else if cfg!(windows) {
        windows_memory(live(false), room(64 * LIBRARY_MEMORY, LIBRARY_MEMORY))
    } else if filled() {
        FILLED_MEMORY
    } else if gives(2 * LEN_MAX) {
        LEN_MAX
    } else {
        let r = room(2 * LEN_MAX, KEEP);
        let more = r.saturating_sub(KEEP);
        if r < 1200 << 20 && live(false) + live(true) == 0 {
            (r / 2).min(r.saturating_sub(SPARE + (1 << 20)))
        } else if more / 8 * 3 < FRESH && more >= FRESH {
            FRESH
        } else {
            more / 8 * 3
        }
    };
    let n = n.min(if wipes() { FILLED_MEMORY } else { LEN_MAX }).max(least);
    let aside = if filled() && !wipes() { set_aside(n) } else { None };
    aside.or_else(|| zeroed(n, &one)).or_else(|| zeroed(least, &one))
}

/// The memory of an instance that ended, kept for the next one. A new memory
/// is zero pages the system gives one by one, at the first touch of each: most of
/// the time an instance took to make (ox-sqlite issue 37). What the last one
/// used is zero again, up to the address kept with it. That nothing was
/// written past that is not assumed (a fault of the C program can write anywhere
/// in its memory): what the next one uses of it, it zeroes first. One at most, small, none of an
/// instance that stopped with a panic, and none where the system has less
/// than a whole memory to give (`library_memory`).
static IDLE: std::sync::Mutex<Option<(Vec<u8>, u32)>> = std::sync::Mutex::new(None);
/// An instance that used more than this does not leave its memory. (One that
/// read a WAL database uses more than 1 MiB, one whose page cache is full
/// about 3.)
const IDLE_MAX: usize = 4 << 20;

/// An idle memory, if a new one would not be larger, else that.
fn idle_or_new(least: usize, small: bool, core: &mut Core) -> Option<Vec<u8>> {
    let enough = if small && counted() { small_memory(live(true)) } else if cfg!(windows) { windows_memory(live(false), usize::MAX) } else if filled() { FILLED_MEMORY } else { LEN_MAX };
    let enough = if wipes() { enough.min(FILLED_MEMORY) } else { enough };
    let idle = IDLE.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(mem, _)| mem.len() >= enough);
    if let Some((mem, cleared)) = idle {
        core.cleared = cleared;
        return Some(mem);
    }
    library_memory(least, small)
}

/// What a panic says where there is no memory for an instance and no result
/// to say it in.
pub const NO_MEMORY: &str = "out of memory: the system has none for an instance of the library";

impl Runtime {
    /// A program's memory and state, with its globals at their addresses.
    pub fn new(globals: &[Global]) -> (Vec<u8>, Self) {
        Runtime::with_memory(globals, PROGRAM_MEMORY)
    }

    /// A library instance's memory and state: `library_memory` to start
    /// with, grown by its owner between calls (`Core::grown`). `small`: it may
    /// be one of many.
    pub fn for_library(globals: &'static [Global], small: bool) -> Option<(Vec<u8>, Self)> {
        static IMAGE: std::sync::OnceLock<Image> = std::sync::OnceLock::new();
        let image = IMAGE.get_or_init(|| Image::new(globals));
        // (a process has one library over this runtime, but for tests)
        let (mem, core) = if image.table == globals.as_ptr() as usize {
            Core::made(image, image.ptrs[..].into(), small, |least, core| idle_or_new(least, small, core))?
        } else {
            let own = Image::new(globals);
            Core::made(&own, own.ptrs.clone().into(), small, |least, core| idle_or_new(least, small, core))?
        };
        Some((mem, Runtime { core, hooks: Hooks::default(), objects: Default::default(), begun: false, failed: false }))
    }

    /// A memory of `size` bytes at least, and its state.
    pub fn with_memory(globals: &[Global], size: usize) -> (Vec<u8>, Self) {
        let (mem, core) = Core::new(globals, size);
        (mem, Runtime { core, hooks: Hooks::default(), objects: Default::default(), begun: false, failed: false })
    }

    /// The state of no memory (nothing can be allocated): what a state
    /// leaves behind while it is lent by value (`std::mem::replace`), as
    /// while a closure the library calls has it.
    pub fn empty() -> Self {
        Runtime { core: Core::empty(), hooks: Hooks::default(), objects: Default::default(), begun: false, failed: false }
    }

    /// Runs `open`, which opens files and asks what they are (`fstat`):
    /// this process keeps them from others from when an instance has one (it
    /// gives a lock back through such a descriptor and has another), if the
    /// descriptor can write, until the last one is closed. (Its instances
    /// share them.)
    pub fn keeping<R>(&mut self, open: impl FnOnce(&mut Self) -> R) -> R {
        struct Guard<'a>(&'a mut Runtime, bool);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.core.posix.keeping = self.1;
            }
        }
        let before = std::mem::replace(&mut self.core.posix.keeping, true);
        let g = Guard(self, before);
        open(g.0)
    }

    /// Runs a function body whose locals live in memory: they are freed on
    /// every return from it (including panics via Drop guard).
    #[inline]
    pub fn framed<R>(&mut self, body: impl FnOnce(&mut Self) -> R) -> R {
        struct Guard<'a>(&'a mut Runtime, u32);
        impl Drop for Guard<'_> {
            #[cfg_attr(debug_assertions, inline)] #[cfg_attr(not(debug_assertions), inline(always))]
            fn drop(&mut self) {
                self.0.core.pop_to(self.1);
            }
        }
        let g = Guard(self, self.core.sp);
        body(g.0)
    }
}

/// Calling a function pointer that is not one of the program's functions
/// (or has another type): undefined behaviour in C.
pub fn bad_call(p: Ptr) -> ! {
    panic!("call through {p:?}: not a function of this type")
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::linux_abi as libc;

    /// Held by the tests that start processes and by the one that checks
    /// a lock is gone once its descriptors are closed: a process being
    /// started holds copies of every descriptor until it execs, and so the
    /// lock a moment longer (as in C).
    static PROCESSES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn processes() -> std::sync::MutexGuard<'static, ()> {
        PROCESSES.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn instances_lock_as_processes() {
        let _p = processes();
        // two instances (each a Core) on one file exclude each other, as two
        // processes would; one instance's descriptors share its locks, kept
        // until its last descriptor of the file is closed
        let path = std::env::temp_dir().join(format!("crt-locks-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let mut name = posix::from_host_path(&path);
        name.push(0);
        let open = |m: &mut M| {
            let p = m.new_bytes(&name);
            posix::open(m.mem, m.core, p, libc::O_RDWR, Ptr::NULL)
        };
        let lock = |m: &mut M, fd: i32, ty: i32| {
            let fl = m.malloc(posix::FLOCK_SIZE as u64);
            m.bytes_mut(fl, posix::FLOCK_SIZE).fill(0);
            m.st(fl, ty as i16);
            m.st(fl.add(8), 0i64);
            m.st(fl.add(16), 1i64);
            let va = m.malloc(8);
            m.st(va, fl);
            posix::fcntl(m.mem, m.core, fd, libc::F_SETLK, va)
        };
        let (mut am, mut ac) = Core::new(&[], 0);
        let (mut bm, mut bc) = Core::new(&[], 0);
        let (mut a, mut b) = (M { mem: &mut am, core: &mut ac }, M { mem: &mut bm, core: &mut bc });
        let (a1, a2, b1) = (open(&mut a), open(&mut a), open(&mut b));
        assert!(a1 >= 0 && a2 >= 0 && b1 >= 0);
        assert_eq!(lock(&mut a, a1, libc::F_WRLCK), 0);
        assert_eq!(lock(&mut b, b1, libc::F_RDLCK), -1);
        assert_eq!(lock(&mut a, a2, libc::F_WRLCK), 0);
        posix::close(a.mem, a.core, a1);
        assert_eq!(lock(&mut b, b1, libc::F_RDLCK), -1);
        posix::close(a.mem, a.core, a2);
        assert_eq!(lock(&mut b, b1, libc::F_RDLCK), 0);
        assert_eq!(lock(&mut b, b1, libc::F_UNLCK), 0);
        posix::close(b.mem, b.core, b1);
        drop(b);
        std::fs::remove_file(&path).unwrap();
    }

    /// The message of the panic that f makes.
    fn panics(f: impl FnOnce()) -> String {
        let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("a panic");
        e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
    }

    /// A local's address counted from the stack's top is its place in the
    /// frame: at the frame's start, after calls that took of the stack and
    /// returned or panicked, and for a frame in the stack's second part.
    #[test]
    fn locals_from_the_stacks_top() {
        let (mut mem, mut state) = Runtime::new(&[]);
        // (a frame of n bytes: its end is rounded as `alloca` rounds)
        fn frame(mem: &mut [u8], rt: &mut Runtime, n: usize, deeper: u32) -> Ptr {
            rt.framed(|rt| {
                let fp = rt.alloca(mem, n as u64);
                let end = n.next_multiple_of(16);
                let same = |rt: &mut Runtime| [0, 1, 8, n - 1].into_iter().all(|x| rt.local(end - x) == fp + x as i64);
                assert!(same(rt));
                // (as `va_call` does)
                let mark = rt.stack_mark();
                rt.va(mem, &[Va::I(1), Va::I(2), Va::I(3)]);
                assert!(!same(rt));
                rt.stack_release(mark);
                assert!(same(rt));
                if deeper > 0 {
                    frame(mem, rt, 40, deeper - 1);
                    assert!(same(rt));
                    // one that does not fit what is left of the first part
                    frame(mem, rt, STACK_FIRST as usize, deeper - 1);
                    assert!(same(rt));
                }
                panics(|| {
                    rt.framed(|rt| {
                        rt.alloca(mem, 100);
                        rt.va(mem, &[Va::I(1)]);
                        panic!("in a call");
                    })
                });
                assert!(same(rt));
                fp
            })
        }
        let first = frame(&mut mem, &mut state, 24, 2);
        let second = frame(&mut mem, &mut state, STACK_FIRST as usize + 8, 2);
        let parts = state.stack_parts;
        assert!(parts[0].0 <= first.off() && first.off() < parts[0].1);
        assert!(parts[1].0 <= second.off() && second.off() < parts[1].1);
        assert_eq!(frame(&mut mem, &mut state, 24, 0), first);
    }

    /// The short way to a block's start gives what the long one does, for
    /// every address in and around the heap.
    #[test]
    fn starts_of_blocks() {
        let (mut mem_, mut core_) = Core::new(&[], 8 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let p: Vec<Ptr> = [1, 100, 1000, 1500, 3000, 9000, 16000, 16384, 70_000].iter().flat_map(|&n| [m.malloc(n), m.malloc(n)]).collect();
        m.free(p[4]);
        m.free(p[17]);
        assert!(p[..17].iter().all(|&q| m.start_of(q) == Some(q.off()) && m.start_of(q.add(1)) == Some(q.off())));
        for a in (BASE..m.heap_base + 100).chain(m.heap_base..m.brk + 100).chain(u32::MAX - 100..=u32::MAX) {
            let q = Ptr::from_addr(a as u64);
            assert_eq!(m.start_of(q), m.start_of_any(q), "{a:#x}");
        }
    }

    /// Blocks made, resized and freed at random keep their bytes, and those a
    /// realloc adds are zero.
    #[test]
    fn blocks_resized_at_random() {
        let (mut mem_, mut core_) = Core::new(&[], 64 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let mut x = 1u64;
        let mut r = |n: u64| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) % n
        };
        let mut blocks: Vec<(Ptr, Vec<u8>)> = Vec::new();
        for round in 0..3000 {
            let n = [r(100), r(20_000), r(300_000), 16368 * r(8) + r(3)][r(4) as usize];
            let i = r(12) as usize;
            if i >= blocks.len() {
                blocks.push((m.malloc(n), vec![0; n as usize]));
            } else if r(3) == 0 {
                let (p, _) = blocks.swap_remove(i);
                m.free(p);
                assert!(!m.is_live(p));
                continue;
            } else {
                let (p, b) = &mut blocks[i];
                *p = m.realloc(*p, n);
                b.resize(n as usize, 0);
            }
            let i = i.min(blocks.len() - 1);
            let (p, b) = &mut blocks[i];
            assert_eq!(m.size_of(*p), b.len());
            assert!(m.bytes(*p, b.len()) == &b[..], "round {round}");
            b.fill(round as u8 | 1);
            m.memset(*p, round | 1, b.len() as u64);
            // (every block, now and then: none has another's bytes)
            if round % 50 == 0 {
                assert!(blocks.iter().all(|(p, b)| m.is_live(*p) && m.bytes(*p, b.len()) == &b[..]), "round {round}");
                assert!(m.runs.len() == m.runs_by_len.len() && m.runs.iter().all(|(&c, &k)| m.runs_by_len.contains(&(k, c))));
            }
        }
        for (p, _) in blocks {
            m.free(p);
        }
        assert!(m.runs.iter().all(|(&c, &k)| (c + k) as usize <= m.chunks.len()));
    }

    #[test]
    fn heap_blocks() {
        let (mut mem_, mut core_) = Core::new(&[], 8 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let p = m.malloc(8);
        m.st(p.add(4), 7i32);
        assert_eq!(m.ld::<i32>(p.add(4)), 7);
        // realloc within the size class: in place; beyond it: moved, the bytes kept, the rest zero
        assert_eq!(m.realloc(p, 16), p);
        let q = m.realloc(p, 100);
        assert_ne!(q.off(), p.off());
        assert_eq!(m.ld::<i32>(q.add(4)), 7);
        assert_eq!(m.ld::<u64>(q.add(92)), 0);
        assert_eq!(m.size_of(q), 100);
        assert!(m.is_live(q) && !m.is_live(p));
        m.free(q);
        assert!(!m.is_live(q));
        // a freed block's bytes are zero for the next block of its class
        let r = m.malloc(100);
        assert_eq!(r.off(), q.off());
        assert_eq!(m.ld::<i32>(r.add(4)), 0);
        m.st(r, 9u64);
        let big = m.malloc(3 << 20);
        assert!(!big.is_null());
        m.st(big.add((3 << 20) - 8), 1u64);
        assert_eq!(m.ld::<u64>(r), 9);
        m.free(big);
        m.free(r);
    }

    /// Large blocks of ever new sizes, two at a time, use the memory of those
    /// freed (ox-sqlite issue 26): 64 MiB hold any number of them. Before,
    /// a freed large block was only for one of its own number of chunks.
    #[test]
    fn large_blocks_of_many_sizes() {
        let (mut mem_, mut core_) = Core::new(&[], 64 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let small = m.malloc(100);
        for i in 0..200 {
            let n = (8 << 20) + i * 100_000;
            let p = m.malloc(n);
            let q = m.malloc(n + 1);
            assert!(!p.is_null() && !q.is_null(), "{n}");
            m.st(p.add(n as i64 - 8), !0u64);
            m.st(q, !0u64);
            // (the order they are freed in: both)
            for b in if i % 2 == 0 { [p, q] } else { [q, p] } {
                m.free(b);
                assert!(!m.is_live(b));
            }
        }
        // all of it is one again, and its bytes are zero for the next
        let all = m.malloc(48 << 20);
        assert!(m.bytes(all, 48 << 20).iter().all(|&b| b == 0));
        assert!(m.is_live(small));
    }

    /// Runs of chunks freed in any order become one, also between blocks that
    /// stay; a small block's chunk may come from one, zero.
    #[test]
    fn freed_runs_of_chunks_join() {
        let (mut mem_, mut core_) = Core::new(&[], 64 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        const N: u64 = 200_000;
        for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            let p = [0; 3].map(|_| m.malloc(N));
            let kept = m.malloc(N);
            for q in p {
                m.memset(q, 0xff, N);
            }
            for i in order {
                m.free(p[i]);
            }
            let end = m.brk;
            let one = m.malloc(3 * N);
            assert_eq!((one.off(), m.brk), (p[0].off(), end));
            assert!(m.bytes(one, 3 * N as usize).iter().all(|&b| b == 0));
            assert!(p.iter().all(|&q| !m.is_live(q)) && m.is_live(kept));
            m.memset(one, 0xff, 3 * N);
            m.free(one);
            // slots of a class no other test block has
            let s = m.malloc(1500);
            assert!(s.off() < kept.off() && m.bytes(s, 1500).iter().all(|&b| b == 0));
            assert!(panics(|| m.free(one)).contains("pointer"));
            m.free(kept);
        }
        assert!(m.runs.len() == m.runs_by_len.len());
    }

    /// A large block made smaller stays where it is, and what it had more is
    /// free for others. Where there is no place for a smaller block, the block
    /// stays as it is (ox-sqlite#83).
    #[test]
    fn a_block_is_made_smaller_in_a_full_memory() {
        let (mut mem_, mut core_) = Core::new(&[], 64 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let (a, b) = (m.malloc(4_000_000), m.malloc(100_000));
        m.memset(a, 7, 4_000_000);
        let tail = a.add(3_900_000);
        assert!(m.is_live(tail));
        // the memory full: no block of 16 kB, then none at all
        let mut full = Vec::new();
        for n in [1 << 20, 16_000, 100] {
            full.extend(std::iter::from_fn(|| Some(m.malloc(n)).filter(|p| !p.is_null())));
        }
        let bytes = m.heap_bytes;
        let small = full.iter().copied().find(|&p| m.size_of(p) == 16_000).unwrap();
        for p in [b, small] {
            m.memset(p, 9, 16_000);
            assert_eq!(m.realloc(p, 40), p);
            assert!(m.bytes(p, 40).iter().all(|&x| x == 9) && m.is_live(p));
        }
        assert_eq!(m.heap_bytes, bytes);
        assert_eq!(m.realloc(a, 1_000_000), a);
        assert_eq!((m.size_of(a), m.heap_bytes), (1_000_000, bytes - 3_000_000));
        assert!(m.bytes(a, 1_000_000).iter().all(|&x| x == 7) && !m.is_live(tail));
        // the rest is one block's, zero
        let c = m.malloc(2_990_000);
        assert!(c.off() > a.off() && c.off() < b.off());
        assert!(m.bytes(c, 2_990_000).iter().all(|&x| x == 0) && !m.is_live(tail));
        for p in full.into_iter().chain([a, b, c]) {
            m.free(p);
        }
        assert_eq!(m.heap_bytes, 0);
    }

    /// The chunks of freed small blocks serve any size once there is no other
    /// room (ox-sqlite#77); what lives in one keeps its chunks, and a pointer
    /// to a freed block stays dead.
    #[test]
    fn freed_small_blocks_serve_other_sizes_in_a_full_memory() {
        let (mut mem_, mut core_) = Core::new(&[], 64 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let mut kept = Vec::new();
        for (round, n) in [4000u64, 13_000, 100, 700, 4000].into_iter().enumerate() {
            let all: Vec<Ptr> = std::iter::from_fn(|| Some(m.malloc(n)).filter(|p| !p.is_null())).collect();
            assert!(all.len() as u64 * n > 40 << 20, "{n}: {} blocks", all.len());
            assert!(all.iter().all(|&p| m.bytes(p, n as usize).iter().all(|&b| b == 0)), "{n}: zero");
            for &p in &all {
                m.memset(p, round as i32 + 1, n);
            }
            // a few live on, here and there
            for (i, &p) in all.iter().enumerate() {
                if i % (all.len() / 3) == 1 { kept.push((p, n as usize, round as u8 + 1)) } else { m.free(p) }
            }
            let large = m.malloc(9 << 20);
            assert!(!large.is_null() && m.bytes(large, 9 << 20).iter().all(|&b| b == 0), "{n}: then a large one");
            m.memset(large, 0xff, 9 << 20);
            let gone = |p: &Ptr| !m.is_live(*p) || kept.iter().any(|k| k.0 == *p);
            assert!(all.iter().all(gone), "{n}: a freed one is live");
            assert!(panics(|| m.free(all[0])).contains("pointer"));
            m.free(large);
            for &(p, n, b) in &kept {
                assert!(m.is_live(p) && m.bytes(p, n).iter().all(|&x| x == b));
            }
        }
        for (p, ..) in kept {
            m.free(p);
        }
        assert_eq!((m.heap_bytes, m.runs.len()), (0, m.runs_by_len.len()));
    }

    /// A handle found live is one until its block is freed: whatever is asked
    /// between, and whoever has its address after.
    #[test]
    fn a_handle_is_tested_until_its_block_is_freed() {
        let (mut mem, mut core) = Core::new(&[], 64 << 20);
        let refused = |core: &mut Core, mem: &mut [u8], p: Ptr| {
            for _ in 0..2 {
                assert!(panics(|| core.live_handle(mem, p)).contains("dangling"), "{p:?}");
                // (as after a caught panic: only the handle was refused)
                core.stopped();
                assert!(!core.is_dead());
            }
        };
        for n in [24, 300, 100_000] {
            let p = core.new_bytes(&mut mem, &vec![7; n]);
            // (SQLite's handles are 8 bytes into their blocks)
            let (h, q) = (p.add(8), core.new_bytes(&mut mem, &vec![7; n]));
            for x in [h, h, p, h, q, h, Ptr::NULL, h] {
                core.live_handle(&mut mem, x);
            }
            core.free(&mut mem, p);
            refused(&mut core, &mut mem, h);
            // another block at the same address
            let r = core.new_bytes(&mut mem, &vec![7; n]);
            assert_eq!(r.off(), p.off());
            refused(&mut core, &mut mem, h);
            core.live_handle(&mut mem, r.add(8));
            refused(&mut core, &mut mem, h);
            core.live_handle(&mut mem, r.add(8));
            // freed while another handle is the last one asked for
            core.live_handle(&mut mem, q);
            core.free(&mut mem, r);
            core.live_handle(&mut mem, q);
            refused(&mut core, &mut mem, r.add(8));
            // made larger: where it is, then in another place
            let one = M { mem: &mut mem, core: &mut core }.realloc(q, n as u64 + 1);
            assert_eq!(one, q);
            core.live_handle(&mut mem, q);
            // (r's place, and one behind q)
            let _full = [(); 2].map(|()| core.new_bytes(&mut mem, &vec![7; n]));
            let two = M { mem: &mut mem, core: &mut core }.realloc(q, 5 * n as u64);
            assert_ne!(two, q);
            refused(&mut core, &mut mem, q);
            core.live_handle(&mut mem, two);
        }
    }

    /// Of two handles used in turn, the one whose block is freed is refused,
    /// also once a new block has its address; the other stays good.
    #[test]
    fn either_of_two_handles_in_turn_is_refused_once_freed() {
        for (n, freed, last) in [24, 300, 100_000].into_iter().flat_map(|n| [(n, 0, 0), (n, 0, 1), (n, 1, 0), (n, 1, 1)]) {
            let (mut mem, mut core) = Core::new(&[], 64 << 20);
            let blocks = [(); 2].map(|()| core.new_bytes(&mut mem, &vec![7; n]));
            let handles = blocks.map(|p| p.add(8));
            for k in [last, 1 - last, last, 1 - last, last] {
                core.live_handle(&mut mem, handles[k]);
            }
            core.free(&mut mem, blocks[freed]);
            let new = core.new_bytes(&mut mem, &vec![7; n]);
            assert_eq!(new.off(), blocks[freed].off());
            for _ in 0..2 {
                assert!(panics(|| core.live_handle(&mut mem, handles[freed])).contains("dangling"), "{n} {freed} {last}");
                core.stopped();
                core.live_handle(&mut mem, handles[1 - freed]);
                core.live_handle(&mut mem, new.add(8));
            }
        }
    }

    /// A pointer to a freed large block stays dead whatever becomes of its
    /// chunks: a second free, a realloc and the API's test of a handle stop.
    #[test]
    fn a_freed_large_block_stays_dead() {
        let (mut mem_, mut core_) = Core::new(&[], 64 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        const N: u64 = 200_000;
        fn dead(m: &mut M, old: &[Ptr], when: &str) {
            for &p in old {
                assert!(!m.is_live(p), "{when}: {p:?} is live");
                assert!(panics(|| m.free(p)).contains("pointer"), "{when}: {p:?} freed twice");
                assert!(panics(|| { m.realloc(p, 10); }).contains("pointer"), "{when}: {p:?} made larger");
                assert!(panics(|| m.live_handle(p)).contains("dangling"), "{when}: {p:?} as a handle");
            }
        }
        let old = [0; 3].map(|_| m.malloc(N));
        let kept = m.malloc(N);
        // joined with the one before it, the one after it, and both
        m.free(old[0]);
        m.free(old[2]);
        dead(m, &[old[0], old[2]], "alone");
        m.free(old[1]);
        dead(m, &old, "joined");
        // given to another block: all of them to one, a part to a smaller
        // one and the rest free, or to small blocks
        for n in [3 * N, N, N / 2, N + N / 2] {
            let new = m.malloc(n);
            assert_eq!(new.off(), old[0].off());
            m.memset(new, 0xff, n);
            dead(m, &old, "in another block");
            m.free(new);
            dead(m, &old, "in another freed block");
        }
        let small: Vec<Ptr> = (0..2000).map(|_| m.malloc(300)).collect();
        assert!(small.iter().any(|s| s.off() > old[2].off() && s.off() < kept.off()));
        dead(m, &old, "in small blocks");
        // cut off at the heap's end, and when the heap has grown over it again
        let last = [0; 2].map(|_| m.malloc(N));
        m.free(last[0]);
        m.free(last[1]);
        assert!(m.brk <= last[0].off());
        dead(m, &last, "cut off");
        for n in [N, 3 * N] {
            let new = m.malloc(n);
            assert_eq!(new.off(), last[0].off());
            m.memset(new, 0xff, n);
            dead(m, &last, "below the heap's end again");
            m.free(new);
        }
        // (nothing that lives was harmed)
        assert!(m.is_live(kept) && small.iter().all(|&s| m.is_live(s)));
    }

    /// A large block grows where it is when what is behind it is free: at the
    /// heap's end, into all of a free run or a part of it. Its bytes stay,
    /// the new ones are zero, and nothing else is touched.
    #[test]
    fn a_large_block_grows_in_place() {
        let (mut mem_, mut core_) = Core::new(&[], 64 << 20);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        const N: u64 = 100_000;
        fn grown(m: &mut M, p: Ptr, old: u64, n: u64, stays: bool) -> Ptr {
            let q = m.realloc(p, n);
            assert_eq!(q == p, stays, "{old} to {n}");
            assert!(m.is_live(q.add(n as i64 - 1)) && m.size_of(q) == n as usize);
            assert!(m.bytes(q, old as usize).iter().all(|&b| b == 7), "{old} to {n}: its bytes");
            assert!(m.bytes(q.add(old as i64), (n - old) as usize).iter().all(|&b| b == 0), "{old} to {n}: zero");
            m.memset(q, 7, n);
            q
        }
        // at the heap's end, also over what was used and cut off
        let gone = m.malloc(5 * N);
        m.memset(gone, 0xff, 5 * N);
        m.free(gone);
        let mut p = m.malloc(N);
        m.memset(p, 7, N);
        for k in 1..80 {
            p = grown(m, p, k * N, (k + 1) * N, true);
        }
        m.free(p);
        // into the run after it, up to the next block and no further
        let [a, b, c, d] = [0; 4].map(|_| m.malloc(N));
        for (q, v) in [(a, 7), (b, 0xff), (c, 0xff), (d, 9)] {
            m.memset(q, v, N);
        }
        m.free(b);
        m.free(c);
        let a = grown(m, a, N, 2 * N, true);
        let a = grown(m, a, 2 * N, 3 * N, true);
        assert!(!m.is_live(b) && !m.is_live(c) && m.runs.len() == m.runs_by_len.len());
        let moved = grown(m, a, 3 * N, 5 * N, false);
        assert!(!m.is_live(a) && m.is_live(moved));
        assert!(m.bytes(d, N as usize).iter().all(|&b| b == 9));
        // no room at all: null, and the block is as it was
        assert!(m.realloc(moved, 1 << 30).is_null());
        assert!(m.is_live(moved) && m.size_of(moved) == 5 * N as usize);
        m.free(d);
        m.free(moved);
        assert!(m.runs.is_empty() && m.runs_by_len.is_empty());
    }

    /// Database pages of every size with what SQLite keeps beside each lose at
    /// most a seventh of the heap (ox-sqlite issue 49: one of 16 KiB took
    /// 32), and freed ones are used again.
    #[test]
    fn pages_lose_little() {
        for page in [512u64, 1024, 2048, 4096, 8192, 16384, 32768, 65536] {
            let (mut mem_, mut core_) = Core::new(&[], 16 << 20);
            let m = &mut M { mem: &mut mem_, core: &mut core_ };
            let n = page + 280;
            let start = m.brk;
            let mut p: Vec<Ptr> = (0..(4 << 20) / n).map(|_| m.malloc(n)).collect();
            assert!(p.iter().all(|&q| m.is_live(q.add(8)) && m.is_live(q.add(n as i64 - 1))), "{page}");
            let (end, used) = (m.brk, p.len() as u64 * n);
            // (and the unused rest of the last chunks)
            assert!((end - start) as u64 <= used * 7 / 6 + (1 << 16), "{page}: {} bytes for {used}", end - start);
            for q in p.iter_mut().step_by(2) {
                let old = *q;
                m.memset(old, 0xff, n);
                m.free(old);
                *q = m.malloc(n);
                assert!(!m.is_live(old.add(8)) && m.bytes(*q, n as usize).iter().all(|&b| b == 0), "{page}");
            }
            assert_eq!(m.brk, end, "{page}");
        }
    }

    /// A copy of every length to 40, apart and overlapping both ways.
    #[test]
    fn small_copies_as_any() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let p = m.malloc(128);
        for n in 0..=40usize {
            for (from, to) in [(0i64, 64i64), (8, 5), (5, 8), (3, 3)] {
                let init: Vec<u8> = (0..128u32).map(|i| (i * 7 + 1) as u8).collect();
                m.bytes_mut(p, 128).copy_from_slice(&init);
                let mut want = init.clone();
                want.copy_within(from as usize..from as usize + n, to as usize);
                assert_eq!(m.memcpy(p.add(to), p.add(from), n as u64), p.add(to));
                assert_eq!(m.bytes(p, 128), &want[..], "n {n} from {from} to {to}");
            }
        }
    }

    /// What an access checks (D65): null and addresses below the memory,
    /// addresses past its end, a function pointer; not the object.
    #[test]
    fn an_access_is_inside_the_memory() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        assert!(panics(|| {
            m.ld::<i32>(Ptr::NULL);
        })
        .contains("read through a null pointer"));
        assert!(panics(|| m.st(Ptr::NULL.add(8), 1i32)).contains("write through a null pointer"));
        assert!(panics(|| {
            m.ld::<i32>(Ptr::func(3));
        })
        .contains("through a function pointer"));
        assert!(panics(|| {
            m.ld::<u8>(Ptr::from_addr(0xfff0_0000));
        })
        .contains("outside the program's memory"));
        let p = m.malloc(10);
        // a window over a shorter object is inside the memory (C's reduced
        // records, a shared check's range); its bytes past the object are
        // other bytes
        assert_eq!(m.bytes(p, 64).len(), 64);
        assert_eq!(m.bytes_mut(p, 4096).len(), 4096);
        assert!(panics(|| {
            m.bytes(p, usize::MAX);
        })
        .contains("outside the program's memory"));
        m.free(p);
    }

    /// What `free`, `realloc` and the API's liveness check: a pointer that
    /// is not a live block's start, also one whose address another block
    /// has now.
    #[test]
    fn a_stale_pointer_is_not_a_live_block() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let p = m.malloc(8);
        m.free(p);
        assert!(panics(|| m.free(p)).contains("dangling pointer"));
        let q = m.malloc(8);
        assert_eq!(q.off(), p.off());
        assert_ne!(q, p);
        assert!(m.is_live(q) && !m.is_live(p));
        assert!(panics(|| m.free(p)).contains("invalid pointer"));
        assert!(panics(|| {
            m.realloc(p, 64);
        })
        .contains("invalid pointer"));
        assert!(panics(|| m.free(q.add(4))).contains("invalid pointer"));
        let local = m.alloca(8);
        assert!(panics(|| m.free(local)).contains("invalid pointer"));
        // a header the program overwrote
        m.st(q.add(-8), 0u64);
        assert!(panics(|| m.free(q)).contains("invalid pointer"));
    }

    /// A pointer anywhere into a block is known live or stale from its
    /// chunk (what the API tests a handle with: SQLite's handles are 8
    /// bytes into their blocks); small blocks and runs of chunks alike.
    #[test]
    fn a_pointer_into_a_block_is_live_while_its_block_is() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        for n in [24u64, 1000, 5000, 20_000, 300_000] {
            let p = m.malloc(n);
            let inner = [p.add(8), p.add(n as i64 - 1)];
            assert!(inner.iter().all(|&q| m.is_live(q) && m.is_live_in(q)), "{n}");
            m.free(p);
            assert!(inner.iter().all(|&q| !m.is_live(q) && !m.is_live_in(q)), "{n} freed");
            // the next block of that size has the address; the old pointers stay stale
            let again = m.malloc(n);
            assert_eq!(again.off(), p.off(), "{n}");
            assert!(m.is_live(again.add(8)) && !m.is_live(inner[0]), "{n} reused");
            m.free(again);
        }
        // what is not in the heap has no serial number: not tested
        let local = m.alloca(16);
        assert!(m.is_live_in(local) && m.is_live_in(Ptr::global(G_BASE)) && m.is_live_in(Ptr::NULL));
        assert!(!m.is_live(local));
    }

    #[test]
    fn globals_and_relocs() {
        static G: [Global; 2] = [
            Global { addr: G_BASE, size: 4, init: &[1, 0, 0, 0], relocs: &[] },
            Global { addr: G_BASE + 16, size: 8, init: &[], relocs: &[Reloc { off: 0, to: Target::Global(G_BASE), add: 0 }] },
        ];
        let (mut mem_, mut core_) = Core::new(&G, 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        assert_eq!(m.g(1), Ptr::global(G_BASE + 16));
        let p: Ptr = m.ld(m.g(1));
        assert_eq!(m.ld::<i32>(p), 1);
    }

    #[test]
    fn frames_free_locals() {
        let (mut mem_, mut state_) = Runtime::new(&[]);
        let (mem, m) = (&mut mem_[..], &mut state_);
        let kept = m.framed(|m| {
            let a = m.alloca(mem, 4);
            mem.st(a, 5i32);
            let b = m.alloca(mem, 24);
            assert_eq!(b.off(), a.off() + 16);
            a
        });
        // the next frame's local has its place, zeroed
        let again = m.framed(|m| {
            let a = m.alloca(mem, 4);
            assert_eq!(mem.ld::<i32>(a), 0);
            a
        });
        assert_eq!(again, kept);
        // a stack that needs more than its first part goes on in the second,
        // and back
        for _ in 0..3 {
            m.framed(|m| {
                let a = m.alloca(mem, STACK_FIRST as u64 - 1024);
                let b = m.framed(|m| {
                    let b = m.alloca(mem, 4096);
                    let c = m.alloca(mem, STACK_SIZE as u64 / 2);
                    assert!(b.off() > a.off() + STACK_FIRST && c.off() == b.off() + 4096);
                    mem.memset(b, 0xff, 4096);
                    b
                });
                // (what fits the first part is in it again)
                let d = m.alloca(mem, 512);
                assert_eq!(d.off(), a.off() + STACK_FIRST - 1024);
                assert_eq!(m.framed(|m| m.alloca(mem, 4096)), b);
                assert!(mem.bytes(b, 4096).iter().all(|&x| x == 0));
            });
        }
        // the stack is bounded
        assert!(panics(|| {
            m.framed(|m| {
                m.alloca(mem, STACK_SIZE as u64 + 1);
            })
        })
        .contains("stack overflow"));
    }

    #[test]
    fn views() {
        // struct r { int a; void *p; unsigned f : 3, g : 5; } through its
        // views, as the translator generates them; a record shorter than
        // its type (an allocation that stops after `a`) has its view too
        struct R {}
        struct RView<'a>(&'a [u8]);
        struct RViewMut<'a>(&'a mut [u8]);
        impl Record for R {
            const SIZE: usize = 24;
            type View<'a> = RView<'a>;
            type ViewMut<'a> = RViewMut<'a>;
            fn view(b: &[u8]) -> RView<'_> {
                RView(b)
            }
            fn view_mut(b: &mut [u8]) -> RViewMut<'_> {
                RViewMut(b)
            }
        }
        let (mut mem_, mut state_) = Runtime::new(&[]);
        let m = &mut M { mem: &mut mem_, core: &mut state_.core };
        let p = m.malloc(24);
        let v = m.view_mut::<R>(p);
        set(v.0, 0, -5i32);
        set(v.0, 8, p);
        set_bits(v.0, 16, 8, 3, 5, false, 21);
        set_bits(v.0, 16, 8, 0, 3, false, 6);
        let v = m.view::<R>(p);
        assert_eq!(get::<i32>(v.0, 0), -5);
        assert_eq!(get::<Ptr>(v.0, 8), p);
        assert_eq!(get_bits(v.0, 16, 8, 3, 5, false), 21);
        assert_eq!(get_bits(v.0, 16, 8, 0, 3, true), -2);
        assert_eq!(m.ld::<u8>(p.add(16)), 21 << 3 | 6);
        let short = m.malloc(4);
        m.st(short, 7i32);
        assert_eq!(get::<i32>(m.view::<R>(short).0, 0), 7);
        m.free(short);
        m.free(p);
    }

    #[test]
    fn varargs() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let ap = m.alloca(24);
        let args = m.va(&[Va::I(3), Va::F(2.5), Va::P(Ptr::NULL)]);
        m.va_start(ap, args);
        assert_eq!(m.va_arg::<i32>(ap), 3);
        assert_eq!(m.va_arg::<f64>(ap), 2.5);
        assert!(m.va_arg::<Ptr>(ap).is_null());
    }

    /// A library's instance with `path` open, to be kept to the process.
    fn instance(path: &std::path::Path, flags: i32) -> (Vec<u8>, Runtime, i32) {
        opened(path, flags, true)
    }

    fn opened(path: &std::path::Path, flags: i32, kept: bool) -> (Vec<u8>, Runtime, i32) {
        let (mut mem, mut state) = Runtime::for_library(&[], true).unwrap();
        let name = state.core.new_cstr(&mut mem, &posix::from_host_path(path));
        let mut open = |state: &mut Runtime| {
            let va = state.core.malloc(&mut mem, 8);
            mem.st(va, 0o600i32);
            let fd = posix::open(&mut mem, &mut state.core, name, flags, va);
            assert!(fd >= 0);
            let st = state.core.malloc(&mut mem, posix::STAT_SIZE as u64);
            assert_eq!(posix::fstat(&mut mem, &mut state.core, fd, st), 0);
            state.core.free(&mut mem, st);
            fd
        };
        let fd = if kept { state.keeping(open) } else { open(&mut state) };
        assert!(!state.core.posix.keeping);
        (mem, state, fd)
    }

    /// `fcntl` with a lock: Ok (F_GETLK: the type it gives), or errno.
    fn lock(i: &mut (Vec<u8>, Runtime, i32), cmd: i32, ty: i32, start: i64, len: i64) -> Result<i32, i32> {
        let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
        let p = m.malloc(posix::FLOCK_SIZE as u64);
        m.st(p, ty as i16);
        m.st(p.add(2), libc::SEEK_SET as i16);
        m.st(p.add(8), start);
        m.st(p.add(16), len);
        let va = m.malloc(8);
        m.st(va, p);
        let r = posix::fcntl64(m.mem, m.core, i.2, cmd, va);
        let ty = m.ld::<i16>(p) as i32;
        m.free(va);
        m.free(p);
        if r == 0 { Ok(ty) } else { Err(m.ld::<i32>(m.errno())) }
    }

    /// A database without pages: a program in C that has committed while the
    /// journal was brought to the disk keeps what it wrote, also when the journal
    /// is rolled back later; the instance's own first pages are in nobody's way.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn the_first_pages_are_not_written_over_anothers() {
        let _p = processes();
        use libc::{F_RDLCK, F_SETLK, F_WRLCK, O_CREAT, O_RDWR};
        let path = std::env::temp_dir().join(format!("crt-first-pages-{}", std::process::id()));
        for (theirs, by) in [(false, posix::fsync as fn(&mut [u8], &mut Core, i32) -> i32), (true, posix::fsync), (true, posix::fdatasync)] {
            std::fs::write(&path, "").unwrap();
            let mut a = instance(&path, O_RDWR);
            for (ty, at, n) in [(F_RDLCK, 2, 510), (F_WRLCK, 1, 1), (F_WRLCK, 2, 510)] {
                assert_eq!(lock(&mut a, F_SETLK, ty, 0x4000_0000 + at, n), Ok(ty));
            }
            let (mem, core) = (&mut a.0, &mut a.1.core);
            let name = core.new_cstr(mem, format!("{}-journal", path.display()).as_bytes());
            let mode = core.malloc(mem, 8);
            mem.st(mode, 0o600i32);
            let journal = posix::open(mem, core, name, O_RDWR | O_CREAT, mode);
            assert!(journal >= 0);
            let page = core.malloc(mem, 512);
            assert_eq!(posix::pwrite64(mem, core, journal, page, 512, 0), 512);
            if theirs {
                std::fs::write(&path, [7; 512]).unwrap();
            }
            assert_eq!(by(mem, core, journal), if theirs { -1 } else { 0 });
            let own = std::fs::read_dir(format!("{}-journal", path.display())).unwrap().next().unwrap().unwrap();
            assert_eq!(own.metadata().unwrap().len(), if theirs { 0 } else { 512 });
            if !theirs {
                assert_eq!(posix::pwrite64(mem, core, a.2, page, 512, 0), 512);
                assert_eq!(by(mem, core, journal), 0);
            }
            drop(a);
        }
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(format!("{}-journal", path.display()));
    }

    #[test]
    fn a_librarys_instances_lock_a_file_as_processes() {
        let _p = processes();
        use libc::{F_GETLK, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDWR};
        let path = std::env::temp_dir().join(format!("crt-lock-{}", std::process::id()));
        std::fs::write(&path, [0u8; 64]).unwrap();
        let (mut a, mut b) = (instance(&path, O_RDWR), instance(&path, O_RDWR));
        let refused = Err(libc::EAGAIN);
        assert_eq!(lock(&mut a, F_SETLK, F_RDLCK, 10, 5), Ok(F_RDLCK));
        assert_eq!(lock(&mut b, F_SETLK, F_RDLCK, 12, 5), Ok(F_RDLCK));
        assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, 10, 5), refused);
        assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, 10, 2), Ok(F_WRLCK));
        assert_eq!(lock(&mut b, F_GETLK, F_RDLCK, 11, 1), Ok(F_WRLCK));
        assert_eq!(lock(&mut b, F_GETLK, F_WRLCK, 13, 1), Ok(F_RDLCK));
        assert_eq!(lock(&mut b, F_GETLK, F_WRLCK, 15, 0), Ok(F_UNLCK));
        // its own locks are not in an instance's way, and a part is given back
        assert_eq!(lock(&mut a, F_GETLK, F_WRLCK, 10, 2), Ok(F_UNLCK));
        assert_eq!(lock(&mut a, F_SETLK, F_UNLCK, 11, 1), Ok(F_UNLCK));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 11, 1), Ok(F_WRLCK));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 10, 1), refused);
        // another process: what was locked is kept from it until the file is
        // closed, from when an instance that has the file gives a lock back
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        {
            use nix::fcntl::{FcntlArg, fcntl};
            let f = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
            let free = |at: i64| {
                let mut fl = nix::libc::flock { l_type: F_RDLCK as i16, l_whence: 0, l_start: at, l_len: 1, l_pid: 0 };
                fcntl(&f, FcntlArg::F_OFD_GETLK(&mut fl)).unwrap();
                fl.l_type as i32 == F_UNLCK
            };
            assert!(free(9) && free(17) && !free(10) && !free(16));
            assert_eq!(lock(&mut b, F_SETLK, F_UNLCK, 11, 1), Ok(F_UNLCK));
            assert_eq!(lock(&mut a, F_SETLK, F_UNLCK, 0, 0), Ok(F_UNLCK));
            assert_eq!(lock(&mut b, F_SETLK, F_UNLCK, 0, 0), Ok(F_UNLCK));
            assert!(!free(10) && !free(16));
            // (an instance gone, as a process killed, holds nothing)
            assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, 0, 1), Ok(F_WRLCK));
            drop(a);
            assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 0, 1), Ok(F_WRLCK));
            assert_eq!(posix::close(&mut b.0, &mut b.1.core, b.2), 0);
            assert!(free(0) && free(10) && free(16));
            // a file only read: others may read it too, and it is not kept
            let mut c = instance(&path, libc::O_RDONLY);
            assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 3, 2), Ok(F_RDLCK));
            assert!(free(3));
            let fl = |ty: i32| nix::libc::flock { l_type: ty as i16, l_whence: 0, l_start: 4, l_len: 1, l_pid: 0 };
            assert!(fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_WRLCK))).is_err());
            assert_eq!(lock(&mut c, F_SETLK, F_UNLCK, 3, 2), Ok(F_UNLCK));
            assert!(fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_WRLCK))).is_ok());
            assert_eq!(lock(&mut c, F_GETLK, F_RDLCK, 3, 2), Ok(F_WRLCK));
            assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 3, 2), refused);
            drop(c);
            assert!(fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_UNLCK))).is_ok());
            // a file opened as any other: this process has the locks its
            // instances have, no more and no longer
            let (mut a, mut b) = (opened(&path, O_RDWR, false), opened(&path, O_RDWR, false));
            let other = |ty: i32| {
                let r = fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(ty))).is_ok();
                fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_UNLCK))).unwrap();
                r
            };
            assert_eq!(lock(&mut a, F_SETLK, F_RDLCK, 4, 1), Ok(F_RDLCK));
            assert_eq!(lock(&mut b, F_SETLK, F_RDLCK, 4, 1), Ok(F_RDLCK));
            assert_eq!((other(F_RDLCK), other(F_WRLCK)), (true, false));
            assert_eq!(lock(&mut a, F_SETLK, F_UNLCK, 4, 1), Ok(F_UNLCK));
            assert_eq!((other(F_RDLCK), other(F_WRLCK)), (true, false));
            assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 4, 1), Ok(F_WRLCK));
            assert_eq!((other(F_RDLCK), other(F_WRLCK)), (false, false));
            assert_eq!(lock(&mut b, F_SETLK, F_RDLCK, 4, 1), Ok(F_RDLCK));
            assert_eq!((other(F_RDLCK), other(F_WRLCK)), (true, false));
            assert_eq!(lock(&mut b, F_SETLK, F_UNLCK, 4, 1), Ok(F_UNLCK));
            assert!(other(F_WRLCK));
            // opened to be kept too, by another instance: kept from when it
            // has it until it is closed, whoever locks it
            let mut c = instance(&path, O_RDWR);
            assert_eq!(lock(&mut a, F_SETLK, F_RDLCK, 4, 1), Ok(F_RDLCK));
            fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_RDLCK))).unwrap();
            assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 4, 1), refused);
            fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_UNLCK))).unwrap();
            assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 4, 1), Ok(F_RDLCK));
            assert_eq!(lock(&mut a, F_SETLK, F_UNLCK, 4, 1), Ok(F_UNLCK));
            assert!(!other(F_RDLCK));
            // (a lock given back by one that has no other: it has not got it)
            assert_eq!(lock(&mut c, F_SETLK, F_UNLCK, 4, 1), Ok(F_UNLCK));
            assert!(other(F_WRLCK));
            assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 4, 2), Ok(F_RDLCK));
            assert_eq!(lock(&mut c, F_SETLK, F_UNLCK, 4, 1), Ok(F_UNLCK));
            assert_eq!(lock(&mut c, F_SETLK, F_UNLCK, 5, 1), Ok(F_UNLCK));
            assert!(!other(F_RDLCK));
            for at in [5, 7] {
                assert_eq!(lock(&mut b, F_SETLK, F_RDLCK, at, 1), Ok(F_RDLCK));
                assert_eq!(lock(&mut b, F_SETLK, F_UNLCK, at, 1), Ok(F_UNLCK));
            }
            assert!(!free(5) && !free(7));
            // closed: what the others have stays, as they have it
            assert_eq!(lock(&mut a, F_SETLK, F_RDLCK, 4, 1), Ok(F_RDLCK));
            assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, 7, 1), Ok(F_WRLCK));
            assert_eq!(posix::close(&mut c.0, &mut c.1.core, c.2), 0);
            assert_eq!((other(F_RDLCK), other(F_WRLCK)), (true, false));
            assert!(free(5) && !free(7));
            drop((a, b, c));
            assert!(other(F_WRLCK) && free(7));
        }
        let _ = std::fs::remove_file(&path);
    }

    /// SQLite's locks on a database: PENDING, RESERVED and the range of those
    /// who read.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    const DB_PENDING: (i64, i64) = (0x4000_0000, 1);
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    const DB_RESERVED: (i64, i64) = (0x4000_0001, 1);
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    const DB_SHARED: (i64, i64) = (0x4000_0002, 510);

    /// A program in C that reads has looked for the journal already, and may
    /// write next: who comes now is refused, each time, and leaves no guard.
    #[cfg(feature = "host")]
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn a_program_that_reads_is_seen() {
        let _p = processes();
        use libc::{F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDONLY, O_RDWR};
        let dir = std::env::temp_dir().join(format!("crt-c-reads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let (path, folder) = (dir.join("a"), dir.join("a-journal"));
        std::fs::write(&path, [1; 512]).unwrap();
        let c = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let c_locks = |ty: i32| {
            let fl = nix::libc::flock { l_type: ty as i16, l_whence: 0, l_start: DB_SHARED.0, l_len: DB_SHARED.1, l_pid: 0 };
            nix::fcntl::fcntl(&c, nix::fcntl::FcntlArg::F_OFD_SETLK(&fl)).unwrap();
        };
        for (flags, kept) in [(O_RDONLY, true), (O_RDWR, false), (O_RDWR, true)] {
            let mut i = opened(&path, flags, kept);
            c_locks(nix::libc::F_RDLCK as i32);
            for _ in 0..3 {
                assert_eq!(lock(&mut i, F_SETLK, F_RDLCK, DB_PENDING.0, DB_PENDING.1), Err(libc::EAGAIN));
                assert!(!folder.exists());
            }
            c_locks(nix::libc::F_UNLCK as i32);
            assert_eq!(lock(&mut i, F_SETLK, F_RDLCK, DB_PENDING.0, DB_PENDING.1), Ok(F_RDLCK));
            assert!(folder.is_dir());
            assert_eq!(lock(&mut i, F_SETLK, F_RDLCK, DB_SHARED.0, DB_SHARED.1), Ok(F_RDLCK));
            assert_eq!(lock(&mut i, F_SETLK, F_UNLCK, DB_PENDING.0, DB_PENDING.1), Ok(F_UNLCK));
            if flags == O_RDWR {
                assert_eq!(lock(&mut i, F_SETLK, F_WRLCK, DB_RESERVED.0, DB_RESERVED.1), Ok(F_WRLCK));
            }
            drop(i);
            assert!(!folder.exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The guard's folder was removed while it was relied on: who has read
    /// before may not write any more, the next transaction may; and a folder
    /// that was renamed with the database is the same.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn a_guard_that_was_removed_is_made_again() {
        let _p = processes();
        use libc::{F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDWR};
        let dir = std::env::temp_dir().join(format!("crt-guard-gone-{}", std::process::id()));
        for kept in [false, true] {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("one")).unwrap();
            let (path, folder) = (dir.join("one/a"), dir.join("one/a-journal"));
            std::fs::write(&path, [1; 512]).unwrap();
            let mut i = opened(&path, O_RDWR, kept);
            let read = |i: &mut (Vec<u8>, Runtime, i32)| {
                assert_eq!(lock(i, F_SETLK, F_RDLCK, DB_PENDING.0, DB_PENDING.1), Ok(F_RDLCK));
                assert_eq!(lock(i, F_SETLK, F_RDLCK, DB_SHARED.0, DB_SHARED.1), Ok(F_RDLCK));
                assert_eq!(lock(i, F_SETLK, F_UNLCK, DB_PENDING.0, DB_PENDING.1), Ok(F_UNLCK));
            };
            read(&mut i);
            std::fs::remove_dir(&folder).unwrap();
            for _ in 0..3 {
                assert_eq!(lock(&mut i, F_SETLK, F_WRLCK, DB_RESERVED.0, DB_RESERVED.1), Err(libc::EAGAIN), "{kept}");
                assert!(folder.is_dir());
            }
            assert_eq!(lock(&mut i, F_SETLK, F_UNLCK, 0, 0), Ok(F_UNLCK));
            read(&mut i);
            assert_eq!(lock(&mut i, F_SETLK, F_WRLCK, DB_RESERVED.0, DB_RESERVED.1), Ok(F_WRLCK));
            assert_eq!(lock(&mut i, F_SETLK, F_UNLCK, DB_RESERVED.0, DB_RESERVED.1), Ok(F_UNLCK));
            std::fs::rename(dir.join("one"), dir.join("two")).unwrap();
            assert_eq!(lock(&mut i, F_SETLK, F_WRLCK, DB_RESERVED.0, DB_RESERVED.1), Ok(F_WRLCK));
            drop(i);
            assert_eq!(std::fs::read_dir(dir.join("two")).unwrap().count(), 1);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A process was killed and has left its log. The next one is about to make
    /// the index from that, as somebody removes the guard's folder: it goes on.
    /// Its index says nothing yet, so nothing is wrong with the log.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn a_log_that_nobody_has_read_yet_is_not_another_programs() {
        let _p = processes();
        use libc::{EAGAIN, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_CREAT, O_RDWR};
        const WRITER: i64 = 120;
        let dir = std::env::temp_dir().join(format!("crt-log-left-{}", std::process::id()));
        for read in [false, true] {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            let (path, folder) = (dir.join("a"), dir.join("a-journal"));
            std::fs::write(&path, [1; 512]).unwrap();
            std::fs::write(dir.join("a-wal"), [2; 32 + 536]).unwrap();
            let mut i = opened(&path, O_RDWR, false);
            lock(&mut i, F_SETLK, F_RDLCK, DB_PENDING.0, DB_PENDING.1).unwrap();
            lock(&mut i, F_SETLK, F_RDLCK, DB_SHARED.0, DB_SHARED.1).unwrap();
            lock(&mut i, F_SETLK, F_UNLCK, DB_PENDING.0, DB_PENDING.1).unwrap();
            let name = i.1.core.new_cstr(&mut i.0, &posix::from_host_path(&dir.join("a-wal")));
            let va = i.1.core.malloc(&mut i.0, 8);
            i.0.st(va, 0o600i32);
            assert!(posix::open(&mut i.0, &mut i.1.core, name, O_RDWR | O_CREAT, va) >= 0);
            let index = open_index(&mut i, &dir.join("a-shm"));
            i.2 = index;
            lock(&mut i, F_SETLK, F_RDLCK, 128, 1).unwrap();
            let head = map(&mut i, 32768);
            if read {
                // (an index of another log than this one)
                i.0.st(head.add(14), 512u16);
                i.0.st(head.add(16), 1u32);
            }
            std::fs::remove_dir(&folder).unwrap();
            assert_eq!(lock(&mut i, F_SETLK, F_WRLCK, WRITER, 1), if read { Err(EAGAIN) } else { Ok(F_WRLCK) });
            assert!(folder.is_dir());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// fcntl(fd, F_SETLK, ty on [start, start + len)) in `m`: 0, or its errno.
    fn set_lock(m: &mut M, fd: i32, ty: i32, start: i64, len: i64) -> i32 {
        let va = m.block(8 + posix::FLOCK_SIZE, Kind::Heap);
        let p = va.add(8);
        m.st(va, p);
        m.st(p, ty as i16);
        m.st(p.add(2), linux_abi::SEEK_SET as i16);
        m.st(p.add(8), start);
        m.st(p.add(16), len);
        if posix::fcntl(m.mem, m.core, fd, linux_abi::F_SETLK, va) == 0 { 0 } else { m.ld::<i32>(m.errno()) }
    }

    /// What a heap had in use for a while goes back to the system at a next
    /// call, from its end and from between what lives (ox-sqlite issue 109):
    /// the memory is a new one, what lives has its bytes and its address, what
    /// was freed is still found to be, and new blocks are zero.
    #[test]
    fn a_heap_gives_up_what_it_does_not_use() {
        let (mut mem, mut a) = Core::new(&[], 256 << 20);
        let own: Vec<(Ptr, u64)> = (1..400u64).map(|i| (a.malloc(&mut mem, i * 37), i * 37)).collect();
        for &(p, n) in &own {
            mem.memset(p, (n % 251) as i32 + 1, n);
        }
        for (large, small) in [(20 << 20, 0), (0, 5000), (3 << 20, 1000)] {
            let sizes = std::iter::repeat_n(4400, small).chain(std::iter::repeat_n(large, if large > 0 { 4 } else { 0 }));
            let freed: Vec<Ptr> = sizes
                .map(|n| {
                    let p = a.malloc(&mut mem, n);
                    mem.memset(p, 0xff, n)
                })
                .collect();
            // (one that lives, behind them: the heap's end stays)
            let last = a.malloc(&mut mem, 100_000);
            mem.memset(last, 9, 100_000);
            let at = mem.as_ptr();
            a.grown(&mut mem);
            assert_eq!(mem.as_ptr(), at, "in use");
            freed.iter().for_each(|&p| a.free(&mut mem, p));
            a.owed = None;
            // (it may wait for the clock)
            (0..200).for_each(|_| a.grown(&mut mem));
            assert_ne!(mem.as_ptr(), at, "{large} {small}: nothing was given up");
            assert!(a.touched as usize * (CHUNK as usize) < 6 << 20 && a.giving_up.is_none());
            assert!(own.iter().all(|&(p, n)| a.is_live(&mut mem, p) && mem.bytes(p, n as usize).iter().all(|&b| b as u64 == n % 251 + 1)));
            assert!(a.is_live(&mut mem, last) && mem.bytes(last, 100_000).iter().all(|&b| b == 9));
            assert!(freed.iter().all(|&p| !a.is_live(&mut mem, p)));
            for n in [300u64, 4400, 70_000, 9 << 20] {
                let p = a.malloc(&mut mem, n);
                assert!(mem.bytes(p, n as usize).iter().all(|&b| b == 0), "{n}");
                mem.memset(p, 0xee, n);
                a.free(&mut mem, p);
            }
            a.free(&mut mem, last);
        }
        // again at once: not before some time has passed
        let p = a.malloc(&mut mem, 60 << 20);
        a.owed = Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        a.free(&mut mem, p);
        let at = mem.as_ptr();
        (0..1000).for_each(|_| a.grown(&mut mem));
        assert!(mem.as_ptr() == at && a.giving_up.is_some());
        // and not when it is in use again
        let p = a.malloc(&mut mem, 60 << 20);
        a.owed = None;
        (0..200).for_each(|_| a.grown(&mut mem));
        assert!(mem.as_ptr() == at && a.giving_up.is_none() && a.look_at == a.grow_at);
        a.free(&mut mem, p);
        a.grown(&mut mem);
        assert_ne!(mem.as_ptr(), at);
    }

    /// A call that was refused a block, and gave back what it had, finds more
    /// memory the next time, also where the heap has pages to give up first
    /// (ox-sqlite issue 177).
    #[test]
    fn a_refused_block_makes_the_memory_grow() {
        refused_until_it_grows(Core::new(&[], 64 << 20));
        refused_until_it_grows(aside(64 << 20));
    }

    /// A memory set aside, as where the program's allocator writes the zeros.
    fn aside(n: usize) -> (Vec<u8>, Core) {
        let (mem, a) = Core::new(&[], n);
        let mut m = set_aside(mem.len()).unwrap();
        m.copy_from_slice(&mem);
        (m, a)
    }

    /// One that was set aside grows where it is, by what is needed, and is
    /// smaller again when little of it is in use (oxlift issue 70).
    #[test]
    fn a_memory_set_aside_grows_in_place() {
        let (mut mem, mut a) = aside(64 << 20);
        let (at, kept) = (mem.as_ptr(), a.new_bytes(&mut mem, b"kept"));
        let held: Vec<Ptr> = (0..40)
            .map(|i| {
                a.grown(&mut mem);
                let p = a.malloc(&mut mem, 10 << 20);
                assert!(mem.bytes(p, 10 << 20).iter().all(|&b| b == 0));
                mem.memset(p, i + 1, 10 << 20);
                p
            })
            .collect();
        a.grown(&mut mem);
        let (used, most) = (a.in_use(), mem.len());
        assert!(mem.as_ptr() == at && most >= 2 * used && most <= used / 2 * 5 + SLACK, "{used} {most}");
        assert!(held.iter().enumerate().all(|(i, &p)| mem.bytes(p, 10 << 20).iter().all(|&b| b as usize == i + 1)));
        // (a large block, asked for before)
        a.make_room(&mut mem, 300 << 20);
        let p = a.malloc(&mut mem, 300 << 20);
        assert!(mem.as_ptr() == at && !p.is_null());
        a.free(&mut mem, p);
        held.iter().for_each(|&p| a.free(&mut mem, p));
        (a.owed, a.giving_up) = (None, a.giving_up.or(Some(0)));
        a.look_again();
        (0..200).for_each(|_| a.grown(&mut mem));
        assert!(mem.len() == FILLED_MEMORY && is_set_aside(&mem), "{}", mem.len());
        assert_eq!(mem.bytes(kept, 4), b"kept");
        let p = a.malloc(&mut mem, 50 << 20);
        assert!(mem.bytes(p, 50 << 20).iter().all(|&b| b == 0));
        a.free(&mut mem, p);
        // with one that lives behind them it is as long as that needs, not more
        a.make_room(&mut mem, 400 << 20);
        let p = a.malloc(&mut mem, 400 << 20);
        let last = a.new_bytes(&mut mem, &[7; 100_000]);
        a.grown(&mut mem);
        let most = mem.len();
        a.free(&mut mem, p);
        (a.owed, a.giving_up) = (None, a.giving_up.or(Some(0)));
        a.look_again();
        (0..200).for_each(|_| a.grown(&mut mem));
        assert!(mem.len() < most / 2 && mem.len() < a.in_use() + (4 << 20), "{most} {} {}", mem.len(), a.in_use());
        assert!(mem.bytes(last, 100_000).iter().all(|&b| b == 7));
    }

    fn refused_until_it_grows((mut mem, mut a): (Vec<u8>, Core)) {
        let mut calls = 0;
        loop {
            let held: Vec<Ptr> = (0..10).map(|_| a.malloc(&mut mem, 20 << 20)).take_while(|p| !p.is_null()).collect();
            for &p in &held {
                mem.memset(p, 1, 20 << 20);
            }
            let all = held.len() == 10;
            held.iter().for_each(|&p| a.free(&mut mem, p));
            if all {
                break;
            }
            a.grown(&mut mem);
            // (others before it is made again)
            for _ in 0..3 {
                let p = a.malloc(&mut mem, 20 << 20);
                a.free(&mut mem, p);
                (a.owed, a.giving_up) = (None, a.giving_up.and(Some(0)));
                a.look_again();
                a.grown(&mut mem);
            }
            calls += 1;
            assert!(calls < 4, "{} bytes", mem.len());
        }
    }

    /// Memories start small, as on Windows, while there is one of these. (Tests
    /// beside it are content with such a memory too.)
    struct Counted(#[expect(dead_code)] std::sync::MutexGuard<'static, ()>);
    impl Counted {
        fn new() -> Counted {
            static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            count_memory(true);
            Counted(one)
        }
    }
    impl Drop for Counted {
        fn drop(&mut self) {
            count_memory(false);
        }
    }

    /// Where the system does not count what is not touched, each of many
    /// instances has a whole memory: one call can use much.
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    #[test]
    fn each_of_many_has_a_whole_memory() {
        static NONE: [Global; 0] = [];
        // (a machine with little memory, or a limit, has no such one to give)
        let _one = Counted::new();
        count_memory(false);
        if !gives(2 * LEN_MAX) {
            return;
        }
        let all: Vec<_> = (0..300).map(|_| Runtime::for_library(&NONE, true).unwrap()).collect();
        assert!(all.iter().all(|(mem, _)| mem.len() == LEN_MAX));
        // (Linux refuses a `fork` for one mapping larger than the machine's
        // memory, and makes one of those side by side; as a new one of another
        // test is until it has its hole, and what `gives` tries: those are gone
        // when it looks again)
        let at = |s: &str| usize::from_str_radix(s, 16).unwrap();
        let largest = || {
            let _one = one_at_a_time();
            let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
            let sizes = maps.lines().filter_map(|l| l.split_whitespace().next()?.split_once('-')).map(|(from, to)| at(to) - at(from));
            sizes.max().unwrap()
        };
        assert!((0..100).any(|i| {
            std::thread::sleep(std::time::Duration::from_millis(i));
            largest() < 2 * LEN_MAX
        }));
        assert!(limits().is_some_and(|left| left < u64::MAX) || all.iter().all(|(mem, a)| a.room_for_more(mem)));
    }

    /// A library's instance starts small, and grows between its calls to what
    /// the last one was refused.
    #[test]
    fn a_librarys_memory_starts_small_and_grows() {
        static NONE: [Global; 0] = [];
        let _small = Counted::new();
        let (mut mem, mut a) = Runtime::for_library(&NONE, true).unwrap();
        assert!(!a.malloc(&mut mem, 8 << 20).is_null());
        let kept = a.new_bytes(&mut mem, b"kept");
        let mut sizes = vec![mem.len()];
        while a.malloc(&mut mem, 300 << 20).is_null() {
            a.grown(&mut mem);
            sizes.push(mem.len());
            assert!(sizes.len() < 6 && sizes.is_sorted_by(|a, b| a < b), "{sizes:?}");
        }
        assert!(sizes.len() > 1);
        assert_eq!(mem.bytes(kept, 4), b"kept");
        // or at once to four times what was too little, but not for one that was
        // refused nothing
        let had = mem.len();
        assert!(!a.more_memory(&mut mem, had));
        assert!(a.malloc(&mut mem, had as u64).is_null());
        assert!(a.more_memory(&mut mem, had) && mem.len() >= (4 * had).min(LEN_MAX));
        // or to what is asked for
        assert!(a.room_for_more(&mem));
        let more: Vec<_> = (0..MANY).map(|_| Runtime::for_library(&NONE, true).unwrap()).collect();
        assert!(!a.room_for_more(&mem));
        drop(more);
        a.make_room(&mut mem, 700 << 20);
        assert!((0..2).all(|_| !a.malloc(&mut mem, 700 << 20).is_null()));
        assert_eq!(mem.bytes(kept, 4), b"kept");
        // one that turns out to be alone has at once what such a one starts with
        let (mut mem, mut b) = Runtime::for_library(&NONE, true).unwrap();
        let kept = b.new_bytes(&mut mem, b"kept");
        b.start_large(&mut mem);
        let (large, _state) = Runtime::for_library(&NONE, false).unwrap();
        assert!(mem.len() >= LIBRARY_MEMORY && large.len() >= LIBRARY_MEMORY && (cfg!(windows) || mem.len() == large.len()));
        assert_eq!(mem.bytes(kept, 4), b"kept");
        assert!(cfg!(windows) || !b.malloc(&mut mem, 1 << 30).is_null());
    }

    /// An allocator that writes a block's zeros is known by it.
    #[test]
    fn an_allocator_that_fills_is_seen() {
        assert!(fills(64, || {
            let mut v = Vec::with_capacity(FRESH);
            // (or the compiler asks for zero pages after all)
            v.resize(FRESH, std::hint::black_box(0));
            v
        }));
        // (the tests' own is the system's, which does not on Linux: elsewhere it is not
        // asked)
        assert!(!cfg!(target_os = "linux") || !fills(64, || vec![0; FRESH]));
        // nor one that takes its time, or that has to write what the program has
        // freed before it comes to new memory
        let used = || std::cell::RefCell::new((0..2 * PROBES).map(|_| vec![1; FRESH]).collect::<Vec<_>>());
        let makes = |freed: &std::cell::RefCell<Vec<Vec<u8>>>| match freed.borrow_mut().pop() {
            Some(mut v) => { v.fill(0); v }
            None => { std::thread::sleep(std::time::Duration::from_millis(1)); vec![0; FRESH] }
        };
        assert!(!cfg!(target_os = "linux") || { let freed = used(); !fills(64, || makes(&freed)) });
    }

    /// An allocator that writes what is freed is known by it, and the tests' own is
    /// none.
    #[test]
    fn an_allocator_that_wipes_is_seen() {
        struct Written(Vec<u8>);
        impl Drop for Written {
            fn drop(&mut self) {
                longer(&mut self.0, FRESH);
                std::hint::black_box(&self.0);
            }
        }
        assert!(slow(|| Some(Written(Vec::with_capacity(FRESH)))));
        // also where it gives the blocks again that the program has used
        struct Again<'a>(Vec<u8>, &'a std::cell::RefCell<Vec<Vec<u8>>>);
        impl Drop for Again<'_> {
            fn drop(&mut self) {
                let mut block = std::mem::take(&mut self.0);
                block.clear();
                longer(&mut block, FRESH);
                self.1.borrow_mut().push(block);
            }
        }
        let used = std::cell::RefCell::new(vec![vec![1; FRESH]; 2]);
        assert!(slow(|| {
            let block = used.borrow_mut().pop();
            Some(Again(block.unwrap_or_else(|| Vec::with_capacity(FRESH)), &used))
        }));
        assert!(!slow(|| Some(std::hint::black_box(Vec::<u8>::with_capacity(FRESH)))));
        assert!(!wipes());
    }

    /// The program's other threads may use as much memory as they like meanwhile:
    /// what they write is not taken for what the allocator writes, however long
    /// they hold this thread up.
    #[test]
    fn other_threads_are_not_the_allocator() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let ends = std::sync::atomic::AtomicBool::new(false);
        // (as slow as on a machine with many processors)
        let wait = || std::thread::sleep(std::time::Duration::from_millis(1));
        struct Slowed<F: Fn()>(Vec<u8>, F);
        impl<F: Fn()> Drop for Slowed<F> {
            fn drop(&mut self) {
                std::hint::black_box(&self.0);
                self.1();
            }
        }
        let (wiped, filled) = std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let mut kept = std::collections::VecDeque::new();
                    while !ends.load(std::sync::atomic::Ordering::Relaxed) {
                        kept.push_back(vec![1_u8; FRESH]);
                        if kept.len() > 4 {
                            kept.pop_front();
                        }
                    }
                });
            }
            let wiped = slow(|| Some(Slowed(Vec::with_capacity(FRESH), wait)));
            let filled = fills(64, || { wait(); vec![0; FRESH] });
            ends.store(true, std::sync::atomic::Ordering::Relaxed);
            (wiped, filled)
        });
        assert_eq!((wiped, filled), (false, false));
    }

    #[test]
    fn the_first_memory_on_windows() {
        let mib = |n: usize| n << 20;
        assert_eq!([0, 1, 7, 100].map(|live| windows_memory(live, mib(4096))), [512, 256, 64, 64].map(mib));
        assert_eq!([mib(2048), mib(800), 0].map(|left| windows_memory(0, left)), [256, 100, 64].map(mib));
        assert_eq!([0, 1, 7, 100].map(small_memory), [256, 128, 32, 32].map(mib));
    }

    #[test]
    fn the_memory_of_an_ended_instance_serves_the_next() {
        static NONE: [Global; 0] = [];
        // (tests beside this one may take the idle memory: until it is ours)
        for _ in 0..200 {
            let (fresh, _state) = Runtime::for_library(&NONE, true).unwrap();
            let (mut mem, mut a) = Runtime::for_library(&NONE, true).unwrap();
            let start = a.in_use();
            let p = a.new_bytes(&mut mem, &[0xaa; 100_000]);
            a.free(&mut mem, p);
            a.new_bytes(&mut mem, &[0xbb; 300]);
            let (used, at) = ((a.top - BASE) as usize, mem.as_ptr());
            assert!(used > start);
            // what the C program's own fault may have written past its heap
            mem[used..used + 200_000].fill(0xcc);
            a.retire(mem);
            let (mut mem, mut b) = Runtime::for_library(&NONE, true).unwrap();
            if mem.as_ptr() != at {
                continue;
            }
            assert!(mem[..used] == fresh[..used], "something of the last instance is left");
            // (the last two past what was cleared, and across its end)
            for n in [24u64, 3000, 150_000, 40_000] {
                let p = c::calloc(&mut mem, &mut b, 1, n);
                assert!(mem.bytes(p, n as usize).iter().all(|x| *x == 0), "calloc({n})");
            }
            // not from an instance that stopped, used much, or has no memory of its own
            b.stopped();
            let at = mem.as_ptr();
            b.retire(mem);
            assert!(IDLE.lock().unwrap().as_ref().is_none_or(|m| m.0.as_ptr() != at));
            let (mut mem, mut c) = Runtime::for_library(&NONE, true).unwrap();
            let p = c.malloc(&mut mem, IDLE_MAX as u64);
            c.free(&mut mem, p);
            let at = mem.as_ptr();
            Runtime::empty().retire(vec![1; 64]);
            c.retire(mem);
            assert!(IDLE.lock().unwrap().as_ref().is_none_or(|m| m.0.as_ptr() != at && m.0[0] == 0));
            return;
        }
        panic!("the memory never came back");
    }

    /// Whether a file has these bytes: their number at least, on Windows,
    /// where bytes that an instance has locked are kept from other handles.
    fn holds(path: &std::path::Path, bytes: &[u8]) -> bool {
        const ERROR_LOCK_VIOLATION: i32 = 33;
        match std::fs::read(path) {
            Err(e) if cfg!(windows) && e.raw_os_error() == Some(ERROR_LOCK_VIOLATION) => {
                std::fs::metadata(path).unwrap().len() == bytes.len() as u64
            }
            r => r.unwrap() == bytes,
        }
    }

    /// As SQLite's unixOpenSharedMemory, for the database that i.2 is: it has
    /// a lock on that, asks about it, and opens the index's file.
    fn open_index(i: &mut (Vec<u8>, Runtime, i32), shm: &std::path::Path) -> i32 {
        lock(i, libc::F_SETLK, libc::F_RDLCK, 9, 1).unwrap();
        let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
        let st = m.malloc(posix::STAT_SIZE as u64);
        assert_eq!(posix::fstat(m.mem, m.core, i.2, st), 0);
        let name = m.new_cstr(&posix::from_host_path(shm));
        let va = m.malloc(8);
        m.st(va, 0o600i32);
        let fd = posix::open(m.mem, m.core, name, libc::O_RDWR | libc::O_CREAT, va);
        assert!(fd >= 0);
        fd
    }

    /// A database `path` and its index, which has no lock yet, as i.2.
    fn indexed(path: &std::path::Path, shm: &std::path::Path) -> (Vec<u8>, Runtime, i32) {
        let mut i = opened(path, libc::O_RDWR | libc::O_CREAT, false);
        i.2 = open_index(&mut i, shm);
        i
    }

    /// Maps the first parts of an index to write.
    fn map(i: &mut (Vec<u8>, Runtime, i32), len: usize) -> Ptr {
        let rw = libc::PROT_READ | libc::PROT_WRITE;
        posix::mmap64(&mut i.0, &mut i.1.core, Ptr::NULL, len as u64, rw, libc::MAP_SHARED, i.2, 0)
    }

    /// The memory of an index, as SQLite uses it (walIndexAppend and others).
    struct Log<'a> {
        i: &'a mut (Vec<u8>, Runtime, i32),
        parts: Vec<Ptr>,
    }

    impl Log<'_> {
        fn map(&mut self) {
            let off = self.parts.len() as i64 * 32768;
            let rw = libc::PROT_READ | libc::PROT_WRITE;
            let p = posix::mmap64(&mut self.i.0, &mut self.i.1.core, Ptr::NULL, 32768, rw, libc::MAP_SHARED, self.i.2, off);
            assert_ne!(p.addr(), u64::MAX);
            self.parts.push(p);
        }
        fn lock(&mut self, ty: i32) {
            lock(self.i, libc::F_SETLK, ty, 120, 1).unwrap();
        }
        fn head(&self, at: i64) -> u32 {
            self.i.0.ld(self.parts[0].add(at))
        }
        fn last(&self) -> u32 {
            self.head(16)
        }
        /// A frame's part, where its part's page numbers begin, and its number in the part.
        fn place(&self, frame: u32) -> (Ptr, i64, u32) {
            let part = (frame + 33) / 4096;
            let p = self.parts[part as usize];
            if part == 0 { (p, 136, frame) } else { (p, 0, (frame + 33) % 4096 + 1) }
        }
        fn slot(&mut self, part: Ptr, k: u32) -> Ptr {
            part.add(16384 + (k % 8192) as i64 * 2)
        }
        /// Forgets the frames after the last one (walCleanupHash).
        fn clean(&mut self) {
            if self.last() == 0 {
                return;
            }
            let (part, begin, n) = self.place(self.last());
            for k in 0..8192 {
                let s = self.slot(part, k);
                if self.i.0.ld::<u16>(s) as u32 > n {
                    self.i.0.st(s, 0u16);
                }
            }
            self.i.0.bytes_mut(part.add(begin + n as i64 * 4), (16384 - begin - n as i64 * 4) as usize).fill(0);
        }
        fn append(&mut self, frame: u32, page: u32) {
            while (frame + 33) / 4096 >= self.parts.len() as u32 {
                self.map();
            }
            let (part, begin, n) = self.place(frame);
            if n == 1 {
                self.i.0.bytes_mut(part.add(begin), (32768 - begin) as usize).fill(0);
            }
            let at = part.add(begin + (n as i64 - 1) * 4);
            if self.i.0.ld::<u32>(at) != 0 {
                self.clean();
            }
            let mut k = page * 383;
            while { let s = self.slot(part, k); self.i.0.ld::<u16>(s) != 0 } {
                k += 1;
            }
            self.i.0.st(at, page);
            let s = self.slot(part, k);
            self.i.0.st(s, n as u16);
        }
        fn commit(&mut self, last: u32, salt: u32) {
            for at in [48, 0] {
                self.i.0.st(self.parts[0].add(at + 16), last);
                self.i.0.st(self.parts[0].add(at + 32), salt);
            }
        }
        /// The last frame of a page, by the hash tables.
        fn find(&mut self, page: u32) -> u32 {
            let last = self.last();
            for i in (0..=(last + 33) / 4096).rev() {
                let p = self.parts[i as usize];
                let (begin, zero) = if i == 0 { (136, 0) } else { (0, i * 4096 - 34) };
                let (mut k, mut found) = (page * 383, 0);
                loop {
                    let s = self.slot(p, k);
                    let n = self.i.0.ld::<u16>(s) as u32;
                    if n == 0 {
                        break;
                    }
                    if zero + n <= last && self.i.0.ld::<u32>(p.add(begin + (n as i64 - 1) * 4)) == page {
                        found = found.max(zero + n);
                    }
                    k += 1;
                }
                if found != 0 {
                    return found;
                }
            }
            0
        }
    }

    /// An instance that has a database in WAL mode open, as SQLite has it: a
    /// lock to read on the database, its log, and its index mapped.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    struct InWal {
        i: (Vec<u8>, Runtime, i32),
        db: i32,
        index: i32,
        head: Ptr,
    }

    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    impl InWal {
        const WRITER: i64 = 120;
        const COPIER: i64 = 121;
        const SALT: u32 = 0x0102_0304;

        fn open(path: &std::path::Path) -> InWal {
            use libc::{F_RDLCK, F_SETLK, F_UNLCK, O_CREAT, O_RDWR};
            let beside = |end: &str| std::path::PathBuf::from(format!("{}{end}", path.display()));
            let mut i = opened(path, O_RDWR, false);
            let db = i.2;
            lock(&mut i, F_SETLK, F_RDLCK, DB_PENDING.0, DB_PENDING.1).unwrap();
            lock(&mut i, F_SETLK, F_RDLCK, DB_SHARED.0, DB_SHARED.1).unwrap();
            lock(&mut i, F_SETLK, F_UNLCK, DB_PENDING.0, DB_PENDING.1).unwrap();
            let name = i.1.core.new_cstr(&mut i.0, &posix::from_host_path(&beside("-wal")));
            let va = i.1.core.malloc(&mut i.0, 8);
            i.0.st(va, 0o600i32);
            assert!(posix::open(&mut i.0, &mut i.1.core, name, O_RDWR | O_CREAT, va) >= 0);
            let index = open_index(&mut i, &beside("-shm"));
            lock(&mut i, F_SETLK, F_UNLCK, 9, 1).unwrap();
            i.2 = index;
            lock(&mut i, F_SETLK, F_RDLCK, 128, 1).unwrap();
            let head = map(&mut i, 32768);
            InWal { i, db, index, head }
        }
        /// A lock on a byte of the index.
        fn lock(&mut self, ty: i32, byte: i64) -> Result<i32, i32> {
            self.i.2 = self.index;
            lock(&mut self.i, libc::F_SETLK, ty, byte, 1)
        }
        /// The database for itself, as who closes the last connection asks.
        fn whole(&mut self) -> Result<i32, i32> {
            self.i.2 = self.db;
            lock(&mut self.i, libc::F_SETLK, libc::F_WRLCK, DB_SHARED.0, DB_SHARED.1)
        }
        /// The index says that the log has `last` frames.
        fn commit(&mut self, last: u32) {
            for at in [0, 48] {
                let h = self.head.add(at);
                self.i.0.st(h.add(14), 512u16);
                self.i.0.st(h.add(16), last);
                self.i.0.st(h.add(32), [InWal::SALT; 2].map(u64::from).iter().fold(0, |a, b| a << 32 | b));
            }
        }
        /// The log gets its frames up to `last`, each one that commits, whoever
        /// writes them.
        fn frames(path: &std::path::Path, last: usize) {
            let mut b = vec![0; 32 + last * 536];
            let salts = [InWal::SALT.to_le_bytes(); 2].concat();
            b[16..24].copy_from_slice(&salts);
            for n in 0..last {
                b[32 + n * 536 + 7] = 1;
                b[32 + n * 536 + 8..][..8].copy_from_slice(&salts);
            }
            std::fs::write(format!("{}-wal", path.display()), b).unwrap();
        }
    }

    /// The guard was gone, and another program has added to the log: nobody of
    /// this process writes by the index it has, nor copies the log, also who
    /// opens the database after that was found; until all have closed it.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn an_index_out_of_date_is_nobodys_to_write_by() {
        let _p = processes();
        use libc::{EAGAIN, F_UNLCK, F_WRLCK};
        let dir = std::env::temp_dir().join(format!("crt-out-of-date-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let (path, folder) = (dir.join("a"), dir.join("a-journal"));
        std::fs::write(&path, [1; 512]).unwrap();
        let mut one = InWal::open(&path);
        let mut two = InWal::open(&path);
        one.lock(F_WRLCK, InWal::WRITER).unwrap();
        InWal::frames(&path, 2);
        one.commit(2);
        one.lock(F_UNLCK, InWal::WRITER).unwrap();
        // (as long as nobody came it is only made again)
        std::fs::remove_dir(&folder).unwrap();
        two.lock(F_WRLCK, InWal::COPIER).unwrap();
        two.lock(F_UNLCK, InWal::COPIER).unwrap();
        assert!(folder.is_dir());

        std::fs::remove_dir(&folder).unwrap();
        InWal::frames(&path, 3);
        assert_eq!(one.lock(F_WRLCK, InWal::WRITER), Err(EAGAIN));
        assert!(folder.is_dir());
        let mut late = InWal::open(&path);
        for i in [&mut two, &mut late] {
            for byte in [InWal::WRITER, InWal::COPIER] {
                assert_eq!(i.lock(F_WRLCK, byte), Err(EAGAIN), "{byte}");
            }
        }
        drop((one, two));
        // (it copies the log by the lock on the database alone)
        assert_eq!(late.whole(), Err(EAGAIN));
        drop(late);
        assert!(!folder.exists());
        let mut new = InWal::open(&path);
        for byte in [InWal::WRITER, InWal::COPIER] {
            new.lock(F_WRLCK, byte).unwrap();
        }
        new.whole().unwrap();
        drop(new);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The guard is gone while one instance adds to the log: what it has added
    /// is not another program's. Who would copy the log waits, and the log is
    /// looked at when that one is done.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn a_guard_is_made_again_beside_one_that_writes() {
        let _p = processes();
        use libc::{EAGAIN, F_UNLCK, F_WRLCK};
        let dir = std::env::temp_dir().join(format!("crt-beside-{}", std::process::id()));
        for foreign in [false, true] {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            let (path, folder) = (dir.join("a"), dir.join("a-journal"));
            std::fs::write(&path, [1; 512]).unwrap();
            let (mut one, mut two) = (InWal::open(&path), InWal::open(&path));
            one.lock(F_WRLCK, InWal::WRITER).unwrap();
            InWal::frames(&path, 1);
            one.commit(1);
            InWal::frames(&path, 4);
            std::fs::remove_dir(&folder).unwrap();
            for _ in 0..2 {
                assert_eq!(two.lock(F_WRLCK, InWal::COPIER), Err(EAGAIN));
                assert!(folder.is_dir());
            }
            one.commit(4);
            one.lock(F_UNLCK, InWal::WRITER).unwrap();
            if foreign {
                InWal::frames(&path, 5);
            }
            let is = if foreign { Err(EAGAIN) } else { Ok(F_WRLCK) };
            assert_eq!(two.lock(F_WRLCK, InWal::COPIER), is);
            assert_eq!(one.lock(F_WRLCK, InWal::WRITER), is);
            drop((one, two));
            assert!(!folder.exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While that is not looked at yet, who has the database last does not copy
    /// the log either.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn a_log_nobody_has_looked_at_is_left() {
        let _p = processes();
        use libc::{EAGAIN, F_UNLCK, F_WRLCK};
        let dir = std::env::temp_dir().join(format!("crt-not-looked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("a");
        std::fs::write(&path, [1; 512]).unwrap();
        let (mut one, mut two) = (InWal::open(&path), InWal::open(&path));
        one.lock(F_WRLCK, InWal::WRITER).unwrap();
        InWal::frames(&path, 1);
        one.commit(1);
        std::fs::remove_dir(dir.join("a-journal")).unwrap();
        assert_eq!(two.lock(F_WRLCK, InWal::COPIER), Err(EAGAIN));
        drop(one);
        assert_eq!(two.whole(), Err(EAGAIN));
        // (it is looked at)
        two.lock(F_WRLCK, InWal::WRITER).unwrap();
        two.lock(F_UNLCK, InWal::WRITER).unwrap();
        two.whole().unwrap();
        drop(two);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An instance that was refused to write, closes the file and opens it
    /// again, is as any new one, also while another one has the file.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn who_opens_the_file_again_writes_again() {
        let _p = processes();
        use libc::{EAGAIN, F_RDLCK, F_SETLK, F_WRLCK, O_RDWR};
        let dir = std::env::temp_dir().join(format!("crt-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("a");
        std::fs::write(&path, [1; 512]).unwrap();
        let (mut one, mut two) = (opened(&path, O_RDWR, false), opened(&path, O_RDWR, false));
        for i in [&mut one, &mut two] {
            lock(i, F_SETLK, F_RDLCK, DB_SHARED.0, DB_SHARED.1).unwrap();
        }
        std::fs::remove_dir(dir.join("a-journal")).unwrap();
        assert_eq!(lock(&mut one, F_SETLK, F_WRLCK, DB_RESERVED.0, DB_RESERVED.1), Err(EAGAIN));
        assert_eq!(posix::close(&mut one.0, &mut one.1.core, one.2), 0);
        let name = one.1.core.new_cstr(&mut one.0, &posix::from_host_path(&path));
        one.2 = posix::open(&mut one.0, &mut one.1.core, name, O_RDWR, Ptr::NULL);
        lock(&mut one, F_SETLK, F_RDLCK, DB_SHARED.0, DB_SHARED.1).unwrap();
        assert_eq!(lock(&mut one, F_SETLK, F_WRLCK, DB_RESERVED.0, DB_RESERVED.1), Ok(F_WRLCK));
        assert_eq!(lock(&mut two, F_SETLK, F_WRLCK, DB_PENDING.0, DB_PENDING.1), Err(EAGAIN));
        drop((one, two));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A statement that reads locks its slot of the index and gives it back,
    /// without asking the system anything.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_reader_of_the_index_asks_the_system_nothing() {
        use libc::{F_RDLCK, F_SETLK, F_UNLCK};
        let db = std::env::temp_dir().join(format!("crt-asks-{}", std::process::id()));
        let path = std::env::temp_dir().join(format!("crt-asks-{}-shm", std::process::id()));
        std::fs::write(&path, [0u8; 8]).unwrap();
        let mut i = indexed(&db, &path);
        lock(&mut i, F_SETLK, F_RDLCK, 128, 1).unwrap();
        let mut read = || {
            let before = posix::shared::ASKED.get();
            lock(&mut i, F_SETLK, F_RDLCK, 124, 1).unwrap();
            lock(&mut i, F_SETLK, F_UNLCK, 124, 1).unwrap();
            posix::shared::ASKED.get() - before
        };
        read();
        assert_eq!([read(), read()], [0, 0]);
        drop(i);
        for p in [&db, &path] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn instances_share_an_index() {
        use libc::{F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK};
        let db = std::env::temp_dir().join(format!("crt-index-{}", std::process::id()));
        let path = std::env::temp_dir().join(format!("crt-index-{}-shm", std::process::id()));
        std::fs::write(&path, [0u8; 8]).unwrap();
        let mut all: Vec<_> = (0..3).map(|_| indexed(&db, &path)).collect();
        for i in &mut all {
            lock(i, F_SETLK, F_RDLCK, 128, 1).unwrap();
        }
        let mut logs: Vec<_> = all.iter_mut().map(|i| Log { i, parts: Vec::new() }).collect();
        logs.iter_mut().for_each(Log::map);
        let mut x = 1u64;
        let mut rnd = |n: u32| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as u32 % n
        };
        let mut pages: Vec<u32> = Vec::new();
        let mut salt = 0;
        for turn in 0..3000 {
            let w = &mut logs[rnd(3) as usize];
            w.lock(F_WRLCK);
            assert_eq!((w.last() as usize, w.head(32)), (pages.len(), salt), "{turn}");
            if rnd(200) == 0 {
                salt += 1;
                pages.clear();
                w.commit(0, salt);
            }
            let (many, last) = (rnd(50) == 0, pages.len());
            for _ in 0..if many { rnd(5000) } else { rnd(8) } {
                pages.push(1 + rnd(3000));
                w.append(pages.len() as u32, *pages.last().unwrap());
            }
            if rnd(5) == 0 {
                pages.truncate(last);
                w.clean();
            } else {
                w.commit(pages.len() as u32, salt);
            }
            w.lock(F_UNLCK);
            // (another one, which may have missed some)
            let r = &mut logs[rnd(3) as usize];
            if rnd(2) == 0 {
                lock(r.i, F_SETLK, F_RDLCK, 124, 1).unwrap();
            } else {
                posix::pthread_mutex_lock(&mut r.i.0, &mut r.i.1.core, Ptr::NULL);
            }
            assert_eq!(r.last() as usize, pages.len());
            while (pages.len() + 33) / 4096 >= r.parts.len() {
                r.map();
            }
            for _ in 0..20 {
                let page = 1 + rnd(3000);
                assert_eq!(r.find(page) as usize, pages.iter().rposition(|p| *p == page).map_or(0, |i| i + 1), "{turn}");
            }
        }
        // what checkpoints and readers note, by two at once
        let [a, b, c] = &mut logs[..] else { unreachable!() };
        lock(a.i, F_SETLK, F_WRLCK, 121, 1).unwrap();
        lock(b.i, F_SETLK, F_WRLCK, 125, 1).unwrap();
        a.i.0.st(a.parts[0].add(96), 11u32);
        b.i.0.st(b.parts[0].add(104), 12u32);
        lock(a.i, F_SETLK, F_UNLCK, 121, 1).unwrap();
        assert_eq!((b.head(96), b.head(104)), (0, 12));
        lock(b.i, F_SETLK, F_UNLCK, 125, 1).unwrap();
        c.lock(F_RDLCK);
        assert_eq!([(a.head(96), a.head(104)), (b.head(96), b.head(104)), (c.head(96), c.head(104))], [(11, 0), (11, 12), (11, 12)]);
        // the file cut short
        assert_eq!(posix::ftruncate(&mut c.i.0, &mut c.i.1.core, c.i.2, 3), 0);
        lock(a.i, F_SETLK, F_RDLCK, 121, 1).unwrap();
        assert_eq!((a.last(), a.head(96), a.head(104)), (0, 0, 0));
        // (the file itself sees nothing)
        assert!(holds(&path, &[0; 3]));
        // unmapped, and only by one with a lock, in order, to write
        let (p, n) = (a.parts[0], a.parts.len());
        assert_eq!(posix::munmap(&mut a.i.0, &mut a.i.1.core, p, 32768), 0);
        assert_eq!(posix::munmap(&mut a.i.0, &mut a.i.1.core, p, 32768), -1);
        assert!(n > 1);
        let mut d = indexed(&db, &path);
        let rw = libc::PROT_READ | libc::PROT_WRITE;
        let mut map = |prot, len, off| posix::mmap64(&mut d.0, &mut d.1.core, Ptr::NULL, len, prot, libc::MAP_SHARED, d.2, off).addr();
        assert_eq!(map(rw, 32768, 0), u64::MAX);
        lock(&mut d, F_SETLK, F_RDLCK, 128, 1).unwrap();
        let mut map = |prot, len, off| posix::mmap64(&mut d.0, &mut d.1.core, Ptr::NULL, len, prot, libc::MAP_SHARED, d.2, off).addr();
        for (prot, len, off) in [(libc::PROT_READ, 32768, 0), (rw, 4096, 0), (rw, 32768, 4096), (rw, 32768, 32768)] {
            assert_eq!(map(prot, len, off), u64::MAX);
        }
        // (also after another one is gone)
        let mut e = indexed(&db, &path);
        lock(&mut e, F_SETLK, F_RDLCK, 128, 1).unwrap();
        drop(e);
        assert_ne!(map(rw, 65536, 0), u64::MAX);
        drop((all, d));
        let _ = (std::fs::remove_file(&path), std::fs::remove_file(&db));
    }

    #[test]
    fn an_index_is_kept_from_other_processes() {
        // however the database was opened, and by a program too: an index's
        // memory is one process's (D50)
        use linux_abi::{EAGAIN, F_RDLCK, F_UNLCK, F_WRLCK, MAP_SHARED, PROT_READ, PROT_WRITE};
        let db = std::env::temp_dir().join(format!("crt-program-{}", std::process::id()));
        let path = std::env::temp_dir().join(format!("crt-program-{}-shm", std::process::id()));
        std::fs::write(&path, [7u8; 8192]).unwrap();
        let (mut mem, mut a, fd) = indexed(&db, &path);
        let a = &mut M { mem: &mut mem, core: &mut a.core };
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        // another process: what SQLite does (its first lock on byte 128 tells
        // that it uses the index, the others are the index's own)
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        let other = |at: i64, ty: i32| {
            use nix::fcntl::{FcntlArg, fcntl};
            let fl = nix::libc::flock { l_type: ty as i16, l_whence: 0, l_start: at, l_len: 1, l_pid: 0 };
            fcntl(&f, FcntlArg::F_OFD_SETLK(&fl)).is_ok()
        };
        #[cfg(not(all(target_os = "linux", feature = "byte_range_locks")))]
        let other = |_: i64, _: i32| false;
        // it was there first: this one maps zeros and gets none of the locks,
        // nor is it in the way of the other's
        if cfg!(all(target_os = "linux", feature = "byte_range_locks")) {
            assert!(other(128, F_RDLCK));
        }
        assert_eq!(set_lock(a, fd, F_RDLCK, 128, 1), 0);
        let p = posix::mmap64(a.mem, a.core, Ptr::NULL, 32768, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        assert_ne!(p.addr(), u64::MAX);
        assert_eq!(a.ld::<u64>(p), 0);
        if cfg!(all(target_os = "linux", feature = "byte_range_locks")) {
            for ty in [F_WRLCK, F_RDLCK] {
                assert_eq!(set_lock(a, fd, ty, 120, 1), EAGAIN);
            }
            assert!(other(120, F_WRLCK) && other(128, F_WRLCK) && other(0, F_UNLCK));
            assert!(other(120, F_UNLCK) && other(128, F_UNLCK));
            assert_eq!(std::fs::read(&path).unwrap(), [7u8; 8192]);
        }
        // gone, the index is this one's: the file gets a header of zeros
        // (and stays as long as it is: the other may have it mapped, and dies
        // where its memory has no file), and the other sees that it is used
        assert_eq!((set_lock(a, fd, F_WRLCK, 120, 1), set_lock(a, fd, F_UNLCK, 120, 1)), (0, 0));
        assert!(holds(&path, &[[0u8; 128].as_slice(), &[7; 8192 - 128]].concat()));
        if cfg!(all(target_os = "linux", feature = "byte_range_locks")) {
            assert!(!other(120, F_RDLCK) && !other(127, F_RDLCK) && !other(128, F_WRLCK) && other(128, F_RDLCK));
            // (which takes nothing away)
            assert_eq!((set_lock(a, fd, F_WRLCK, 121, 1), set_lock(a, fd, F_RDLCK, 124, 1)), (0, 0));
        }
        // another instance that comes and goes changes nothing
        let mut b = indexed(&db, &path);
        assert_eq!(lock(&mut b, linux_abi::F_SETLK, F_RDLCK, 128, 1), Ok(F_RDLCK));
        assert_eq!(lock(&mut b, linux_abi::F_SETLK, F_RDLCK, 123, 1), Ok(F_RDLCK));
        drop(b);
        if cfg!(all(target_os = "linux", feature = "byte_range_locks")) {
            assert!(!other(120, F_RDLCK) && !other(127, F_RDLCK) && !other(128, F_WRLCK));
        }
        // no more used, it is anyone's
        assert_eq!(posix::munmap(a.mem, a.core, p, 32768), 0);
        assert_eq!(posix::close(a.mem, a.core, fd), 0);
        assert!(!cfg!(all(target_os = "linux", feature = "byte_range_locks")) || other(120, F_WRLCK) && other(128, F_WRLCK));
        let _ = (std::fs::remove_file(&path), std::fs::remove_file(&db));
    }

    /// What a commit changed is there at a reader's next call, with mutexes and
    /// without, before it takes a lock: SQLite compares the header's two copies,
    /// and would take a new second one for a commit that is being written.
    #[test]
    fn a_call_begins_with_the_index_as_it_is() {
        use libc::{F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK};
        let db = std::env::temp_dir().join(format!("crt-calls-{}", std::process::id()));
        let path = std::env::temp_dir().join(format!("crt-calls-{}-shm", std::process::id()));
        let mut all: Vec<_> = (0..2).map(|_| indexed(&db, &path)).collect();
        for i in &mut all {
            lock(i, F_SETLK, F_RDLCK, 128, 1).unwrap();
            posix::pthread_mutex_init(&mut i.0, &mut i.1.core, Ptr::NULL, Ptr::NULL);
        }
        let mut logs: Vec<_> = all.iter_mut().map(|i| Log { i, parts: Vec::new() }).collect();
        logs.iter_mut().for_each(Log::map);
        let [w, r] = &mut logs[..] else { unreachable!() };
        for n in 1..100 {
            w.lock(F_WRLCK);
            w.append(n, n);
            w.commit(n, 7);
            w.lock(F_UNLCK);
            r.i.1.core.grown(&mut r.i.0);
            assert_eq!((r.head(16), r.head(48 + 16)), (n, n));
            assert_eq!(r.find(n), n);
        }
        drop(all);
        let _ = (std::fs::remove_file(&path), std::fs::remove_file(&db));
    }

    /// The instances of a process, some of which only read, get and are refused
    /// a file's locks as processes are by `fcntl`, however the system locks the
    /// file for the process. Where that is Windows' lock of the whole file, which
    /// cannot be exchanged, there are two rules more:
    ///
    /// * Who can write is refused every lock while the process has the file only
    ///   to read: from when an instance that only reads got the first lock, with
    ///   nobody open who can write, until all locks are given back. Not if the
    ///   process has the index of the database's log for itself (WAL mode).
    /// * Once the file was somebody else's for a moment, nobody gets a lock until
    ///   all locks are given back (`posix::lose`).
    #[test]
    fn instances_exclude_each_other_however_the_file_is_locked() {
        use libc::{EAGAIN, F_GETLK, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDONLY, O_RDWR};
        const WHOLE: bool = cfg!(all(windows, not(feature = "byte_range_locks")));
        let _p = processes();
        // SQLite's: PENDING, RESERVED, those that read
        const PLACES: [(i64, i64); 3] = [(1 << 30, 1), ((1 << 30) + 1, 1), ((1 << 30) + 2, 510)];
        const FLAGS: [i32; 4] = [O_RDWR, O_RDWR, O_RDWR, O_RDONLY];
        let path = std::env::temp_dir().join(format!("crt-exclude-{}", std::process::id()));
        let shm = path.with_extension("shm");
        std::fs::write(&path, [0u8; 64]).unwrap();
        for (kept, wal) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut x = 88172645463325252u64;
            let mut rnd = |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 20) % n
            };
            // (one that only reads, and has the index; it was there first)
            let _reads = wal.then(|| {
                let mut r = opened(&path, O_RDONLY, false);
                r.2 = open_index(&mut r, &shm);
                lock(&mut r, F_SETLK, F_RDLCK, 128, 1).unwrap();
                lock(&mut r, F_SETLK, F_RDLCK, 124, 1).unwrap();
                r
            });
            let mut all = [const { None }; 4];
            let mut has = [[F_UNLCK; 3]; 4];
            let (mut only_read, mut lost) = (false, false);
            // (refused: by another's lock, as only read, as lost)
            let mut refused = [0; 3];
            for turn in 0..40_000 {
                // they come, and go with all they had, those that write also at once
                for o in 0..4 {
                    if all[o].is_none() && rnd(100) == 0 {
                        all[o] = Some(opened(&path, FLAGS[o], kept));
                    }
                }
                let gone = if rnd(400) == 0 { 0..3 } else if rnd(200) == 0 { 3..4 } else { 0..0 };
                for o in gone {
                    (all[o], has[o]) = (None, [F_UNLCK; 3]);
                }
                let nobody = |has: &[[i32; 3]; 4]| has.iter().flatten().all(|t| *t == F_UNLCK);
                lost &= !nobody(&has);
                let writes = all[..3].iter().any(Option::is_some);
                let (i, at) = (rnd(4) as usize, rnd(3) as usize);
                let Some(one) = &mut all[i] else { continue };
                #[cfg(all(windows, not(feature = "byte_range_locks")))]
                if !kept && !wal && !nobody(&has) && rnd(300) == 0 {
                    posix::lose(&one.1.core, one.2);
                    lost = true;
                }
                let (start, len) = PLACES[at];
                let ty = [F_UNLCK, F_RDLCK, F_WRLCK][rnd(if FLAGS[i] == O_RDONLY { 2 } else { 3 }) as usize];
                let others = |ty| (0..4).any(|o| o != i && has[o][at] == ty);
                let way = if others(F_WRLCK) { F_WRLCK } else if others(F_RDLCK) && ty == F_WRLCK { F_RDLCK } else { F_UNLCK };
                if ty != F_UNLCK && rnd(4) == 0 {
                    assert_eq!(lock(one, F_GETLK, ty, start, len), Ok(way), "{turn}");
                    continue;
                }
                if nobody(&has) {
                    only_read = WHOLE && !wal && !writes;
                }
                let why = [way != F_UNLCK, only_read && FLAGS[i] == O_RDWR, lost];
                if ty != F_UNLCK && why.contains(&true) {
                    assert_eq!(lock(one, F_SETLK, ty, start, len), Err(EAGAIN), "{turn} {why:?}");
                    let first = why.iter().position(|w| *w).unwrap();
                    refused[first] += 1;
                } else {
                    assert_eq!(lock(one, F_SETLK, ty, start, len), Ok(ty), "{turn}");
                    has[i][at] = ty;
                }
            }
            assert!(refused[0] > 1000, "{refused:?}");
            assert_eq!(refused[1] > 50, WHOLE && !wal, "{refused:?}");
            assert_eq!(refused[2] > 50, WHOLE && !wal && !kept, "{refused:?}");
        }
        let _ = (std::fs::remove_file(&path), std::fs::remove_file(&shm));
    }

    #[test]
    fn a_read_only_descriptor_releases_no_write_lock() {
        use linux_abi::{EAGAIN, EBADF, F_RDLCK, F_UNLCK, F_WRLCK, O_RDONLY, O_RDWR};
        let path = std::env::temp_dir().join(format!("crt-ro-lock-{}", std::process::id()));
        std::fs::write(&path, [7u8; 100]).unwrap();
        let (mut mem_a, mut a) = Runtime::new(&[]);
        let (mut mem_b, mut b) = Runtime::new(&[]);
        let a = &mut M { mem: &mut mem_a, core: &mut a.core };
        let b = &mut M { mem: &mut mem_b, core: &mut b.core };
        let open = |m: &mut M, flags| {
            let name = m.new_cstr(&posix::from_host_path(&path));
            posix::open(m.mem, m.core, name, flags, Ptr::NULL)
        };
        let (ro, rw, other) = (open(a, O_RDONLY), open(a, O_RDWR), open(b, O_RDWR));
        assert_eq!(set_lock(a, ro, F_WRLCK, 10, 5), EBADF);
        assert_eq!(set_lock(a, rw, F_WRLCK, 10, 5), 0);
        for ty in [F_RDLCK, F_UNLCK] {
            assert_eq!(set_lock(a, ro, ty, 0, 0), 0);
            assert_eq!(set_lock(b, other, F_RDLCK, 12, 1), EAGAIN);
        }
        assert_eq!(set_lock(a, rw, F_UNLCK, 0, 0), 0);
        // its own locks are its own
        assert_eq!(set_lock(a, ro, F_RDLCK, 10, 5), 0);
        assert_eq!(set_lock(b, other, F_WRLCK, 12, 1), EAGAIN);
        assert_eq!(set_lock(a, ro, F_UNLCK, 0, 0), 0);
        assert_eq!(set_lock(b, other, F_WRLCK, 12, 1), 0);
        let _ = std::fs::remove_file(&path);
    }

    /// SQLite's locks for reading a database (unixLock): PENDING, the shared
    /// range, PENDING back.
    #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
    fn begin_read(i: &mut (Vec<u8>, Runtime, i32)) -> Result<(), i32> {
        use libc::{F_RDLCK, F_SETLK, F_UNLCK};
        lock(i, F_SETLK, F_RDLCK, PENDING, 1)?;
        let r = lock(i, F_SETLK, F_RDLCK, PENDING + 2, 510);
        lock(i, F_SETLK, F_UNLCK, PENDING, 1)?;
        r.map(|_| ())
    }
    #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
    const PENDING: i64 = 0x4000_0000;

    /// Who is refused a file, or a part of it, is in no one's way after.
    #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
    #[test]
    fn a_refused_lock_leaves_nothing_behind() {
        use libc::{EAGAIN, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDWR};
        use nix::fcntl::{FcntlArg, fcntl};
        let _p = processes();
        let path = std::env::temp_dir().join(format!("crt-refused-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let other = |ty: i32, at: i64, len: i64| {
            let fl = nix::libc::flock { l_type: ty as i16, l_whence: 0, l_start: at, l_len: len, l_pid: 0 };
            fcntl(&f, FcntlArg::F_OFD_SETLK(&fl)).is_ok()
        };
        let (shared, reserved) = (PENDING + 2, PENDING + 1);
        let (mut a, mut b) = (instance(&path, O_RDWR), instance(&path, O_RDWR));
        // another process reads: each is refused, and that one can commit
        assert!(other(F_RDLCK, shared, 510));
        for i in [&mut a, &mut b] {
            assert_eq!(begin_read(i), Err(EAGAIN));
        }
        assert!(other(F_WRLCK, PENDING, 1) && other(F_WRLCK, shared, 510) && other(F_WRLCK, reserved, 1));
        assert_eq!(begin_read(&mut a), Err(EAGAIN));
        assert!(other(F_UNLCK, 0, 0));
        // (the same where another instance only reads it, not to be kept)
        let mut c = opened(&path, O_RDWR, false);
        assert_eq!(begin_read(&mut c), Ok(()));
        assert!(other(F_RDLCK, shared, 510));
        assert_eq!(begin_read(&mut a), Err(EAGAIN));
        assert!(other(F_WRLCK, PENDING, 1) && other(F_WRLCK, reserved, 1) && !other(F_WRLCK, shared, 510));
        assert!(other(F_UNLCK, 0, 0));
        // one that has it keeps it, also from a third's refusals
        assert_eq!(begin_read(&mut a), Ok(()));
        assert!(!other(F_RDLCK, shared, 1) && !other(F_RDLCK, PENDING, 1));
        assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, reserved, 1), Ok(F_WRLCK));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, reserved, 1), Err(EAGAIN));
        assert_eq!(lock(&mut b, F_SETLK, F_UNLCK, 0, 0), Ok(F_UNLCK));
        assert!(!other(F_RDLCK, shared, 1) && !other(F_RDLCK, PENDING, 1) && !other(F_RDLCK, reserved, 1));
        // gone, only what the program's own connection has is left
        drop((a, b));
        assert!(other(F_WRLCK, PENDING, 2) && other(F_RDLCK, shared, 510) && !other(F_WRLCK, shared, 510));
        drop(c);
        assert!(other(F_WRLCK, 0, 0));
        // RESERVED refused, which no other process has without the file: the
        // rest is as it was
        assert!(other(F_UNLCK, 0, 0) && other(F_WRLCK, reserved, 1));
        let mut a = instance(&path, O_RDWR);
        assert_eq!(begin_read(&mut a), Ok(()));
        assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, reserved, 1), Err(EAGAIN));
        assert!(other(F_UNLCK, reserved, 1) && other(F_WRLCK, reserved, 1) && !other(F_RDLCK, shared, 510));
        drop(a);
        assert!(other(F_WRLCK, 0, 0));
        let _ = std::fs::remove_file(&path);
    }

    /// The process locks a file by what its instances have open: also when
    /// the file could not be opened to write any more, and when the first of
    /// them only reads it.
    #[test]
    fn a_file_is_locked_by_a_descriptor_that_can() {
        use libc::{EAGAIN, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDONLY, O_RDWR};
        let _p = processes();
        let path = std::env::temp_dir().join(format!("crt-writable-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let read_only = |yes: bool| {
            let mut p = std::fs::metadata(&path).unwrap().permissions();
            p.set_readonly(yes);
            std::fs::set_permissions(&path, p).unwrap();
        };
        // the reader first, then two that write: they lock what they ask for
        let mut r = opened(&path, O_RDONLY, false);
        assert_eq!(lock(&mut r, F_SETLK, F_RDLCK, 10, 5), Ok(F_RDLCK));
        let (mut a, mut b) = (opened(&path, O_RDWR, false), opened(&path, O_RDWR, false));
        read_only(true);
        if cfg!(all(windows, not(feature = "byte_range_locks"))) {
            // (not while the first reads: `nobody_writes_between_two_locks`)
            assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, 20, 5), Err(EAGAIN));
            assert_eq!(lock(&mut r, F_SETLK, F_UNLCK, 0, 0), Ok(F_UNLCK));
        }
        assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, 20, 5), Ok(F_WRLCK));
        assert_eq!(lock(&mut r, F_SETLK, F_RDLCK, 10, 5), Ok(F_RDLCK));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 20, 5), Err(EAGAIN));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 12, 1), Err(EAGAIN));
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        {
            use nix::fcntl::{FcntlArg, fcntl};
            let f = std::fs::File::open(&path).unwrap();
            let read = |at: i64| {
                let fl = |ty: i32| nix::libc::flock { l_type: ty as i16, l_whence: 0, l_start: at, l_len: 1, l_pid: 0 };
                let r = fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_RDLCK))).is_ok();
                fcntl(&f, FcntlArg::F_OFD_SETLK(&fl(F_UNLCK))).unwrap();
                r
            };
            assert!(read(12) && !read(20));
            // to be kept, and the first to lock its file
            let two = path.with_extension("two");
            std::fs::write(&two, b"x").unwrap();
            let mut k = instance(&two, O_RDWR);
            std::fs::set_permissions(&two, std::fs::metadata(&path).unwrap().permissions()).unwrap();
            assert_eq!(begin_read(&mut k), Ok(()));
            let g = std::fs::File::open(&two).unwrap();
            let fl = nix::libc::flock { l_type: F_RDLCK as i16, l_whence: 0, l_start: PENDING, l_len: 1, l_pid: 0 };
            assert!(fcntl(&g, FcntlArg::F_OFD_SETLK(&fl)).is_err());
            std::fs::remove_file(&two).unwrap();
        }
        // (the reader gone, the others' locks are theirs)
        drop(r);
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 12, 1), Ok(F_WRLCK));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 20, 5), Err(EAGAIN));
        assert_eq!(lock(&mut a, F_SETLK, F_UNLCK, 0, 0), Ok(F_UNLCK));
        drop((a, b));
        read_only(false);
        let _ = std::fs::remove_file(&path);
    }

    /// What an instance did to its index is there for the others when they
    /// can see that it went on, whatever locks it has; and all of a
    /// database's instances have one index, whichever file it is in.
    #[test]
    fn an_index_is_shared_by_what_others_can_see() {
        use libc::{F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDWR};
        let dir = std::env::temp_dir().join(format!("crt-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (db, shm) = (dir.join("a"), dir.join("a-shm"));
        std::fs::write(&db, b"x").unwrap();
        let index = |i: &mut (Vec<u8>, Runtime, i32)| {
            let fd = open_index(i, &shm);
            let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
            assert_eq!(set_lock(m, fd, F_RDLCK, 128, 1), 0);
            assert_eq!(set_lock(m, fd, F_RDLCK, 123, 1), 0);
            let p = posix::mmap64(m.mem, m.core, Ptr::NULL, 32768, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0);
            assert_ne!(p.addr(), u64::MAX);
            (fd, p)
        };
        let (mut a, mut b) = (opened(&db, O_RDWR, false), opened(&db, O_RDWR, false));
        let (fa, pa) = index(&mut a);
        // (the file made anew: Windows keeps the one that is open by its name)
        #[cfg(unix)]
        std::fs::remove_file(&shm).unwrap();
        let (_, pb) = index(&mut b);
        // no lock on the index at all: seen with the next call on any file
        let sees = |b: &mut (Vec<u8>, Runtime, i32)| {
            lock(b, F_SETLK, F_RDLCK, 9, 1).unwrap();
            b.0.ld::<u32>(pb.add(96))
        };
        let text = a.1.core.malloc(&mut a.0, 8);
        let mut n = 0;
        let calls: [&dyn Fn(&mut (Vec<u8>, Runtime, i32)); 5] = [
            &|a| assert_eq!(lock(a, F_SETLK, F_WRLCK, 2, 1), Ok(F_WRLCK)),
            &|a| assert_eq!(lock(a, F_SETLK, F_UNLCK, 2, 1), Ok(F_UNLCK)),
            &|a| assert_eq!(posix::pwrite64(&mut a.0, &mut a.1.core, a.2, text, 8, 0), 8),
            &|a| assert_eq!(posix::ftruncate64(&mut a.0, &mut a.1.core, a.2, 4), 0),
            &|a| assert_eq!(posix::close(&mut a.0, &mut a.1.core, fa), 0),
        ];
        for call in calls {
            n += 1;
            a.0.st(pa.add(96), n);
            assert_eq!(sees(&mut b), n - 1);
            call(&mut a);
            assert_eq!(sees(&mut b), n);
        }
        drop((a, b));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file is an index if it is used as one, and of the database that
    /// SQLite asks about: its name says neither, and it is as it was until
    /// that is certain.
    #[test]
    fn a_file_is_an_index_by_its_use() {
        let _p = processes();
        use libc::{EAGAIN, ENODEV, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_CREAT, O_RDWR};
        let dir = std::env::temp_dir().join(format!("crt-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (db, shm) = (dir.join("a"), dir.join("a-shm"));
        std::fs::write(&shm, [7u8; 5000]).unwrap();
        // a database with an index's name: locked, never touched, never mapped
        let mut a = opened(&shm, O_RDWR, false);
        for (ty, at) in [(F_RDLCK, 128), (F_WRLCK, 128), (F_WRLCK, 120), (F_UNLCK, 0)] {
            assert_eq!(lock(&mut a, F_SETLK, ty, at, 1), Ok(ty));
            assert_eq!(map(&mut a, 32768).addr(), u64::MAX);
            let e = a.1.core.errno();
            assert_eq!(a.0.ld::<i32>(e), ENODEV);
        }
        assert!(holds(&shm, &[7; 5000]));
        // in use as one, it is no other's index; nor is the index a database
        let mut b = indexed(&db, &shm);
        assert_eq!(lock(&mut b, F_SETLK, F_RDLCK, 128, 1), Err(EAGAIN));
        drop(a);
        assert_eq!(lock(&mut b, F_SETLK, F_RDLCK, 128, 1), Ok(F_RDLCK));
        assert!(holds(&shm, &[7; 5000]));
        assert_ne!(map(&mut b, 32768).addr(), u64::MAX);
        let mut a = opened(&shm, O_RDWR, false);
        assert_eq!(lock(&mut a, F_SETLK, F_RDLCK, 9, 1), Err(EAGAIN));
        drop((a, b));
        // nor in the same instance, in either order
        for index_first in [false, true] {
            std::fs::write(&shm, [7u8; 5000]).unwrap();
            let mut c = opened(&db, O_RDWR, false);
            let name = c.1.core.new_cstr(&mut c.0, &posix::from_host_path(&shm));
            let index = open_index(&mut c, &shm);
            let file = posix::open(&mut c.0, &mut c.1.core, name, O_RDWR, Ptr::NULL);
            let of = [(file, 9), (index, 128)];
            for (n, (fd, at)) in [of[index_first as usize], of[!index_first as usize]].into_iter().enumerate() {
                c.2 = fd;
                assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, at, 1), if n == 0 { Ok(F_RDLCK) } else { Err(EAGAIN) });
            }
            assert!(holds(&shm, &[7; 5000]));
        }
        // the first lock is another, no database is asked about, or that has
        // no lock: no index
        for case in 0..3 {
            std::fs::write(&shm, [7u8; 5000]).unwrap();
            let mut c = if case == 0 { opened(&shm, O_RDWR, false) } else { indexed(&db, &shm) };
            if case == 1 {
                lock(&mut c, F_SETLK, F_RDLCK, 120, 1).unwrap();
            }
            if case == 2 {
                c = opened(&db, O_RDWR, false);
                let name = c.1.core.new_cstr(&mut c.0, &posix::from_host_path(&shm));
                c.2 = posix::open(&mut c.0, &mut c.1.core, name, O_RDWR, Ptr::NULL);
            }
            assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 128, 1), if case == 1 { Err(EAGAIN) } else { Ok(F_RDLCK) });
            assert_eq!(map(&mut c, 32768).addr(), u64::MAX, "{case}");
            assert!(holds(&shm, &[7; 5000]));
        }
        // (Windows neither renames nor removes a database that is open)
        if cfg!(windows) {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        // a database moved, and a new one by its name: each its own index
        let mut old = indexed(&db, &shm);
        assert_eq!(lock(&mut old, F_SETLK, F_RDLCK, 128, 1), Ok(F_RDLCK));
        let p = map(&mut old, 32768);
        std::fs::rename(&db, dir.join("b")).unwrap();
        let mut refused = indexed(&db, &shm);
        assert_eq!(lock(&mut refused, F_SETLK, F_RDLCK, 128, 1), Err(EAGAIN));
        std::fs::rename(&shm, dir.join("b-shm")).unwrap();
        let mut new = indexed(&db, &shm);
        assert_eq!(lock(&mut new, F_SETLK, F_RDLCK, 128, 1), Ok(F_RDLCK));
        let q = map(&mut new, 32768);
        old.0.st(p.add(96), 5u32);
        assert_eq!(lock(&mut old, F_SETLK, F_WRLCK, 121, 1), Ok(F_WRLCK));
        assert_eq!(lock(&mut new, F_SETLK, F_WRLCK, 121, 1), Ok(F_WRLCK));
        assert_eq!(new.0.ld::<u32>(q.add(96)), 0);
        // and one more of the old, by its new names
        let mut b = indexed(&dir.join("b"), &dir.join("b-shm"));
        assert_eq!(lock(&mut b, F_SETLK, F_RDLCK, 128, 1), Ok(F_RDLCK));
        let r = map(&mut b, 32768);
        assert_eq!(b.0.ld::<u32>(r.add(96)), 5);
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 121, 1), Err(EAGAIN));
        drop((old, new, refused, b));
        // a file removed, and a new one by its name (Windows keeps the one
        // that is open by it)
        let mut old = opened(&db, O_RDWR, false);
        assert_eq!(lock(&mut old, F_SETLK, F_WRLCK, 9, 1), Ok(F_WRLCK));
        std::fs::remove_file(&db).unwrap();
        if cfg!(unix) {
            let mut new = opened(&db, O_RDWR | O_CREAT, false);
            assert_eq!(lock(&mut new, F_SETLK, F_WRLCK, 9, 1), Ok(F_WRLCK));
        }
        drop(old);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An instance made dead in the middle of a change of an index, with its
    /// locks: a process that was killed.
    #[test]
    fn a_killed_instance_leaves_what_a_process_would() {
        let _p = processes();
        use libc::{EAGAIN, EBADF, EIO, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_CREAT, O_RDWR};
        let dir = std::env::temp_dir().join(format!("crt-kill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (db, shm, journal) = (dir.join("a"), dir.join("a-shm"), dir.join("a-journal"));
        std::fs::write(&journal, b"hot").unwrap();
        let (mut a, mut b) = (indexed(&db, &shm), indexed(&db, &shm));
        let (mut la, mut lb) = (Log { i: &mut a, parts: Vec::new() }, Log { i: &mut b, parts: Vec::new() });
        for l in [&mut la, &mut lb] {
            lock(l.i, F_SETLK, F_RDLCK, 128, 1).unwrap();
            l.map();
        }
        la.lock(F_WRLCK);
        la.append(1, 70);
        la.commit(1, 3);
        la.lock(F_UNLCK);
        // two frames and half a header (its first copy is still the old one)
        la.lock(F_WRLCK);
        la.append(2, 71);
        la.append(3, 72);
        la.i.0.st(la.parts[0].add(48 + 16), 3u32);
        la.i.0.st(la.parts[0].add(16), 3u32);
        assert_eq!(lock(lb.i, F_SETLK, F_WRLCK, 120, 1), Err(EAGAIN));
        la.i.1.core.stopped();
        la.i.1.core.stopped();
        // the other has the locks and what was there before, and goes on
        lb.lock(F_WRLCK);
        assert_eq!((lb.last(), lb.head(48 + 16), lb.head(32)), (1, 1, 3));
        assert_eq!((lb.find(70), lb.find(71), lb.find(72)), (1, 0, 0));
        lb.clean();
        lb.append(2, 72);
        lb.commit(2, 3);
        lb.lock(F_UNLCK);
        // nothing it still does is seen: it gets no file, and removes none
        la.i.0.st(la.parts[0].add(16), 9u32);
        let errno = |i: &mut (Vec<u8>, Runtime, i32)| {
            let e = i.1.core.errno();
            i.0.ld::<i32>(e)
        };
        for (ty, at) in [(F_WRLCK, 120), (F_UNLCK, 120), (F_RDLCK, 128)] {
            assert_eq!(lock(la.i, F_SETLK, ty, at, 1), Err(EBADF));
        }
        let name = la.i.1.core.new_cstr(&mut la.i.0, &posix::from_host_path(&journal));
        assert_eq!(posix::open(&mut la.i.0, &mut la.i.1.core, name, O_RDWR | O_CREAT, Ptr::NULL), -1);
        assert_eq!(errno(la.i), EIO);
        assert_eq!(posix::unlink(&mut la.i.0, &mut la.i.1.core, name), -1);
        assert_eq!(errno(la.i), EIO);
        assert_eq!(posix::pwrite64(&mut la.i.0, &mut la.i.1.core, la.i.2, name, 1, 0), -1);
        assert_eq!(posix::ftruncate(&mut la.i.0, &mut la.i.1.core, la.i.2, 0), -1);
        assert_eq!(posix::close(&mut la.i.0, &mut la.i.1.core, la.i.2), -1);
        assert_eq!(std::fs::read(&journal).unwrap(), b"hot");
        lb.lock(F_WRLCK);
        assert_eq!((lb.last(), lb.find(72)), (2, 2));
        // (gone, it takes nothing with it)
        drop(a);
        let mut c = indexed(&db, &shm);
        assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 128, 1), Ok(F_RDLCK));
        assert_eq!(lock(&mut c, F_SETLK, F_WRLCK, 120, 1), Err(EAGAIN));
        drop((b, c));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An index that another process has, where the system does not say who has
    /// which lock: it is in use (Linux: `an_index_is_owned_and_...`), not being
    /// made, for which SQLite waits ten seconds.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn an_index_in_use_elsewhere_is_busy_at_once() {
        let _p = processes();
        use linux_abi::{EAGAIN, F_GETLK, F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDWR};
        let dir = std::env::temp_dir().join(format!("crt-elsewhere-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (db, shm) = (dir.join("a.db"), dir.join("a.db-shm"));
        std::fs::write(&shm, [7u8; 32768]).unwrap();
        // (the same to the system: another handle)
        let other = std::fs::OpenOptions::new().read(true).write(true).open(&shm).unwrap();
        other.lock().unwrap();
        let (mut a, mut b) = (indexed(&db, &shm), indexed(&db, &shm));
        for i in [&mut a, &mut b] {
            assert_eq!(lock(i, F_GETLK, F_WRLCK, 128, 1), Ok(F_RDLCK));
            assert_eq!(lock(i, F_SETLK, F_WRLCK, 128, 1), Err(EAGAIN));
            assert_eq!(lock(i, F_SETLK, F_RDLCK, 128, 1), Ok(F_RDLCK));
            let p = map(i, 32768);
            assert_eq!(i.0.ld::<u64>(p), 0);
            for (ty, at) in [(F_WRLCK, 120), (F_RDLCK, 124)] {
                assert_eq!(lock(i, F_SETLK, ty, at, 1), Err(EAGAIN));
            }
        }
        // the other one goes, and the index is this process's
        drop(other);
        assert_eq!(lock(&mut a, F_SETLK, F_WRLCK, 120, 1), Ok(F_WRLCK));
        assert!(holds(&shm, &[[0u8; 128].as_slice(), &[7; 32768 - 128]].concat()));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 120, 1), Err(EAGAIN));
        assert_eq!(lock(&mut a, F_SETLK, F_UNLCK, 120, 1), Ok(F_UNLCK));
        assert_eq!(lock(&mut b, F_SETLK, F_WRLCK, 120, 1), Ok(F_WRLCK));
        let other = std::fs::OpenOptions::new().read(true).write(true).open(&shm).unwrap();
        assert!(other.try_lock_shared().is_err());
        drop((a, b));
        other.try_lock().unwrap();
        drop(other);
        // (not of a file that is no index)
        let mut c = opened(&shm, O_RDWR, false);
        let other = std::fs::OpenOptions::new().read(true).write(true).open(&shm).unwrap();
        other.lock().unwrap();
        assert_eq!(lock(&mut c, F_GETLK, F_WRLCK, 128, 1), Ok(F_WRLCK));
        assert_eq!(lock(&mut c, F_SETLK, F_RDLCK, 128, 1), Err(EAGAIN));
        drop((c, other));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that another process has locked whole is not taken for another
    /// one, however its locks are asked for.
    #[cfg(windows)]
    #[test]
    fn a_locked_file_is_no_other_file() {
        let dir = std::env::temp_dir().join(format!("crt-whole-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let all = std::fs::OpenOptions::new().read(true).write(true).create(true).to_owned();
        for shared in [false, true] {
            let mut a = opened(&dir.join("a"), libc::O_RDWR | libc::O_CREAT, false);
            let other = all.open(dir.join("a")).unwrap();
            if shared { other.lock_shared() } else { other.lock() }.unwrap();
            let id = |i: &mut (Vec<u8>, Runtime, i32)| {
                let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
                let st = m.malloc(posix::STAT_SIZE as u64);
                assert_eq!(posix::fstat(m.mem, m.core, i.2, st), 0);
                m.ld::<u64>(st.add(8))
            };
            let mut b = opened(&dir.join("b"), libc::O_RDWR | libc::O_CREAT, false);
            let mut c = opened(&dir.join("a"), libc::O_RDWR, false);
            assert!(id(&mut a) != id(&mut b) && id(&mut b) != id(&mut c));
            drop(other);
            assert_eq!(id(&mut opened(&dir.join("b"), libc::O_RDWR, false)), id(&mut b));
            assert_ne!(id(&mut opened(&dir.join("a"), libc::O_RDWR, false)), id(&mut b));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The first bytes of the file that i.2 is, or the error.
    #[cfg(all(windows, not(feature = "byte_range_locks")))]
    fn first(i: &mut (Vec<u8>, Runtime, i32)) -> Result<u32, i32> {
        let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
        let p = m.malloc(4);
        let n = posix::pread64(m.mem, m.core, i.2, p, 4, 0);
        let r = if n == 4 { Ok(m.ld::<u32>(p)) } else { Err(m.ld::<i32>(m.errno())) };
        m.free(p);
        r
    }

    /// Windows exchanges no lock for another. While one instance reads, and
    /// another one of the process begins to write, nobody else writes the file
    /// unseen: what was read stays so as long as it is locked.
    #[cfg(all(windows, not(feature = "byte_range_locks")))]
    #[test]
    fn nobody_writes_between_two_locks() {
        use libc::{F_RDLCK, F_SETLK, F_UNLCK, F_WRLCK, O_RDONLY, O_RDWR};
        use std::os::windows::fs::FileExt;
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let path = std::env::temp_dir().join(format!("crt-between-{}", std::process::id()));
        std::fs::write(&path, [0; 4096]).unwrap();
        let stop = AtomicBool::new(false);
        fn until(i: &mut (Vec<u8>, Runtime, i32), ty: i32, at: i64) {
            let start = std::time::Instant::now();
            while lock(i, F_SETLK, ty, at, 1).is_err() {
                assert!(start.elapsed().as_secs() < 60, "never given");
                std::thread::yield_now();
            }
        }
        std::thread::scope(|s| {
            // another program, which commits whenever it can
            s.spawn(|| {
                let f = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
                while !stop.load(Relaxed) {
                    if f.try_lock().is_ok() {
                        let mut b = [0; 4];
                        f.seek_read(&mut b, 0).unwrap();
                        f.seek_write(&(u32::from_le_bytes(b) + 1).to_le_bytes(), 0).unwrap();
                        let _ = f.unlock(); // (Wine: refused, but done)
                    }
                    std::thread::yield_now();
                }
            });
            for keep in [false, true] {
                for _ in 0..100 {
                    let mut r = opened(&path, O_RDONLY, false);
                    until(&mut r, F_RDLCK, 12);
                    let was = first(&mut r).unwrap();
                    let mut w = opened(&path, O_RDWR, keep);
                    for ty in [F_RDLCK, F_WRLCK] {
                        assert!(lock(&mut w, F_SETLK, ty, 10, 1).is_err());
                        assert_eq!(first(&mut r), Ok(was));
                    }
                    lock(&mut r, F_SETLK, F_UNLCK, 0, 0).unwrap();
                    until(&mut w, F_RDLCK, 12);
                    let was = first(&mut w).unwrap();
                    lock(&mut w, F_SETLK, F_WRLCK, 10, 1).unwrap();
                    assert_eq!(first(&mut w), Ok(was));
                    // (its reader reads beside it now)
                    lock(&mut r, F_SETLK, F_RDLCK, 14, 1).unwrap();
                    assert_eq!(first(&mut r), Ok(was));
                }
            }
            stop.store(true, Relaxed);
        });
        let _ = std::fs::remove_file(&path);
    }

    /// In WAL mode who reads has a lock all the time, and who writes gets the
    /// file for the process all the same; and by a handle that can write, where
    /// the first could not.
    #[cfg(all(windows, not(feature = "byte_range_locks")))]
    #[test]
    fn a_writer_comes_to_a_reader() {
        use libc::{F_RDLCK, F_SETLK, F_UNLCK, O_CREAT, O_RDONLY, O_RDWR};
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("crt-comes-{}", std::process::id()));
        let shm = path.with_extension("shm");
        std::fs::write(&path, [7; 4096]).unwrap();
        let shared = || std::fs::File::open(&path).unwrap().try_lock_shared().is_ok();
        let mut r = opened(&path, O_RDONLY, false);
        let db = r.2;
        r.2 = open_index(&mut r, &shm);
        lock(&mut r, F_SETLK, F_RDLCK, 128, 1).unwrap();
        lock(&mut r, F_SETLK, F_RDLCK, 124, 1).unwrap();
        assert!(shared());
        let mut w = opened(&path, O_RDWR | O_CREAT, false);
        lock(&mut w, F_SETLK, F_RDLCK, 12, 1).unwrap();
        assert!(!shared());
        r.2 = db;
        assert_eq!((first(&mut r), first(&mut w)), (Ok(0x0707_0707), Ok(0x0707_0707)));
        drop((r, w));
        assert!(shared());
        // while another program lets nobody write
        let other = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        let mut r = opened(&path, O_RDONLY, false);
        drop(other);
        lock(&mut r, F_SETLK, F_RDLCK, 12, 1).unwrap();
        lock(&mut r, F_SETLK, F_UNLCK, 0, 0).unwrap();
        let mut w = opened(&path, O_RDWR, false);
        lock(&mut r, F_SETLK, F_RDLCK, 12, 1).unwrap();
        lock(&mut w, F_SETLK, F_RDLCK, 12, 1).unwrap();
        assert_eq!((first(&mut r), first(&mut w)), (Ok(0x0707_0707), Ok(0x0707_0707)));
        drop((r, w));
        let _ = (std::fs::remove_file(&path), std::fs::remove_file(&shm));
    }

    /// A file is the same one after it was renamed, though Windows may give it
    /// the time at which the last file of that name was made.
    #[cfg(windows)]
    #[test]
    fn a_renamed_file_is_the_same() {
        let dir = std::env::temp_dir().join(format!("crt-renamed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let id = |i: &mut (Vec<u8>, Runtime, i32)| {
            let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
            let st = m.malloc(posix::STAT_SIZE as u64);
            assert_eq!(posix::fstat(m.mem, m.core, i.2, st), 0);
            m.ld::<u64>(st.add(8))
        };
        // (journals: a database that is open cannot be renamed)
        let [a, b, c] = ["a-journal", "b-journal", "c-journal"].map(|n| dir.join(n));
        std::fs::write(&a, b"a").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&b, b"b").unwrap();
        let mut open = opened(&b, libc::O_RDWR, false);
        std::fs::rename(&a, &c).unwrap();
        std::fs::rename(&b, &a).unwrap();
        assert_eq!(id(&mut opened(&a, libc::O_RDWR, false)), id(&mut open));
        assert_ne!(id(&mut opened(&c, libc::O_RDWR, false)), id(&mut open));
        drop(open);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A database that is open is neither deleted nor renamed, as with SQLite's
    /// own code for Windows; the files its Unix code deletes while they are open
    /// are (ox-sqlite issue 184).
    #[cfg(windows)]
    #[test]
    fn an_open_database_stays() {
        let dir = std::env::temp_dir().join(format!("crt-stays-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for flags in [libc::O_RDWR | libc::O_CREAT, libc::O_RDWR, libc::O_RDONLY] {
            let db = dir.join("a.db");
            let open = opened(&db, flags, false);
            for r in [std::fs::remove_file(&db), std::fs::rename(&db, dir.join("b.db"))] {
                // (ERROR_SHARING_VIOLATION)
                assert_eq!(r.unwrap_err().raw_os_error(), Some(32));
            }
            assert!(db.exists());
            drop(open);
            std::fs::rename(&db, dir.join("b.db")).unwrap();
            std::fs::rename(dir.join("b.db"), &db).unwrap();
        }
        for (name, flags) in [("a.db-journal", 0), ("a.db-wal", 0), ("a.db-shm", 0), ("a.db-mj0123AB9CD", 0), ("etilqs_1", libc::O_EXCL)] {
            let open = opened(&dir.join(name), libc::O_RDWR | libc::O_CREAT | flags, false);
            std::fs::remove_file(dir.join(name)).unwrap();
            drop(open);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What an instance closed has no handle left, whatever others open
    /// meanwhile: Windows may keep a removed file's name until the last
    /// one is closed, and what is written by that name goes with it.
    #[cfg(windows)]
    #[test]
    fn a_closed_file_is_closed() {
        let dir = std::env::temp_dir().join(format!("crt-closed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let open = |i: &mut (Vec<u8>, Runtime, i32), path: &std::path::Path| {
            let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
            let (name, va) = (m.new_cstr(&posix::from_host_path(path)), m.malloc(8));
            m.st(va, 0o600i32);
            let fd = posix::open(m.mem, m.core, name, libc::O_RDWR | libc::O_CREAT, va);
            assert!(fd >= 0);
            (m.free(name), m.free(va));
            fd
        };
        std::thread::scope(|s| {
            for k in 0..3 {
                let (dir, stop) = (&dir, &stop);
                s.spawn(move || {
                    let mut i = opened(&dir.join(format!("other-{k}")), libc::O_RDWR | libc::O_CREAT, false);
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        let fd = open(&mut i, &dir.join(format!("more-{k}")));
                        assert_eq!(posix::close(&mut i.0, &mut i.1.core, fd), 0);
                    }
                });
            }
            let mut a = opened(&dir.join("a"), libc::O_RDWR | libc::O_CREAT, false);
            let journal = dir.join("a-journal");
            let left = (0..1500u32).filter(|n| {
                let fd = open(&mut a, &journal);
                let m = &mut M { mem: &mut a.0, core: &mut a.1.core };
                let st = m.malloc(posix::STAT_SIZE as u64);
                assert_eq!(posix::fstat(m.mem, m.core, fd, st), 0);
                let number = m.ld::<u64>(st.add(8));
                m.free(st);
                let its = posix::open_files().1.iter().find(|f| f.0 == number).unwrap().1.clone();
                // (for the others to have come to it)
                let t = std::time::Instant::now();
                while t.elapsed() < std::time::Duration::from_micros(25) * (n % 64) {}
                assert_eq!(posix::close(&mut a.0, &mut a.1.core, fd), 0);
                its.strong_count() > 0
            });
            let left = left.count();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(left, 0);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maps_are_private_and_shared_ones_are_refused() {
        let path = std::env::temp_dir().join(format!("crt-map-{}", std::process::id()));
        std::fs::write(&path, [7u8; 8192]).unwrap();
        let (mut mem_, mut state_) = Runtime::new(&[]);
        let m = &mut M { mem: &mut mem_, core: &mut state_.core };
        let name = m.new_cstr(&posix::from_host_path(&path));
        let fd = posix::open(m.mem, m.core, name, libc::O_RDWR, Ptr::NULL);
        assert!(fd >= 0);
        let rw = libc::PROT_READ | libc::PROT_WRITE;
        // MAP_SHARED: refused (D50), as a system without shared memory would
        // (but for an index: `instances_share_an_index`), locked too
        assert_eq!(set_lock(m, fd, libc::F_WRLCK, 0, 0), 0);
        for prot in [libc::PROT_READ, rw] {
            let p = posix::mmap64(m.mem, m.core, Ptr::NULL, 4096, prot, libc::MAP_SHARED, fd, 0);
            assert_eq!(p.addr(), u64::MAX);
            assert_eq!(m.ld::<i32>(m.errno()), libc::ENODEV);
        }
        assert_eq!(set_lock(m, fd, libc::F_UNLCK, 0, 0), 0);
        // MAP_PRIVATE: a copy of the file's bytes, which sees the program's writes to the file
        let p = posix::mmap64(m.mem, m.core, Ptr::NULL, 8192, rw, libc::MAP_PRIVATE, fd, 0);
        assert_ne!(p.addr(), u64::MAX);
        assert_eq!(m.ld::<u8>(p.add(5000)), 7);
        let b = m.block(4, Kind::Heap);
        m.st(b, 0x0102_0304u32);
        assert_eq!(posix::pwrite64(m.mem, m.core, fd, b, 4, 4096), 4);
        assert_eq!(m.ld::<u32>(p.add(4096)), 0x0102_0304u32);
        // its own changes stay its own: not in the file, after msync or munmap
        m.st(p.add(16), 0xffff_ffffu32);
        assert_eq!(posix::msync(m.mem, m.core, p, 8192, libc::MS_SYNC), 0);
        assert_eq!(posix::munmap(m.mem, m.core, p, 8192), 0);
        assert_eq!(std::fs::read(&path).unwrap()[16..20], [7u8; 4]);
        assert_eq!(posix::munmap(m.mem, m.core, p, 8192), -1);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn env_is_isolated_per_instance() {
        let (mut am, mut ac) = Core::new(&[], 0);
        let (mut bm, mut bc) = Core::new(&[], 0);
        let (mut a, mut b) = (M { mem: &mut am, core: &mut ac }, M { mem: &mut bm, core: &mut bc });
        let k = a.new_cstr(b"CRT_TEST_ISO_KEY");
        let v = a.new_cstr(b"from_a");
        assert_eq!(posix::setenv(a.mem, a.core, k, v, 1), 0);
        assert!(std::env::var_os("CRT_TEST_ISO_KEY").is_none());
        let ka = c::getenv(a.mem, a.core, k);
        assert!(!ka.is_null());
        assert_eq!(a.cstr(ka), b"from_a");
        let kb = b.new_cstr(b"CRT_TEST_ISO_KEY");
        assert!(c::getenv(b.mem, b.core, kb).is_null());

        // overwrite = 0 keeps existing key; unsetenv masks host env only in that instance
        let v2 = a.new_cstr(b"from_a_2");
        assert_eq!(posix::setenv(a.mem, a.core, k, v2, 0), 0);
        let got = c::getenv(a.mem, a.core, k);
        assert_eq!(a.cstr(got), b"from_a");
        assert_eq!(posix::unsetenv(a.mem, a.core, k), 0);
        assert!(c::getenv(a.mem, a.core, k).is_null());

        // Invalid key ("", "A=B") rejected with EINVAL
        let bad = a.new_cstr(b"A=B");
        assert_eq!(posix::setenv(a.mem, a.core, bad, v, 1), -1);
        assert_eq!(a.ld::<i32>(a.errno()), libc::EINVAL);
        assert_eq!(posix::unsetenv(a.mem, a.core, bad), -1);
        assert_eq!(a.ld::<i32>(a.errno()), libc::EINVAL);
    }

    #[test]
    fn call_object_and_framed_recover_after_panic() {
        type F = dyn FnMut(&mut [u8], &mut Runtime, i32) -> i32 + Send;
        let (mut mem_, mut state_) = Runtime::new(&[]);
        let (mem, m) = (&mut mem_[..], &mut state_);
        let f = m.new_object(Box::new(Box::new(|mem: &mut [u8], m: &mut Runtime, x: i32| {
            m.framed(|m| {
                let _s = m.alloca(mem, 16);
                if x == 0 {
                    panic!("boom");
                }
                x + 1
            })
        }) as Box<F>));
        let mark_before = m.core.sp;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            objects::call_object::<F, _>(m, f, |m, c| c(mem, m, 0))
        }));
        assert!(res.is_err());
        assert_eq!(m.core.sp, mark_before);
        // Slot must be restored so subsequent calls work cleanly.
        assert_eq!(objects::call_object::<F, _>(m, f, |m, c| c(mem, m, 41)), 42);
        assert_eq!(m.core.sp, mark_before);
    }

    #[test]
    fn localtime_getenv_opendir_do_not_leak_blocks() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let t = m.malloc(8);
        m.st(t, 1_700_000_000i64);
        let k = m.new_cstr(b"PATH");
        let dir = std::env::temp_dir().join(format!("crt-dir-noleak-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut dbytes = posix::from_host_path(&dir);
        dbytes.push(0);
        let dp = m.new_bytes(&dbytes);

        let gp0 = c::getenv(m.mem, m.core, k);
        let mut base = None;
        for i in 0..500 {
            assert!(!posix::localtime(m.mem, m.core, t).is_null());
            let gp = c::getenv(m.mem, m.core, k);
            assert_eq!(gp, gp0);
            let dh = posix::opendir(m.mem, m.core, dp);
            assert!(!dh.is_null());
            let _ = posix::readdir(m.mem, m.core, dh);
            assert_eq!(posix::closedir(m.mem, m.core, dh), 0);
            // after the first round (the caches warm, each size class with
            // its block) nothing more is held and the heap does not grow
            if i == 0 {
                base = Some((m.heap_bytes, m.brk));
            }
        }
        assert_eq!(Some((m.heap_bytes, m.brk)), base);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atanh_is_c_s_below_zero_too() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        // (glibc's results; another C library's ln_1p may differ in the last digit)
        for (x, want) in [
            (1e-300, 1e-300),
            (0.1, 0.10033534773107558),
            (0.5, 0.5493061443340548),
            (0.9, 1.4722194895832204),
            (0.9999, 4.951718775643098),
            (0.999999999, 10.708206522644144),
            (1.0, f64::INFINITY),
        ] {
            let up = posix::atanh(m.mem, m.core, x);
            let down = posix::atanh(m.mem, m.core, -x);
            assert!(up.to_bits().abs_diff(f64::to_bits(want)) <= 2, "atanh({x}) = {up}");
            assert_eq!(down, -up, "atanh({})", -x);
        }
        assert!(posix::atanh(m.mem, m.core, -1.5).is_nan() && posix::atanh(m.mem, m.core, f64::NAN).is_nan());
        assert_eq!(posix::atanh(m.mem, m.core, -0.0).to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn strtol_negative_overflow_and_sscanf_modifiers() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let big_neg = m.new_cstr(b"-999999999999999999999999999");
        assert_eq!(c::strtol(m.mem, m.core, big_neg, Ptr::NULL, 10), i64::MIN);
        assert_eq!(m.ld::<i32>(m.errno()), 34);

        let inp = m.new_cstr(b"127 -30000 0x1a 077 1.259");
        let fmt = m.new_cstr(b"%hhd %hd %i %i %4f");
        let a = m.malloc(4);
        let b = m.malloc(4);
        let c_ = m.malloc(4);
        let d = m.malloc(4);
        let e = m.malloc(4);
        m.st(a.add(1), 0xaau8);
        m.st(b.add(2), 0xbbu8);
        let va = m.va(&[Va::P(a), Va::P(b), Va::P(c_), Va::P(d), Va::P(e)]);
        assert_eq!(posix::sscanf(m.mem, m.core, inp, fmt, va), 5);
        assert_eq!(m.ld::<i8>(a), 127);
        assert_eq!(m.ld::<u8>(a.add(1)), 0xaau8);
        assert_eq!(m.ld::<i16>(b), -30000);
        assert_eq!(m.ld::<u8>(b.add(2)), 0xbbu8);
        assert_eq!(m.ld::<i32>(c_), 0x1a);
        assert_eq!(m.ld::<i32>(d), 63);
        assert_eq!(m.ld::<f32>(e), 1.25f32);
    }

    /// A pointer before an object's start is below it, as in C
    /// (SQLite's `accessPayload` tests `&pBuf[-4] >= pBufStart`).
    #[test]
    fn pointer_order_before_at_and_past_an_object() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let p = m.malloc(16);
        for k in 1..=8i64 {
            assert!(p.add(-k) < p, "p - {k}");
            assert!(p.add(-k) < p.add(1 - k));
            assert_eq!(p.add(-k).diff(p), -k);
            assert_eq!(p.diff(p.add(-k)), k);
        }
        assert!(p >= p && p <= p);
        assert!(p.add(16) > p && p.add(16) > p.add(15));
        assert_eq!(p.add(16).diff(p), 16);
        assert_eq!(p.add(-4).add(4), p);
        // across blocks: by serial number, then address (deterministic)
        let q = m.malloc(16);
        assert!(p < q && p.serial() < q.serial());
        assert!(p.add(-4) < q && p.add(100) < q);
        assert!(Ptr::NULL < p && Ptr::NULL < p.add(-4));
        m.free(q);
        m.free(p);
    }

    #[test]
    fn objects_are_under_2_gib() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        assert!(m.malloc(MAX_OBJECT + 1).is_null());
        let p = m.malloc(8);
        assert!(m.realloc(p, MAX_OBJECT + 1).is_null());
        m.free(p);
    }

    #[test]
    fn malloc_and_realloc_oom_return_null() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        assert!(m.malloc(u32::MAX as u64 + 1).is_null());
        let p = m.malloc(8);
        assert!(!p.is_null());
        m.st(p, 0x1234_5678u32);
        assert!(m.realloc(p, u32::MAX as u64 + 1).is_null());
        assert_eq!(m.ld::<u32>(p), 0x1234_5678u32);
        assert!(m.calloc(1 << 20, 1 << 20).is_null());
        m.free(p);
    }

    /// A library's instance can use in one call what an address can name,
    /// where the system gives it (here), and a copy that does not fit is
    /// null, not a write through null.
    #[test]
    fn a_library_has_room_in_one_call() {
        // (another test's memories start small meanwhile)
        let _one = Counted::new();
        count_memory(false);
        let (mut mem, mut rt) = Runtime::for_library(&[], true).unwrap();
        if cfg!(all(target_os = "linux", target_pointer_width = "64")) {
            let p = rt.malloc(&mut mem, 200 << 20);
            assert!(!p.is_null());
            mem.st(p.add((200 << 20) - 8), 7u64);
            rt.free(&mut mem, p);
        }
        let (mut mem, mut rt) = Runtime::with_memory(&[], 0);
        let big = vec![1u8; 4 << 20];
        assert!(rt.new_bytes(&mut mem, &big).is_null());
        assert!(rt.new_cstr(&mut mem, &big).is_null());
        let p = rt.new_bytes(&mut mem, b"ok");
        assert_eq!(mem.bytes(p, 2), b"ok");
    }

    /// A path as the C program's NUL-terminated string.
    fn c_path(m: &mut M, p: &std::path::Path) -> Ptr {
        m.new_cstr(&posix::from_host_path(p))
    }

    fn errno_of(m: &M) -> i32 {
        m.ld::<i32>(m.errno())
    }

    #[test]
    fn open_flags_and_descriptors() {
        // the OS through std: C's flags, counts and errno
        let dir = std::env::temp_dir().join(format!("crt-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f");
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let name = c_path(m, &path);
        let mode = m.malloc(4);
        m.st(mode, 0o640u32);
        let rw_new = libc::O_RDWR | libc::O_CREAT | libc::O_EXCL;
        let fd = posix::open(m.mem, m.core, name, rw_new, mode);
        assert!(fd > 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let md = std::fs::metadata(&path).unwrap();
            assert_eq!(md.permissions().mode() & 0o777 & !0o022, 0o640 & !0o022);
        }
        assert_eq!(posix::open(m.mem, m.core, name, rw_new, mode), -1);
        assert_eq!(errno_of(&m), libc::EEXIST);
        let b = m.new_bytes(b"hello, world");
        assert_eq!(posix::write(m.mem, m.core, fd, b, 12), 12);
        assert_eq!(posix::pwrite64(m.mem, m.core, fd, b, 5, 100), 5);
        let r = m.malloc(16);
        assert_eq!(posix::pread64(m.mem, m.core, fd, r, 5, 7), 5);
        assert_eq!(m.bytes(r, 5), b"world");
        assert_eq!(posix::pread64(m.mem, m.core, fd, r, 16, 200), 0);
        assert_eq!(posix::ftruncate(m.mem, m.core, fd, 3), 0);
        assert_eq!(std::fs::read(&path).unwrap(), b"hel");
        assert_eq!(posix::fsync(m.mem, m.core, fd), 0);
        assert_eq!(posix::close(m.mem, m.core, fd), 0);
        // after close, and for a number this instance never opened: EBADF
        for bad in [fd, 9999] {
            assert_eq!(posix::read(m.mem, m.core, bad, r, 1), -1);
            assert_eq!(errno_of(&m), libc::EBADF);
        }
        assert_eq!(posix::close(m.mem, m.core, fd), -1);
        // read-only: a write is EBADF; O_TRUNC empties
        let ro = posix::open(m.mem, m.core, name, libc::O_RDONLY, Ptr::NULL);
        assert_eq!(posix::write(m.mem, m.core, ro, b, 1), -1);
        assert_eq!(errno_of(&m), libc::EBADF);
        assert_eq!(posix::read(m.mem, m.core, ro, r, 16), 3);
        posix::close(m.mem, m.core, ro);
        let t = posix::open(m.mem, m.core, name, libc::O_WRONLY | libc::O_TRUNC, Ptr::NULL);
        assert!(t > 2);
        posix::close(m.mem, m.core, t);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        // a file that is not there; a directory opens (for fsync), as in C
        let none = c_path(m, &dir.join("none"));
        assert_eq!(posix::open(m.mem, m.core, none, libc::O_RDONLY, Ptr::NULL), -1);
        assert_eq!(errno_of(&m), libc::ENOENT);
        let d = c_path(m, &dir);
        let dfd = posix::open(m.mem, m.core, d, libc::O_RDONLY, Ptr::NULL);
        assert!(dfd > 2);
        assert_eq!(posix::fsync(m.mem, m.core, dfd), 0);
        posix::close(m.mem, m.core, dfd);
        // access, unlink, mkdir, rmdir, getcwd
        assert_eq!(posix::access(m.mem, m.core, name, libc::R_OK | libc::W_OK), 0);
        assert_eq!(posix::access(m.mem, m.core, none, libc::F_OK), -1);
        assert_eq!(posix::unlink(m.mem, m.core, name), 0);
        assert_eq!(posix::unlink(m.mem, m.core, name), -1);
        assert_eq!(errno_of(&m), libc::ENOENT);
        let sub = c_path(m, &dir.join("sub"));
        assert_eq!(posix::mkdir(m.mem, m.core, sub, 0o755), 0);
        assert_eq!(posix::mkdir(m.mem, m.core, sub, 0o755), -1);
        assert_eq!(errno_of(&m), libc::EEXIST);
        assert_eq!(posix::rmdir(m.mem, m.core, sub), 0);
        let cwd = m.malloc(4096);
        assert_eq!(posix::getcwd(m.mem, m.core, cwd, 4096), cwd);
        assert_eq!(m.cstr(cwd), posix::from_host_path(&std::env::current_dir().unwrap()).as_slice());
        assert!(posix::getcwd(m.mem, m.core, cwd, 1).is_null());
        assert_eq!(errno_of(&m), libc::ERANGE);
        let page_size = posix::sysconf(m.mem, m.core, libc::_SC_PAGESIZE);
        assert!(page_size >= 4096 && (page_size as u64).is_power_of_two(), "unexpected page size {page_size}");
        assert_eq!(posix::getpid(m.mem, m.core), std::process::id() as i32);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stat_is_glibc_s_struct() {
        let dir = std::env::temp_dir().join(format!("crt-stat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f");
        std::fs::write(&path, [1u8; 5000]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&path, dir.join("l")).unwrap();
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let st = m.malloc(posix::STAT_SIZE as u64);
        let name = c_path(m, &path);
        // (open, for its number: Windows' files have none otherwise)
        let fd = posix::open(m.mem, m.core, name, libc::O_RDONLY, Ptr::NULL);
        assert_eq!(posix::stat64(m.mem, m.core, name, st), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let md = std::fs::metadata(&path).unwrap();
            assert_eq!(m.ld::<u64>(st), md.dev());
            assert_eq!(m.ld::<u64>(st.add(8)), md.ino());
            assert_eq!(m.ld::<u64>(st.add(16)), md.nlink());
            assert_eq!(m.ld::<u32>(st.add(24)), md.mode());
            assert_eq!(m.ld::<u32>(st.add(28)), md.uid());
            assert_eq!(m.ld::<i64>(st.add(64)), md.blocks() as i64);
            assert_eq!(m.ld::<i64>(st.add(88)), md.mtime());
            assert_eq!(m.ld::<i64>(st.add(96)), md.mtime_nsec());
        }
        assert_eq!(m.ld::<i64>(st.add(48)), 5000);
        assert_eq!(m.ld::<u32>(st.add(24)) & libc::S_IFMT, libc::S_IFREG);
        // fstat of an open file: the same; lstat of a link: the link (Unix)
        let st2 = m.malloc(posix::STAT_SIZE as u64);
        assert_eq!(posix::fstat64(m.mem, m.core, fd, st2), 0);
        assert_eq!(m.bytes(st, 64), m.bytes(st2, 64));
        posix::close(m.mem, m.core, fd);
        #[cfg(unix)]
        {
            let link = c_path(m, &dir.join("l"));
            assert_eq!(posix::lstat64(m.mem, m.core, link, st), 0);
            assert_eq!(m.ld::<u32>(st.add(24)) & libc::S_IFMT, libc::S_IFLNK);
            assert_eq!(posix::stat64(m.mem, m.core, link, st), 0);
            assert_eq!(m.ld::<u32>(st.add(24)) & libc::S_IFMT, libc::S_IFREG);
            let buf = m.malloc(4096);
            let n = posix::readlink(m.mem, m.core, link, buf, 4096);
            assert_eq!(m.bytes(buf, n as usize), path.to_str().unwrap().as_bytes());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn o_tmpfile_rejected_off_linux() {
        #[cfg(not(target_os = "linux"))]
        {
            let (mut mem_, mut core_) = Core::new(&[], 0);
            let m = &mut M { mem: &mut mem_, core: &mut core_ };
            let d = c_path(m, &std::env::temp_dir());
            assert_eq!(posix::open(m.mem, m.core, d, libc::O_RDWR | libc::O_EXCL | libc::O_TMPFILE, Ptr::NULL), -1);
            assert_eq!(errno_of(&m), libc::EOPNOTSUPP);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_codec_handles_raw_and_prefixed_paths() {
        assert!(matches!(posix::to_host_path(b"/dev/urandom"), posix::WinPath::Urandom));
        assert!(matches!(posix::to_host_path(b"/"), posix::WinPath::VirtualRoot));
        match posix::to_host_path(br"/D:/cwd/C:\Users\dev\a.db") {
            posix::WinPath::Host(p) => assert_eq!(p, std::path::PathBuf::from(r"C:\Users\dev\a.db")),
            _ => panic!("expected Host"),
        }
        match posix::to_host_path(b"/D:/cwd/C:/Users/dev/a.db") {
            posix::WinPath::Host(p) => assert_eq!(p, std::path::PathBuf::from(r"C:\Users\dev\a.db")),
            _ => panic!("expected Host"),
        }
        assert_eq!(posix::from_host_path(std::path::Path::new(r"C:\Users\dev\a.db")), b"/C:/Users/dev/a.db");
        // a share (ox-sqlite issue 178), and what the library makes of its
        // name behind the current directory's
        assert_eq!(posix::from_host_path(std::path::Path::new(r"\\srv\data\dir\a.db")), br"/\\srv\data/dir/a.db");
        for name in [&br"/\\srv\data/dir/a.db"[..], br"/D:/cwd/\\srv\data\dir\a.db", br"/\\srv\cwd/\\srv\data/dir/a.db"] {
            match posix::to_host_path(name) {
                posix::WinPath::Host(p) => assert_eq!(p, std::path::PathBuf::from(r"\\srv\data\dir\a.db")),
                _ => panic!("expected Host"),
            }
        }
    }

    /// What another program holds for a moment is waited for (ox-sqlite
    /// issue 179).
    #[cfg(windows)]
    #[test]
    fn a_file_held_for_a_moment_is_opened_and_deleted() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("crt-held-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let name = c_path(m, &path);
        let held = || {
            let f = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(150));
                drop(f);
            })
        };
        let t = held();
        let fd = posix::open(m.mem, m.core, name, libc::O_RDWR, Ptr::NULL);
        assert!(fd >= 0, "errno {}", errno_of(&m));
        t.join().unwrap();
        posix::close(m.mem, m.core, fd);
        let t = held();
        assert_eq!(posix::unlink(m.mem, m.core, name), 0, "errno {}", errno_of(&m));
        t.join().unwrap();
        assert!(!path.exists());
    }

    /// Run again by `locks_between_processes`: an instance in another
    /// process tries the lock and says what it got.
    #[test]
    fn lock_probe_in_another_process() {
        let Ok(path) = std::env::var("CRT_LOCK_PROBE") else { return };
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let name = c_path(m, std::path::Path::new(&path));
        let fd = posix::open(m.mem, m.core, name, libc::O_RDWR, Ptr::NULL);
        let fl = m.malloc(posix::FLOCK_SIZE as u64);
        m.st(fl, libc::F_WRLCK as i16);
        m.st(fl.add(8), 0i64);
        m.st(fl.add(16), 1i64);
        let va = m.malloc(8);
        m.st(va, fl);
        let r = posix::fcntl(m.mem, m.core, fd, libc::F_SETLK, va);
        let e = errno_of(&m);
        // F_GETLK on another byte range held by the other process
        m.st(fl, libc::F_RDLCK as i16);
        m.st(fl.add(8), 10i64);
        posix::fcntl(m.mem, m.core, fd, libc::F_GETLK, va);
        println!("LOCK {r} {e} {}", m.ld::<i16>(fl));
    }

    #[test]
    fn locks_between_processes() {
        let _p = processes();
        let path = std::env::temp_dir().join(format!("crt-plocks-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let probe = || {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["lock_probe_in_another_process", "--nocapture", "--test-threads=1"])
                .env("CRT_LOCK_PROBE", &path)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            text.lines().find_map(|l| l.split_once("LOCK ").map(|(_, a)| a.trim().to_owned())).unwrap_or(text)
        };
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let name = c_path(m, &path);
        let fd = posix::open(m.mem, m.core, name, libc::O_RDWR, Ptr::NULL);
        let fl = m.malloc(posix::FLOCK_SIZE as u64);
        let va = m.malloc(8);
        m.st(va, fl);
        let lock = |m: &mut M, ty: i32, start: i64| {
            m.st(fl, ty as i16);
            m.st(fl.add(8), start);
            m.st(fl.add(16), 1i64);
            posix::fcntl(m.mem, m.core, fd, libc::F_SETLK, va)
        };
        // nothing held: the other process gets the lock (and sees no lock at 10)
        assert_eq!(probe(), format!("0 0 {}", libc::F_UNLCK));
        // held here: the other process is refused (EAGAIN) and sees the write lock at 10
        assert_eq!(lock(m, libc::F_WRLCK, 0), 0);
        assert_eq!(lock(m, libc::F_WRLCK, 10), 0);
        assert_eq!(probe(), format!("-1 {} {}", libc::EAGAIN, libc::F_WRLCK));
        assert_eq!(lock(m, libc::F_UNLCK, 0), 0);
        assert_eq!(lock(m, libc::F_UNLCK, 10), 0);
        assert_eq!(probe(), format!("0 0 {}", libc::F_UNLCK));
        posix::close(m.mem, m.core, fd);
        std::fs::remove_file(&path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn localtime_is_c_s() {
        let _p = processes();
        // localtime_r against the system's `date` (C's), for zones by name,
        // by file and by rule (without the dates of its summer time, and
        // with a flaw: ox-sqlite#95), in and out of summer time
        let Ok(probe) = std::process::Command::new("date").arg("-d").arg("@0").output() else { return };
        if !probe.status.success() {
            return;
        }
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let t = m.malloc(8);
        let tm = m.malloc(56);
        let key = m.new_cstr(b"TZ");
        for zone in ["UTC", "America/New_York", "Europe/Berlin", "Asia/Kolkata", "EST5EDT", "<+0330>-3:30",
            "/usr/share/zoneinfo/Europe/Berlin", ":/usr/share/zoneinfo/Asia/Kolkata", "CET-1CEST", "NZST-12NZDT",
            "CET-1CEST,M3.5.0,M10.5.0/3 ", "CET-1 ", "MSK-3\r", "EST5EDT,M3.2.0,M11.1.0,", "IST-5.5", "CET- 1",
            "IST-0530", "BRT+0300", "CET-1CEST-0200,M3.5.0,M10.5.0/3", "XXX-5:3", "XXX-5:99", "XXX-25", "CET-1CEST ",
            "CET-1CEST,M3.5.0", "CET-1CEST,M3.5.0/2,", "EST5EDT,M3.2.0/170,M11.1.0/50", "CET-1CE",
            "CET-1CEST;M3.5.0;M10.5.0/3", "<-03>3<-02>,M3.5.0/-2,M10.5.0/-1", "AAA3BBB,J60/0,300/1:2:3"] {
            let v = m.new_cstr(zone.as_bytes());
            assert_eq!(posix::setenv(m.mem, m.core, key, v, 1), 0);
            for secs in [0i64, 1_700_000_000, 1_720_000_000, -86_400 * 365 * 30] {
                m.st(t, secs);
                assert_eq!(posix::localtime_r(m.mem, m.core, t, tm), tm);
                let f: Vec<i32> = (0..9).map(|i| m.ld::<i32>(tm.add(4 * i))).collect();
                let off: i64 = m.ld(tm.add(40));
                let z: Ptr = m.ld(tm.add(48));
                let ours = format!(
                    "{:02} {:02} {:02} {:02} {:02} {} {} {:03} {} {} {}",
                    f[0], f[1], f[2], f[3], f[4] + 1, f[5] + 1900, f[6], f[7] + 1, f[8],
                    off, String::from_utf8_lossy(m.cstr(z))
                );
                let out = std::process::Command::new("date")
                    .env("TZ", zone)
                    .args(["-d", &format!("@{secs}"), "+%S %M %H %d %m %Y %w %j %z %Z"])
                    .output()
                    .unwrap();
                let c = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                // (date prints the offset as +hhmm: turn it into seconds, and
                // read isdst from glibc's own struct tm via %Z/%z alone)
                let parts: Vec<&str> = c.split(' ').collect();
                let z = parts[8];
                let sign = if z.starts_with('-') { -1 } else { 1 };
                let digits = z.trim_start_matches(['+', '-']);
                let (h, mi) = digits.split_at(digits.len() - 2);
                let off_c = sign * (h.parse::<i64>().unwrap() * 3600 + mi.parse::<i64>().unwrap() * 60);
                let mine: Vec<&str> = ours.split(' ').collect();
                assert_eq!(&mine[..8], &parts[..8], "{zone} at {secs}");
                assert_eq!(mine[9].parse::<i64>().unwrap(), off_c, "{zone} at {secs}: offset");
                assert_eq!(mine[10], parts[9], "{zone} at {secs}: zone name");
            }
        }
    }

    /// A zone file (TZif, version 2): its changes (when, to which type), its
    /// types (offset, summer time, name's place in `names`) and the rule after them.
    fn zone_file(changes: &[(i64, u8)], types: &[(i32, u8, u8)], names: &[u8], rule: &str) -> Vec<u8> {
        zone_file_with(changes, types, names, &[], format!("\n{rule}\n").as_bytes())
    }
    /// The same with leap seconds (from when, how many in all), and its end as it is.
    fn zone_file_with(changes: &[(i64, u8)], types: &[(i32, u8, u8)], names: &[u8], leaps: &[(i64, i32)], end: &[u8]) -> Vec<u8> {
        let head = |leaps: usize, changes: usize, types: usize, names: usize| {
            let mut h = b"TZif2".to_vec();
            h.resize(20, 0);
            for n in [0, 0, leaps, changes, types, names] {
                h.extend((n as u32).to_be_bytes());
            }
            h
        };
        // (the part of version 1: one type, no change)
        let mut f = head(0, 0, 1, 1);
        f.extend([0; 7]);
        f.extend(head(leaps.len(), changes.len(), types.len(), names.len()));
        f.extend(changes.iter().flat_map(|c| c.0.to_be_bytes()));
        f.extend(changes.iter().map(|c| c.1));
        for t in types {
            f.extend(t.0.to_be_bytes());
            f.extend([t.1, t.2]);
        }
        f.extend(names);
        for l in leaps {
            f.extend(l.0.to_be_bytes());
            f.extend(l.1.to_be_bytes());
        }
        f.extend(end);
        f
    }
    /// The instance's TZ (or another variable) set to a value.
    fn set_env(m: &mut M, key: &str, v: &[u8]) {
        let (k, v) = (m.new_cstr(key.as_bytes()), m.new_cstr(v));
        assert_eq!(posix::setenv(m.mem, m.core, k, v, 1), 0);
    }
    /// localtime's offset and whether it is summer time.
    fn local(m: &mut M, secs: i64) -> (i64, i32) {
        let t = m.malloc(8);
        m.st(t, secs);
        let tm = posix::localtime(m.mem, m.core, t);
        (m.ld(tm.add(40)), m.ld(tm.add(32)))
    }

    #[test]
    fn localtime_takes_files_and_summer_time_without_dates() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let dir = std::env::temp_dir().join(format!("crt-zones-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("us")).unwrap();
        let berlin = zone_file(&[(1, 0)], &[(3600, 0, 0), (7200, 1, 4)], b"CET\0CEST\0", "CET-1CEST,M3.5.0,M10.5.0/3");
        std::fs::write(dir.join("Berlin"), &berlin).unwrap();
        std::fs::write(dir.join("broken"), &berlin[..60]).unwrap();
        let (jan, jul) = (1_705_320_000, 1_720_000_000);
        // a zone file by its path, and by its name in TZDIR
        set_env(m, "TZDIR", &posix::from_host_path(&dir));
        let path = |name: &str| posix::from_host_path(&dir.join(name));
        for tz in [path("Berlin"), [b":", &path("Berlin")[..]].concat(), b"Berlin".to_vec(), b":./Berlin".to_vec()] {
            set_env(m, "TZ", &tz);
            assert_eq!([local(m, jan), local(m, jul)], [(3600, 0), (7200, 1)], "{}", String::from_utf8_lossy(&tz));
        }
        // no zone at all: UTC
        for tz in [path("none"), path("broken"), path(""), b"garbage".to_vec(), b"".to_vec(), b":".to_vec()] {
            set_env(m, "TZ", &tz);
            assert_eq!([local(m, jan), local(m, jul)], [(0, 0); 2], "{}", String::from_utf8_lossy(&tz));
        }
        // a summer time without dates has those of the United States, by its own clock
        for tz in ["CET-1CEST", "CET-1CEST,", ":CET-1CEST-2"] {
            set_env(m, "TZ", tz.as_bytes());
            let (start, end) = (1_710_032_400, 1_730_592_000);
            assert_eq!([start - 1, start, end - 1, end].map(|t| local(m, t).0), [3600, 7200, 7200, 3600], "{tz}");
        }
        // or those of the file posixrules, moved as glibc moves them
        let changes = [(1_710_054_000, 1), (1_730_613_600, 0), (1_741_503_600, 1)];
        let us = zone_file(&changes, &[(-18000, 0, 0), (-14400, 1, 4)], b"EST\0EDT\0", "EST5EDT,M3.2.0,M11.1.0");
        std::fs::write(dir.join("us").join("posixrules"), us).unwrap();
        set_env(m, "TZDIR", &path("us"));
        for (tz, std, dst, start, end) in [
            ("CET-1CEST", 3600, 7200, 1_710_075_600, 1_730_620_800),
            ("NZST-12NZDT", 43200, 46800, 1_710_115_200, 1_730_660_400),
        ] {
            set_env(m, "TZ", tz.as_bytes());
            assert_eq!([start - 1, start, end - 1, end].map(|t| local(m, t).0), [std, dst, dst, std], "{tz}");
        }
        // which has only the dates before its rule's (ox-sqlite issue 126), and
        // may have no summer time any more
        let berlin = [(828_234_000, 1), (846_378_000, 0)];
        let types = [(3600, 0, 0), (7200, 1, 4)];
        for (rule, tz, std, dst, start, end) in [
            ("CET-1CEST,M3.5.0,M10.5.0/3", "CET-1CEST", 3600, 7200, 1_711_846_800, 1_729_990_800),
            ("CET-1CEST,M3.5.0,M10.5.0/3", "XYZ-2XYS", 7200, 10800, 1_711_843_200, 1_729_987_200),
            ("CET-1", "CET-1CEST", 3600, 3600, 1_711_846_800, 1_729_990_800),
            ("", "CET-1CEST", 3600, 3600, 1_711_846_800, 1_729_990_800),
        ] {
            std::fs::write(dir.join("us").join("posixrules"), zone_file(&berlin, &types, b"CET\0CEST\0", rule)).unwrap();
            // (read again: another value for the same zone)
            set_env(m, "TZ", b"UTC0");
            local(m, 0);
            set_env(m, "TZ", tz.as_bytes());
            assert_eq!([start - 1, start, end - 1, end].map(|t| local(m, t).0), [std, dst, dst, std], "{rule} {tz}");
        }
        // empty: the file Universal, but a colon alone names none (ox-sqlite issue 127)
        let kolkata = zone_file(&[], &[(19800, 0, 0)], b"IST\0", "IST-5:30");
        std::fs::write(dir.join("us").join("Universal"), kolkata).unwrap();
        for (tz, offset) in [("", if cfg!(windows) { 0 } else { 19800 }), (":", 0)] {
            set_env(m, "TZ", tz.as_bytes());
            assert_eq!(local(m, 0), (offset, 0), "{tz:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn localtime_takes_a_zone_file_as_c_does() {
        // (what glibc 2.39 says of the same files: ox-sqlite#84, #87)
        let (jan, oct, y2100) = (1_705_320_000, 1_730_203_200, 4_118_126_400);
        let types = [(3600, 0, 0), (7200, 1, 4)];
        let changes = [(1_700_000_000, 1), (1_711_846_800, 0)];
        let file = |leaps: &[(i64, i32)], end: &str| {
            zone::File::read(&zone_file_with(&changes, &types, b"CET\0CEST\0", leaps, end.as_bytes()))
        };
        let offsets = |end: &str| {
            let z = file(&[], end).unwrap();
            let z = zone::Zone::File(z);
            [jan, oct, y2100].map(|t| z.at(t).offset)
        };
        // a rule that does not fit the last change, no rule, another zone's rule
        assert_eq!(offsets("\nCET-1CEST,M3.5.0,M10.5.0/3\n"), [7200, 3600, 7200]);
        assert_eq!(offsets("\n\n"), [7200, 3600, 3600]);
        assert_eq!(offsets("\nMSK-3\n"), [7200, 10800, 10800]);
        // the last byte is the line's end, whatever it is; one date of two
        assert_eq!(offsets("\nCET-1CEST,M3.5.0,M10.5.0/3"), [7200, 3600, 7200]);
        assert_eq!(offsets("\nCET-1CEST,M3.5.0\n"), [7200, 7200, 7200]);
        // without the line it is no zone file
        assert!(file(&[], "").is_none() && file(&[], "\n").is_none());
        // leap seconds are taken off, and the clock shows :60 at one
        let z = zone::Zone::File(file(&[(1_483_228_825, 26), (1_720_000_046, 27)], "\n\n").unwrap());
        let time = |t: i64| z.at(t).fields(t).unwrap()[..3].to_vec();
        assert_eq!([1_720_000_045, 1_720_000_046, 1_720_000_047].map(time), [[59, 46, 10], [60, 46, 10], [0, 47, 10]]);
        // cut anywhere, or with any byte changed, it is refused or read: no panic
        let whole = zone_file_with(&changes, &types, b"CET\0CEST\0", &[(5, 1)], b"\nCET-1CEST,M3.5.0,M10.5.0/3\n");
        for i in 0..whole.len() {
            let mut spoilt = whole.clone();
            for b in [0, 1, b'-', 127, 255] {
                spoilt[i] = b;
                for f in [&whole[..i], &spoilt].into_iter().filter_map(zone::File::read).map(zone::Zone::File) {
                    for t in [i64::MIN, -1, 0, jan, oct, y2100, i64::MAX] {
                        f.at(t).fields(t);
                    }
                }
            }
        }
    }

    #[test]
    fn inverse_hyperbolics_are_c_s() {
        // (glibc's digits, with every Rust: ox-sqlite#48, #89, #92; another C
        // library's logarithm may differ in the last one)
        let same = |a: f64, b: f64| a == b || a.to_bits().abs_diff(b.to_bits()) <= 2;
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        for (x, r) in [(1e308, 709.889_355_822_726), (-1e308, -709.889_355_822_726), (0.5, 0.481_211_825_059_603_47), (-1e-9, -1e-9), (f64::INFINITY, f64::INFINITY)] {
            assert!(same(posix::asinh(m.mem, m.core, x), r), "asinh({x})");
        }
        for (x, r) in [(1e308, 709.889_355_822_726), (268_435_456.0, 20.101_268_236_238_41), (1.000_000_000_1, 1.414_213_620_867_586_2e-5), (1.000_001, 0.001_414_213_444_463_82), (2.0, 1.316_957_896_924_816_6), (1.0, 0.0)] {
            assert!(same(posix::acosh(m.mem, m.core, x), r), "acosh({x})");
        }
        assert_eq!([1.85e-9, -2.45e-9].map(|x| posix::atanh(m.mem, m.core, x)), [1.85e-9, -2.45e-9]);
        for (x, r) in [(0.5, 0.549_306_144_334_054_8), (1.0, f64::INFINITY)] {
            assert!(same(posix::atanh(m.mem, m.core, x), r), "atanh({x})");
        }
        assert!(posix::acosh(m.mem, m.core, 0.5).is_nan() && posix::atanh(m.mem, m.core, 1.5).is_nan());
        assert!(posix::asinh(m.mem, m.core, -0.0).is_sign_negative());
    }

    /// Where glibc goes from one formula to the next its two results may
    /// differ (ox-sqlite issue 112): the last digit is by which one it was.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn inverse_hyperbolics_change_formulas_where_c_does() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        for (x, r) in [
            (2.0000006928, 1.4436357850083463),
            (2.0000012158, 1.4436360189009674),
            (268435457.0, 20.101268239963705),
            (268435521.0, 20.101268478382256),
        ] {
            assert_eq!((posix::asinh(m.mem, m.core, x), posix::asinh(m.mem, m.core, -x)), (r, -r), "{x}");
        }
    }

    /// Who opens a database's log finds that it is the one the others have open,
    /// also while it gets longer, by this process or by another program (here:
    /// by a handle of its own).
    #[test]
    fn a_log_that_grows_is_opened() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let _p = processes();
        let db = std::env::temp_dir().join(format!("crt-busy-log-{}", std::process::id()));
        let wal = std::path::PathBuf::from(format!("{}-wal", db.display()));
        let flags = libc::O_RDWR | libc::O_CREAT;
        let open_log = || {
            let mut i = opened(&db, flags, false);
            let m = &mut M { mem: &mut i.0, core: &mut i.1.core };
            let name = m.new_cstr(&posix::from_host_path(&wal));
            let va = m.malloc(8);
            m.st(va, 0o600i32);
            i.2 = posix::open(m.mem, m.core, name, flags, va);
            i
        };
        for own in [true, false] {
            let (mut w, r) = (open_log(), open_log());
            assert!(w.2 >= 0 && r.2 >= 0);
            let stop = AtomicBool::new(false);
            let opens = std::thread::scope(|s| {
                s.spawn(|| {
                    let mut f = std::fs::OpenOptions::new().write(true).open(&wal).unwrap();
                    let m = &mut M { mem: &mut w.0, core: &mut w.1.core };
                    let buf = m.malloc(4096);
                    while !stop.load(Relaxed) {
                        assert_eq!(posix::ftruncate(m.mem, m.core, w.2, 0), 0);
                        for k in 0..2000 {
                            if own {
                                assert_eq!(posix::pwrite64(m.mem, m.core, w.2, buf, 4096, k * 4096), 4096);
                            } else {
                                use std::io::{Seek, Write};
                                f.seek(std::io::SeekFrom::Start(k as u64 * 4096)).unwrap();
                                f.write_all(&[0; 4096]).unwrap();
                            }
                        }
                    }
                });
                let opens: Vec<_> = (0..60).map(|_| open_log().2 >= 0).collect();
                stop.store(true, Relaxed);
                opens
            });
            let refused = opens.iter().filter(|o| !**o).count();
            assert_eq!(refused, 0, "{own}");
        }
        let _ = (std::fs::remove_file(&wal), std::fs::remove_file(&db));
    }

    /// The system is asked about few of the logs that were left, however many
    /// there are (ox-sqlite issue 122).
    #[cfg(unix)]
    #[test]
    fn logs_that_were_left_do_not_slow_an_open() {
        use posix::shared::{Id, Log, Names};
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        const OPENS: u64 = 2000;
        fn id(name: &[u8]) -> Option<Id> {
            ASKED.fetch_add(1, Ordering::Relaxed);
            Some((u64::MAX, std::str::from_utf8(name).ok()?.strip_prefix("left-")?.parse().ok()?))
        }
        let names = Names { id, lasting: true, size: |_| 1, same: |a, b| a == b };
        for i in 0..OPENS {
            let name = format!("left-{i}");
            let log = Log::open((u64::MAX, i), name.as_bytes(), &names, || Some((3, (0, i)))).unwrap();
            assert!(log.1.is_some());
        }
        let asked = ASKED.load(Ordering::Relaxed);
        assert!(asked < 10 * OPENS as usize, "{asked}");
    }

    #[test]
    fn localtime_keeps_its_zone_until_tz_changes() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let path = std::env::temp_dir().join(format!("crt-zone-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let tz = posix::from_host_path(&path);
        // that there is no zone is kept too (each row would look for it again)
        set_env(m, "TZ", &tz);
        assert_eq!(local(m, 0), (0, 0));
        std::fs::write(&path, zone_file(&[], &[(19800, 0, 0)], b"IST\0", "IST-5:30")).unwrap();
        assert_eq!(local(m, 0), (0, 0));
        set_env(m, "TZ", b"XYZ-1");
        assert_eq!(local(m, 0), (3600, 0));
        set_env(m, "TZ", &tz);
        assert_eq!(local(m, 0), (19800, 0));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(local(m, 0), (19800, 0));
        set_env(m, "TZ", b"");
        assert_eq!(local(m, 0), (0, 0));
    }

    /// A zone of Windows that has no name here, by the registry's offsets and
    /// dates (ox-sqlite issue 185).
    #[test]
    fn a_zone_without_a_name_is_as_the_registry_says() {
        let said = |disabled: u8, start: &str| {
            zone::Registry(format!(
                "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Control\\TimeZoneInformation\r\n\
                 \x20   Bias    REG_DWORD    0xfffffd8a\r\n    StandardBias    REG_DWORD    0x0\r\n\
                 \x20   StandardName    REG_SZ    Lord Howe Standard Time\r\n    DaylightBias    REG_DWORD    0xffffffe2\r\n\
                 \x20   StandardStart    REG_BINARY    00000400010002000000000000000000\r\n\
                 \x20   DaylightStart    REG_BINARY    {start}\r\n    TimeZoneKeyName    REG_SZ    \r\n\
                 \x20   DynamicDaylightTimeDisabled    REG_DWORD    0x{disabled:x}\r\n"
            ))
        };
        let offsets = |of: zone::Registry| {
            assert_eq!((of.value("StandardName"), of.value("TimeZoneKeyName")), (Some("Lord Howe Standard Time"), None));
            let z = of.zone().unwrap();
            // January, July, and about 2026-04-04 15:00 UTC (02:00 there) and 2026-10-03 15:30
            [1_768_435_200, 1_784_073_600, 1_775_314_799, 1_775_314_800, 1_791_041_399, 1_791_041_400].map(|t| z.at(t).offset)
        };
        let october = "00000a00010002000000000000000000";
        // (1 is what Windows has for a zone without a name)
        for disabled in [0, 1] {
            assert_eq!(offsets(said(disabled, october)), [39600, 37800, 39600, 37800, 37800, 39600]);
            assert_eq!(offsets(said(disabled, &"0".repeat(32))), [37800; 6]);
        }
        // to the west: New York's
        let of = "Bias REG_DWORD 0x12c\nDaylightBias REG_DWORD 0xffffffc4\n\
            StandardStart REG_BINARY 00000B00010002000000000000000000\nDaylightStart REG_BINARY 00000300020002000000000000000000";
        let z = zone::Registry(of.to_owned()).zone().unwrap();
        let at = |t: i64| (z.at(t).offset, std::str::from_utf8(z.at(t).name).unwrap().to_owned());
        assert_eq!([at(1_768_435_200), at(1_784_073_600)], [(-18000, "-0500".into()), (-14400, "-0400".into())]);
        assert!(zone::Registry("ERROR: no such key".to_owned()).zone().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn localtime_resolves_bundled_iana_zones() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let t = m.malloc(8);
        let tm = m.malloc(56);
        let key = m.new_cstr(b"TZ");
        for (zone, secs, want_off, want_abbr) in [
            ("UTC", 0i64, 0i64, "UTC"),
            ("America/New_York", 1_700_000_000, -18000, "EST"),
            ("America/New_York", 1_720_000_000, -14400, "EDT"),
            ("Europe/Berlin", 1_700_000_000, 3600, "CET"),
            ("Europe/Berlin", 1_720_000_000, 7200, "CEST"),
        ] {
            let v = m.new_cstr(zone.as_bytes());
            assert_eq!(posix::setenv(m.mem, m.core, key, v, 1), 0);
            m.st(t, secs);
            assert_eq!(posix::localtime_r(m.mem, m.core, t, tm), tm);
            assert_eq!(m.ld::<i64>(tm.add(40)), want_off, "{zone} at {secs}");
            let z: Ptr = m.ld(tm.add(48));
            assert_eq!(std::str::from_utf8(m.cstr(z)).unwrap(), want_abbr, "{zone} at {secs}");
        }
    }
}
