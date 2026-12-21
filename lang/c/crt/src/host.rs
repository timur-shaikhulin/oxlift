//! What only the safe programs (SQLite's shell and test programs) call of
//! the C library, and the engine never does: the terminal, the user, the
//! process's resources, `strftime`, the working directory, `chmod`,
//! `symlink`, `realpath`. Behind crt's feature `host` (on by default): the
//! safe crate is made without this module, so it may call glibc through
//! `nix::libc` with `unsafe`; the programs are not shipped.
//! Re-exported in `c` with `posix`.

#![allow(unsafe_code)]

use super::{Core, Kind, Memory, Ptr, M};
use nix::libc;
use std::ffi::CString;

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

/// A C byte string (up to its NUL, if any) as a `CString`.
fn cs(b: &[u8]) -> CString {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    CString::new(&b[..end]).unwrap()
}

/// A `#[repr(C)]` struct's bytes; its padding must have been zeroed.
unsafe fn bytes_of<T>(v: &T) -> Vec<u8> {
    // SAFETY: the caller's struct has all its bytes initialized.
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }.to_vec()
}

fn path(mem: &mut [u8], m: &mut Core, p: Ptr) -> Vec<u8> {
    let m = &mut M { mem, core: m };
    m.cstr(p).to_vec()
}

fn os_path(b: &[u8]) -> &std::path::Path {
    use std::os::unix::ffi::OsStrExt;
    std::path::Path::new(std::ffi::OsStr::from_bytes(b))
}

/// An `io::Result<()>` as C's 0 / -1 with errno.
fn ret_io(mem: &mut [u8], m: &mut Core, r: std::io::Result<()>) -> i32 {
    let m = &mut M { mem, core: m };
    match r {
        Ok(()) => 0,
        Err(e) => {
            m.set_errno(e.raw_os_error().unwrap_or(libc::EIO));
            -1
        }
    }
}

// ---- the working directory and paths (std's)

pub fn chdir(mem: &mut [u8], m: &mut Core, p: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let b = path(m.mem, m.core, p);
    let r = std::env::set_current_dir(os_path(&b));
    ret_io(m.mem, m.core, r)
}
pub fn chmod(mem: &mut [u8], m: &mut Core, p: Ptr, mode: u32) -> i32 {
    let m = &mut M { mem, core: m };
    use std::os::unix::fs::PermissionsExt;
    let b = path(m.mem, m.core, p);
    let r = std::fs::set_permissions(os_path(&b), std::fs::Permissions::from_mode(mode));
    ret_io(m.mem, m.core, r)
}
pub fn symlink(mem: &mut [u8], m: &mut Core, a: Ptr, b: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let (x, y) = (path(m.mem, m.core, a), path(m.mem, m.core, b));
    let r = std::os::unix::fs::symlink(os_path(&x), os_path(&y));
    ret_io(m.mem, m.core, r)
}
pub fn realpath(mem: &mut [u8], m: &mut Core, p: Ptr, out: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    use std::os::unix::ffi::OsStringExt;
    let b = path(m.mem, m.core, p);
    match std::fs::canonicalize(os_path(&b)) {
        Ok(v) => {
            let mut v = v.into_os_string().into_vec();
            if out.is_null() {
                m.new_cstr(&v)
            } else {
                v.push(0);
                m.bytes_mut(out, v.len()).copy_from_slice(&v);
                out
            }
        }
        Err(e) => {
            m.set_errno(e.raw_os_error().unwrap_or(libc::ENOENT));
            Ptr::NULL
        }
    }
}

// ---- the user and the terminal

