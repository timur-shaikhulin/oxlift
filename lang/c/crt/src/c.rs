#![forbid(unsafe_code)]

//! The C library over `Core`: what C programs translated in checked mode
//! call (named as in C). Behaviour follows glibc where a program can see it
//! (stdout buffering, printf formats, strtol's edge cases).

#[allow(unused_imports)]
pub use super::posix::*;
#[cfg(feature = "host")]
pub use super::host::*;
use super::{Core, Kind, Memory, Ptr, M};
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};

// ---- streams

/// A FILE: its handle, its output buffer and its state.
pub struct Stream {
    handle: Handle,
    buf: Vec<u8>,
    /// 0: unbuffered, 1: line, 2: full (glibc's _IONBF / _IOLBF / _IOFBF)
    mode: u8,
    cap: usize,
    unread: Vec<u8>,
    eof: bool,
    err: bool,
}

enum Handle {
    Stdin,
    Stdout,
    Stderr,
    File(std::fs::File),
    /// popen(cmd, "r") / popen(cmd, "w")
    PipeIn(std::process::Child),
    PipeOut(std::process::Child),
    Closed,
}

#[derive(Default)]
pub struct Files {
    streams: Vec<Stream>,
    free_streams: Vec<usize>,
    /// FILE* (a 4-byte block holding its stream index) of each stream
    ptrs: Vec<Ptr>,
    /// the variables stdin, stdout, stderr (each holds a FILE*)
    vars: [Ptr; 3],
    /// open file descriptors (index = fd; 0-2 are the standard ones)
    fds: Vec<Option<std::fs::File>>,
}

fn blksize_of(fd: u32) -> usize {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(format!("/proc/self/fd/{fd}")).map(|m| m.blksize() as usize).unwrap_or(4096).max(1)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fd;
        4096
    }
}

pub(super) fn init(mem: &mut [u8], m: &mut Core) {
    let m = &mut M { mem, core: m };
    // (asked for once: a library has many instances)
    static OUT: std::sync::OnceLock<(bool, usize)> = std::sync::OnceLock::new();
    let (out_tty, out_blksize) = *OUT.get_or_init(|| (std::io::stdout().is_terminal(), blksize_of(1)));
    for (i, h) in [Handle::Stdin, Handle::Stdout, Handle::Stderr].into_iter().enumerate() {
        let (mode, cap) = match i {
            1 if out_tty => (1, 1024),
            1 => (2, out_blksize),
            2 => (0, 0),
            _ => (2, 4096),
        };
        add_stream(m.mem, m.core, Stream { handle: h, buf: Vec::new(), mode, cap, unread: Vec::new(), eof: false, err: false });
    }
    for i in 0..3 {
        let v = m.block(8, Kind::Global);
        let f = m.files.ptrs[i];
        m.st(v, f);
        m.files.vars[i] = v;
    }
    m.files.fds = vec![None, None, None];
}

fn add_stream(mem: &mut [u8], m: &mut Core, s: Stream) -> Ptr {
    let m = &mut M { mem, core: m };
    let i = match m.files.free_streams.pop() {
        Some(idx) => {
            m.files.streams[idx] = s;
            idx as u32
        }
        None => {
            let idx = m.files.streams.len() as u32;
            m.files.streams.push(s);
            m.files.ptrs.push(Ptr::NULL);
            idx
        }
    };
    let p = m.block(4, Kind::File);
    m.st(p, i);
    m.files.ptrs[i as usize] = p;
    p
}

/// The address of the C library's variable `name` (stdin, stdout, stderr).
pub fn var(m: &Core, name: &str) -> Ptr {
    match name {
        "stdin" => m.files.vars[0],
        "stdout" => m.files.vars[1],
        "stderr" => m.files.vars[2],
        _ => panic!("the C library variable {name} is not provided"),
    }
}

fn stream_index(mem: &mut [u8], m: &mut Core, f: Ptr) -> usize {
    let m = &mut M { mem, core: m };
    if f.is_null() {
        panic!("stdio call with a null FILE*");
    }
    let b = m.live(f, "stdio");
    if b.kind != Kind::File {
        panic!("{f:?} is not a FILE*");
    }
    m.ld::<u32>(f) as usize
}

fn raw_write(h: &mut Handle, b: &[u8]) -> bool {
    match h {
        Handle::Stdout => {
            let mut o = std::io::stdout().lock();
            o.write_all(b).is_ok() && o.flush().is_ok()
        }
        Handle::Stderr => {
            let mut o = std::io::stderr().lock();
            o.write_all(b).is_ok() && o.flush().is_ok()
        }
        Handle::File(f) => f.write_all(b).is_ok(),
        Handle::PipeOut(c) => c.stdin.as_mut().is_some_and(|w| w.write_all(b).is_ok()),
        _ => false,
    }
}

fn flush_stream(s: &mut Stream) -> bool {
    if s.buf.is_empty() {
        return true;
    }
    let b = std::mem::take(&mut s.buf);
    let ok = raw_write(&mut s.handle, &b);
    if !ok {
        s.err = true;
    }
    ok
}

/// Writes bytes to a stream as glibc would (its buffering mode).
pub fn stream_write(mem: &mut [u8], m: &mut Core, f: Ptr, b: &[u8]) -> bool {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    // reading stdin first flushes stdout's line buffer in glibc: not modelled
    let s = &mut m.files.streams[i];
    match s.mode {
        0 => {
            let ok = flush_stream(s) && raw_write(&mut s.handle, b);
            if !ok {
                s.err = true;
            }
            ok
        }
        1 => {
            s.buf.extend_from_slice(b);
            if let Some(n) = s.buf.iter().rposition(|&c| c == b'\n') {
                let rest = s.buf.split_off(n + 1);
                let ok = flush_stream(s);
                s.buf = rest;
                ok
            } else if s.buf.len() >= s.cap {
                flush_stream(s)
            } else {
                true
            }
        }
        _ => {
            if s.buf.len() + b.len() > s.cap {
                // glibc: fill the buffer, write it, then the rest in whole blocks
                let room = s.cap - s.buf.len();
                s.buf.extend_from_slice(&b[..room]);
                if !flush_stream(s) {
                    return false;
                }
                let mut rest = &b[room..];
                while rest.len() >= s.cap {
                    if !raw_write(&mut s.handle, &rest[..s.cap]) {
                        s.err = true;
                        return false;
                    }
                    rest = &rest[s.cap..];
                }
                s.buf.extend_from_slice(rest);
                true
            } else {
                s.buf.extend_from_slice(b);
                true
            }
        }
    }
}

pub fn fflush(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if f.is_null() {
        let mut ok = true;
        for s in &mut m.files.streams {
            ok &= flush_stream(s);
        }
        return if ok { 0 } else { -1 };
    }
    let i = stream_index(m.mem, m.core, f);
    if flush_stream(&mut m.files.streams[i]) { 0 } else { -1 }
}

