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
//! Safe Rust only: the operating system through `std`, `nix` and `jiff`
//! (`posix`); what only the programs call, with `unsafe`, in `host`.

#![deny(unsafe_code)]

pub mod c;
pub mod linux_abi;
pub mod posix;
pub mod objects;
pub use objects::{call_object, call_object_any, object_is};
// (only the programs': the safe crate is made without it, and without these
// two lines: lang/c/translate.py)
#[cfg(feature = "host")]
pub mod host;
pub mod fmt;
pub mod ops;

use std::fmt as sfmt;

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
    #[inline(always)]
    pub const fn global(a: u32) -> Ptr {
        Ptr(a as u64)
    }
    /// The address (the low 32 bits).
    #[inline(always)]
    pub fn off(self) -> u32 {
        self.0 as u32
    }
    /// What tells its allocation from others at its address (the high 32
    /// bits): a heap block's serial number.
    #[inline(always)]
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
    #[inline(always)]
    fn add(self, n: i64) -> Ptr {
        Ptr(self.0.wrapping_add(n as u64))
    }
}

impl std::ops::Sub<i64> for Ptr {
    type Output = Ptr;
    #[inline(always)]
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

/// The heap is made of chunks of this many bytes. A chunk holds the slots
/// (a header and its block's capacity) of one size class, or is part of
/// one large block's run of chunks. So the block that holds any address
/// is found from its chunk alone (`start_of`): what `free`, `realloc` and
/// the API's test of a handle need, with no table of blocks.
const CHUNK: u32 = 1 << 16;
/// A block whose slot is larger than this is a run of whole chunks.
const SLOT_MAX: usize = (CHUNK / 4) as usize;
/// Size classes: 16 bytes apart up to `SMALL`, then eight for each
/// doubling (at most an eighth unused), up to `SLOT_MAX`.
const SMALL: usize = 1024;
const BINS: usize = SMALL / 16 + 1 + 4 * 8;

/// What a chunk holds (`Core::chunks`): nothing yet (0), slots of this
/// many bytes, the first chunk of a large block of so many chunks
/// (`LARGE`), or a later one, so many chunks after its first (`LARGE_REST`).
const LARGE: u32 = 0x4000_0000;
const LARGE_REST: u32 = 0x8000_0000;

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

/// The stack of locals: this many bytes of the memory, after the globals.
const STACK_SIZE: u32 = 8 << 20;
/// The heap's first bytes when a memory is made, and how many bytes past
/// the heap's end the memory always has (so a record's view at any block
/// is inside the memory, however short the block: C allocates a record
/// shorter than its type, SQLite's reduced Expr).
const HEAP_FIRST: usize = 1 << 20;
const SLACK: usize = 1 << 16;
/// The memory's end at most: addresses have 32 bits. (With `SLACK` past
/// it the memory still ends 64 KiB below 4 GiB: an index made from a null
/// pointer, or from one a few bytes below it, is past any memory.)
const MEM_MAX: usize = 0xfffe_0000;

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

/// Where r's first NUL or byte `c` is (strcspn of one byte, strchr).
#[inline]
pub(crate) fn find_nul_or(r: &[u8], c: u8) -> Option<usize> {
    let pat = ONES * c as u64;
    let mut i = 0;
    while let Some(w) = r.get(i..i + 8) {
        let v = u64::from_le_bytes(w.try_into().unwrap());
        let x = v ^ pat;
        let z = (v.wrapping_sub(ONES) & !v | x.wrapping_sub(ONES) & !x) & HIGHS;
        if z != 0 {
            return Some(i + (z.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    r[i..].iter().position(|&b| b == 0 || b == c).map(|k| i + k)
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
            #[inline(always)]
            fn read(b: &[u8]) -> Self {
                <$t>::from_le_bytes(b[..Self::SIZE].try_into().unwrap())
            }
            #[inline(always)]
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
    #[inline(always)]
    fn read(b: &[u8]) -> Self {
        Ptr(u64::read(b))
    }
    #[inline(always)]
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
#[inline(always)]
pub fn get<T: Scalar>(b: &[u8], o: usize) -> T {
    match b.get(o..o + T::SIZE) {
        Some(f) => T::read(f),
        None => field_fail(b.len(), o, T::SIZE),
    }
}

#[inline(always)]
pub fn set<T: Scalar>(b: &mut [u8], o: usize, v: T) {
    let n = b.len();
    match b.get_mut(o..o + T::SIZE) {
        Some(f) => v.write(f),
        None => field_fail(n, o, T::SIZE),
    }
}

/// A bit-field of a view: `size` bits from bit `at` of the unit of `w`
/// bits at offset o (little-endian), sign-extended when `signed`.
#[inline(always)]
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

#[inline(always)]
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
    /// the stack of locals: its top, and its end (the heap's start)
    sp: u32,
    stack_end: u32,
    /// the heap: its first address and its end (whole chunks from the first)
    heap_base: u32,
    brk: u32,
    /// what each chunk of the heap holds (`CHUNK`)
    chunks: Vec<u32>,
    /// by size class: its freed blocks (their addresses), reused last freed
    /// first; and the unused rest of its newest chunk (next slot, end)
    bins: Vec<Vec<u32>>,
    fresh: Vec<(u32, u32)>,
    /// freed large blocks by their number of chunks
    large_free: std::collections::BTreeMap<u32, Vec<u32>>,
    /// the next heap block's serial number
    serial: u32,
    globals: Vec<Ptr>,
    pub(crate) errno: Ptr,
    pub(crate) files: c::Files,
    /// bytes allocated by malloc/realloc and not freed (for statistics)
    pub heap_bytes: usize,
    pub(crate) posix: posix::State,
}

static NEXT_CORE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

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
    #[inline(always)]
    fn deref(&self) -> &Core {
        &self.core
    }
}

impl std::ops::DerefMut for Runtime {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Core {
        &mut self.core
    }
}

/// The index in the memory of p's address (below `BASE`: past any length).
#[inline(always)]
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
    #[inline(always)]
    fn view<R: Record>(&self, p: Ptr) -> R::View<'_> {
        R::view(self.bytes(p, R::SIZE))
    }

    /// A record's view at p, to write its fields.
    #[inline(always)]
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
    #[inline(always)]
    fn bytes(&self, p: Ptr, n: usize) -> &[u8] {
        let i = at(p);
        match self.get(i..i.wrapping_add(n)) {
            Some(s) => s,
            None => fail(p, n, "read"),
        }
    }

    #[inline(always)]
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
    #[inline(always)]
    fn deref(&self) -> &Core {
        self.core
    }
}

impl std::ops::DerefMut for M<'_> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Core {
        self.core
    }
}