pub fn getuid(_mem: &mut [u8], _m: &mut Core) -> u32 {
    nix::unistd::getuid().as_raw()
}
pub fn isatty(mem: &mut [u8], m: &mut Core, fd: i32) -> i32 {
    let m = &mut M { mem, core: m };
    use std::io::IsTerminal;
    let t = match fd {
        0 => std::io::stdin().is_terminal(),
        1 => std::io::stdout().is_terminal(),
        2 => std::io::stderr().is_terminal(),
        _ => false,
    };
    if !t {
        m.set_errno(libc::ENOTTY);
    }
    t as i32
}
pub fn gethostname(mem: &mut [u8], m: &mut Core, buf: Ptr, n: u64) -> i32 {
    let m = &mut M { mem, core: m };
    match nix::unistd::gethostname() {
        Ok(h) => {
            use std::os::unix::ffi::OsStrExt;
            let mut v = h.as_bytes().to_vec();
            v.push(0);
            let k = v.len().min(n as usize);
            m.bytes_mut(buf, k).copy_from_slice(&v[..k]);
            0
        }
        Err(e) => {
            m.set_errno(e as i32);
            -1
        }
    }
}
/// ioctl: the terminal's size (TIOCGWINSZ) only.
pub fn ioctl(mem: &mut [u8], m: &mut Core, fd: i32, req: u64, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if req == libc::TIOCGWINSZ as u64 {
        let p: Ptr = m.ld(va);
        // SAFETY: `libc::winsize` is plain data; zeroed is a valid value.
        let mut w: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: TIOCGWINSZ writes one `winsize` into `w`.
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut w) } != 0 {
            let e = errno();
            m.set_errno(e);
            return -1;
        }
        // SAFETY: `w` was zeroed before the call.
        let b = unsafe { bytes_of(&w) };
        m.bytes_mut(p, b.len()).copy_from_slice(&b);
        return 0;
    }
    m.set_errno(libc::ENOTTY);
    -1
}
/// getpwuid: a struct passwd (48 bytes) with name, dir and shell.
pub fn getpwuid(mem: &mut [u8], m: &mut Core, u: u32) -> Ptr {
    let m = &mut M { mem, core: m };
    let Ok(Some(user)) = nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(u)) else { return Ptr::NULL };
    use std::os::unix::ffi::OsStrExt;
    let (name, dir, shell) =
        (user.name.into_bytes(), user.dir.as_os_str().as_bytes().to_vec(), user.shell.as_os_str().as_bytes().to_vec());
    if m.posix.pw.is_null() {
        m.posix.pw = m.block(48, Kind::Global);
    }
    let prev = std::mem::take(&mut m.posix.pw_strs);
    for p in prev {
        if !p.is_null() {
            m.free(p);
        }
    }
    let pw = m.posix.pw;
    let (n, d, s, e) = (m.new_cstr(&name), m.new_cstr(&dir), m.new_cstr(&shell), m.new_cstr(b""));
    m.posix.pw_strs = [n, d, s, e];
    m.st(pw, n);
    m.st(pw.add(8), e);
    m.st(pw.add(16), u);
    m.st(pw.add(20), user.gid.as_raw());
    m.st(pw.add(24), e);
    m.st(pw.add(32), d);
    m.st(pw.add(40), s);
    pw
}

// ---- the process's resources

pub fn getrusage(mem: &mut [u8], m: &mut Core, who: i32, ru: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    // SAFETY: `libc::rusage` is plain data; zeroed is a valid value.
    let mut r: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `r` is writable storage for one `rusage`.
    if unsafe { libc::getrusage(who, &mut r) } != 0 {
        let e = errno();
        m.set_errno(e);
        return -1;
    }
    // SAFETY: `r` was zeroed before the call.
    let b = unsafe { bytes_of(&r) };
    m.bytes_mut(ru, b.len()).copy_from_slice(&b);
    0
}
/// getrlimit: write `{ rlim_cur: u64, rlim_max: u64 }` into `rlim`.
pub fn getrlimit(mem: &mut [u8], m: &mut Core, resource: i32, rlim: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if rlim.is_null() {
        m.set_errno(libc::EFAULT);
        return -1;
    }
    let mut rl = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `rl` is writable storage for one `rlimit`.
    if unsafe { libc::getrlimit(resource as _, &mut rl) } != 0 {
        let e = errno();
        m.set_errno(e);
        return -1;
    }
    m.st(rlim, rl.rlim_cur as u64);
    m.st(rlim.add(8), rl.rlim_max as u64);
    0
}
/// setrlimit: apply `{ rlim_cur: u64, rlim_max: u64 }` from `rlim`.
pub fn setrlimit(mem: &mut [u8], m: &mut Core, resource: i32, rlim: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if rlim.is_null() {
        m.set_errno(libc::EFAULT);
        return -1;
    }
    let rl = libc::rlimit { rlim_cur: m.ld::<u64>(rlim) as libc::rlim_t, rlim_max: m.ld::<u64>(rlim.add(8)) as libc::rlim_t };
    // SAFETY: `rl` is one `rlimit` passed by pointer.
    if unsafe { libc::setrlimit(resource as _, &rl) } != 0 {
        let e = errno();
        m.set_errno(e);
        return -1;
    }
    0
}

