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
pub use objects::{call_object, call_object_any, object_is};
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
/// written with zeros, which can only be refused but is all resident.
fn zeroed(n: usize, _one: &OneAtATime) -> Option<Vec<u8>> {
    if gives(n + SPARE) {
        return Some(vec![0; n]);
    }
    let mut v = Vec::new();
    if n >= FRESH || v.try_reserve_exact(n).is_err() {
        return None;
    }
    v.resize(n, 0);
    Some(v)
}

/// Held while an instance finds and takes its memory: what one thread found
/// is still there when it takes it.
type OneAtATime = std::sync::MutexGuard<'static, ()>;
fn one_at_a_time() -> OneAtATime {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the system would give n bytes now.
fn gives(n: usize) -> bool {
    let mut v: Vec<u8> = Vec::new();
    let ok = v.try_reserve_exact(n).is_ok();
    std::hint::black_box(&v);
    ok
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
    /// bytes allocated by malloc/realloc and not freed (for statistics)
    pub heap_bytes: usize,
    pub(crate) posix: posix::State,
    /// the program stopped in the middle of something (`stopped`)
    dead: bool,
    /// `live_handle` refused a handle: the program itself did not stop
    refused: bool,
    /// the handle `live_handle` found live last, until its block is freed
    /// (`release`): the calls on a statement come one after the other
    known: Ptr,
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
            self.grow_at = grow_at;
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
            self.grow_at = 0;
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
        if b.serial == self.known.serial() {
            self.known = Ptr::NULL;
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
                self.top = self.top.max(self.brk);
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
            posix: posix::State::default(),
            dead: false,
            refused: false,
            known: Ptr::NULL,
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

    /// Memory barrier (an instance's memory is its own: no other process
    /// maps it, D50).
    #[inline]
    pub fn fence(&mut self, ord: std::sync::atomic::Ordering) {
        std::sync::atomic::fence(ord);
    }


    /// A memory of `size` bytes at least and its state (`Core::made`).
    pub fn new(globals: &[Global], size: usize) -> (Vec<u8>, Core) {
        let image = Image::new(globals);
        Core::made(&image, image.ptrs.clone().into(), |least, _| zeroed(size.clamp(least, LEN_MAX), &one_at_a_time()).or_else(|| library_memory(least)))
            .unwrap_or_else(|| panic!("{NO_MEMORY}"))
    }

    /// The memory `memory` gives, which is told the least it can be, and its
    /// state, with the program's globals (`image`; global i of their table is
    /// `g(i)`), the stack after them and the heap after it.
    fn made(image: &Image, globals: std::borrow::Cow<'static, [Ptr]>, memory: impl FnOnce(usize, &mut Core) -> Option<Vec<u8>>) -> Option<(Vec<u8>, Core)> {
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
        core.grow_at = mem.len() / 2;
        core._live = Some(Live::new());
        mem.bytes_mut(Ptr::global(G_BASE), image.bytes.len()).copy_from_slice(&image.bytes);
        let mut m = M { mem: &mut mem, core: &mut core };
        m.core.errno = m.block(4, Kind::Global);
        c::init(m.mem, m.core);
        Some((mem, core))
    }

    /// The memory grown for the next call when more than half of it is
    /// in use (doubled, to at most 4 GiB; less where the system has less), so
    /// a call can use at least as much again as is in use. Only its owner can,
    /// between calls: a memory lent as a slice does not grow.
    #[inline]
    pub fn grown(&mut self, mem: &mut Vec<u8>) {
        if self.in_use() > self.grow_at {
            self.grow(mem);
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, mem: &mut Vec<u8>) {
        let (used, len) = (self.in_use(), mem.len());
        // (the old memory is there until the new one has its bytes)
        let one = one_at_a_time();
        let r = room(2 * len + 2 * KEEP, 2 << 20);
        let most = if r > 2 * KEEP { r - KEEP } else if r >= 2 * SPARE { r / 2 } else { (r / 2).min(FRESH - 1) };
        let to = (2 * len).max(if most >= 2 * FRESH { FRESH } else { 0 }).min(LEN_MAX).min(most);
        if to > len + len / 8 {
            if let Some(mut m) = zeroed(to, &one) {
                m[..used].copy_from_slice(&mem[..used]);
                *mem = m;
                // (what is past the bytes in use was not copied: zero)
                (self.clean, self.cleared) = (self.brk, u32::MAX);
                self.grow_at = to / 2;
                return;
            }
        }
        // not now: again when half of what is left is used
        self.grow_at = if len < LEN_MAX { used + (len - used) / 2 } else { usize::MAX };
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
        if p != self.known {
            self.test_handle(mem, p);
        }
    }

    /// `live_handle` for another handle than the last.
    #[inline(never)]
    fn test_handle(&mut self, mem: &mut [u8], p: Ptr) {
        self.refused = true;
        M { mem, core: self }.live_handle(p);
        self.refused = false;
        self.known = p;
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
        let full = if cfg!(windows) { LIBRARY_MEMORY } else { LEN_MAX };
        let used = self.top.saturating_sub(BASE) as usize;
        // (an empty state, the memory being another's, says nothing of `mem`)
        if self._live.is_none() || self.dead || used > IDLE_MAX || mem.len() < full {
            return;
        }
        mem[..used].fill(0);
        let before = IDLE.lock().unwrap_or_else(|e| e.into_inner()).replace((mem, self.top));
        drop(before);   // (after the lock)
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

/// How many memories there are (`library_memory` asks), each with a `Live`.
static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct Live;
impl Live {
    fn new() -> Live {
        LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Live
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The memory a library's instance starts with on Windows.
const LIBRARY_MEMORY: usize = 64 << 20;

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

/// How many bytes of address space the limits of the process (`ulimit -v`,
/// `ulimit -d`) and of a system that promises no more than it has
/// (`vm.overcommit_memory` 2) leave now: on Linux, where they say so.
fn limits() -> Option<u64> {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return None;
    }
    let read = |p: &str| std::fs::read_to_string(p).ok();
    // the number after a name at the start of a line
    let number = |text: &str, name: &str| -> Option<u64> { text.lines().find_map(|l| l.strip_prefix(name))?.split_whitespace().next()?.parse().ok() };
    let (limits, used) = (read("/proc/self/limits")?, read("/proc/self/status")?);
    let mut left = u64::MAX;
    for (limit, use_of) in [("Max address space", "VmSize:"), ("Max data size", "VmData:")] {
        // ("unlimited" is no number)
        if let Some(n) = number(&limits, limit) {
            left = left.min(n.saturating_sub(number(&used, use_of)? << 10));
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
/// until used. Where the system would refuse twice that (a limit on the
/// process's address space, a small machine), it is a good third of what there
/// is beyond `KEEP` (where that is little, half of all while there is no
/// other instance): enough for one large call, and there is still
/// room for others and for the host program; the least it can be (`least`) when there is no
/// more. `Core::grown` makes it larger between calls. On Windows, which sets
/// memory aside when it is asked for, it starts small. None when the system
/// has not even the least.
fn library_memory(least: usize) -> Option<Vec<u8>> {
    let one = one_at_a_time();
    let n = if cfg!(windows) {
        LIBRARY_MEMORY
    } else if gives(2 * LEN_MAX) {
        LEN_MAX
    } else {
        let r = room(2 * LEN_MAX, KEEP);
        let more = r.saturating_sub(KEEP);
        if r < 1200 << 20 && LIVE.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            (r / 2).min(r.saturating_sub(SPARE + (1 << 20)))
        } else if more / 8 * 3 < FRESH && more >= FRESH {
            FRESH
        } else {
            more / 8 * 3
        }
    };
    zeroed(n.clamp(least, LEN_MAX), &one).or_else(|| zeroed(least, &one))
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

/// An idle memory, else a new one.
fn idle_or_new(least: usize, core: &mut Core) -> Option<Vec<u8>> {
    let idle = IDLE.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((mem, cleared)) = idle {
        core.cleared = cleared;
        return Some(mem);
    }
    library_memory(least)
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
    /// with, grown by its owner between calls (`Core::grown`).
    pub fn for_library(globals: &'static [Global]) -> Option<(Vec<u8>, Self)> {
        static IMAGE: std::sync::OnceLock<Image> = std::sync::OnceLock::new();
        let image = IMAGE.get_or_init(|| Image::new(globals));
        // (a process has one library over this runtime, but for tests)
        let (mem, core) = if image.table == globals.as_ptr() as usize {
            Core::made(image, image.ptrs[..].into(), idle_or_new)?
        } else {
            let own = Image::new(globals);
            Core::made(&own, own.ptrs.clone().into(), idle_or_new)?
        };
        Some((mem, Runtime { core, hooks: Hooks::default(), objects: Default::default() }))
    }

    /// A memory of `size` bytes at least, and its state.
    pub fn with_memory(globals: &[Global], size: usize) -> (Vec<u8>, Self) {
        let (mem, core) = Core::new(globals, size);
        (mem, Runtime { core, hooks: Hooks::default(), objects: Default::default() })
    }

    /// The state of no memory (nothing can be allocated): what a state
    /// leaves behind while it is lent by value (`std::mem::replace`), as
    /// while a closure the library calls has it.
    pub fn empty() -> Self {
        Runtime { core: Core::empty(), hooks: Hooks::default(), objects: Default::default() }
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
        drop(b);
        std::fs::remove_file(&path).unwrap();
    }

    /// The message of the panic that f makes.
    fn panics(f: impl FnOnce()) -> String {
        let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("a panic");
        e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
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

    #[test]
    fn the_memory_of_an_ended_instance_serves_the_next() {
        static NONE: [Global; 0] = [];
        // (tests beside this one may take the idle memory: until it is ours)
        for _ in 0..200 {
            let (fresh, _state) = Runtime::for_library(&NONE).unwrap();
            let (mut mem, mut a) = Runtime::for_library(&NONE).unwrap();
            let start = a.in_use();
            let p = a.new_bytes(&mut mem, &[0xaa; 100_000]);
            a.free(&mut mem, p);
            a.new_bytes(&mut mem, &[0xbb; 300]);
            let (used, at) = ((a.top - BASE) as usize, mem.as_ptr());
            assert!(used > start);
            // what the C program's own fault may have written past its heap
            mem[used..used + 200_000].fill(0xcc);
            a.retire(mem);
            let (mut mem, mut b) = Runtime::for_library(&NONE).unwrap();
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
            let (mut mem, mut c) = Runtime::for_library(&NONE).unwrap();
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

    #[test]
    fn a_shared_map_keeps_the_file() {
        use linux_abi::{EAGAIN, F_RDLCK, F_UNLCK, F_WRLCK, MAP_SHARED, O_RDWR, PROT_READ, PROT_WRITE};
        let path = std::env::temp_dir().join(format!("crt-shared-map-{}-shm", std::process::id()));
        std::fs::write(&path, [0u8; 8192]).unwrap();
        let (mut mem_a, mut a) = Runtime::new(&[]);
        let (mut mem_b, mut b) = Runtime::new(&[]);
        let a = &mut M { mem: &mut mem_a, core: &mut a.core };
        let b = &mut M { mem: &mut mem_b, core: &mut b.core };
        let map = |m: &mut M, fd| {
            let p = posix::mmap64(m.mem, m.core, Ptr::NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
            assert_ne!(p.addr(), u64::MAX);
            p
        };
        let open = |m: &mut M| {
            let name = m.new_cstr(&posix::from_host_path(&path));
            posix::open(m.mem, m.core, name, O_RDWR, Ptr::NULL)
        };
        // one instance has a lock that says it uses the file, and maps it
        let fa = open(a);
        assert_eq!(set_lock(a, fa, F_RDLCK, 128, 1), 0);
        let pa = map(a, fa);
        a.st(pa, 7u32);
        assert_eq!(set_lock(a, fa, F_WRLCK, 120, 1), 0);
        assert_eq!(set_lock(a, fa, F_UNLCK, 120, 1), 0);
        // another gets a map too, and no lock while the first has the file,
        // whose bytes say nothing
        let fb = open(b);
        assert_eq!(set_lock(b, fb, F_RDLCK, 128, 1), 0);
        let fa = {
            let pb = map(b, fb);
            assert_eq!(b.ld::<u32>(pb), 0);
            assert_eq!(set_lock(b, fb, F_WRLCK, 120, 1), EAGAIN);
            assert_eq!(set_lock(b, fb, F_RDLCK, 121, 1), EAGAIN);
            assert_eq!(posix::close(a.mem, a.core, fa), 0);
            assert_eq!(set_lock(b, fb, F_WRLCK, 120, 1), 0);
            let fa = open(a);
            assert_eq!(set_lock(a, fa, F_WRLCK, 121, 1), EAGAIN);
            fa
        };
        // (Windows lets nobody read a file that is locked)
        for (m, fd) in [(a, fa), (b, fb)] {
            assert_eq!(posix::close(m.mem, m.core, fd), 0);
        }
        assert_eq!(std::fs::read(&path).unwrap(), [0u8; 8192]);
        let _ = std::fs::remove_file(&path);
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
        // (but for a scratch file: `a_shared_map_keeps_the_file`), locked too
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
        let (mut mem, mut rt) = Runtime::for_library(&[]).unwrap();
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
        let fd = posix::open(m.mem, m.core, name, libc::O_RDONLY, Ptr::NULL);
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
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn localtime_takes_a_zone_file_as_c_does() {
        // (what glibc 2.39 says of the same files: ox-sqlite#84, #87)
        let (jan, oct, y2100) = (1_705_320_000, 1_730_203_200, 4_118_126_400);
        let types = [(3600, 0, 0), (7200, 1, 4)];
        let changes = [(1_700_000_000, 1), (1_711_846_800, 0)];
        let file = |leaps: &[(i64, i32)], end: &str| {
            crate::zone::File::read(&zone_file_with(&changes, &types, b"CET\0CEST\0", leaps, end.as_bytes()))
        };
        let offsets = |end: &str| {
            let z = file(&[], end).unwrap();
            let z = crate::zone::Zone::File(z);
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
        let z = crate::zone::Zone::File(file(&[(1_483_228_825, 26), (1_720_000_046, 27)], "\n\n").unwrap());
        let time = |t: i64| z.at(t).fields(t).unwrap()[..3].to_vec();
        assert_eq!([1_720_000_045, 1_720_000_046, 1_720_000_047].map(time), [[59, 46, 10], [60, 46, 10], [0, 47, 10]]);
        // cut anywhere, or with any byte changed, it is refused or read: no panic
        let whole = zone_file_with(&changes, &types, b"CET\0CEST\0", &[(5, 1)], b"\nCET-1CEST,M3.5.0,M10.5.0/3\n");
        for i in 0..whole.len() {
            let mut spoilt = whole.clone();
            for b in [0, 1, b'-', 127, 255] {
                spoilt[i] = b;
                for f in [&whole[..i], &spoilt].into_iter().filter_map(crate::zone::File::read).map(crate::zone::Zone::File) {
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