impl Memory for M<'_> {
    #[inline(always)]
    fn bytes(&self, p: Ptr, n: usize) -> &[u8] {
        self.mem.bytes(p, n)
    }
    #[inline(always)]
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

    /// `k` new chunks at the heap's end, the first marked `first` (the
    /// memory grown to hold them); None when the memory cannot.
    fn new_chunks(&mut self, k: u32, first: u32) -> Option<u32> {
        let start = self.brk;
        let end = start as usize + k as usize * CHUNK as usize;
        if !self.reach(end) {
            return None;
        }
        self.chunks.push(first);
        for back in 1..k {
            self.chunks.push(LARGE_REST | back);
        }
        self.brk = end as u32;
        Some(start)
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
        end - BASE as usize + SLACK <= self.mem.len()
    }

    /// A new block of n zero bytes, or null when the memory cannot hold it:
    /// the last freed block of its size class, or the next unused slot of
    /// the class's newest chunk, or a new chunk; a large one, a freed run
    /// of as many chunks or new chunks.
    #[inline]
    pub(crate) fn try_block(&mut self, n: usize, kind: Kind) -> Ptr {
        if n as u64 > MAX_OBJECT || self.heap_base == 0 {
            return Ptr::NULL;
        }
        let reused = match slot_of(n) {
            Slot::Small(bin, _) => self.bins[bin].pop(),
            Slot::Large(k) => self.large_free.get_mut(&k).and_then(Vec::pop),
        };
        let a = match reused {
            Some(a) => {
                let i = (a - BASE) as usize;
                self.mem[i..i + n].fill(0);
                a
            }
            // (a slot never used, and new chunks, are zero)
            None => match self.unused_slot(n) {
                Some(a) => a,
                None => return Ptr::NULL,
            },
        };
        let serial = self.serial;
        self.serial = if serial >= 0x0dff_ffff { 1 } else { serial + 1 };
        self.set_hdr(a, &Block { len: n, serial, kind, live: true });
        Ptr(((serial as u64) << 32) | a as u64)
    }

    /// A slot never used for a block of n bytes (its block's address).
    fn unused_slot(&mut self, n: usize) -> Option<u32> {
        match slot_of(n) {
            Slot::Small(bin, cap) => {
                let slot = (HDR + cap) as u32;
                let (next, end) = self.fresh[bin];
                let at = if next + slot <= end {
                    next
                } else {
                    let c = self.new_chunks(1, slot)?;
                    self.fresh[bin].1 = c + CHUNK;
                    c
                };
                self.fresh[bin].0 = at + slot;
                Some(at + HDR as u32)
            }
            Slot::Large(k) => Some(self.new_chunks(k, LARGE | k)? + HDR as u32),
        }
    }

    #[inline]
    fn block(&mut self, n: usize, kind: Kind) -> Ptr {
        let p = self.try_block(n, kind);
        if p.is_null() {
            panic!("out of memory: a block of {n} bytes does not fit the program's memory ({} bytes in use)", self.heap_bytes);
        }
        p
    }

    /// Frees the live block that starts at p (checked: `live`), for the
    /// next block of its size class.
    #[inline]
    pub(crate) fn release(&mut self, p: Ptr) {
        let b = self.live(p, "free");
        self.set_hdr(p.off(), &Block { live: false, ..b });
        match slot_of(b.len) {
            Slot::Small(bin, _) => self.bins[bin].push(p.off()),
            Slot::Large(k) => self.large_free.entry(k).or_default().push(p.off()),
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
    /// (the pointer stays), else a new block with the bytes copied and p
    /// freed. Bytes it adds are zero.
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
        let q = self.try_block(new_len, Kind::Heap);
        if q.is_null() {
            return Ptr::NULL;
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
    #[inline(always)]
    pub fn alloca(&mut self, n: u64) -> Ptr {
        let a = self.sp;
        let end = a as u64 + n.max(1).next_multiple_of(16);
        if end > self.stack_end as u64 {
            self.stack_overflow(n);
        }
        self.sp = end as u32;
        let i = (a - BASE) as usize;
        self.mem[i..i + n as usize].fill(0);
        Ptr(a as u64)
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
            stack_end: 0,
            heap_base: 0,
            brk: 0,
            chunks: Vec::new(),
            bins: Vec::new(),
            fresh: Vec::new(),
            large_free: Default::default(),
            serial: 1,
            globals: Vec::new(),
            errno: Ptr::NULL,
            files: c::Files::default(),
            heap_bytes: 0,
            posix: posix::State::default(),
        }
    }

    /// Unique non-zero instance id (`0` for `Runtime::empty`).
    #[inline(always)]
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
    fn start_of(&self, p: Ptr) -> Option<u32> {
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
            slot => {
                let s = base + (a - base) / slot * slot;
                if s + slot > base + CHUNK {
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
    #[inline(always)]
    fn pop_to(&mut self, mark: u32) {
        debug_assert!(mark <= self.sp);
        self.sp = mark;
    }

    /// Memory statistics (CRT_STATS=1 prints them at exit).
    pub fn stats(&self) -> String {
        format!(
            "crt: heap {} chunks, {} bytes in live blocks, {} blocks free",
            self.chunks.len(),
            self.heap_bytes,
            self.bins.iter().map(Vec::len).sum::<usize>() + self.large_free.values().map(Vec::len).sum::<usize>()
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


/// A memory of `size` bytes at least and its state, with the program's
    /// globals at their addresses (global i of the table is `g(i)`), the
    /// stack after them and the heap after it.
    pub fn new(globals: &[Global], size: usize) -> (Vec<u8>, Core) {
        let mut core = Core { id: NEXT_CORE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed), ..Core::empty() };
        let mut end = G_BASE;
        for g in globals {
            assert!(g.addr >= end && g.addr % 16 == 0, "a global at {:#x}: not after the one before, or not aligned", g.addr);
            end = g.addr.checked_add(g.size.max(1)).and_then(|e| e.checked_next_multiple_of(16)).expect("the globals fit the memory");
        }
        core.sp = end.next_multiple_of(4096);
        core.stack_end = core.sp + STACK_SIZE;
        core.heap_base = core.stack_end.next_multiple_of(CHUNK);
        core.brk = core.heap_base;
        core.bins = vec![Vec::new(); BINS];
        core.fresh = vec![(0, 0); BINS];
        let least = (core.brk - BASE) as usize + HEAP_FIRST + SLACK;
        let mut mem = vec![0u8; size.clamp(least, MEM_MAX - BASE as usize + SLACK)];
        for g in globals {
            let p = Ptr::global(g.addr);
            let n = g.init.len().min(g.size as usize);
            mem.bytes_mut(p, n).copy_from_slice(&g.init[..n]);
            core.globals.push(p);
        }
        for g in globals {
            for r in g.relocs {
                let to = match r.to {
                    Target::Global(a) => Ptr::global(a),
                    Target::Func(f) => Ptr::func(f),
                }
                .add(r.add);
                mem.st(Ptr::global(g.addr).add(r.off as i64), to);
            }
        }
        let mut m = M { mem: &mut mem, core: &mut core };
        m.core.errno = m.block(4, Kind::Global);
        c::init(m.mem, m.core);
        (mem, core)
    }

    /// The memory grown for the next call when more than half of it is
    /// in use (doubled, to at most 4 GiB), so a call can use at least as
    /// much again as is in use. Only its owner can, between calls: a
    /// memory lent as a slice does not grow.
    pub fn grown(&self, mem: &mut Vec<u8>) {
        let used = (self.brk - BASE) as usize + SLACK;
        let most = MEM_MAX - BASE as usize + SLACK;
        if used > mem.len() / 2 && mem.len() < most {
            let to = (mem.len() * 2).min(most);
            if mem.try_reserve_exact(to - mem.len()).is_ok() {
                mem.resize(to, 0);
            }
        }
    }

    /// The bytes of the memory in use, from its start: the globals, the
    /// stack and the heap so far. Past them it was never written.
    pub fn in_use(&self) -> usize {
        (self.brk - BASE) as usize
    }

    // ---- with the memory: what the translation and the API call on the
    // state (crt's own code uses `M`)

    /// A local in memory, n zero bytes (`M::alloca`).
    #[inline(always)]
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
    pub fn live_handle(&mut self, mem: &mut [u8], p: Ptr) {
        M { mem, core: self }.live_handle(p)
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

/// The least memory a library's instance starts with (`library_memory`).
const LIBRARY_MEMORY: usize = 64 << 20;

/// The memory a library's instance starts with. It cannot grow during a
/// call, so it is all the 4 GiB an address can name, of zero pages the
/// system gives when they are first touched: 64 MiB or 4 GiB cost the same
/// until used. Less where the system would refuse twice that (a limit on
/// the process's address space, a small machine: the rest is the host
/// program's), and the least on Windows, which sets memory aside when it is
/// asked for; there `Core::grown` makes it larger between calls.
fn library_memory() -> usize {
    let gives = |n: usize| {
        let mut v: Vec<u8> = Vec::new();
        let ok = v.try_reserve_exact(n).is_ok();
        std::hint::black_box(&v);
        ok
    };
    if cfg!(windows) {
        return LIBRARY_MEMORY;
    }
    [MEM_MAX, 1 << 31, 1 << 30, 1 << 28].into_iter().find(|&n| gives(2 * n)).unwrap_or(LIBRARY_MEMORY)
}

impl Runtime {
    /// A program's memory and state, with its globals at their addresses.
    pub fn new(globals: &[Global]) -> (Vec<u8>, Self) {
        Runtime::with_memory(globals, PROGRAM_MEMORY)
    }

    /// A library instance's memory and state: `library_memory` to start
    /// with, grown by its owner between calls (`Core::grown`).
    pub fn for_library(globals: &[Global]) -> (Vec<u8>, Self) {
        Runtime::with_memory(globals, library_memory())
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
            #[inline(always)]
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

    #[test]
    fn heap_blocks() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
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
        // the heap grows the memory; a block's address and bytes stay
        m.st(r, 9u64);
        let big = m.malloc(3 << 20);
        m.st(big.add((3 << 20) - 8), 1u64);
        assert_eq!(m.ld::<u64>(r), 9);
        m.free(big);
        m.free(r);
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
        #[cfg(target_os = "linux")]
        assert_eq!(set_lock(b, fb, F_RDLCK, 128, 1), 0);
        #[cfg(not(target_os = "linux"))]
        assert_eq!(set_lock(b, fb, F_RDLCK, 128, 1), EAGAIN);
        #[cfg(target_os = "linux")]
        {
            let pb = map(b, fb);
            assert_eq!(b.ld::<u32>(pb), 0);
            assert_eq!(set_lock(b, fb, F_WRLCK, 120, 1), EAGAIN);
            assert_eq!(set_lock(b, fb, F_RDLCK, 121, 1), EAGAIN);
            assert_eq!(posix::close(a.mem, a.core, fa), 0);
            assert_eq!(set_lock(b, fb, F_WRLCK, 120, 1), 0);
            let fa = open(a);
            assert_eq!(set_lock(a, fa, F_WRLCK, 121, 1), EAGAIN);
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
        let (mut mem, mut rt) = Runtime::for_library(&[]);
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
        // localtime_r through jiff against the system's `date` (C's), for
        // zones by name, by file and by POSIX rule (with and without the
        // dates of its summer time), in and out of summer time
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
            "/usr/share/zoneinfo/Europe/Berlin", ":/usr/share/zoneinfo/Asia/Kolkata", "CET-1CEST", "NZST-12NZDT"] {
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
        let head = |changes: usize, types: usize, names: usize| {
            let mut h = b"TZif2".to_vec();
            h.resize(20, 0);
            for n in [0, 0, 0, changes, types, names] {
                h.extend((n as u32).to_be_bytes());
            }
            h
        };
        // (the part of version 1: one type, no change)
        let mut f = head(0, 1, 1);
        f.extend([0; 7]);
        f.extend(head(changes.len(), types.len(), names.len()));
        f.extend(changes.iter().flat_map(|c| c.0.to_be_bytes()));
        f.extend(changes.iter().map(|c| c.1));
        for t in types {
            f.extend(t.0.to_be_bytes());
            f.extend([t.1, t.2]);
        }
        f.extend(names);
        f.extend(format!("\n{rule}\n").bytes());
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
