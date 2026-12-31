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
    t.tm_zone = zone.as_ptr() as _;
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

/// The crate's own numbers are `libc`'s, on whatever this is built for.
mod same_numbers {
    use super::super::linux_abi::{self as abi, host};
    use nix::libc;
    macro_rules! flags {
        ($($f:ident)*) => { $(const _: () = assert!(host::$f == libc::$f, stringify!($f));)* };
    }
    macro_rules! errnos {
        ($($e:ident)*) => { $(const _: () = assert!(abi::errno_from_host(libc::$e) == abi::$e, stringify!($e));)* };
    }
    flags!(O_NONBLOCK O_DSYNC O_SYNC O_CLOEXEC O_DIRECTORY O_NOFOLLOW);
    #[cfg(target_os = "linux")]
    flags!(O_TMPFILE);
    errnos!(EPERM ENOENT ESRCH EINTR EIO ENXIO EBADF EAGAIN ENOMEM EACCES EFAULT EBUSY EEXIST EXDEV ENODEV ENOTDIR EISDIR
        EINVAL ENFILE EMFILE ENOTTY EFBIG ENOSPC ESPIPE EROFS EPIPE ERANGE EDEADLK ENAMETOOLONG ENOLCK ENOSYS ENOTEMPTY
        ELOOP EOVERFLOW EOPNOTSUPP);
    const _: () = assert!(abi::errno_from_host(libc::EWOULDBLOCK) == abi::EAGAIN);
    const _: () = assert!(abi::errno_from_host(libc::ENOTSUP) == abi::EOPNOTSUPP);
}

/// What stands in for system calls `std` has no function for, against the
/// calls themselves (`nix`, which only the tests and `host` use).
#[cfg(test)]
mod against_the_system {
    use super::super::linux_abi as abi;
    use super::super::{posix, Core, Memory, Ptr, M};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn with(f: impl FnOnce(&mut M)) {
        let (mut mem, mut core) = Core::new(&[], 0);
        f(&mut M { mem: &mut mem, core: &mut core });
    }

    #[test]
    fn the_user_is_the_systems() {
        with(|m| assert_eq!(posix::geteuid(m.mem, m.core), nix::unistd::geteuid().as_raw()));
    }