pub fn fputs(mem: &mut [u8], m: &mut Core, s: Ptr, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let b = m.cstr(s).to_vec();
    if stream_write(m.mem, m.core, f, &b) { 1 } else { -1 }
}

pub fn puts(mem: &mut [u8], m: &mut Core, s: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let mut b = m.cstr(s).to_vec();
    b.push(b'\n');
    let out = m.files.ptrs[1];
    if stream_write(m.mem, m.core, out, &b) { 1 } else { -1 }
}

pub fn fputc(mem: &mut [u8], m: &mut Core, c: i32, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if stream_write(m.mem, m.core, f, &[c as u8]) { c & 0xff } else { -1 }
}

pub fn putc(mem: &mut [u8], m: &mut Core, c: i32, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    fputc(m.mem, m.core, c, f)
}

pub fn putchar(mem: &mut [u8], m: &mut Core, c: i32) -> i32 {
    let m = &mut M { mem, core: m };
    let out = m.files.ptrs[1];
    fputc(m.mem, m.core, c, out)
}

pub fn fwrite(mem: &mut [u8], m: &mut Core, p: Ptr, size: u64, n: u64, f: Ptr) -> u64 {
    let m = &mut M { mem, core: m };
    let t = size * n;
    if t == 0 {
        return 0;
    }
    let b = m.bytes(p, t as usize).to_vec();
    if stream_write(m.mem, m.core, f, &b) { n } else { 0 }
}

fn read_some(mem: &mut [u8], m: &mut Core, i: usize, want: usize) -> Vec<u8> {
    let m = &mut M { mem, core: m };
    let s = &mut m.files.streams[i];
    let mut out = Vec::new();
    while !s.unread.is_empty() && out.len() < want {
        out.push(s.unread.pop().unwrap());
    }
    if out.len() == want {
        return out;
    }
    let mut buf = vec![0u8; want - out.len()];
    let n = match &mut s.handle {
        Handle::Stdin => std::io::stdin().lock().read(&mut buf),
        Handle::File(f) => f.read(&mut buf),
        Handle::PipeIn(c) => match c.stdout.as_mut() {
            Some(r) => r.read(&mut buf),
            None => Ok(0),
        },
        _ => Ok(0),
    };
    match n {
        Ok(0) => s.eof = true,
        Ok(n) => out.extend_from_slice(&buf[..n]),
        Err(_) => s.err = true,
    }
    out
}

pub fn fgetc(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    match read_some(m.mem, m.core, i, 1).first() {
        Some(&c) => c as i32,
        None => -1,
    }
}

pub fn getc(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    fgetc(m.mem, m.core, f)
}

pub fn getchar(mem: &mut [u8], m: &mut Core) -> i32 {
    let m = &mut M { mem, core: m };
    let i = m.files.ptrs[0];
    fgetc(m.mem, m.core, i)
}

pub fn ungetc(mem: &mut [u8], m: &mut Core, c: i32, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if c < 0 {
        return -1;
    }
    let i = stream_index(m.mem, m.core, f);
    m.files.streams[i].unread.push(c as u8);
    m.files.streams[i].eof = false;
    c
}

pub fn fgets(mem: &mut [u8], m: &mut Core, s: Ptr, n: i32, f: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    if n <= 0 {
        return Ptr::NULL;
    }
    let i = stream_index(m.mem, m.core, f);
    let mut line = Vec::new();
    while line.len() + 1 < n as usize {
        match read_some(m.mem, m.core, i, 1).first() {
            Some(&c) => {
                line.push(c);
                if c == b'\n' {
                    break;
                }
            }
            None => break,
        }
    }
    if line.is_empty() {
        return Ptr::NULL;
    }
    line.push(0);
    m.bytes_mut(s, line.len()).copy_from_slice(&line);
    s
}

pub fn fread(mem: &mut [u8], m: &mut Core, p: Ptr, size: u64, n: u64, f: Ptr) -> u64 {
    let m = &mut M { mem, core: m };
    let t = (size * n) as usize;
    if t == 0 {
        return 0;
    }
    let i = stream_index(m.mem, m.core, f);
    let mut got = Vec::new();
    while got.len() < t {
        let b = read_some(m.mem, m.core, i, t - got.len());
        if b.is_empty() {
            break;
        }
        got.extend_from_slice(&b);
    }
    m.bytes_mut(p, got.len()).copy_from_slice(&got);
    (got.len() as u64) / size
}

pub fn feof(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    m.files.streams[i].eof as i32
}

pub fn ferror(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    m.files.streams[i].err as i32
}

pub fn clearerr(mem: &mut [u8], m: &mut Core, f: Ptr) {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    m.files.streams[i].eof = false;
    m.files.streams[i].err = false;
}

pub fn fopen(mem: &mut [u8], m: &mut Core, path: Ptr, mode: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let raw_path = m.cstr(path).to_vec();
    #[cfg(unix)]
    let p = std::path::PathBuf::from(super::posix::bytes_to_os_string(&raw_path));
    #[cfg(windows)]
    let p = match super::posix::to_host_path(&raw_path) {
        super::posix::WinPath::Host(h) => h,
        super::posix::WinPath::VirtualRoot => {
            m.set_errno(super::linux_abi::EISDIR);
            return Ptr::NULL;
        }
        super::posix::WinPath::Urandom => {
            m.set_errno(super::linux_abi::EOPNOTSUPP);
            return Ptr::NULL;
        }
    };
    let md = m.cstr(mode).to_vec();
    let mut o = std::fs::OpenOptions::new();
    let plus = md.contains(&b'+');
    match md.first() {
        Some(b'r') => o.read(true).write(plus),
        Some(b'w') => o.write(true).create(true).truncate(true).read(plus),
        Some(b'a') => o.append(true).create(true).read(plus),
        _ => {
            m.set_errno(super::linux_abi::EINVAL);
            return Ptr::NULL;
        }
    };
    match o.open(p) {
        Ok(f) => {
            let cap = blksize_of(0).max(4096);
            add_stream(m.mem, m.core, Stream { handle: Handle::File(f), buf: Vec::new(), mode: 2, cap, unread: Vec::new(), eof: false, err: false })
        }
        Err(e) => {
            m.set_errno(super::linux_abi::errno_from_io(&e));
            Ptr::NULL
        }
    }
}

pub fn fopen64(mem: &mut [u8], m: &mut Core, path: Ptr, mode: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    fopen(m.mem, m.core, path, mode)
}

pub fn popen(mem: &mut [u8], m: &mut Core, cmd: Ptr, mode: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    use std::process::{Command, Stdio};
    flush_all(m.mem, m.core);
    let raw_cmd = m.cstr(cmd).to_vec();
    let c = super::posix::bytes_to_os_string(&raw_cmd);
    let w = m.cstr(mode).first() == Some(&b'w');
    let mut k = if cfg!(windows) {
        let mut cmd = Command::new("cmd");
        cmd.arg("/C");
        cmd
    } else {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c");
        cmd
    };
    k.arg(c);
    if w { k.stdin(Stdio::piped()); } else { k.stdout(Stdio::piped()); }
    match k.spawn() {
        Ok(child) => {
            let h = if w { Handle::PipeOut(child) } else { Handle::PipeIn(child) };
            add_stream(m.mem, m.core, Stream { handle: h, buf: Vec::new(), mode: 2, cap: 4096, unread: Vec::new(), eof: false, err: false })
        }
        Err(e) => {
            m.set_errno(super::linux_abi::errno_from_io(&e));
            Ptr::NULL
        }
    }
}