// ---- strftime (glibc's, on the program's struct tm)

pub fn strftime(mem: &mut [u8], m: &mut Core, s: Ptr, max: u64, fmt: Ptr, tm: Ptr) -> u64 {
    let m = &mut M { mem, core: m };
    let mut f = [0i32; 9];
    for (i, v) in f.iter_mut().enumerate() {
        *v = m.ld(tm.add(4 * i as i64));
    }
    let gmtoff: i64 = m.ld(tm.add(40));
    let zp: Ptr = m.ld(tm.add(48));
    let zone = cs(if zp.is_null() { b"" } else { m.cstr(zp) });
    let fmt_cs = cs(m.cstr(fmt));
    // SAFETY: `libc::tm` is plain data; zeroed is a valid value.
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    (t.tm_sec, t.tm_min, t.tm_hour, t.tm_mday, t.tm_mon) = (f[0], f[1], f[2], f[3], f[4]);
    (t.tm_year, t.tm_wday, t.tm_yday, t.tm_isdst) = (f[5], f[6], f[7], f[8]);
    t.tm_gmtoff = gmtoff;
    t.tm_zone = zone.as_ptr();
    let mut buf = vec![0u8; (max as usize).max(1)];
    // SAFETY: `buf` holds `max` bytes; `fmt_cs`, `t` and the zone `t`
    // points to live across the call.
    let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut _, max as usize, fmt_cs.as_ptr(), &t) };
    if n == 0 && max == 0 {
        return 0;
    }
    buf.truncate(n.min(buf.len()));
    buf.push(0);
    m.bytes_mut(s, buf.len()).copy_from_slice(&buf);
    n as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getpwuid_is_thread_safe() {
        let uid = nix::unistd::getuid().as_raw();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(move || {
                    let (mut mem_, mut core_) = Core::new(&[], 0);
                    let m = &mut M { mem: &mut mem_, core: &mut core_ };
                    let pw = getpwuid(m.mem, m.core, uid);
                    if !pw.is_null() {
                        assert_eq!(m.ld::<u32>(pw.add(16)), uid);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    }

    #[test]
    fn getrlimit_reads_nofile_and_rejects_null() {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        assert_eq!(getrlimit(m.mem, m.core, libc::RLIMIT_NOFILE as i32, Ptr::NULL), -1);
        assert_eq!(m.ld::<i32>(m.errno()), libc::EFAULT);
        assert_eq!(setrlimit(m.mem, m.core, libc::RLIMIT_NOFILE as i32, Ptr::NULL), -1);
        assert_eq!(m.ld::<i32>(m.errno()), libc::EFAULT);
        let p = m.malloc(16);
        assert_eq!(getrlimit(m.mem, m.core, libc::RLIMIT_NOFILE as i32, p), 0);
        let cur: u64 = m.ld(p);
        let max: u64 = m.ld(p.add(8));
        assert!(cur > 0 && cur <= max);
        assert_eq!(setrlimit(m.mem, m.core, libc::RLIMIT_NOFILE as i32, p), 0);
        m.free(p);
    }
}