    /// `access`, for each mode of a file and of a directory.
    #[test]
    fn access_is_the_systems() {
        let dir = std::env::temp_dir().join(format!("crt-access-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("d")).unwrap();
        std::fs::write(dir.join("f"), "x").unwrap();
        for name in ["f", "d", "none"] {
            let p = dir.join(name);
            for bits in [0o000, 0o100, 0o200, 0o300, 0o400, 0o500, 0o600, 0o700, 0o007, 0o070] {
                if name != "none" {
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(bits)).unwrap();
                }
                for mode in 0..8 {
                    let c = nix::unistd::access(&p, nix::unistd::AccessFlags::from_bits_truncate(mode));
                    // (a file that others may run; a directory to write in that may not be entered)
                    let differs = name == "f" && mode & 1 != 0 && bits & 0o111 != 0 && bits & 0o100 == 0
                        || name == "d" && mode & 2 != 0 && bits & 0o300 == 0o200;
                    if !differs {
                        let ours = posix::may(&p, mode).map_err(|e| abi::errno_from_io(&e));
                        assert_eq!(ours, c.map_err(|e| abi::errno_from_host(e as i32)), "{name} {bits:o} {mode}");
                    }
                }
            }
        }
        std::fs::set_permissions(dir.join("d"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(std::fs::read_dir(dir.join("d")).unwrap().count(), 0);
        assert!(posix::may(std::path::Path::new("/dev/null"), 6).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn utimes_sets_both_times() {
        let p = std::env::temp_dir().join(format!("crt-utimes-{}", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        with(|m| {
            let name = m.new_bytes(&[p.to_str().unwrap().as_bytes(), b"\0"].concat());
            let t: Ptr = m.malloc(32);
            for (i, v) in [-5i64, 250_000, 1_700_000_000, 999_999].into_iter().enumerate() {
                m.st(t.add(i as i64 * 8), v);
            }
            for mode in [0o600, 0o200, 0o400] {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
                assert_eq!(posix::utimes(m.mem, m.core, name, t), 0);
                let md = std::fs::metadata(&p).unwrap();
                assert_eq!((md.atime(), md.atime_nsec()), (-5, 250_000_000));
                assert_eq!((md.mtime(), md.mtime_nsec()), (1_700_000_000, 999_999_000));
            }
            assert_eq!(posix::utimes(m.mem, m.core, name, Ptr::NULL), 0);
            assert!(std::fs::metadata(&p).unwrap().mtime() > 1_700_000_000);
        });
        std::fs::remove_file(&p).unwrap();
    }

    /// Run again by the next: a process opens a database, reads, `closes` it and
    /// ends, and its child, made by `fork`, then reads by its copy. Says what a
    /// lock to write by another open file is told meanwhile.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_reads_when_its_process_has_ended() {
        let Ok(path) = std::env::var("CRT_FORK") else { return };
        let closes = std::env::var("CRT_FORK_CLOSES").is_ok();
        // SAFETY: the test's process has no other thread that has anything
        // locked: it runs this test alone.
        let fork = || unsafe { nix::libc::fork() };
        let end = || -> ! { unsafe { nix::libc::_exit(0) } };
        if fork() != 0 {
            return;
        }
        with(|m| {
            let name = m.core.new_cstr(m.mem, path.as_bytes());
            m.core.posix.keeping = true;
            let fd = posix::open(m.mem, m.core, name, abi::O_RDWR, Ptr::NULL);
            let st = m.core.malloc(m.mem, posix::STAT_SIZE as u64);
            assert_eq!(posix::fstat(m.mem, m.core, fd, st), 0);
            m.core.posix.keeping = false;
            // (as SQLite does: PENDING, then the range of those who read)
            let lock = |m: &mut M, ty: i32, start: i64, len: i64| {
                let p = m.core.malloc(m.mem, posix::FLOCK_SIZE as u64 + 8);
                m.st(p, ty as i16);
                m.st(p.add(2), abi::SEEK_SET as i16);
                m.st(p.add(8), start);
                m.st(p.add(16), len);
                let va = p.add(posix::FLOCK_SIZE as i64);
                m.st(va, p);
                posix::fcntl(m.mem, m.core, fd, abi::F_SETLK, va)
            };
            let read = |m: &mut M| {
                lock(m, abi::F_RDLCK, 0x4000_0000, 1) == 0
                    && lock(m, abi::F_RDLCK, 0x4000_0002, 510) == 0
                    && lock(m, abi::F_UNLCK, 0x4000_0000, 1) == 0
            };
            assert!(read(m) && lock(m, abi::F_UNLCK, 0, 0) == 0);
            let parent = std::process::id();
            if fork() != 0 {
                if closes {
                    posix::close(m.mem, m.core, fd);
                }
                end();
            }
            // (a child gets another parent a moment before the system says that
            // the last one has ended. Until then the copy relies on its locks,
            // which it may have given back: to read, not to write)
            let ended = || match std::fs::read_to_string(format!("/proc/{parent}/stat")) {
                Ok(l) => l.rsplit_once(") ").is_some_and(|(_, l)| l.starts_with(['Z', 'X'])),
                Err(e) => e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(nix::libc::ESRCH),
            };
            while std::os::unix::process::parent_id() == parent || !ended() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let mut said = String::new();
            for _ in 0..2 {
                // (refused for a moment, if what the last one had open still goes)
                let since = std::time::Instant::now();
                let mut has = read(m);
                while !has && since.elapsed().as_secs() < 5 {
                    lock(m, abi::F_UNLCK, 0, 0);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    has = read(m);
                }
                let other = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
                #[cfg(not(feature = "byte_range_locks"))]
                let free = other.try_lock().is_ok();
                #[cfg(feature = "byte_range_locks")]
                let free = {
                    let fl = nix::libc::flock { l_type: nix::libc::F_WRLCK as i16, l_whence: 0, l_start: 0x4000_0002, l_len: 510, l_pid: 0 };
                    nix::fcntl::fcntl(&other, nix::fcntl::FcntlArg::F_OFD_SETLK(&fl)).is_ok()
                };
                said += &format!("{has} {free} ");
                assert_eq!(lock(m, abi::F_UNLCK, 0, 0), 0);
            }
            posix::close(m.mem, m.core, fd);
            std::fs::write(format!("{path}.part"), said).unwrap();
            std::fs::rename(format!("{path}.part"), format!("{path}.said")).unwrap();
            end();
        });
    }

    /// The locks a process has given back are not its child's either (OxSmith's
    /// finding): one that goes on with a copy of a connection when its parent
    /// has ended asks the system for the first lock it reads by.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_has_locks_of_its_own() {
        for closes in [true, false] {
            let dir = std::env::temp_dir().join(format!("crt-fork-{}-{closes}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            let path = dir.join("a");
            std::fs::write(&path, [1; 512]).unwrap();
            let mut c = std::process::Command::new(std::env::current_exe().unwrap());
            c.args(["a_copy_reads_when_its_process_has_ended", "--nocapture", "--test-threads=1"]).env("CRT_FORK", &path);
            if closes {
                c.env("CRT_FORK_CLOSES", "1");
            }
            assert!(c.output().unwrap().status.success());
            let since = std::time::Instant::now();
            let said = loop {
                match std::fs::read_to_string(dir.join("a.said")) {
                    Ok(said) => break said,
                    Err(_) if since.elapsed().as_secs() < 20 => std::thread::sleep(std::time::Duration::from_millis(5)),
                    Err(e) => panic!("the child says nothing: {e}"),
                }
            };
            assert_eq!(said, "true false true false ", "{closes}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "{closes}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Another program's locks, SQLite's in C (here: this process's own by
    /// `fcntl`), are seen in /proc/locks; `std`'s are none of those.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    #[test]
    fn locks_by_fcntl_are_found() {
        use super::super::posix::foreign;
        let p = std::env::temp_dir().join(format!("crt-foreign-{}", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        let open = || std::fs::OpenOptions::new().read(true).write(true).open(&p).unwrap();
        let (f, g) = (open(), open());
        let lock = |ty: i32| {
            let fl = nix::libc::flock { l_type: ty as i16, l_whence: 0, l_start: 1 << 30, l_len: 1, l_pid: 0 };
            nix::fcntl::fcntl(&g, nix::fcntl::FcntlArg::F_OFD_SETLK(&fl)).unwrap();
        };
        f.try_lock().unwrap();
        assert_eq!(foreign::locks(&f, true), Ok(false));
        for (ty, reading, any) in [(nix::libc::F_RDLCK, false, true), (nix::libc::F_WRLCK, true, true), (nix::libc::F_UNLCK, false, false)] {
            lock(ty);
            assert_eq!((foreign::locks(&f, false), foreign::locks(&f, true)), (Ok(reading), Ok(any)), "{ty}");
        }
        std::fs::remove_file(&p).unwrap();
        // a file system whose files have another device there than `stat` says
        // (btrfs): it is the one this process's own lock has
        let all = "1: FLOCK  ADVISORY  WRITE 77 00:2a:512 0 EOF\n2: POSIX  ADVISORY  READ 5 00:2a:512 0 EOF\n\
                   3: POSIX  ADVISORY  WRITE 6 08:01:512 0 EOF\n4: -> OFDLCK ADVISORY  WRITE -1 00:2a:513 0 EOF\n";
        assert!(!foreign::found(all, 0x99, 512, 77, false) && foreign::found(all, 0x99, 512, 77, true));
        assert!(!foreign::found(all, 0x99, 512, 78, true) && foreign::found(all, 0x801, 512, 77, false));
        assert!(!foreign::found("", 1, 1, 1, true) && !foreign::found("nonsense\n1: POSIX", 1, 1, 1, true));
    }
}