pub fn pclose(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    flush_stream(&mut m.files.streams[i]);
    let h = std::mem::replace(&mut m.files.streams[i].handle, Handle::Closed);
    if i >= 3 {
        m.files.streams[i].buf = Vec::new();
        m.files.streams[i].unread = Vec::new();
        m.files.ptrs[i] = Ptr::NULL;
        m.files.free_streams.push(i);
        m.release(f);
    }
    match h {
        Handle::PipeIn(mut c) | Handle::PipeOut(mut c) => {
            drop(c.stdin.take());
            c.wait().map(super::posix::exit_status_raw).unwrap_or(-1)
        }
        _ => -1,
    }
}

pub fn fclose(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    let ok = flush_stream(&mut m.files.streams[i]);
    m.files.streams[i].handle = Handle::Closed;
    if i >= 3 {
        m.files.streams[i].buf = Vec::new();
        m.files.streams[i].unread = Vec::new();
        m.files.ptrs[i] = Ptr::NULL;
        m.files.free_streams.push(i);
        m.release(f);
    }
    if ok { 0 } else { -1 }
}

pub fn fseek(mem: &mut [u8], m: &mut Core, f: Ptr, off: i64, whence: i32) -> i32 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    let s = &mut m.files.streams[i];
    flush_stream(s);
    s.unread.clear();
    s.eof = false;
    let pos = match whence {
        0 => SeekFrom::Start(off as u64),
        1 => SeekFrom::Current(off),
        _ => SeekFrom::End(off),
    };
    match &mut s.handle {
        Handle::File(f) => {
            if f.seek(pos).is_ok() {
                0
            } else {
                -1
            }
        }
        _ => -1,
    }
}

pub fn ftell(mem: &mut [u8], m: &mut Core, f: Ptr) -> i64 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    let s = &mut m.files.streams[i];
    let pending = s.buf.len() as i64 - s.unread.len() as i64;
    match &mut s.handle {
        Handle::File(f) => f.stream_position().map(|p| p as i64 + pending).unwrap_or(-1),
        _ => -1,
    }
}

pub fn rewind(mem: &mut [u8], m: &mut Core, f: Ptr) {
    let m = &mut M { mem, core: m };
    fseek(m.mem, m.core, f, 0, 0);
    let i = stream_index(m.mem, m.core, f);
    m.files.streams[i].err = false;
}

pub fn setvbuf(mem: &mut [u8], m: &mut Core, f: Ptr, _buf: Ptr, mode: i32, size: u64) -> i32 {
    let m = &mut M { mem, core: m };
    let i = stream_index(m.mem, m.core, f);
    let s = &mut m.files.streams[i];
    flush_stream(s);
    s.mode = match mode {
        2 => 0,
        1 => 1,
        _ => 2,
    };
    if size > 0 {
        s.cap = size as usize;
    }
    0
}

/// Flushes every stream (exit and returning from main do this).
pub fn flush_all(mem: &mut [u8], m: &mut Core) {
    let m = &mut M { mem, core: m };
    fflush(m.mem, m.core, Ptr::NULL);
}

pub fn exit(mem: &mut [u8], m: &mut super::Runtime, code: i32) -> ! {
    super::posix::run_atexit(mem, m);
    flush_all(mem, &mut m.core);
    if std::env::var_os("CRT_STATS").is_some() {
        eprintln!("{}", m.stats());
    }
    std::process::exit(code)
}

pub fn abort(mem: &mut [u8], m: &mut Core) -> ! {
    let m = &mut M { mem, core: m };
    let _ = m;
    std::process::abort()
}

pub fn __assert_fail(mem: &mut [u8], m: &mut Core, expr: Ptr, file: Ptr, line: u32, func: Ptr) -> ! {
    let m = &mut M { mem, core: m };
    let e = String::from_utf8_lossy(m.cstr(expr)).into_owned();
    let f = String::from_utf8_lossy(m.cstr(file)).into_owned();
    let fun = String::from_utf8_lossy(m.cstr(func)).into_owned();
    flush_all(m.mem, m.core);
    let prog = std::env::args().next().unwrap_or_default();
    eprintln!("{prog}: {f}:{line}: {fun}: Assertion `{e}' failed.");
    std::process::abort()
}

// ---- memory and strings

pub fn malloc(mem: &mut [u8], m: &mut Core, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    m.malloc(n)
}
pub fn calloc(mem: &mut [u8], m: &mut Core, n: u64, s: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    m.calloc(n, s)
}
pub fn realloc(mem: &mut [u8], m: &mut Core, p: Ptr, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    m.realloc(p, n)
}
pub fn free(mem: &mut [u8], m: &mut Core, p: Ptr) {
    let m = &mut M { mem, core: m };
    m.free(p)
}
pub fn memcpy(mem: &mut [u8], m: &mut Core, d: Ptr, s: Ptr, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    m.memcpy(d, s, n)
}
pub fn memmove(mem: &mut [u8], m: &mut Core, d: Ptr, s: Ptr, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    m.memcpy(d, s, n)
}
pub fn memset(mem: &mut [u8], m: &mut Core, d: Ptr, c: i32, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    m.memset(d, c, n)
}

pub fn memcmp(mem: &mut [u8], m: &mut Core, a: Ptr, b: Ptr, n: u64) -> i32 {
    let m = &mut M { mem, core: m };
    if n == 0 {
        return 0;
    }
    let (x, y) = (m.bytes(a, n as usize), m.bytes(b, n as usize));
    // eight bytes at a time; the first that differ are found in the two
    // words' difference, and give what one byte at a time gives
    let mut i = 0;
    while i + 8 <= x.len() {
        let p = u64::from_le_bytes(x[i..i + 8].try_into().unwrap());
        let q = u64::from_le_bytes(y[i..i + 8].try_into().unwrap());
        if p != q {
            let k = (p ^ q).trailing_zeros() & !7;
            return (p >> k) as u8 as i32 - (q >> k) as u8 as i32;
        }
        i += 8;
    }
    for (p, q) in x[i..].iter().zip(&y[i..]) {
        if p != q {
            return *p as i32 - *q as i32;
        }
    }
    0
}

pub fn memchr(mem: &mut [u8], m: &mut Core, s: Ptr, c: i32, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    if n == 0 {
        return Ptr::NULL;
    }
    match m.bytes(s, n as usize).iter().position(|&x| x == c as u8) {
        Some(i) => s.add(i as i64),
        None => Ptr::NULL,
    }
}

pub fn strlen(mem: &mut [u8], m: &mut Core, s: Ptr) -> u64 {
    let m = &mut M { mem, core: m };
    m.cstr(s).len() as u64
}

pub fn strnlen(mem: &mut [u8], m: &mut Core, s: Ptr, n: u64) -> u64 {
    let m = &mut M { mem, core: m };
    let r = m.rest(s);
    let lim = r.len().min(n as usize);
    r[..lim].iter().position(|&c| c == 0).unwrap_or(lim) as u64
}

pub fn strcmp(mem: &mut [u8], m: &mut Core, a: Ptr, b: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    compare_words(m, a, b, usize::MAX)
}

pub fn strncmp(mem: &mut [u8], m: &mut Core, a: Ptr, b: Ptr, n: u64) -> i32 {
    let m = &mut M { mem, core: m };
    if n == 0 {
        return 0;
    }
    compare_words(m, a, b, n as usize)
}

/// `compare` of the bytes as they are, eight at a time as `memcmp` does,
/// while the memory has eight of both.
fn compare_words(m: &M, a: Ptr, b: Ptr, n: usize) -> i32 {
    let (x, y) = (m.rest(a), m.rest(b));
    for (i, (p, q)) in x.chunks_exact(8).zip(y.chunks_exact(8)).enumerate() {
        let (p, q) = (u64::from_le_bytes(p.try_into().unwrap()), u64::from_le_bytes(q.try_into().unwrap()));
        // the first byte that differs or is p's NUL (a byte after a NUL may
        // be marked too, none before)
        let nul = p.wrapping_sub(super::ONES) & !p & super::HIGHS;
        let stop = (p ^ q) | nul;
        if stop != 0 {
            let k = stop.trailing_zeros() & !7;
            let within = i * 8 + ((k / 8) as usize) < n;
            return if within { (p >> k) as u8 as i32 - (q >> k) as u8 as i32 } else { 0 };
        }
        if i * 8 + 8 >= n {
            return 0;
        }
    }
    compare(m, a, b, n, |c| c)
}

/// strncmp's comparison of each byte's `of`: reads no more of the strings
/// than up to the first bytes that differ, their NUL, or n bytes.
#[inline]
fn compare(m: &M, a: Ptr, b: Ptr, n: usize, of: impl Fn(u8) -> u8) -> i32 {
    let (x, y) = (m.rest(a), m.rest(b));
    for (&p, &q) in x.iter().zip(y).take(n) {
        let (p, q) = (of(p), of(q));
        if p != q {
            return p as i32 - q as i32;
        }
        if p == 0 {
            return 0;
        }
    }
    if n > x.len().min(y.len()) {
        panic!("C string at {:?} has no NUL in the memory", if x.len() < y.len() { a } else { b });
    }
    0
}

/// The bytes of the string at p up to its NUL or n bytes.
fn bounded(mem: &mut [u8], m: &mut Core, p: Ptr, n: usize) -> Vec<u8> {
    let m = &mut M { mem, core: m };
    let r = m.rest(p);
    let mut v = Vec::new();
    for &c in r.iter().take(n) {
        if c == 0 {
            break;
        }
        v.push(c);
    }
    if v.len() < n && v.len() == r.len() {
        panic!("C string at {p:?} has no NUL in its object");
    }
    v
}

/// strcasecmp (POSIX): strcmp of the strings with ASCII letters lowered
/// (the C locale's tolower, as glibc's in it).
pub fn strcasecmp(mem: &mut [u8], m: &mut Core, a: Ptr, b: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    compare(m, a, b, usize::MAX, |c| c.to_ascii_lowercase())
}

/// strncasecmp (POSIX): strcasecmp of at most n bytes.
pub fn strncasecmp(mem: &mut [u8], m: &mut Core, a: Ptr, b: Ptr, n: u64) -> i32 {
    let m = &mut M { mem, core: m };
    if n == 0 {
        return 0;
    }
    compare(m, a, b, n as usize, |c| c.to_ascii_lowercase())
}

pub fn strcpy(mem: &mut [u8], m: &mut Core, d: Ptr, s: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let mut b = m.cstr(s).to_vec();
    b.push(0);
    m.bytes_mut(d, b.len()).copy_from_slice(&b);
    d
}

pub fn strncpy(mem: &mut [u8], m: &mut Core, d: Ptr, s: Ptr, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    let mut b = bounded(m.mem, m.core, s, n as usize);
    b.resize(n as usize, 0);
    m.bytes_mut(d, n as usize).copy_from_slice(&b);
    d
}

pub fn strcat(mem: &mut [u8], m: &mut Core, d: Ptr, s: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let n = m.cstr(d).len();
    strcpy(m.mem, m.core, d.add(n as i64), s);
    d
}

pub fn strncat(mem: &mut [u8], m: &mut Core, d: Ptr, s: Ptr, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    let at = d.add(m.cstr(d).len() as i64);
    let mut b = bounded(m.mem, m.core, s, n as usize);
    b.push(0);
    m.bytes_mut(at, b.len()).copy_from_slice(&b);
    d
}

pub fn strdup(mem: &mut [u8], m: &mut Core, s: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let b = m.cstr(s).to_vec();
    m.new_cstr(&b)
}

pub fn strndup(mem: &mut [u8], m: &mut Core, s: Ptr, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    let b = bounded(m.mem, m.core, s, n as usize);
    m.new_cstr(&b)
}

pub fn strchr(mem: &mut [u8], m: &mut Core, s: Ptr, c: i32) -> Ptr {
    let m = &mut M { mem, core: m };
    // (a word at a time, to the byte or the string's end)
    let c = c as u8;
    let r = m.rest(s);
    match super::find_nul_or(r, c, c) {
        Some(i) if r[i] == c => s.add(i as i64),
        Some(_) => Ptr::NULL,
        None => panic!("C string at {s:?} has no NUL in the memory"),
    }
}

pub fn strrchr(mem: &mut [u8], m: &mut Core, s: Ptr, c: i32) -> Ptr {
    let m = &mut M { mem, core: m };
    let b = m.cstr(s);
    let c = c as u8;
    if c == 0 {
        return s.add(b.len() as i64);
    }
    match b.iter().rposition(|&x| x == c) {
        Some(i) => s.add(i as i64),
        None => Ptr::NULL,
    }
}

pub fn strstr(mem: &mut [u8], m: &mut Core, h: Ptr, n: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let (r, nb) = (m.rest(h), m.cstr(n));
    // (n's bytes are not NUL: they are found before h's end or not at all)
    match (0..r.len()).find(|&i| r[i] == 0 || r[i..].starts_with(nb)) {
        Some(i) if r[i..].starts_with(nb) => h.add(i as i64),
        Some(_) => Ptr::NULL,
        None => panic!("C string at {h:?} has no NUL in the memory"),
    }
}

/// The bytes of a C string as a set: a bit for each byte value (no
/// copy of the string on the heap).
struct ByteSet([u64; 4]);
impl ByteSet {
    fn of(bytes: &[u8]) -> ByteSet {
        let mut t = [0u64; 4];
        for &c in bytes {
            t[(c >> 6) as usize] |= 1 << (c & 63);
        }
        ByteSet(t)
    }
    #[inline]
    fn has(&self, c: u8) -> bool {
        self.0[(c >> 6) as usize] & (1 << (c & 63)) != 0
    }
}

pub fn strspn(mem: &mut [u8], m: &mut Core, s: Ptr, a: Ptr) -> u64 {
    let m = &mut M { mem, core: m };
    let acc = ByteSet::of(m.cstr(a));
    // (the NUL is not in the set: the span ends there at the latest)
    match m.rest(s).iter().position(|&c| !acc.has(c)) {
        Some(i) => i as u64,
        None => panic!("C string at {s:?} has no NUL in the memory"),
    }
}

pub fn strcspn(mem: &mut [u8], m: &mut Core, s: Ptr, r: Ptr) -> u64 {
    let m = &mut M { mem, core: m };
    let rej = m.cstr(r);
    if let [c] | [c, _] = *rej {
        // one byte to stop at (SQLite's formats: "%") or two (its LIKE: a
        // letter's two cases): a word at a time
        return super::find_nul_or(m.rest(s), c, rej[rej.len() - 1]).expect("a NUL in the memory") as u64;
    }
    let rej = ByteSet::of(rej);
    m.rest(s).iter().position(|&c| c == 0 || rej.has(c)).expect("a NUL in the memory") as u64
}

pub fn strpbrk(mem: &mut [u8], m: &mut Core, s: Ptr, a: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let acc = ByteSet::of(m.cstr(a));
    let r = m.rest(s);
    match r.iter().position(|&c| c == 0 || acc.has(c)) {
        Some(i) if r[i] != 0 => s.add(i as i64),
        Some(_) => Ptr::NULL,
        None => panic!("C string at {s:?} has no NUL in the memory"),
    }
}

// ---- ctype (the "C" locale)

// (the ctype functions take m like every C library function here: the
// translation calls them all the same way)
fn c_isspace(c: i32) -> i32 {
    matches!(c, 9..=13 | 32) as i32
}
fn c_isdigit(c: i32) -> i32 {
    (48..=57).contains(&c) as i32
}
fn c_isxdigit(c: i32) -> i32 {
    (c_isdigit(c) != 0 || (65..=70).contains(&c) || (97..=102).contains(&c)) as i32
}
fn c_isalpha(c: i32) -> i32 {
    ((65..=90).contains(&c) || (97..=122).contains(&c)) as i32
}
fn c_isalnum(c: i32) -> i32 {
    (c_isalpha(c) != 0 || c_isdigit(c) != 0) as i32
}
fn c_isupper(c: i32) -> i32 {
    (65..=90).contains(&c) as i32
}
fn c_islower(c: i32) -> i32 {
    (97..=122).contains(&c) as i32
}
fn c_isprint(c: i32) -> i32 {
    (32..=126).contains(&c) as i32
}
fn c_ispunct(c: i32) -> i32 {
    (c_isprint(c) != 0 && c_isalnum(c) == 0 && c != 32) as i32
}
fn c_iscntrl(c: i32) -> i32 {
    ((0..32).contains(&c) || c == 127) as i32
}
fn c_toupper(c: i32) -> i32 {
    if c_islower(c) != 0 { c - 32 } else { c }
}
fn c_tolower(c: i32) -> i32 {
    if c_isupper(c) != 0 { c + 32 } else { c }
}

pub fn isspace(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_isspace(c)
}
pub fn isdigit(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_isdigit(c)
}
pub fn isxdigit(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_isxdigit(c)
}
pub fn isalpha(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_isalpha(c)
}
pub fn isalnum(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_isalnum(c)
}
pub fn isupper(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_isupper(c)
}
pub fn islower(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_islower(c)
}
pub fn isprint(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_isprint(c)
}
pub fn ispunct(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_ispunct(c)
}
pub fn iscntrl(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_iscntrl(c)
}
pub fn toupper(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_toupper(c)
}
pub fn tolower(_mem: &mut [u8], _m: &mut Core, c: i32) -> i32 {
    c_tolower(c)
}

// ---- numbers

/// strtol's core: the value, the bytes used, overflow.
fn parse_int(b: &[u8], base: i32, signed: bool) -> (i128, usize, bool) {
    let mut i = 0;
    while i < b.len() && c_isspace(b[i] as i32) != 0 {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let mut base = base as u32;
    let start = i;
    if (base == 0 || base == 16) && i + 1 < b.len() && b[i] == b'0' && (b[i + 1] | 32) == b'x' && i + 2 < b.len()
        && (b[i + 2] as char).is_ascii_hexdigit()
    {
        base = 16;
        i += 2;
    } else if base == 0 {
        base = if i < b.len() && b[i] == b'0' { 8 } else { 10 };
    }
    let digits = i;
    let mut v: i128 = 0;
    let mut over = false;
    while i < b.len() {
        let d = match (b[i] as char).to_digit(36) {
            Some(d) if d < base => d,
            _ => break,
        };
        v = v * base as i128 + d as i128;
        if v > u64::MAX as i128 * 2 {
            over = true;
            v = u64::MAX as i128 * 2;
        }
        i += 1;
    }
    if i == digits {
        return (0, if base == 16 && digits > start { start + 1 } else { 0 }, false);
    }
    let _ = signed;
    (if neg { -v } else { v }, i, over)
}

/// The bytes from s, for strtol and strtod, which read no further than the
/// number (and so not past the string's NUL, if there is one: it is looked
/// for only where the memory does not end with one).
fn number<'a>(m: &'a M, s: Ptr) -> &'a [u8] {
    let r = m.rest(s);
    if r.last() != Some(&0) {
        m.cstr(s);
    }
    r
}

fn strto(mem: &mut [u8], m: &mut Core, s: Ptr, end: Ptr, base: i32, lo: i128, hi: i128, unsigned: bool) -> i128 {
    let m = &mut M { mem, core: m };
    let (v, used, over) = parse_int(number(m, s), base, !unsigned);
    if !end.is_null() {
        m.st(end, s.add(used as i64));
    }
    if unsigned {
        let mag = v.unsigned_abs();
        if over || mag > hi as u128 {
            m.set_errno(34);
            return hi;
        }
        return if v < 0 { (hi as u128 + 1 - mag) as i128 } else { v };
    }
    if over {
        m.set_errno(34);
        return if v < 0 { lo } else { hi };
    }
    if v > hi {
        m.set_errno(34);
        return hi;
    }
    if v < lo {
        m.set_errno(34);
        return lo;
    }
    v
}

pub fn strtol(mem: &mut [u8], m: &mut Core, s: Ptr, end: Ptr, base: i32) -> i64 {
    let m = &mut M { mem, core: m };
    strto(m.mem, m.core, s, end, base, i64::MIN as i128, i64::MAX as i128, false) as i64
}
pub fn strtoll(mem: &mut [u8], m: &mut Core, s: Ptr, end: Ptr, base: i32) -> i64 {
    let m = &mut M { mem, core: m };
    strtol(m.mem, m.core, s, end, base)
}
pub fn strtoul(mem: &mut [u8], m: &mut Core, s: Ptr, end: Ptr, base: i32) -> u64 {
    let m = &mut M { mem, core: m };
    strto(m.mem, m.core, s, end, base, 0, u64::MAX as i128, true) as u64
}
pub fn strtoull(mem: &mut [u8], m: &mut Core, s: Ptr, end: Ptr, base: i32) -> u64 {
    let m = &mut M { mem, core: m };
    strtoul(m.mem, m.core, s, end, base)
}
pub fn atoi(mem: &mut [u8], m: &mut Core, s: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    strtol(m.mem, m.core, s, Ptr::NULL, 10) as i32
}
pub fn atol(mem: &mut [u8], m: &mut Core, s: Ptr) -> i64 {
    let m = &mut M { mem, core: m };
    strtol(m.mem, m.core, s, Ptr::NULL, 10)
}
pub fn atoll(mem: &mut [u8], m: &mut Core, s: Ptr) -> i64 {
    let m = &mut M { mem, core: m };
    strtol(m.mem, m.core, s, Ptr::NULL, 10)
}

pub fn strtod(mem: &mut [u8], m: &mut Core, s: Ptr, end: Ptr) -> f64 {
    let m = &mut M { mem, core: m };
    let (v, used) = super::fmt::parse_double(number(m, s));
    if !end.is_null() {
        m.st(end, s.add(used as i64));
    }
    v
}
pub fn atof(mem: &mut [u8], m: &mut Core, s: Ptr) -> f64 {
    let m = &mut M { mem, core: m };
    strtod(m.mem, m.core, s, Ptr::NULL)
}

pub fn abs(_mem: &mut [u8], _m: &mut Core, x: i32) -> i32 {
    x.wrapping_abs()
}
pub fn labs(_mem: &mut [u8], _m: &mut Core, x: i64) -> i64 {
    x.wrapping_abs()
}
pub fn llabs(_mem: &mut [u8], _m: &mut Core, x: i64) -> i64 {
    x.wrapping_abs()
}

// ---- environment and time

pub fn getenv(mem: &mut [u8], m: &mut Core, name: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let key = m.cstr(name).to_vec();
    let val = match m.posix.env.get(&key) {
        Some(Some(v)) => Some(v.clone()),
        Some(None) => None,
        None => match std::env::var_os(super::posix::bytes_to_os_string(&key)) {
            Some(v) => Some(super::posix::os_str_to_bytes(&v)),
            None => {
                #[cfg(windows)]
                if key == b"TMPDIR" {
                    Some(super::posix::from_host_path(&std::env::temp_dir()))
                } else {
                    None
                }
                #[cfg(not(windows))]
                {
                    None
                }
            }
        },
    };
    let Some(bytes) = val else {
        if let Some((_, old)) = m.posix.env_ptrs.remove(&key) {
            if !old.is_null() {
                m.free(old);
            }
        }
        return Ptr::NULL;
    };
    if let Some((cached, ptr)) = m.posix.env_ptrs.get(&key) {
        if *cached == bytes && m.is_live(*ptr) {
            return *ptr;
        }
    }
    if let Some((_, old)) = m.posix.env_ptrs.remove(&key) {
        if !old.is_null() {
            m.free(old);
        }
    }
    let ptr = m.new_cstr(&bytes);
    m.posix.env_ptrs.insert(key, (bytes, ptr));
    ptr
}

pub fn time(mem: &mut [u8], m: &mut Core, t: Ptr) -> i64 {
    let m = &mut M { mem, core: m };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    if !t.is_null() {
        m.st(t, now);
    }
    now
}

pub fn __errno_location(mem: &mut [u8], m: &mut Core) -> Ptr {
    let m = &mut M { mem, core: m };
    m.errno()
}

// ---- printf family

fn vformat(mem: &mut [u8], m: &mut Core, fmt: Ptr, ap: Ptr) -> Vec<u8> {
    let m = &mut M { mem, core: m };
    let mut at: Ptr = m.ld(ap.add(8));
    let out = super::fmt::format(m.mem, m.core, fmt, &mut at);
    m.st(ap.add(8), at);
    out
}

fn put_n(mem: &mut [u8], m: &mut Core, s: Ptr, n: u64, b: &[u8]) {
    let m = &mut M { mem, core: m };
    if n == 0 {
        return;
    }
    let k = b.len().min(n as usize - 1);
    let mut v = b[..k].to_vec();
    v.push(0);
    m.bytes_mut(s, v.len()).copy_from_slice(&v);
}

pub fn printf(mem: &mut [u8], m: &mut Core, fmt: Ptr, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let mut at = va;
    let b = super::fmt::format(m.mem, m.core, fmt, &mut at);
    let out = m.files.ptrs[1];
    if stream_write(m.mem, m.core, out, &b) { b.len() as i32 } else { -1 }
}

pub fn fprintf(mem: &mut [u8], m: &mut Core, f: Ptr, fmt: Ptr, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let mut at = va;
    let b = super::fmt::format(m.mem, m.core, fmt, &mut at);
    if stream_write(m.mem, m.core, f, &b) { b.len() as i32 } else { -1 }
}

pub fn sprintf(mem: &mut [u8], m: &mut Core, s: Ptr, fmt: Ptr, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let mut at = va;
    let b = super::fmt::format(m.mem, m.core, fmt, &mut at);
    put_n(m.mem, m.core, s, b.len() as u64 + 1, &b);
    b.len() as i32
}

pub fn snprintf(mem: &mut [u8], m: &mut Core, s: Ptr, n: u64, fmt: Ptr, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let mut at = va;
    let b = super::fmt::format(m.mem, m.core, fmt, &mut at);
    put_n(m.mem, m.core, s, n, &b);
    b.len() as i32
}

pub fn vprintf(mem: &mut [u8], m: &mut Core, fmt: Ptr, ap: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let b = vformat(m.mem, m.core, fmt, ap);
    let out = m.files.ptrs[1];
    if stream_write(m.mem, m.core, out, &b) { b.len() as i32 } else { -1 }
}

pub fn vfprintf(mem: &mut [u8], m: &mut Core, f: Ptr, fmt: Ptr, ap: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let b = vformat(m.mem, m.core, fmt, ap);
    if stream_write(m.mem, m.core, f, &b) { b.len() as i32 } else { -1 }
}

pub fn vsnprintf(mem: &mut [u8], m: &mut Core, s: Ptr, n: u64, fmt: Ptr, ap: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let b = vformat(m.mem, m.core, fmt, ap);
    put_n(m.mem, m.core, s, n, &b);
    b.len() as i32
}

pub fn vsprintf(mem: &mut [u8], m: &mut Core, s: Ptr, fmt: Ptr, ap: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let b = vformat(m.mem, m.core, fmt, ap);
    put_n(m.mem, m.core, s, b.len() as u64 + 1, &b);
    b.len() as i32
}

// ---- the program's arguments

/// argc, argv and envp in memory, as the C program's main gets them.
pub fn args(mem: &mut [u8], m: &mut Core) -> (i32, Ptr, Ptr) {
    let m = &mut M { mem, core: m };
    let args: Vec<Vec<u8>> = std::env::args_os().map(|a| super::posix::os_str_to_bytes(&a)).collect();
    let env: Vec<Vec<u8>> = std::env::vars_os()
        .map(|(k, v)| {
            let mut e = super::posix::os_str_to_bytes(&k);
            e.push(b'=');
            e.extend_from_slice(&super::posix::os_str_to_bytes(&v));
            e
        })
        .collect();
    let table = |m: &mut M, items: &[Vec<u8>]| {
        let t = m.block(8 * (items.len() + 1), Kind::Global);
        for (i, a) in items.iter().enumerate() {
            let s = m.block(a.len() + 1, Kind::Global);
            m.bytes_mut(s, a.len()).copy_from_slice(a);
            m.st(t.add(8 * i as i64), s);
        }
        t
    };
    let argv = table(m, &args);
    let envp = table(m, &env);
    (args.len() as i32, argv, envp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cs(m: &mut M, s: &str) -> Ptr {
        let p = m.malloc(s.len() as u64 + 1);
        m.bytes_mut(p, s.len()).copy_from_slice(s.as_bytes());
        m.st(p.add(s.len() as i64), 0u8);
        p
    }

    #[test]
    fn case_insensitive_compare() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let (a, b, c, d) = (cs(m, "Hello"), cs(m, "hELLO"), cs(m, "help"), cs(m, "Hel"));
        assert_eq!(strcasecmp(m.mem, m.core, a, b), 0);
        assert!(strcasecmp(m.mem, m.core, a, c) < 0); // 'l' < 'p'
        assert!(strcasecmp(m.mem, m.core, c, a) > 0);
        assert!(strcasecmp(m.mem, m.core, a, d) > 0); // longer
        assert_eq!(strncasecmp(m.mem, m.core, a, c, 3), 0);
        assert!(strncasecmp(m.mem, m.core, a, c, 4) < 0);
        assert_eq!(strncasecmp(m.mem, m.core, a, c, 0), 0);
        let (e, f) = (cs(m, "["), cs(m, "a")); // as glibc: lowered first
        assert!(strcasecmp(m.mem, m.core, e, f) < 0);
    }

    /// memcmp eight bytes at a time and the span functions by a
    /// table give what one byte at a time gives.
    #[test]
    fn memcmp_and_spans_as_byte_by_byte() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let base: Vec<u8> = (0..40u32).map(|i| (i * 37 % 251) as u8).collect();
        let a = m.malloc(40);
        m.bytes_mut(a, 40).copy_from_slice(&base);
        for k in 0..40 {
            for d in [1u8, 128, 255] {
                let mut other = base.clone();
                other[k] = other[k].wrapping_add(d);
                let b = m.malloc(40);
                m.bytes_mut(b, 40).copy_from_slice(&other);
                for n in [k as u64, k as u64 + 1, 40] {
                    let want = base[..n as usize].iter().zip(&other).find(|(p, q)| p != q).map_or(0, |(p, q)| *p as i32 - *q as i32);
                    assert_eq!(memcmp(m.mem, m.core, a, b, n), want, "k {k} d {d} n {n}");
                }
                m.free(b);
            }
        }
        let (s, set) = (cs(m, "abc,; xyz\u{7f}"), cs(m, " ;,"));
        assert_eq!(strcspn(m.mem, m.core, s, set), 3);
        let s2 = s.add(3);
        assert_eq!(strspn(m.mem, m.core, s2, set), 3);
        assert_eq!(strpbrk(m.mem, m.core, s, set), s.add(3));
        let (hi, none) = (cs(m, "\u{7f}"), cs(m, ""));
        assert_eq!(strcspn(m.mem, m.core, s, hi), 9);
        assert_eq!(strcspn(m.mem, m.core, s, none), 10);
        assert_eq!(strspn(m.mem, m.core, s, none), 0);
        assert!(strpbrk(m.mem, m.core, s, none).is_null());
    }

    /// The scans a word at a time find what a byte at a time finds, at
    /// every position and for bytes with the high bit.
    #[test]
    fn word_scans_as_byte_by_byte() {
        for len in 0..40usize {
            for fill in [1u8, 0x7f, 0x80, 0xff, b'%' + 1] {
                for at in 0..=len {
                    for c in [b'%', 0x80u8, 0xff] {
                        let mut v = vec![fill; len + 3];
                        v[len] = 0;
                        if at < len {
                            v[at] = c;
                        }
                        assert_eq!(super::super::find_nul(&v), v.iter().position(|&b| b == 0), "len {len} fill {fill}");
                        assert_eq!(super::super::find_nul_or(&v, c, c), v.iter().position(|&b| b == 0 || b == c), "len {len} fill {fill} at {at} c {c}");
                        assert_eq!(super::super::find_nul_or(&v, 0x81, c), v.iter().position(|&b| b == 0 || b == 0x81 || b == c), "len {len} fill {fill} at {at} c {c}");
                    }
                }
            }
        }
        assert_eq!(super::super::find_nul(&[1, 2, 3]), None);
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let (s, pct) = (cs(m, "select a, b from t where x=%d and y like '%q'"), cs(m, "%"));
        assert_eq!(strcspn(m.mem, m.core, s, pct), 27);
        assert_eq!(strcspn(m.mem, m.core, s.add(28), pct), 14);
        assert_eq!(strlen(m.mem, m.core, s), 45);
        assert_eq!(strchr(m.mem, m.core, s, b'%' as i32), s.add(27));
        assert_eq!(strchr(m.mem, m.core, s, 0), s.add(45));
        assert!(strchr(m.mem, m.core, s, b'Z' as i32).is_null());
    }

    /// Random numbers below what it is called with.
    fn random() -> impl FnMut(usize) -> usize {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        move |n| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as usize % n
        }
    }

    /// `len` random bytes of `of` as the memory's last: where they start.
    fn at_the_end(m: &mut M, len: usize, of: &[u8], r: &mut impl FnMut(usize) -> usize) -> usize {
        let at = m.mem.len() - len;
        m.mem[at..].fill_with(|| of[r(of.len())]);
        at
    }

    fn ptr(at: usize) -> Ptr {
        Ptr::from_addr(at as u64 + super::super::BASE as u64)
    }

    /// What f gives, or None where it panics.
    fn result<T>(f: impl FnOnce() -> T) -> Option<T> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
    }

    /// The span functions and strstr read no byte past the one they stop at
    /// (ox-sqlite issue 47): here the memory ends with no NUL after it.
    #[test]
    fn spans_stop_at_their_end() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let (sp, b) = (cs(m, " \n"), cs(m, "ab"));
        let s = m.mem.len() - 8;
        m.mem[s..].copy_from_slice(b" \n ab123");
        assert_eq!(strspn(m.mem, m.core, ptr(s), sp), 3);
        assert_eq!(strpbrk(m.mem, m.core, ptr(s), b), ptr(s + 3));
        assert_eq!(strstr(m.mem, m.core, ptr(s), b), ptr(s + 3));
        assert_eq!(result(|| strspn(m.mem, m.core, Ptr::NULL, sp)), None);
        assert_eq!(result(|| strspn(m.mem, m.core, sp, Ptr::NULL)), None);
        assert_eq!(result(|| strpbrk(m.mem, m.core, Ptr::NULL, sp)), None);
        assert_eq!(result(|| strstr(m.mem, m.core, Ptr::NULL, sp)), None);
    }

    /// They, strtol and strtod give what a byte at a time gives, at every
    /// alignment, up to the memory's last byte (None: they read past it).
    #[test]
    fn spans_and_numbers_as_byte_by_byte() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let (mut r, set, end) = (random(), m.malloc(8), m.malloc(8));
        for round in 0..20_000 {
            let len = r(40);
            let at = at_the_end(m, len, if round % 2 == 0 { b"  \tab\xff\x80\0" } else { b"  \t+-0011x9.eEpinfa\0" }, &mut r);
            let of: Vec<u8> = (0..r(5)).map(|_| b" \tab\xff\x80"[r(6)]).collect();
            m.bytes_mut(set, 8).fill(0);
            m.bytes_mut(set, of.len()).copy_from_slice(&of);
            let s = m.mem[at..].to_vec();
            let text = s.iter().position(|&c| c == 0).map(|n| &s[..n]);
            let span = |stop: &dyn Fn(u8) -> bool| s.iter().position(|&c| c == 0 || stop(c));
            let (p, what) = (ptr(at), format!("{s:?} {of:?}"));
            assert_eq!(result(|| strspn(m.mem, m.core, p, set)), span(&|c| !of.contains(&c)).map(|n| n as u64), "{what}");
            let brk = span(&|c| of.contains(&c));
            assert_eq!(result(|| strcspn(m.mem, m.core, p, set)), brk.map(|n| n as u64), "{what}");
            assert_eq!(result(|| strpbrk(m.mem, m.core, p, set)), brk.map(|n| if s[n] == 0 { Ptr::NULL } else { ptr(at + n) }), "{what}");
            let found = (0..len).find(|&i| s[i] == 0 || (0..of.len()).all(|k| s.get(i + k) == Some(&of[k])));
            let found = found.map(|i| if s[i] == 0 && !of.is_empty() { Ptr::NULL } else { ptr(at + i) });
            assert_eq!(result(|| strstr(m.mem, m.core, p, set)), found, "{what}");
            // (a number's string has its NUL, or this panics)
            let base = [0, 8, 10, 16, 36][r(5)];
            let want = text.map(|t| {
                let (v, used, _) = parse_int(t, base, true);
                (v.clamp(i64::MIN as i128, i64::MAX as i128) as i64, ptr(at + used))
            });
            assert_eq!(result(|| strtol(m.mem, m.core, p, end, base)).map(|v| (v, m.ld(end))), want, "{what} {base}");
            let want = text.map(|t| {
                let (v, used) = super::super::fmt::parse_double(t);
                (v.to_bits(), ptr(at + used))
            });
            assert_eq!(result(|| strtod(m.mem, m.core, p, end)).map(|v| (v.to_bits(), m.ld(end))), want, "{what}");
        }
    }

    /// The comparisons read no byte past the first that differ (ox-sqlite
    /// issue 50): here the memory ends with no NUL after them.
    #[test]
    fn compares_stop_at_the_first_difference() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let b = cs(m, "trap");
        let a = m.mem.len() - 5;
        m.mem[a..].copy_from_slice(b"truex");
        let a = ptr(a);
        let d = b'u' as i32 - b'a' as i32;
        assert_eq!(strcmp(m.mem, m.core, a, b), d);
        assert_eq!(strncmp(m.mem, m.core, a, b, u64::MAX), d);
        assert_eq!(strcasecmp(m.mem, m.core, b, a), -d);
        assert_eq!(strncasecmp(m.mem, m.core, b, a, 100), -d);
        assert_eq!(strncmp(m.mem, m.core, Ptr::NULL, Ptr::NULL, 0), 0);
        for (a, b) in [(Ptr::NULL, b), (b, Ptr::NULL), (Ptr::func(1), b)] {
            assert_eq!(result(|| strcmp(m.mem, m.core, a, b)), None);
            assert_eq!(result(|| strncmp(m.mem, m.core, a, b, 1)), None);
            assert_eq!(result(|| strcasecmp(m.mem, m.core, a, b)), None);
            assert_eq!(result(|| strncasecmp(m.mem, m.core, a, b, 1)), None);
        }
    }

    /// They give what a byte at a time gives, at every alignment of both, up
    /// to the memory's last byte (None: they read past it).
    #[test]
    fn compares_as_byte_by_byte() {
        fn want(a: &[u8], b: &[u8], n: usize, lower: bool) -> Option<i32> {
            for i in 0..n {
                let (mut x, mut y) = (*a.get(i)?, *b.get(i)?);
                if lower {
                    (x, y) = (x.to_ascii_lowercase(), y.to_ascii_lowercase());
                }
                if x != y || x == 0 {
                    return Some(x as i32 - y as i32);
                }
            }
            Some(0)
        }
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let mut r = random();
        for round in 0..20_000 {
            let len = 1 + r(50);
            let at = at_the_end(m, len, [&b"aaaaaaaaA\0"[..], b"aaaaaaaaaaaaaaaaaaaaaa\xff", b"@AZ[`az{\x80\xff\0"][round % 3], &mut r);
            let (i, j) = (r(len + 1), r(len + 1));
            let (a, b) = (m.mem[at + i..].to_vec(), m.mem[at + j..].to_vec());
            let (p, q) = (ptr(at + i), ptr(at + j));
            let n = [r(60) as u64, u64::MAX, i64::MAX as u64, (len - i) as u64][r(4)];
            let what = format!("{a:?} {b:?} {n}");
            assert_eq!(result(|| strcmp(m.mem, m.core, p, q)), want(&a, &b, usize::MAX, false), "{what}");
            assert_eq!(result(|| strncmp(m.mem, m.core, p, q, n)), want(&a, &b, n as usize, false), "{what}");
            assert_eq!(result(|| strcasecmp(m.mem, m.core, p, q)), want(&a, &b, usize::MAX, true), "{what}");
            assert_eq!(result(|| strncasecmp(m.mem, m.core, p, q, n)), want(&a, &b, n as usize, true), "{what}");
        }
    }
}
