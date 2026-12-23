#![forbid(unsafe_code)]

//! POSIX and the rest of the C library over `Core` (re-exported in `c`):
//! files and directories, time, the environment, processes, threads (one
//! thread: mutexes always succeed, pthread_create declines so callers run
//! the task themselves), dynamic loading (not supported), math, sscanf.
//! The operating system through `std`, `jiff`, and (on Unix) `nix`, with no
//! `unsafe`. Guest arguments and return values use Linux
//! x86-64 ABI constants (`linux_abi`) on every host platform.

use super::linux_abi as abi;
use super::{Core, Kind, Memory, Ptr, M};
use std::fs::File;
#[cfg(unix)]
use std::io::{Read, Seek, Write};
#[cfg(windows)]
use std::io::{Read, Write};
#[cfg(windows)]
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
#[cfg(all(unix, not(target_os = "linux")))]
enum LockMode {
    #[default]
    None,
    Shared,
    Exclusive,
}

#[derive(Clone, Copy)]
#[cfg(all(unix, not(target_os = "linux")))]
struct LockRange {
    start: i64,
    end: i64,
    write: bool,
}

#[cfg(all(unix, not(target_os = "linux")))]
fn update_lock_ranges(ranges: &[LockRange], start: i64, len: i64, ty: i32) -> Result<(Vec<LockRange>, LockMode), i32> {
    if start < 0 || len < 0 {
        return Err(abi::EINVAL);
    }
    let end = if len == 0 { i64::MAX } else { start.saturating_add(len) };
    let mut next = Vec::with_capacity(ranges.len() + 2);
    for &r in ranges {
        if r.end <= start || r.start >= end {
            next.push(r);
        } else {
            if r.start < start {
                next.push(LockRange { start: r.start, end: start, write: r.write });
            }
            if r.end > end {
                next.push(LockRange { start: end, end: r.end, write: r.write });
            }
        }
    }
    match ty {
        abi::F_RDLCK => next.push(LockRange { start, end, write: false }),
        abi::F_WRLCK => next.push(LockRange { start, end, write: true }),
        abi::F_UNLCK => {}
        _ => return Err(abi::EINVAL),
    }
    let mode = if next.is_empty() {
        LockMode::None
    } else if next.iter().any(|r| r.write) {
        LockMode::Exclusive
    } else {
        LockMode::Shared
    };
    Ok((next, mode))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn apply_std_lock(file: &File, cur: LockMode, want: LockMode, blocking: bool) -> Result<(), i32> {
    if cur == want {
        return Ok(());
    }
    let map_try = |r: Result<(), std::fs::TryLockError>| match r {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => Err(abi::EAGAIN),
        Err(std::fs::TryLockError::Error(e)) => Err(abi::errno_from_io(&e)),
    };
    match (cur, want) {
        (_, LockMode::None) => file.unlock().map_err(|e| abi::errno_from_io(&e)),
        (LockMode::None, LockMode::Shared) | (LockMode::Exclusive, LockMode::Shared) => {
            if blocking {
                file.lock_shared().map_err(|e| abi::errno_from_io(&e))
            } else {
                map_try(file.try_lock_shared())
            }
        }
        (LockMode::None, LockMode::Exclusive) | (LockMode::Shared, LockMode::Exclusive) => {
            if blocking {
                file.lock().map_err(|e| abi::errno_from_io(&e))
            } else {
                map_try(file.try_lock())
            }
        }
        (LockMode::Shared, LockMode::Shared) | (LockMode::Exclusive, LockMode::Exclusive) => Ok(()),
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
struct UnixLockEntry {
    file: Option<File>,
    path: std::path::PathBuf,
    refs: u32,
    ranges: Vec<LockRange>,
    os_lock: LockMode,
}

#[cfg(windows)]
struct WinOpenFile {
    file: Option<std::sync::Arc<File>>,
    path: PathBuf,
    key: String,
    dev: u64,
    ino: u64,
    writable: bool,
    refs: u32,
    guards: Vec<(i64, i64, bool, file_guard::FileGuard<std::sync::Arc<File>>)>,
    pending_unlink: Vec<PathBuf>,
}

#[cfg(windows)]
impl Drop for WinOpenFile {
    fn drop(&mut self) {
        self.guards.clear();
        self.file.take();
        for p in self.pending_unlink.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(windows)]
enum WinFd {
    File { idx: usize, pos: u64, writable: bool, append: bool },
    Dir { path: PathBuf, dev: u64, ino: u64 },
    Urandom,
}

#[derive(Default)]
pub struct State {
    atexit: Vec<Ptr>,
    tm: Ptr,
    tm_zone: Ptr,
    tm_zone_bytes: Vec<u8>,
    zone: Option<Zone>,
    // (getpwuid's, in `host`)
    #[allow(dead_code)]
    pub(super) pw: Ptr,
    #[allow(dead_code)]
    pub(super) pw_strs: [Ptr; 4],
    dlerr: Ptr,
    dlerr_alloc: Ptr,
    dirs: Vec<Option<(std::fs::ReadDir, Ptr)>>,
    maps: Vec<MapEntry>,
    /// The instance's hold on its open files, by `plat::lock_key`.
    holds: std::collections::HashMap<(u64, u64), Hold>,
    /// Per-instance environment overrides (avoids process-global `setenv`/`unsetenv` UB).
    pub(super) env: std::collections::HashMap<Vec<u8>, Option<Vec<u8>>>,
    pub(super) env_ptrs: std::collections::HashMap<Vec<u8>, (Vec<u8>, Ptr)>,
    /// Linux file locks: an instance (a `Core`) locks as a process of its own
    /// would (D31: instances coordinate through file locks, in one process
    /// too), using open file description locks (F_OFD_*) through one lock
    /// descriptor per (dev, ino).
    #[cfg(target_os = "linux")]
    locks: std::collections::HashMap<(u64, u64), (Option<File>, u32)>,
    /// Non-Linux Unix (macOS) file locks: OFD-scoped `std::fs::File::try_lock*`
    /// (`flock(2)` on XNU shares the advisory lock table with `fcntl(F_SETLK)`).
    #[cfg(all(unix, not(target_os = "linux")))]
    locks: std::collections::HashMap<(u64, u64), UnixLockEntry>,
    /// open descriptors: their file
    #[cfg(unix)]
    fd_files: std::collections::HashMap<i32, (u64, u64)>,
    /// the open descriptors opened with O_RDONLY
    #[cfg(unix)]
    read_only_fds: std::collections::HashSet<i32>,
    /// the open descriptors of files that may have a shared map (`SCRATCH`)
    scratch_fds: std::collections::HashSet<i32>,
    /// The instance's open files by their OS descriptor number (unique in
    /// the process, as C's); a number it did not open is EBADF here.
    #[cfg(unix)]
    files: std::collections::HashMap<i32, File>,
    /// Windows shared OS file handles (one handle per canonical path inside a
    /// `Core` so mandatory `LockFileEx` never blocks the instance's own I/O).
    #[cfg(windows)]
    win_files: Vec<Option<WinOpenFile>>,
    #[cfg(windows)]
    win_fds: std::collections::HashMap<i32, WinFd>,
    #[cfg(windows)]
    win_next_fd: i32,
    #[cfg(windows)]
    win_inodes: std::collections::HashMap<String, u64>,
    #[cfg(windows)]
    win_next_ino: u64,
    #[cfg(windows)]
    win_unlink_seq: u64,
}

impl State {
    /// Lets go of every file, as the end of a process does: nothing is
    /// written, the locks go with the descriptors. (The one place that does.)
    pub(super) fn abandon(&mut self) {
        let env = std::mem::take(&mut self.env);
        *self = State { env, ..State::default() };
    }
}

/// An emulated memory map: a block with a file region's bytes. Writes the
/// program makes through the file (pwrite, write) are copied into it; its
/// own changes stay its own, as POSIX has them for `MAP_PRIVATE`. A
/// `MAP_SHARED` one is this instance's alone (`own_file`).
struct MapEntry {
    at: Ptr,
    len: usize,
    id: (u64, u64),
    off: i64,
    shared: bool,
}

/// What an instance holds of an open file, until its last descriptor of it
/// is closed.
#[derive(Default)]
struct Hold {
    /// the ranges it has locked: start, end, for writing
    ranges: Vec<(i64, i64, bool)>,
    shared_map: SharedMap,
}

/// How the name of a file ends that may have a shared map: SQLite's memory of
/// its write-ahead log, made again from the log when it says nothing. What
/// such a map has in the file is lost (`own_file`), so no other file gets one.
const SCRATCH: &[u8] = b"-shm";

/// Whether the instance has the file for itself, for a shared map of it
/// (`own_file`).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SharedMap {
    /// it has no shared map
    #[default]
    None,
    /// it does: every lock it asks for is granted
    Owned,
    /// another one uses the file: every lock is refused until that ends
    Refused,
}

/// Platform-neutral byte <-> `OsStr` conversions.
pub(super) fn bytes_to_os_string(b: &[u8]) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(b).to_os_string()
    }
    #[cfg(not(unix))]
    {
        std::ffi::OsString::from(String::from_utf8_lossy(b).into_owned())
    }
}

pub(super) fn os_str_to_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        s.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        s.to_string_lossy().into_owned().into_bytes()
    }
}

pub(super) fn exit_status_raw(s: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        s.into_raw()
    }
    #[cfg(not(unix))]
    {
        s.code().unwrap_or(-1)
    }
}

/// Convert a host filesystem path to the guest POSIX representation used by
/// the translated Unix VFS. On Unix this is the raw byte string; on Windows
/// drive letters become `/C:/...` and UNC paths `//server/share/...`.
#[cfg(unix)]
pub(super) fn from_host_path(p: &std::path::Path) -> Vec<u8> {
    os_str_to_bytes(p.as_os_str())
}

#[cfg(windows)]
pub(super) fn from_host_path(p: &Path) -> Vec<u8> {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = if let Some(rest) = s.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = s.strip_prefix("//?/") {
        rest.to_owned()
    } else {
        s
    };
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let mut out = Vec::with_capacity(b.len() + 1);
        out.push(b'/');
        out.extend_from_slice(b);
        out
    } else {
        s.into_bytes()
    }
}

#[cfg(windows)]
pub(super) enum WinPath {
    Urandom,
    VirtualRoot,
    Host(PathBuf),
}

/// Decode a guest path string (possibly with a `getcwd()` prefix added by
/// SQLite's `unixFullPathname` when a caller passed a raw `C:\...` path) into
/// a Windows host path.
#[cfg(windows)]
pub(super) fn to_host_path(raw: &[u8]) -> WinPath {
    if raw == b"/dev/urandom" {
        return WinPath::Urandom;
    }
    if raw == b"/" || raw == b"//" {
        return WinPath::VirtualRoot;
    }
    let s = String::from_utf8_lossy(raw);
    let b = s.as_bytes();
    // Find the last absolute Windows root marker in `s` so `/D:/cwd/C:\foo.db`
    // and `/D:/cwd/C:/foo.db` resolve to `C:\foo.db`.
    let mut root_start: Option<usize> = None;
    let is_sep = |c: u8| c == b'/' || c == b'\\';
    let mut i = 0;
    while i < b.len() {
        let at_boundary = i == 0 || is_sep(b[i - 1]);
        if at_boundary {
            if i + 4 <= b.len()
                && ((b[i] == b'\\' && b[i + 1] == b'\\' && b[i + 2] == b'?' && b[i + 3] == b'\\')
                    || (b[i] == b'/' && b[i + 1] == b'/' && b[i + 2] == b'?' && b[i + 3] == b'/'))
            {
                root_start = Some(i + 4);
                i += 4;
                continue;
            }
            if i + 2 <= b.len()
                && b[i].is_ascii_alphabetic()
                && b[i + 1] == b':'
                && (i + 2 == b.len() || is_sep(b[i + 2]))
            {
                root_start = Some(i);
                i += 2;
                continue;
            }
            if i == 0 && i + 2 < b.len() && is_sep(b[0]) && is_sep(b[1]) && !is_sep(b[2]) {
                // UNC path `//server/share/...` or `\\server\share\...`
                let norm = s.replace('/', "\\");
                return WinPath::Host(PathBuf::from(norm));
            }
        }
        i += 1;
    }
    if let Some(start) = root_start {
        let mut tail = s[start..].replace('/', "\\");
        if tail.len() == 2 && tail.as_bytes()[0].is_ascii_alphabetic() && tail.as_bytes()[1] == b':' {
            tail.push('\\');
        }
        if tail.starts_with("UNC\\") || tail.starts_with("unc\\") {
            return WinPath::Host(PathBuf::from(format!("\\\\{}", &tail[4..])));
        }
        return WinPath::Host(PathBuf::from(tail));
    }
    WinPath::Host(PathBuf::from(s.replace('/', "\\")))
}

#[cfg(unix)]
fn os_path_buf(b: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b))
}

/// After bytes were written to fd at off: the private maps of that file see them.
fn sync_maps(m: &mut M, fd: i32, off: i64, b: &[u8]) {
    if m.posix.maps.is_empty() || b.is_empty() {
        return;
    }
    let Some(id) = file_id(m, fd) else { return };
    let hits: Vec<(Ptr, usize, i64)> =
        m.posix.maps.iter().filter(|e| e.id == id).map(|e| (e.at, e.len, e.off)).collect();
    for (at, len, moff) in hits {
        let lo = off.max(moff);
        let hi = (off + b.len() as i64).min(moff + len as i64);
        if lo < hi {
            let src = &b[(lo - off) as usize..(hi - off) as usize];
            m.bytes_mut(at.add(lo - moff), src.len()).copy_from_slice(src);
        }
    }
}

fn path(m: &mut M, p: Ptr) -> Vec<u8> {
    m.cstr(p).to_vec()
}

/// An I/O error's Linux x86-64 errno.
fn errno_of(e: &std::io::Error) -> i32 {
    abi::errno_from_io(e)
}

/// C's 0 / -1 with errno.
fn ret_io(m: &mut M, r: std::io::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => fail(m, errno_of(&e)),
    }
}

fn fail(m: &mut M, e: i32) -> i32 {
    m.set_errno(e);
    -1
}

/// 0 or -1 with errno.
fn ret0(m: &mut M, r: Result<(), i32>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => fail(m, e),
    }
}

/// A count or -1 with errno.
fn ret_n(m: &mut M, r: Result<usize, i32>) -> i64 {
    match r {
        Ok(n) => n as i64,
        Err(e) => fail(m, e) as i64,
    }
}

/// glibc's struct stat on x86-64 (144 bytes): dev, ino, nlink, mode, uid,
/// gid, rdev, size, blksize, blocks, then atime, mtime, ctime with their
/// nanoseconds.
pub const STAT_SIZE: usize = 144;
/// glibc's struct flock on x86-64 (32 bytes): l_type (i16), l_whence
/// (i16), l_start (i64 at 8), l_len (i64 at 16), l_pid (i32 at 24).
pub const FLOCK_SIZE: usize = 32;

// =========================================================================
// Unix backend (Linux x86-64 / aarch64, macOS aarch64)
// =========================================================================

#[cfg(unix)]
mod plat {
    use super::*;
    use nix::libc;

    /// One of the standard streams as a file of its own (a duplicate of its
    /// descriptor, for what std's streams do not offer: its metadata).
    fn std_stream(fd: i32) -> Option<File> {
        use std::os::fd::AsFd;
        let d = match fd {
            0 => std::io::stdin().as_fd().try_clone_to_owned(),
            1 => std::io::stdout().as_fd().try_clone_to_owned(),
            2 => std::io::stderr().as_fd().try_clone_to_owned(),
            _ => return None,
        };
        d.ok().map(File::from)
    }

    /// `op` on the instance's file fd (a standard stream's duplicate for 0, 1
    /// and 2 when the instance has no file by that number); Err(linux_errno).
    fn with_file<R>(m: &Core, fd: i32, op: impl FnOnce(&File) -> std::io::Result<R>) -> Result<R, i32> {
        let r = match m.posix.files.get(&fd) {
            Some(f) => op(f),
            None => match std_stream(fd) {
                Some(f) => op(&f),
                None => return Err(abi::EBADF),
            },
        };
        r.map_err(|e| errno_of(&e))
    }

    /// `op` on the instance's file fd, with nix's errors converted to Linux errno.
    fn with_fd(m: &Core, fd: i32, op: impl FnOnce(&File) -> nix::Result<i32>) -> nix::Result<i32> {
        match m.posix.files.get(&fd) {
            Some(f) => op(f),
            None => match std_stream(fd) {
                Some(f) => op(&f),
                None => Err(nix::errno::Errno::EBADF),
            },
        }
    }

    pub fn file_id(m: &Core, fd: i32) -> Option<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        with_file(m, fd, |f| f.metadata()).ok().map(|md| (md.dev(), md.ino()))
    }

    /// The file whose locks fd takes, if it can take any.
    pub fn lock_key(m: &Core, fd: i32) -> Option<(u64, u64)> {
        m.posix.fd_files.get(&fd).copied()
    }

    pub fn is_read_only(m: &Core, fd: i32) -> bool {
        m.posix.read_only_fds.contains(&fd)
    }

    pub fn open64(m: &mut M, p: Ptr, flags: i32, va: Ptr) -> i32 {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;

        let is_tmpfile = (flags & abi::O_TMPFILE) == abi::O_TMPFILE;
        #[cfg(not(target_os = "linux"))]
        if is_tmpfile {
            // macOS has no O_TMPFILE; SQLite falls back cleanly to unixGetTempname().
            return fail(m, abi::EOPNOTSUPP);
        }

        let mode = if flags & abi::O_CREAT != 0 { m.ld::<u32>(va) } else { 0 };
        let b = path(m, p);
        let host_path = os_path_buf(&b);
        let mut o = std::fs::OpenOptions::new();
        match flags & abi::O_ACCMODE {
            abi::O_RDONLY => {
                o.read(true);
            }
            abi::O_WRONLY => {
                o.write(true);
            }
            _ => {
                o.read(true).write(true);
            }
        }
        let mut custom = 0i32;
        if is_tmpfile {
            #[cfg(target_os = "linux")]
            {
                custom |= libc::O_TMPFILE;
            }
        } else {
            if flags & abi::O_CREAT != 0 && flags & abi::O_EXCL != 0 {
                o.create_new(true);
            } else if flags & abi::O_CREAT != 0 {
                o.create(true);
            }
            if flags & abi::O_DIRECTORY != 0 {
                custom |= libc::O_DIRECTORY;
            }
        }
        if flags & abi::O_TRUNC != 0 {
            o.truncate(true);
        }
        if flags & abi::O_APPEND != 0 {
            o.append(true);
        }
        if flags & abi::O_NONBLOCK != 0 {
            custom |= libc::O_NONBLOCK;
        }
        if flags & abi::O_NOFOLLOW != 0 {
            custom |= libc::O_NOFOLLOW;
        }
        if flags & abi::O_CLOEXEC != 0 {
            custom |= libc::O_CLOEXEC;
        }
        if flags & abi::O_SYNC == abi::O_SYNC {
            custom |= libc::O_SYNC;
        } else if flags & abi::O_DSYNC != 0 {
            custom |= libc::O_DSYNC;
        }
        o.custom_flags(custom);
        if flags & abi::O_CREAT != 0 || is_tmpfile {
            o.mode(mode);
        }
        match o.open(&host_path) {
            Ok(f) => {
                let fd = f.as_raw_fd();
                m.posix.files.insert(fd, f);
                if flags & abi::O_ACCMODE == abi::O_RDONLY {
                    m.posix.read_only_fds.insert(fd);
                }
                opened(m, fd, &host_path);
                fd
            }
            Err(e) => fail(m, errno_of(&e)),
        }
    }

    pub fn close(m: &mut M, fd: i32) -> i32 {
        closed(m, fd);
        m.posix.read_only_fds.remove(&fd);
        match m.posix.files.remove(&fd) {
            Some(f) => {
                drop(f);
                0
            }
            // (the standard streams stay open: std owns them)
            None if (0..=2).contains(&fd) => 0,
            None => fail(m, abi::EBADF),
        }
    }

    #[cfg(target_os = "linux")]
    fn opened(m: &mut M, fd: i32, _path: &std::path::Path) {
        let Some(id) = file_id(m, fd) else { return };
        if let Some(e) = m.posix.locks.get_mut(&id) {
            e.1 += 1;
        } else {
            let again = format!("/proc/self/fd/{fd}");
            let l = File::options()
                .read(true)
                .write(true)
                .open(&again)
                .or_else(|_| m.posix.files[&fd].try_clone())
                .ok();
            m.posix.locks.insert(id, (l, 1));
        }
        m.posix.fd_files.insert(fd, id);
    }

    #[cfg(not(target_os = "linux"))]
    fn opened(m: &mut M, fd: i32, path: &std::path::Path) {
        let Some(id) = file_id(m, fd) else { return };
        if let Some(e) = m.posix.locks.get_mut(&id) {
            e.refs += 1;
        } else {
            // Open an independent open file description for OFD-scoped flock(2)
            // locking (macOS lacks /proc/self/fd and F_OFD_SETLK).
            let l = File::options()
                .read(true)
                .write(true)
                .open(path)
                .or_else(|_| File::options().read(true).open(path))
                .or_else(|_| m.posix.files[&fd].try_clone())
                .ok();
            m.posix.locks.insert(
                id,
                UnixLockEntry {
                    file: l,
                    path: path.to_path_buf(),
                    refs: 1,
                    ranges: Vec::new(),
                    os_lock: LockMode::None,
                },
            );
        }
        m.posix.fd_files.insert(fd, id);
    }

    #[cfg(target_os = "linux")]
    fn closed(m: &mut M, fd: i32) {
        let st = &mut m.posix;
        let Some(id) = st.fd_files.remove(&fd) else { return };
        if let Some(e) = st.locks.get_mut(&id) {
            e.1 -= 1;
            if e.1 == 0 {
                st.locks.remove(&id);
                st.holds.remove(&id);
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn closed(m: &mut M, fd: i32) {
        let st = &mut m.posix;
        let Some(id) = st.fd_files.remove(&fd) else { return };
        if let Some(e) = st.locks.get_mut(&id) {
            e.refs -= 1;
            if e.refs == 0 {
                st.locks.remove(&id);
                st.holds.remove(&id);
            }
        }
    }

    pub fn read(m: &mut M, fd: i32, buf: Ptr, n: u64) -> i64 {
        let mut v = vec![0u8; n as usize];
        let r = if fd == 0 && !m.posix.files.contains_key(&0) {
            std::io::stdin().lock().read(&mut v).map_err(|e| errno_of(&e))
        } else {
            with_file(m, fd, |mut f| f.read(&mut v))
        };
        if let Ok(k) = r {
            m.bytes_mut(buf, k).copy_from_slice(&v[..k]);
        }
        ret_n(m, r)
    }

    pub fn write(m: &mut M, fd: i32, buf: Ptr, n: u64) -> i64 {
        let v = if n == 0 { Vec::new() } else { m.bytes(buf, n as usize).to_vec() };
        let standard = (fd == 1 || fd == 2) && !m.posix.files.contains_key(&fd);
        if standard {
            super::super::c::flush_all(m.mem, m.core);
            let r = if fd == 1 {
                let mut o = std::io::stdout().lock();
                o.write_all(&v).and_then(|_| o.flush())
            } else {
                let mut o = std::io::stderr().lock();
                o.write_all(&v).and_then(|_| o.flush())
            };
            return ret_n(m, r.map(|_| v.len()).map_err(|e| errno_of(&e)));
        }
        let at = if m.posix.maps.is_empty() { None } else { with_file(m, fd, |mut f| f.stream_position()).ok() };
        let r = with_file(m, fd, |mut f| f.write(&v));
        if let (Ok(k), Some(at)) = (r, at) {
            sync_maps(m, fd, at as i64, &v[..k]);
        }
        ret_n(m, r)
    }

    pub fn pread_raw(m: &Core, fd: i32, buf: &mut [u8], off: u64) -> Result<usize, i32> {
        use std::os::unix::fs::FileExt;
        with_file(m, fd, |f| f.read_at(buf, off))
    }

    pub fn pread64(m: &mut M, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
        let mut v = vec![0u8; n as usize];
        let r = if off < 0 { Err(abi::EINVAL) } else { pread_raw(m, fd, &mut v, off as u64) };
        if let Ok(k) = r {
            m.bytes_mut(buf, k).copy_from_slice(&v[..k]);
        }
        ret_n(m, r)
    }

    pub fn pwrite64(m: &mut M, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
        use std::os::unix::fs::FileExt;
        let v = if n == 0 { Vec::new() } else { m.bytes(buf, n as usize).to_vec() };
        let r = if off < 0 { Err(abi::EINVAL) } else { with_file(m, fd, |f| f.write_at(&v, off as u64)) };
        if let Ok(k) = r {
            sync_maps(m, fd, off, &v[..k]);
        }
        ret_n(m, r)
    }

    fn stat_bytes(md: &std::fs::Metadata) -> [u8; STAT_SIZE] {
        use std::os::unix::fs::MetadataExt;
        let mut b = [0u8; STAT_SIZE];
        let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
        put(0, &md.dev().to_le_bytes());
        put(8, &md.ino().to_le_bytes());
        put(16, &md.nlink().to_le_bytes());
        put(24, &md.mode().to_le_bytes());
        put(28, &md.uid().to_le_bytes());
        put(32, &md.gid().to_le_bytes());
        put(40, &md.rdev().to_le_bytes());
        put(48, &md.size().to_le_bytes());
        put(56, &md.blksize().to_le_bytes());
        put(64, &md.blocks().to_le_bytes());
        put(72, &md.atime().to_le_bytes());
        put(80, &md.atime_nsec().to_le_bytes());
        put(88, &md.mtime().to_le_bytes());
        put(96, &md.mtime_nsec().to_le_bytes());
        put(104, &md.ctime().to_le_bytes());
        put(112, &md.ctime_nsec().to_le_bytes());
        b
    }

    fn put_stat(m: &mut M, st: Ptr, r: Result<std::fs::Metadata, i32>) -> i32 {
        match r {
            Ok(md) => {
                m.bytes_mut(st, STAT_SIZE).copy_from_slice(&stat_bytes(&md));
                0
            }
            Err(e) => fail(m, e),
        }
    }

    pub fn fstat64(m: &mut M, fd: i32, st: Ptr) -> i32 {
        let r = with_file(m, fd, |f| f.metadata());
        put_stat(m, st, r)
    }

    pub fn stat64(m: &mut M, p: Ptr, st: Ptr) -> i32 {
        let b = path(m, p);
        let r = std::fs::metadata(os_path_buf(&b)).map_err(|e| errno_of(&e));
        put_stat(m, st, r)
    }

    pub fn lstat64(m: &mut M, p: Ptr, st: Ptr) -> i32 {
        let b = path(m, p);
        let r = std::fs::symlink_metadata(os_path_buf(&b)).map_err(|e| errno_of(&e));
        put_stat(m, st, r)
    }

    pub fn ftruncate64(m: &mut M, fd: i32, n: i64) -> i32 {
        let r = if n < 0 { Err(abi::EINVAL) } else { with_file(m, fd, |f| f.set_len(n as u64)) };
        ret0(m, r)
    }

    pub fn fsync(m: &mut M, fd: i32) -> i32 {
        let r = with_file(m, fd, |f| f.sync_all());
        ret0(m, r)
    }

    pub fn fdatasync(m: &mut M, fd: i32) -> i32 {
        let r = with_file(m, fd, |f| f.sync_data());
        ret0(m, r)
    }

    pub fn fchmod(m: &mut M, fd: i32, mode: u32) -> i32 {
        use std::os::unix::fs::PermissionsExt;
        let r = with_file(m, fd, |f| f.set_permissions(std::fs::Permissions::from_mode(mode)));
        ret0(m, r)
    }

    pub fn fchown(m: &mut M, fd: i32, u: u32, g: u32) -> i32 {
        let id = |x: u32| if x == u32::MAX { None } else { Some(x) };
        let r = with_file(m, fd, |f| std::os::unix::fs::fchown(f, id(u), id(g)));
        ret0(m, r)
    }

    fn host_flags_to_linux_fl(host: i32) -> i32 {
        let mut out = match host & libc::O_ACCMODE {
            libc::O_RDONLY => abi::O_RDONLY,
            libc::O_WRONLY => abi::O_WRONLY,
            _ => abi::O_RDWR,
        };
        if host & libc::O_APPEND != 0 {
            out |= abi::O_APPEND;
        }
        if host & libc::O_NONBLOCK != 0 {
            out |= abi::O_NONBLOCK;
        }
        out
    }

    pub fn fcntl64(m: &mut M, fd: i32, cmd: i32, va: Ptr) -> i32 {
        use nix::fcntl::{FcntlArg, FdFlag, fcntl as nix_fcntl};
        match cmd {
            abi::F_GETLK | abi::F_SETLK | abi::F_SETLKW => {
                #[cfg(target_os = "linux")]
                {
                    let p: Ptr = m.ld(va);
                    let l_type = match m.ld::<i16>(p) as i32 {
                        abi::F_RDLCK => libc::F_RDLCK as i16,
                        abi::F_WRLCK => libc::F_WRLCK as i16,
                        abi::F_UNLCK => libc::F_UNLCK as i16,
                        _ => return fail(m, abi::EINVAL),
                    };
                    let l_whence = match m.ld::<i16>(p.add(2)) as i32 {
                        abi::SEEK_SET => libc::SEEK_SET as i16,
                        abi::SEEK_CUR => libc::SEEK_CUR as i16,
                        abi::SEEK_END => libc::SEEK_END as i16,
                        _ => return fail(m, abi::EINVAL),
                    };
                    let mut fl = libc::flock {
                        l_type,
                        l_whence,
                        l_start: m.ld(p.add(8)),
                        l_len: m.ld(p.add(16)),
                        l_pid: 0,
                    };
                    let lock = m
                        .posix
                        .fd_files
                        .get(&fd)
                        .and_then(|id| m.posix.locks.get(id))
                        .and_then(|e| e.0.as_ref());
                    let f = match lock.or(m.posix.files.get(&fd)) {
                        Some(f) => f,
                        None => return fail(m, abi::EBADF),
                    };
                    let r = match cmd {
                        abi::F_GETLK => nix_fcntl(f, FcntlArg::F_OFD_GETLK(&mut fl)),
                        abi::F_SETLK => nix_fcntl(f, FcntlArg::F_OFD_SETLK(&fl)),
                        _ => nix_fcntl(f, FcntlArg::F_OFD_SETLKW(&fl)),
                    };
                    match r {
                        Ok(v) => {
                            if cmd == abi::F_GETLK {
                                let out_type = match fl.l_type as i32 {
                                    libc::F_RDLCK => abi::F_RDLCK as i16,
                                    libc::F_WRLCK => abi::F_WRLCK as i16,
                                    _ => abi::F_UNLCK as i16,
                                };
                                let out_whence = match fl.l_whence as i32 {
                                    libc::SEEK_CUR => abi::SEEK_CUR as i16,
                                    libc::SEEK_END => abi::SEEK_END as i16,
                                    _ => abi::SEEK_SET as i16,
                                };
                                m.st(p, out_type);
                                m.st(p.add(2), out_whence);
                                m.st(p.add(8), fl.l_start);
                                m.st(p.add(16), fl.l_len);
                                m.st(p.add(24), fl.l_pid);
                            }
                            v
                        }
                        Err(e) => fail(m, abi::errno_from_nix(e)),
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let p: Ptr = m.ld(va);
                    let ty = m.ld::<i16>(p) as i32;
                    let start: i64 = m.ld(p.add(8));
                    let len: i64 = m.ld(p.add(16));
                    let Some(id) = m.posix.fd_files.get(&fd).copied() else {
                        return fail(m, abi::EBADF);
                    };
                    if cmd == abi::F_GETLK {
                        let (cur, probe_path) = match m.posix.locks.get(&id) {
                            Some(e) => (e.os_lock, e.path.clone()),
                            None => return fail(m, abi::EBADF),
                        };
                        let conflict = match (cur, ty) {
                            (LockMode::Exclusive, _) => false,
                            (LockMode::Shared, abi::F_RDLCK) => false,
                            // The instance reads the file, so nobody has a part of it
                            // locked for writing. That others read it too is no conflict:
                            // SQLite asks here whether a writer is alive (the RESERVED
                            // byte, which is never locked for reading), and would take a
                            // crashed one's journal for a live one's and not roll it back.
                            (LockMode::Shared, _) if !m.posix.scratch_fds.contains(&fd) => false,
                            (LockMode::Shared, _) => {
                                // Probe on our own lock fd: try_lock succeeds iff no other holder exists.
                                let Some(f) = m.posix.locks.get(&id).and_then(|e| e.file.as_ref()) else {
                                    return fail(m, abi::EBADF);
                                };
                                match f.try_lock() {
                                    Ok(()) => {
                                        let _ = f.lock_shared();
                                        false
                                    }
                                    Err(std::fs::TryLockError::WouldBlock) => true,
                                    Err(std::fs::TryLockError::Error(e)) => return fail(m, errno_of(&e)),
                                }
                            }
                            (LockMode::None, _) => {
                                // Open a fresh OFD to test against other instances and processes.
                                let f = File::options()
                                    .read(true)
                                    .open(&probe_path)
                                    .or_else(|_| {
                                        m.posix.locks.get(&id).and_then(|e| e.file.as_ref()).ok_or_else(|| {
                                            std::io::Error::from_raw_os_error(libc::EBADF)
                                        })?.try_clone()
                                    });
                                let f = match f {
                                    Ok(f) => f,
                                    Err(e) => return fail(m, errno_of(&e)),
                                };
                                let res = if ty == abi::F_RDLCK { f.try_lock_shared() } else { f.try_lock() };
                                match res {
                                    Ok(()) => {
                                        let _ = f.unlock();
                                        false
                                    }
                                    Err(std::fs::TryLockError::WouldBlock) => true,
                                    Err(std::fs::TryLockError::Error(e)) => return fail(m, errno_of(&e)),
                                }
                            }
                        };
                        if conflict {
                            m.st(p, abi::F_WRLCK as i16);
                            m.st(p.add(24), 0i32);
                        } else {
                            m.st(p, abi::F_UNLCK as i16);
                        }
                        return 0;
                    }
                    let blocking = cmd == abi::F_SETLKW;
                    let Some(entry) = m.posix.locks.get_mut(&id) else {
                        return fail(m, abi::EBADF);
                    };
                    let (next_ranges, want) = match update_lock_ranges(&entry.ranges, start, len, ty) {
                        Ok(v) => v,
                        Err(e) => return fail(m, e),
                    };
                    let Some(ref f) = entry.file else {
                        return fail(m, abi::EBADF);
                    };
                    match apply_std_lock(f, entry.os_lock, want, blocking) {
                        Ok(()) => {
                            entry.ranges = next_ranges;
                            entry.os_lock = want;
                            0
                        }
                        Err(e) => fail(m, e),
                    }
                }
            }
            abi::F_GETFL => match with_fd(m, fd, |f| nix_fcntl(f, FcntlArg::F_GETFL)) {
                Ok(v) => host_flags_to_linux_fl(v),
                Err(e) => fail(m, abi::errno_from_nix(e)),
            },
            abi::F_GETFD => match with_fd(m, fd, |f| nix_fcntl(f, FcntlArg::F_GETFD)) {
                Ok(v) => {
                    if v & libc::FD_CLOEXEC != 0 {
                        abi::FD_CLOEXEC
                    } else {
                        0
                    }
                }
                Err(e) => fail(m, abi::errno_from_nix(e)),
            },
            abi::F_SETFD => {
                let a: i64 = m.ld(va);
                let host_fd = if (a as i32) & abi::FD_CLOEXEC != 0 {
                    FdFlag::FD_CLOEXEC
                } else {
                    FdFlag::empty()
                };
                match with_fd(m, fd, |f| nix_fcntl(f, FcntlArg::F_SETFD(host_fd))) {
                    Ok(v) => v,
                    Err(e) => fail(m, abi::errno_from_nix(e)),
                }
            }
            _ => fail(m, abi::EINVAL),
        }
    }

    pub fn unlink(m: &mut M, p: Ptr) -> i32 {
        let b = path(m, p);
        let r = std::fs::remove_file(os_path_buf(&b));
        ret_io(m, r)
    }

    pub fn access(m: &mut M, p: Ptr, mode: i32) -> i32 {
        use nix::unistd::AccessFlags;
        let b = path(m, p);
        let mut flags = AccessFlags::empty();
        if mode & abi::R_OK != 0 {
            flags |= AccessFlags::R_OK;
        }
        if mode & abi::W_OK != 0 {
            flags |= AccessFlags::W_OK;
        }
        if mode & abi::X_OK != 0 {
            flags |= AccessFlags::X_OK;
        }
        match nix::unistd::access(os_path_buf(&b).as_path(), flags) {
            Ok(()) => 0,
            Err(e) => fail(m, abi::errno_from_nix(e)),
        }
    }

    pub fn mkdir(m: &mut M, p: Ptr, mode: u32) -> i32 {
        use std::os::unix::fs::DirBuilderExt;
        let b = path(m, p);
        let r = std::fs::DirBuilder::new().mode(mode).create(os_path_buf(&b));
        ret_io(m, r)
    }

    pub fn rmdir(m: &mut M, p: Ptr) -> i32 {
        let b = path(m, p);
        let r = std::fs::remove_dir(os_path_buf(&b));
        ret_io(m, r)
    }

    pub fn utimes(m: &mut M, p: Ptr, t: Ptr) -> i32 {
        use nix::sys::time::TimeVal;
        let b = path(m, p);
        let (a, w) = if t.is_null() {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let tv = TimeVal::new(now.as_secs() as _, now.subsec_micros() as _);
            (tv, tv)
        } else {
            (TimeVal::new(m.ld(t), m.ld(t.add(8))), TimeVal::new(m.ld(t.add(16)), m.ld(t.add(24))))
        };
        match nix::sys::stat::utimes(os_path_buf(&b).as_path(), &a, &w) {
            Ok(()) => 0,
            Err(e) => fail(m, abi::errno_from_nix(e)),
        }
    }

    pub fn readlink(m: &mut M, p: Ptr, buf: Ptr, n: u64) -> i64 {
        use std::os::unix::ffi::OsStringExt;
        let b = path(m, p);
        match std::fs::read_link(os_path_buf(&b)) {
            Ok(v) => {
                let v = v.into_os_string().into_vec();
                let k = v.len().min(n as usize);
                m.bytes_mut(buf, k).copy_from_slice(&v[..k]);
                k as i64
            }
            Err(e) => fail(m, errno_of(&e)) as i64,
        }
    }

    pub fn opendir(m: &mut M, p: Ptr) -> Ptr {
        let b = path(m, p);
        match std::fs::read_dir(os_path_buf(&b)) {
            Ok(rd) => {
                let d = m.block(4, Kind::File);
                let ent = m.block(280, Kind::Global);
                let i = match m.posix.dirs.iter().position(|x| x.is_none()) {
                    Some(idx) => {
                        m.posix.dirs[idx] = Some((rd, ent));
                        idx as u32
                    }
                    None => {
                        let idx = m.posix.dirs.len() as u32;
                        m.posix.dirs.push(Some((rd, ent)));
                        idx
                    }
                };
                m.st(d, i);
                d
            }
            Err(e) => {
                m.set_errno(errno_of(&e));
                Ptr::NULL
            }
        }
    }

    pub fn readdir64(m: &mut M, d: Ptr) -> Ptr {
        use std::os::unix::fs::DirEntryExt;
        let i = m.ld::<u32>(d) as usize;
        let (next, ent) = match &mut m.posix.dirs[i] {
            Some((rd, ent)) => (rd.next(), *ent),
            None => panic!("readdir of a closed DIR*"),
        };
        match next {
            Some(Ok(e)) => {
                let name = os_str_to_bytes(&e.file_name());
                let mut b = vec![0u8; 280];
                b[..8].copy_from_slice(&e.ino().to_le_bytes());
                b[16..18].copy_from_slice(&280u16.to_le_bytes());
                b[18] = match e.file_type() {
                    Ok(t) if t.is_dir() => 4,
                    Ok(t) if t.is_symlink() => 10,
                    Ok(t) if t.is_file() => 8,
                    _ => 0,
                };
                let n = name.len().min(255);
                b[19..19 + n].copy_from_slice(&name[..n]);
                m.bytes_mut(ent, 280).copy_from_slice(&b);
                ent
            }
            _ => Ptr::NULL,
        }
    }

    pub fn geteuid(_m: &mut M) -> u32 {
        nix::unistd::geteuid().as_raw()
    }

    pub fn sysconf(m: &mut M, n: i32) -> i64 {
        use nix::unistd::{SysconfVar, sysconf as nix_sysconf};
        match n {
            abi::_SC_PAGESIZE => nix_sysconf(SysconfVar::PAGE_SIZE).ok().flatten().unwrap_or(4096) as i64,
            abi::_SC_NPROCESSORS_ONLN | abi::_SC_NPROCESSORS_CONF => {
                std::thread::available_parallelism().map_or(1, |k| k.get()) as i64
            }
            _ => fail(m, abi::EINVAL) as i64,
        }
    }

    pub fn dlopen_exists(name: &[u8]) -> bool {
        name.contains(&b'/') && std::fs::metadata(os_path_buf(name)).is_ok()
    }
}

// =========================================================================
// Windows backend (pure std, zero nix, zero unsafe)
// =========================================================================

#[cfg(windows)]
mod plat {
    use super::*;
    use std::os::windows::fs::FileExt;
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_ALL: u32 = 1 | 2 | 4; // FILE_SHARE_READ | WRITE | DELETE

    fn canonical_key(p: &Path) -> String {
        let norm = if let Ok(c) = std::fs::canonicalize(p) {
            c
        } else if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
            if let Ok(cp) = std::fs::canonicalize(parent) {
                cp.join(name)
            } else {
                p.to_path_buf()
            }
        } else {
            p.to_path_buf()
        };
        let s = norm.to_string_lossy();
        let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
        s.replace('/', "\\").to_ascii_lowercase()
    }

    fn alloc_inode(m: &mut M, key: &str) -> u64 {
        if let Some(&ino) = m.posix.win_inodes.get(key) {
            return ino;
        }
        m.posix.win_next_ino = m.posix.win_next_ino.saturating_add(1).max(2);
        let ino = m.posix.win_next_ino;
        m.posix.win_inodes.insert(key.to_owned(), ino);
        ino
    }

    fn alloc_fd(m: &mut M, entry: WinFd) -> i32 {
        let mut fd = m.posix.win_next_fd.max(3);
        while m.posix.win_fds.contains_key(&fd) {
            fd += 1;
        }
        m.posix.win_next_fd = fd + 1;
        m.posix.win_fds.insert(fd, entry);
        fd
    }

    fn find_open_by_key(m: &Core, key: &str) -> Option<usize> {
        m.posix
            .win_files
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|e| e.key == key))
    }

    fn push_open_file(m: &mut M, entry: WinOpenFile) -> usize {
        if let Some(i) = m.posix.win_files.iter().position(|s| s.is_none()) {
            m.posix.win_files[i] = Some(entry);
            i
        } else {
            let i = m.posix.win_files.len();
            m.posix.win_files.push(Some(entry));
            i
        }
    }

    fn fill_urandom(dst: &mut [u8]) {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        let mut off = 0;
        while off < dst.len() {
            let mut h = RandomState::new().build_hasher();
            h.write_usize(off);
            let bytes = h.finish().to_le_bytes();
            let k = (dst.len() - off).min(bytes.len());
            dst[off..off + k].copy_from_slice(&bytes[..k]);
            off += k;
        }
    }

    fn system_time_parts(r: std::io::Result<std::time::SystemTime>) -> (i64, i64) {
        let Ok(t) = r else { return (0, 0) };
        match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => (d.as_secs() as i64, d.subsec_nanos() as i64),
            Err(e) => {
                let d = e.duration();
                let s = d.as_secs() as i64;
                let ns = d.subsec_nanos() as i64;
                if ns == 0 { (-s, 0) } else { (-s - 1, 1_000_000_000 - ns) }
            }
        }
    }

    fn stat_bytes_win(dev: u64, ino: u64, md: &std::fs::Metadata) -> [u8; STAT_SIZE] {
        let mut b = [0u8; STAT_SIZE];
        let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
        let ft = md.file_type();
        let ro = md.permissions().readonly();
        let mode: u32 = if ft.is_dir() {
            abi::S_IFDIR | if ro { 0o555 } else { 0o755 }
        } else if ft.is_symlink() {
            abi::S_IFLNK | 0o777
        } else {
            abi::S_IFREG | if ro { 0o444 } else { 0o644 }
        };
        let size = md.len();
        let blocks = size.div_ceil(512) as i64;
        let (atime, atime_ns) = system_time_parts(md.accessed());
        let (mtime, mtime_ns) = system_time_parts(md.modified());
        let (ctime, ctime_ns) = system_time_parts(md.created());
        put(0, &dev.to_le_bytes());
        put(8, &ino.to_le_bytes());
        put(16, &1u64.to_le_bytes());
        put(24, &mode.to_le_bytes());
        put(28, &1000u32.to_le_bytes());
        put(32, &1000u32.to_le_bytes());
        put(40, &0u64.to_le_bytes());
        put(48, &size.to_le_bytes());
        put(56, &4096i64.to_le_bytes());
        put(64, &blocks.to_le_bytes());
        put(72, &atime.to_le_bytes());
        put(80, &atime_ns.to_le_bytes());
        put(88, &mtime.to_le_bytes());
        put(96, &mtime_ns.to_le_bytes());
        put(104, &ctime.to_le_bytes());
        put(112, &ctime_ns.to_le_bytes());
        b
    }

    fn stat_bytes_vroot() -> [u8; STAT_SIZE] {
        let mut b = [0u8; STAT_SIZE];
        let mode: u32 = abi::S_IFDIR | 0o755;
        b[0..8].copy_from_slice(&1u64.to_le_bytes());
        b[8..16].copy_from_slice(&1u64.to_le_bytes());
        b[16..24].copy_from_slice(&1u64.to_le_bytes());
        b[24..28].copy_from_slice(&mode.to_le_bytes());
        b[56..64].copy_from_slice(&4096i64.to_le_bytes());
        b
    }

    pub fn file_id(m: &Core, fd: i32) -> Option<(u64, u64)> {
        match m.posix.win_fds.get(&fd)? {
            WinFd::File { idx, .. } => m.posix.win_files.get(*idx)?.as_ref().map(|e| (e.dev, e.ino)),
            WinFd::Dir { dev, ino, .. } => Some((*dev, *ino)),
            WinFd::Urandom => Some((0, 0)),
        }
    }

    /// The file whose locks fd takes, if it can take any.
    pub fn lock_key(m: &Core, fd: i32) -> Option<(u64, u64)> {
        match m.posix.win_fds.get(&fd)? {
            WinFd::File { .. } => file_id(m, fd),
            _ => None,
        }
    }

    pub fn is_read_only(m: &Core, fd: i32) -> bool {
        matches!(m.posix.win_fds.get(&fd), Some(WinFd::File { writable: false, .. }))
    }

    pub fn open64(m: &mut M, p: Ptr, flags: i32, _va: Ptr) -> i32 {
        if (flags & abi::O_TMPFILE) == abi::O_TMPFILE {
            return fail(m, abi::EOPNOTSUPP);
        }
        let b = path(m, p);
        let wp = to_host_path(&b);
        let want_read = (flags & abi::O_ACCMODE) != abi::O_WRONLY;
        let want_write = (flags & abi::O_ACCMODE) != abi::O_RDONLY;
        let append = (flags & abi::O_APPEND) != 0;

        let host = match wp {
            WinPath::Urandom => {
                if want_write {
                    return fail(m, abi::EACCES);
                }
                return alloc_fd(m, WinFd::Urandom);
            }
            WinPath::VirtualRoot => {
                if want_write {
                    return fail(m, abi::EISDIR);
                }
                return alloc_fd(m, WinFd::Dir { path: PathBuf::from(r"\"), dev: 1, ino: 1 });
            }
            WinPath::Host(h) => h,
        };

        // Virtual directory fd (SQLite opens parent dirs read-only for fsync).
        if let Ok(md) = std::fs::metadata(&host) {
            if md.is_dir() {
                if want_write {
                    return fail(m, abi::EISDIR);
                }
                let key = canonical_key(&host);
                let ino = alloc_inode(m, &key);
                return alloc_fd(m, WinFd::Dir { path: host, dev: 1, ino });
            }
        } else if (flags & abi::O_DIRECTORY) != 0 {
            return fail(m, abi::ENOENT);
        }

        let key = canonical_key(&host);
        let is_excl = (flags & abi::O_CREAT) != 0 && (flags & abi::O_EXCL) != 0;
        let is_creat = (flags & abi::O_CREAT) != 0;
        let is_trunc = (flags & abi::O_TRUNC) != 0;

        // Reuse existing shared OS handle inside this Core so mandatory LockFileEx
        // never blocks another logical fd of the same instance.
        if let Some(idx) = find_open_by_key(m, &key) {
            if is_excl {
                return fail(m, abi::EEXIST);
            }
            let need_upgrade = want_write && !m.posix.win_files[idx].as_ref().unwrap().writable;
            if need_upgrade {
                let mut o = std::fs::OpenOptions::new();
                o.read(true).write(true).share_mode(FILE_SHARE_ALL);
                if is_trunc {
                    o.truncate(true);
                }
                if !m.posix.win_files[idx].as_ref().unwrap().guards.is_empty() {
                    return fail(m, abi::EACCES);
                }
                match o.open(&host) {
                    Ok(f) => {
                        let e = m.posix.win_files[idx].as_mut().unwrap();
                        e.file = Some(std::sync::Arc::new(f));
                        e.writable = true;
                        e.refs += 1;
                    }
                    Err(e) => return fail(m, errno_of(&e)),
                }
            } else {
                let e = m.posix.win_files[idx].as_mut().unwrap();
                if is_trunc && want_write {
                    if let Some(ref f) = e.file {
                        if let Err(err) = f.set_len(0) {
                            return fail(m, errno_of(&err));
                        }
                    }
                }
                e.refs += 1;
            }
            return alloc_fd(m, WinFd::File { idx, pos: 0, writable: want_write, append });
        }

        // The shared handle is writable where it can be, also for a read-only
        // logical fd (which refuses writes itself): a later read-write one
        // could not replace it while it holds locks.
        let both = if want_write || is_creat || is_trunc {
            None
        } else {
            std::fs::OpenOptions::new().read(true).write(true).share_mode(FILE_SHARE_ALL).open(&host).ok()
        };
        let handle_writable = want_write || both.is_some();
        let mut o = std::fs::OpenOptions::new();
        // Always open with read permission when writing so shared handles can serve
        // later read-only logical fds on the same file inside this Core.
        o.read(want_read || want_write).write(want_write).share_mode(FILE_SHARE_ALL);
        if is_excl {
            o.create_new(true);
        } else if is_creat {
            o.create(true);
        }
        if is_trunc && !is_excl {
            o.truncate(true);
        }
        match both.map_or_else(|| o.open(&host), Ok) {
            Ok(f) => {
                let ino = alloc_inode(m, &key);
                let idx = push_open_file(
                    m,
                    WinOpenFile {
                        file: Some(std::sync::Arc::new(f)),
                        path: host,
                        key,
                        dev: 1,
                        ino,
                        writable: handle_writable,
                        refs: 1,
                        guards: Vec::new(),
                        pending_unlink: Vec::new(),
                    },
                );
                alloc_fd(m, WinFd::File { idx, pos: 0, writable: want_write, append })
            }
            Err(e) => fail(m, errno_of(&e)),
        }
    }

    pub fn close(m: &mut M, fd: i32) -> i32 {
        let id = lock_key(m, fd);
        let Some(entry) = m.posix.win_fds.remove(&fd) else {
            return if (0..=2).contains(&fd) { 0 } else { fail(m, abi::EBADF) };
        };
        if let WinFd::File { idx, .. } = entry {
            let remove = if let Some(Some(e)) = m.posix.win_files.get_mut(idx) {
                e.refs -= 1;
                e.refs == 0
            } else {
                false
            };
            if remove {
                // Dropping WinOpenFile closes the OS handle (releasing LockFileEx) and
                // removes any pending_unlink renamed files.
                m.posix.win_files[idx] = None;
                if let Some(id) = id {
                    m.posix.holds.remove(&id);
                }
            }
        }
        0
    }

    pub fn read(m: &mut M, fd: i32, buf: Ptr, n: u64) -> i64 {
        let mut v = vec![0u8; n as usize];
        let r = match m.posix.win_fds.get(&fd) {
            None if fd == 0 => std::io::stdin().lock().read(&mut v).map_err(|e| errno_of(&e)),
            None => Err(abi::EBADF),
            Some(WinFd::Urandom) => {
                fill_urandom(&mut v);
                Ok(v.len())
            }
            Some(WinFd::Dir { .. }) => Err(abi::EISDIR),
            Some(WinFd::File { idx, pos, .. }) => {
                let (idx, pos) = (*idx, *pos);
                let res = match m.posix.win_files.get(idx).and_then(|s| s.as_ref()).and_then(|e| e.file.as_ref()) {
                    Some(f) => f.seek_read(&mut v, pos).map_err(|e| errno_of(&e)),
                    None => Err(abi::EBADF),
                };
                if let Ok(k) = res {
                    if let Some(WinFd::File { pos: p, .. }) = m.posix.win_fds.get_mut(&fd) {
                        *p = pos.saturating_add(k as u64);
                    }
                }
                res
            }
        };
        if let Ok(k) = r {
            m.bytes_mut(buf, k).copy_from_slice(&v[..k]);
        }
        ret_n(m, r)
    }

    pub fn write(m: &mut M, fd: i32, buf: Ptr, n: u64) -> i64 {
        let v = if n == 0 { Vec::new() } else { m.bytes(buf, n as usize).to_vec() };
        if (fd == 1 || fd == 2) && !m.posix.win_fds.contains_key(&fd) {
            super::super::c::flush_all(m.mem, m.core);
            let r = if fd == 1 {
                let mut o = std::io::stdout().lock();
                o.write_all(&v).and_then(|_| o.flush())
            } else {
                let mut o = std::io::stderr().lock();
                o.write_all(&v).and_then(|_| o.flush())
            };
            return ret_n(m, r.map(|_| v.len()).map_err(|e| errno_of(&e)));
        }
        let Some((idx, pos, writable, append)) = m.posix.win_fds.get(&fd).and_then(|w| match w {
            WinFd::File { idx, pos, writable, append } => Some((*idx, *pos, *writable, *append)),
            _ => None,
        }) else {
            return fail(m, abi::EBADF) as i64;
        };
        if !writable {
            return fail(m, abi::EBADF) as i64;
        }
        let mut at = pos;
        let r = match m.posix.win_files.get(idx).and_then(|s| s.as_ref()).and_then(|e| e.file.as_ref()) {
            Some(f) => {
                if append {
                    if let Ok(md) = f.metadata() {
                        at = md.len();
                    }
                }
                f.seek_write(&v, at).map_err(|e| errno_of(&e))
            }
            None => Err(abi::EBADF),
        };
        if let Ok(k) = r {
            if let Some(WinFd::File { pos: p, .. }) = m.posix.win_fds.get_mut(&fd) {
                *p = at.saturating_add(k as u64);
            }
            sync_maps(m, fd, at as i64, &v[..k]);
        }
        ret_n(m, r)
    }

    pub fn pread_raw(m: &Core, fd: i32, buf: &mut [u8], off: u64) -> Result<usize, i32> {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::Urandom) => {
                fill_urandom(buf);
                Ok(buf.len())
            }
            Some(WinFd::Dir { .. }) => Err(abi::EISDIR),
            Some(WinFd::File { idx, .. }) => match m.posix.win_files.get(*idx).and_then(|s| s.as_ref()).and_then(|e| e.file.as_ref()) {
                Some(f) => f.seek_read(buf, off).map_err(|e| errno_of(&e)),
                None => Err(abi::EBADF),
            },
            None => Err(abi::EBADF),
        }
    }

    pub fn pread64(m: &mut M, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
        let mut v = vec![0u8; n as usize];
        let r = if off < 0 { Err(abi::EINVAL) } else { pread_raw(m, fd, &mut v, off as u64) };
        if let Ok(k) = r {
            m.bytes_mut(buf, k).copy_from_slice(&v[..k]);
        }
        ret_n(m, r)
    }

    pub fn pwrite64(m: &mut M, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
        if off < 0 {
            return fail(m, abi::EINVAL) as i64;
        }
        let v = if n == 0 { Vec::new() } else { m.bytes(buf, n as usize).to_vec() };
        let Some((idx, writable)) = (match m.posix.win_fds.get(&fd) {
            Some(WinFd::File { idx, writable, .. }) => Some((*idx, *writable)),
            _ => None,
        }) else {
            return fail(m, abi::EBADF) as i64;
        };
        if !writable {
            return fail(m, abi::EBADF) as i64;
        }
        let r = match m.posix.win_files.get(idx).and_then(|s| s.as_ref()).and_then(|e| e.file.as_ref()) {
            Some(f) => f.seek_write(&v, off as u64).map_err(|e| errno_of(&e)),
            None => Err(abi::EBADF),
        };
        if let Ok(k) = r {
            sync_maps(m, fd, off, &v[..k]);
        }
        ret_n(m, r)
    }

    pub fn fstat64(m: &mut M, fd: i32, st: Ptr) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::File { idx, .. }) => {
                let Some(e) = m.posix.win_files.get(*idx).and_then(|s| s.as_ref()) else {
                    return fail(m, abi::EBADF);
                };
                let Some(ref f) = e.file else { return fail(m, abi::EBADF) };
                match f.metadata() {
                    Ok(md) => {
                        let b = stat_bytes_win(e.dev, e.ino, &md);
                        m.bytes_mut(st, STAT_SIZE).copy_from_slice(&b);
                        0
                    }
                    Err(err) => fail(m, errno_of(&err)),
                }
            }
            Some(WinFd::Dir { path, dev, ino }) => {
                if path == Path::new(r"\") {
                    m.bytes_mut(st, STAT_SIZE).copy_from_slice(&stat_bytes_vroot());
                    return 0;
                }
                match std::fs::metadata(path) {
                    Ok(md) => {
                        let b = stat_bytes_win(*dev, *ino, &md);
                        m.bytes_mut(st, STAT_SIZE).copy_from_slice(&b);
                        0
                    }
                    Err(err) => fail(m, errno_of(&err)),
                }
            }
            Some(WinFd::Urandom) => {
                let mut b = [0u8; STAT_SIZE];
                b[24..28].copy_from_slice(&0o020666u32.to_le_bytes()); // S_IFCHR | 0666
                m.bytes_mut(st, STAT_SIZE).copy_from_slice(&b);
                0
            }
            None => fail(m, abi::EBADF),
        }
    }

    fn stat_path(m: &mut M, p: Ptr, st: Ptr, follow: bool) -> i32 {
        let b = path(m, p);
        let host = match to_host_path(&b) {
            WinPath::VirtualRoot => {
                m.bytes_mut(st, STAT_SIZE).copy_from_slice(&stat_bytes_vroot());
                return 0;
            }
            WinPath::Urandom => {
                let mut buf = [0u8; STAT_SIZE];
                buf[24..28].copy_from_slice(&0o020666u32.to_le_bytes());
                m.bytes_mut(st, STAT_SIZE).copy_from_slice(&buf);
                return 0;
            }
            WinPath::Host(h) => h,
        };
        let r = if follow { std::fs::metadata(&host) } else { std::fs::symlink_metadata(&host) };
        match r {
            Ok(md) => {
                let key = canonical_key(&host);
                let ino = alloc_inode(m, &key);
                let buf = stat_bytes_win(1, ino, &md);
                m.bytes_mut(st, STAT_SIZE).copy_from_slice(&buf);
                0
            }
            Err(e) => fail(m, errno_of(&e)),
        }
    }

    pub fn stat64(m: &mut M, p: Ptr, st: Ptr) -> i32 {
        stat_path(m, p, st, true)
    }

    pub fn lstat64(m: &mut M, p: Ptr, st: Ptr) -> i32 {
        stat_path(m, p, st, false)
    }

    pub fn ftruncate64(m: &mut M, fd: i32, n: i64) -> i32 {
        if n < 0 {
            return fail(m, abi::EINVAL);
        }
        let Some((idx, writable)) = (match m.posix.win_fds.get(&fd) {
            Some(WinFd::File { idx, writable, .. }) => Some((*idx, *writable)),
            _ => None,
        }) else {
            return fail(m, abi::EBADF);
        };
        if !writable {
            return fail(m, abi::EBADF);
        }
        let r = match m.posix.win_files.get(idx).and_then(|s| s.as_ref()).and_then(|e| e.file.as_ref()) {
            Some(f) => f.set_len(n as u64).map_err(|e| errno_of(&e)),
            None => Err(abi::EBADF),
        };
        ret0(m, r)
    }

    pub fn fsync(m: &mut M, fd: i32) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::Dir { .. } | WinFd::Urandom) => 0,
            Some(WinFd::File { idx, .. }) => {
                let r = match m.posix.win_files.get(*idx).and_then(|s| s.as_ref()).and_then(|e| e.file.as_ref()) {
                    Some(f) => f.sync_all().map_err(|e| errno_of(&e)),
                    None => Err(abi::EBADF),
                };
                ret0(m, r)
            }
            None => fail(m, abi::EBADF),
        }
    }

    pub fn fdatasync(m: &mut M, fd: i32) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::Dir { .. } | WinFd::Urandom) => 0,
            Some(WinFd::File { idx, .. }) => {
                let r = match m.posix.win_files.get(*idx).and_then(|s| s.as_ref()).and_then(|e| e.file.as_ref()) {
                    Some(f) => f.sync_data().map_err(|e| errno_of(&e)),
                    None => Err(abi::EBADF),
                };
                ret0(m, r)
            }
            None => fail(m, abi::EBADF),
        }
    }

    pub fn fchmod(m: &mut M, fd: i32, mode: u32) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::File { idx, .. }) => {
                let Some(e) = m.posix.win_files.get(*idx).and_then(|s| s.as_ref()) else {
                    return fail(m, abi::EBADF);
                };
                let Some(ref f) = e.file else { return fail(m, abi::EBADF) };
                let r = f.metadata().and_then(|md| {
                    let mut perm = md.permissions();
                    perm.set_readonly((mode & 0o222) == 0);
                    f.set_permissions(perm)
                });
                ret_io(m, r)
            }
            Some(WinFd::Dir { .. } | WinFd::Urandom) => 0,
            None => fail(m, abi::EBADF),
        }
    }

    pub fn fchown(_m: &mut M, _fd: i32, _u: u32, _g: u32) -> i32 {
        0
    }

    pub fn fcntl64(m: &mut M, fd: i32, cmd: i32, va: Ptr) -> i32 {
        use std::sync::Arc;
        let lock_len_of = |len: i64| -> usize { if len == 0 { 1usize << 40 } else { len as usize } };
        let acquire_guard = |f: &Arc<File>, write: bool, start: i64, end: i64, blocking: bool| {
            let mode = if write { file_guard::Lock::Exclusive } else { file_guard::Lock::Shared };
            let l = if end == i64::MAX { 1usize << 40 } else { (end - start) as usize };
            if blocking {
                file_guard::lock(Arc::clone(f), mode, start as usize, l)
            } else {
                file_guard::try_lock(Arc::clone(f), mode, start as usize, l)
            }
        };
        match cmd {
            abi::F_GETLK | abi::F_SETLK | abi::F_SETLKW => {
                let p: Ptr = m.ld(va);
                let ty = m.ld::<i16>(p) as i32;
                let start: i64 = m.ld(p.add(8));
                let len: i64 = m.ld(p.add(16));
                if start < 0 || len < 0 {
                    return fail(m, abi::EINVAL);
                }
                let end = if len == 0 { i64::MAX } else { start.saturating_add(len) };
                let Some(idx) = (match m.posix.win_fds.get(&fd) {
                    Some(WinFd::File { idx, .. }) => Some(*idx),
                    _ => None,
                }) else {
                    return fail(m, abi::EBADF);
                };
                if cmd == abi::F_GETLK {
                    if ty != abi::F_RDLCK && ty != abi::F_WRLCK {
                        return fail(m, abi::EINVAL);
                    }
                    let (self_blocks, probe_path) = match m.posix.win_files.get(idx).and_then(|s| s.as_ref()) {
                        Some(e) => {
                            let covered = e
                                .guards
                                .iter()
                                .any(|(gs, ge, gw, _)| *gs < end && *ge > start && (*gw || ty == abi::F_RDLCK));
                            (covered, e.path.clone())
                        }
                        None => return fail(m, abi::EBADF),
                    };
                    if self_blocks {
                        m.st(p, abi::F_UNLCK as i16);
                        return 0;
                    }
                    let probe = std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .share_mode(FILE_SHARE_ALL)
                        .open(&probe_path)
                        .or_else(|_| {
                            std::fs::OpenOptions::new()
                                .read(true)
                                .share_mode(FILE_SHARE_ALL)
                                .open(&probe_path)
                        });
                    let probe = match probe {
                        Ok(f) => f,
                        Err(e) => return fail(m, errno_of(&e)),
                    };
                    let want = if ty == abi::F_RDLCK {
                        file_guard::Lock::Shared
                    } else {
                        file_guard::Lock::Exclusive
                    };
                    let l = lock_len_of(len);
                    match file_guard::try_lock(&probe, want, start as usize, l) {
                        Ok(g) => {
                            drop(g);
                            m.st(p, abi::F_UNLCK as i16);
                        }
                        Err(e) if abi::errno_from_io(&e) == abi::EAGAIN => {
                            m.st(p, abi::F_WRLCK as i16);
                            m.st(p.add(24), 0i32);
                        }
                        Err(e) => return fail(m, errno_of(&e)),
                    }
                    return 0;
                }
                let blocking = cmd == abi::F_SETLKW;
                let Some(Some(entry)) = m.posix.win_files.get_mut(idx) else {
                    return fail(m, abi::EBADF);
                };
                let Some(ref f) = entry.file else {
                    return fail(m, abi::EBADF);
                };
                let f = Arc::clone(f);
                match ty {
                    abi::F_UNLCK => {
                        let old = std::mem::take(&mut entry.guards);
                        let mut detached = Vec::new();
                        for g in old {
                            if g.0 < end && g.1 > start {
                                detached.push((g.0, g.1, g.2));
                            } else {
                                entry.guards.push(g);
                            }
                        }
                        // Drop detached guards before re-acquiring any trimmed remnants.
                        for (gs, ge, gw) in detached {
                            if gs < start {
                                if let Ok(ng) = acquire_guard(&f, gw, gs, start, false) {
                                    entry.guards.push((gs, start, gw, ng));
                                }
                            }
                            if ge > end {
                                if let Ok(ng) = acquire_guard(&f, gw, end, ge, false) {
                                    entry.guards.push((end, ge, gw, ng));
                                }
                            }
                        }
                        0
                    }
                    abi::F_RDLCK | abi::F_WRLCK => {
                        let want_write = ty == abi::F_WRLCK;
                        if entry
                            .guards
                            .iter()
                            .any(|(gs, ge, gw, _)| *gs <= start && *ge >= end && *gw == want_write)
                        {
                            return 0;
                        }
                        let old = std::mem::take(&mut entry.guards);
                        let mut detached = Vec::new();
                        for g in old {
                            if g.0 < end && g.1 > start {
                                detached.push((g.0, g.1, g.2));
                            } else {
                                entry.guards.push(g);
                            }
                        }
                        // Win32 LockFileEx fails if overlapping ranges are locked twice on the same handle;
                        // release detached overlapping guards (already dropped above) before acquiring.
                        match acquire_guard(&f, want_write, start, end, blocking) {
                            Ok(ng) => {
                                entry.guards.push((start, end, want_write, ng));
                                for (gs, ge, gw) in detached {
                                    if gs < start {
                                        if let Ok(rg) = acquire_guard(&f, gw, gs, start, false) {
                                            entry.guards.push((gs, start, gw, rg));
                                        }
                                    }
                                    if ge > end {
                                        if let Ok(rg) = acquire_guard(&f, gw, end, ge, false) {
                                            entry.guards.push((end, ge, gw, rg));
                                        }
                                    }
                                }
                                0
                            }
                            Err(e) => {
                                let code = abi::errno_from_io(&e);
                                for (gs, ge, gw) in detached {
                                    if let Ok(rg) = acquire_guard(&f, gw, gs, ge, false) {
                                        entry.guards.push((gs, ge, gw, rg));
                                    }
                                }
                                fail(m, code)
                            }
                        }
                    }
                    _ => fail(m, abi::EINVAL),
                }
            }
            abi::F_GETFL => match m.posix.win_fds.get(&fd) {
                Some(WinFd::File { writable, append, .. }) => {
                    let mut fl = if *writable { abi::O_RDWR } else { abi::O_RDONLY };
                    if *append {
                        fl |= abi::O_APPEND;
                    }
                    fl
                }
                Some(WinFd::Dir { .. } | WinFd::Urandom) => abi::O_RDONLY,
                None => fail(m, abi::EBADF),
            },
            abi::F_GETFD => {
                if m.posix.win_fds.contains_key(&fd) || (0..=2).contains(&fd) {
                    abi::FD_CLOEXEC
                } else {
                    fail(m, abi::EBADF)
                }
            }
            abi::F_SETFD => {
                if m.posix.win_fds.contains_key(&fd) || (0..=2).contains(&fd) {
                    0
                } else {
                    fail(m, abi::EBADF)
                }
            }
            _ => fail(m, abi::EINVAL),
        }
    }

    pub fn unlink(m: &mut M, p: Ptr) -> i32 {
        let b = path(m, p);
        let host = match to_host_path(&b) {
            WinPath::Host(h) => h,
            WinPath::VirtualRoot => return fail(m, abi::EISDIR),
            WinPath::Urandom => return fail(m, abi::EACCES),
        };
        let key = canonical_key(&host);
        let open_idx = find_open_by_key(m, &key);
        if open_idx.is_none() {
            match std::fs::remove_file(&host) {
                Ok(()) => return 0,
                Err(e) => {
                    // If missing, return ENOENT immediately; if sharing violation (another handle),
                    // fall through to rename-aside so recreating `-journal`/`-wal` does not hit DELETE_PENDING.
                    let raw = e.raw_os_error();
                    if raw != Some(5) && raw != Some(32) && raw != Some(33) {
                        return fail(m, errno_of(&e));
                    }
                }
            }
        }
        // Rename the open file out of the way in the same directory so Windows
        // STATUS_DELETE_PENDING never blocks recreating the same filename.
        match std::fs::metadata(&host) {
            Ok(md) if md.is_dir() => return fail(m, abi::EISDIR),
            Ok(_) => {}
            Err(e) => return fail(m, errno_of(&e)),
        }
        m.posix.win_unlink_seq = m.posix.win_unlink_seq.wrapping_add(1);
        let seq = m.posix.win_unlink_seq;
        let name = host.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        let trash = host.with_file_name(format!(".{name}.oxdel.{}.{seq}", std::process::id()));
        if let Err(e) = std::fs::rename(&host, &trash) {
            return fail(m, errno_of(&e));
        }
        if std::fs::remove_file(&trash).is_err() {
            if let Some(idx) = open_idx {
                if let Some(Some(entry)) = m.posix.win_files.get_mut(idx) {
                    entry.pending_unlink.push(trash);
                }
            }
        }
        0
    }

    pub fn access(m: &mut M, p: Ptr, mode: i32) -> i32 {
        let b = path(m, p);
        let host = match to_host_path(&b) {
            WinPath::VirtualRoot => return 0,
            WinPath::Urandom => return if mode & abi::W_OK != 0 { fail(m, abi::EACCES) } else { 0 },
            WinPath::Host(h) => h,
        };
        match std::fs::metadata(&host) {
            Ok(md) => {
                if mode & abi::W_OK != 0 && md.permissions().readonly() && !md.is_dir() {
                    fail(m, abi::EACCES)
                } else {
                    0
                }
            }
            Err(e) => fail(m, errno_of(&e)),
        }
    }

    pub fn mkdir(m: &mut M, p: Ptr, _mode: u32) -> i32 {
        let b = path(m, p);
        let WinPath::Host(host) = to_host_path(&b) else {
            return fail(m, abi::EEXIST);
        };
        ret_io(m, std::fs::create_dir(host))
    }

    pub fn rmdir(m: &mut M, p: Ptr) -> i32 {
        let b = path(m, p);
        let WinPath::Host(host) = to_host_path(&b) else {
            return fail(m, abi::EACCES);
        };
        ret_io(m, std::fs::remove_dir(host))
    }

    pub fn utimes(m: &mut M, p: Ptr, t: Ptr) -> i32 {
        let b = path(m, p);
        let WinPath::Host(host) = to_host_path(&b) else {
            return 0;
        };
        let tv_to_sys = |s: i64, us: i64| -> std::time::SystemTime {
            if s >= 0 {
                std::time::UNIX_EPOCH + std::time::Duration::new(s as u64, (us.max(0) as u32) * 1000)
            } else {
                std::time::UNIX_EPOCH - std::time::Duration::from_secs((-s) as u64)
            }
        };
        let (a, w) = if t.is_null() {
            let now = std::time::SystemTime::now();
            (now, now)
        } else {
            (tv_to_sys(m.ld(t), m.ld(t.add(8))), tv_to_sys(m.ld(t.add(16)), m.ld(t.add(24))))
        };
        let f = match std::fs::OpenOptions::new().write(true).share_mode(FILE_SHARE_ALL).open(&host) {
            Ok(f) => f,
            Err(e) => return fail(m, errno_of(&e)),
        };
        let times = std::fs::FileTimes::new().set_accessed(a).set_modified(w);
        ret_io(m, f.set_times(times))
    }

    pub fn readlink(m: &mut M, p: Ptr, buf: Ptr, n: u64) -> i64 {
        let b = path(m, p);
        let WinPath::Host(host) = to_host_path(&b) else {
            return fail(m, abi::EINVAL) as i64;
        };
        match std::fs::read_link(host) {
            Ok(v) => {
                let bytes = from_host_path(&v);
                let k = bytes.len().min(n as usize);
                m.bytes_mut(buf, k).copy_from_slice(&bytes[..k]);
                k as i64
            }
            Err(e) => fail(m, errno_of(&e)) as i64,
        }
    }

    pub fn opendir(m: &mut M, p: Ptr) -> Ptr {
        let b = path(m, p);
        let WinPath::Host(host) = to_host_path(&b) else {
            m.set_errno(abi::ENOENT);
            return Ptr::NULL;
        };
        match std::fs::read_dir(host) {
            Ok(rd) => {
                let d = m.block(4, Kind::File);
                let ent = m.block(280, Kind::Global);
                let i = match m.posix.dirs.iter().position(|x| x.is_none()) {
                    Some(idx) => {
                        m.posix.dirs[idx] = Some((rd, ent));
                        idx as u32
                    }
                    None => {
                        let idx = m.posix.dirs.len() as u32;
                        m.posix.dirs.push(Some((rd, ent)));
                        idx
                    }
                };
                m.st(d, i);
                d
            }
            Err(e) => {
                m.set_errno(errno_of(&e));
                Ptr::NULL
            }
        }
    }

    pub fn readdir64(m: &mut M, d: Ptr) -> Ptr {
        let i = m.ld::<u32>(d) as usize;
        let (next, ent) = match &mut m.posix.dirs[i] {
            Some((rd, ent)) => (rd.next(), *ent),
            None => panic!("readdir of a closed DIR*"),
        };
        match next {
            Some(Ok(e)) => {
                let name = os_str_to_bytes(&e.file_name());
                let key = canonical_key(&e.path());
                let ino = alloc_inode(m, &key);
                let mut b = vec![0u8; 280];
                b[..8].copy_from_slice(&ino.to_le_bytes());
                b[16..18].copy_from_slice(&280u16.to_le_bytes());
                b[18] = match e.file_type() {
                    Ok(t) if t.is_dir() => 4,
                    Ok(t) if t.is_symlink() => 10,
                    Ok(t) if t.is_file() => 8,
                    _ => 0,
                };
                let n = name.len().min(255);
                b[19..19 + n].copy_from_slice(&name[..n]);
                m.bytes_mut(ent, 280).copy_from_slice(&b);
                ent
            }
            _ => Ptr::NULL,
        }
    }

    pub fn geteuid(_m: &mut M) -> u32 {
        1000
    }

    pub fn sysconf(m: &mut M, n: i32) -> i64 {
        match n {
            abi::_SC_PAGESIZE => 4096,
            abi::_SC_NPROCESSORS_ONLN | abi::_SC_NPROCESSORS_CONF => {
                std::thread::available_parallelism().map_or(1, |k| k.get()) as i64
            }
            _ => fail(m, abi::EINVAL) as i64,
        }
    }

    pub fn dlopen_exists(name: &[u8]) -> bool {
        if !(name.contains(&b'/') || name.contains(&b'\\')) {
            return false;
        }
        match to_host_path(name) {
            WinPath::Host(h) => std::fs::metadata(&h).is_ok(),
            _ => false,
        }
    }
}

// =========================================================================
// Public POSIX interface dispatching to `plat`
// =========================================================================

fn file_id(m: &Core, fd: i32) -> Option<(u64, u64)> {
    plat::file_id(m, fd)
}

pub fn open64(mem: &mut [u8], m: &mut Core, p: Ptr, flags: i32, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if m.is_dead() {
        return fail(m, abi::EIO);
    }
    let fd = plat::open64(m, p, flags, va);
    if fd >= 0 && m.cstr(p).ends_with(SCRATCH) {
        m.posix.scratch_fds.insert(fd);
    }
    fd
}
pub fn open(mem: &mut [u8], m: &mut Core, p: Ptr, flags: i32, va: Ptr) -> i32 {
    open64(mem, m, p, flags, va)
}
pub fn close(mem: &mut [u8], m: &mut Core, fd: i32) -> i32 {
    m.posix.scratch_fds.remove(&fd);
    let m = &mut M { mem, core: m };
    plat::close(m, fd)
}
pub fn read(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64) -> i64 {
    let m = &mut M { mem, core: m };
    plat::read(m, fd, buf, n)
}
pub fn write(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64) -> i64 {
    let m = &mut M { mem, core: m };
    plat::write(m, fd, buf, n)
}
pub fn pread64(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
    let m = &mut M { mem, core: m };
    plat::pread64(m, fd, buf, n, off)
}
pub fn pwrite64(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
    let m = &mut M { mem, core: m };
    plat::pwrite64(m, fd, buf, n, off)
}
pub fn fstat64(mem: &mut [u8], m: &mut Core, fd: i32, st: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::fstat64(m, fd, st)
}
pub fn stat64(mem: &mut [u8], m: &mut Core, p: Ptr, st: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::stat64(m, p, st)
}
pub fn lstat64(mem: &mut [u8], m: &mut Core, p: Ptr, st: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::lstat64(m, p, st)
}
pub fn fstat(mem: &mut [u8], m: &mut Core, fd: i32, st: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::fstat64(m, fd, st)
}
pub fn stat(mem: &mut [u8], m: &mut Core, p: Ptr, st: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::stat64(m, p, st)
}
pub fn lstat(mem: &mut [u8], m: &mut Core, p: Ptr, st: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::lstat64(m, p, st)
}
pub fn ftruncate64(mem: &mut [u8], m: &mut Core, fd: i32, n: i64) -> i32 {
    let m = &mut M { mem, core: m };
    plat::ftruncate64(m, fd, n)
}
pub fn ftruncate(mem: &mut [u8], m: &mut Core, fd: i32, n: i64) -> i32 {
    let m = &mut M { mem, core: m };
    plat::ftruncate64(m, fd, n)
}
pub fn fsync(mem: &mut [u8], m: &mut Core, fd: i32) -> i32 {
    let m = &mut M { mem, core: m };
    plat::fsync(m, fd)
}
pub fn fdatasync(mem: &mut [u8], m: &mut Core, fd: i32) -> i32 {
    let m = &mut M { mem, core: m };
    plat::fdatasync(m, fd)
}
pub fn fchmod(mem: &mut [u8], m: &mut Core, fd: i32, mode: u32) -> i32 {
    let m = &mut M { mem, core: m };
    plat::fchmod(m, fd, mode)
}
pub fn fchown(mem: &mut [u8], m: &mut Core, fd: i32, u: u32, g: u32) -> i32 {
    let m = &mut M { mem, core: m };
    plat::fchown(m, fd, u, g)
}
pub fn fcntl64(mem: &mut [u8], m: &mut Core, fd: i32, cmd: i32, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    locks(m, fd, cmd, va)
}
pub fn fcntl(mem: &mut [u8], m: &mut Core, fd: i32, cmd: i32, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    locks(m, fd, cmd, va)
}
/// fcntl. An instance's descriptors of a file share its locks, as a
/// process's do, with two rules of its own:
///
/// - A lock asked for through a read-only descriptor never takes away what
///   the instance has locked for writing through another one: a program
///   that keeps a file for itself (SQLite's unix-excl) keeps it while it
///   also reads the file through a read-only descriptor, which has locks of
///   its own there (D50).
/// - The locks of a file with a shared map are `own_file`'s.
fn locks(m: &mut M, fd: i32, cmd: i32, va: Ptr) -> i32 {
    if !matches!(cmd, abi::F_GETLK | abi::F_SETLK | abi::F_SETLKW) {
        return plat::fcntl64(m, fd, cmd, va);
    }
    let p: Ptr = m.ld(va);
    let (ty, whence) = (m.ld::<i16>(p) as i32, m.ld::<i16>(p.add(2)) as i32);
    let (start, len): (i64, i64) = (m.ld(p.add(8)), m.ld(p.add(16)));
    let key = plat::lock_key(m, fd).filter(|_| whence == abi::SEEK_SET && start >= 0 && len >= 0);
    let Some(key) = key else { return plat::fcntl64(m, fd, cmd, va) };
    let end = if len == 0 { i64::MAX } else { start.saturating_add(len) };
    let set = cmd != abi::F_GETLK;
    let read_only = plat::is_read_only(m, fd);
    if set && read_only && ty == abi::F_WRLCK {
        return fail(m, abi::EBADF);
    }
    let r = match m.posix.holds.get(&key) {
        Some(h) if h.shared_map == SharedMap::Owned => {
            if !set {
                m.st(p, abi::F_UNLCK as i16);
            }
            return 0;
        }
        Some(h) if h.shared_map == SharedMap::Refused && set && ty != abi::F_UNLCK => {
            if own_file(m, fd, key) != SharedMap::Owned {
                return fail(m, abi::EAGAIN);
            }
            0
        }
        Some(h) if set && read_only && h.ranges.iter().any(|&(s, e, write)| write && s < end && e > start) => return 0,
        _ => plat::fcntl64(m, fd, cmd, va),
    };
    // Where a file is only locked whole, an instance that has a scratch file for
    // itself (`own_file`) is not seen to say by a read lock that it uses it.
    // So it is said here as Linux has it: the file is in use, not being made
    // (SQLite waits ten seconds for the one, and is busy at once for the
    // other), and another one may say so too. It gets nothing by that: every
    // lock it asks for then is refused until it has the file for itself.
    let r = if !cfg!(target_os = "linux") && m.posix.scratch_fds.contains(&fd) {
        let e = m.errno();
        if !set && r != -1 && m.ld::<i16>(p) as i32 == abi::F_WRLCK {
            m.st(p, abi::F_RDLCK as i16);
            r
        } else if set && r == -1 && ty == abi::F_RDLCK && m.ld::<i32>(e) == abi::EAGAIN {
            m.posix.holds.entry(key).or_default().shared_map = SharedMap::Refused;
            0
        } else {
            r
        }
    } else {
        r
    };
    if r != -1 && set {
        let h = m.posix.holds.entry(key).or_default();
        let old = std::mem::take(&mut h.ranges);
        let rest = |(s, e, w): (i64, i64, bool)| [(s, e.min(start), w), (s.max(end), e, w)];
        h.ranges.extend(old.into_iter().flat_map(rest).filter(|(s, e, _)| s < e));
        if ty != abi::F_UNLCK {
            h.ranges.push((start, end, ty == abi::F_WRLCK));
        }
    }
    r
}

/// Takes fd's file for the instance, which has a shared map of it: no memory
/// is shared with another process (D50), so the map is right only while
/// nobody else uses the file. All of it is locked for writing until it is
/// closed, except what the program has locked for reading, which stays a
/// read lock, to tell others that the file is in use. Where another one has
/// a lock on the file, the instance gives up its read locks (two instances
/// that wait for each other would never end) and each lock it asks for tries
/// again: a program that takes a lock before it uses the memory waits as for
/// any lock.
///
/// The memory is not written to the file, whose mapped bytes become zero
/// here, as in the map: they would grow stale. So only a scratch file is
/// mapped this way (`SCRATCH`), and only one the program has a lock on.
fn own_file(m: &mut M, fd: i32, key: (u64, u64)) -> SharedMap {
    let hold = m.posix.holds.entry(key).or_default();
    let (was, ranges) = (hold.shared_map, hold.ranges.clone());
    if was == SharedMap::Owned || plat::is_read_only(m, fd) || was == SharedMap::None && ranges.is_empty() {
        return was;
    }
    // (fcntl's argument, in the program's memory: a pointer to a struct flock)
    let va = m.try_block(8 + FLOCK_SIZE, Kind::Map);
    if va.is_null() {
        return was;
    }
    let p = va.add(8);
    let mut set = |m: &mut M, ty: i32, start: i64, len: i64| {
        m.bytes_mut(p, FLOCK_SIZE).fill(0);
        m.st(va, p);
        m.st(p, ty as i16);
        m.st(p.add(2), abi::SEEK_SET as i16);
        m.st(p.add(8), start);
        m.st(p.add(16), len);
        plat::fcntl64(m, fd, abi::F_SETLK, va)
    };
    let read = ranges.into_iter().filter(|r| !r.2).map(|(start, end, _)| (start, if end == i64::MAX { 0 } else { end - start }));
    let now = if set(m, abi::F_WRLCK, 0, 0) != -1 {
        // (elsewhere a part of a lock cannot become a read lock at once, and
        // a read lock is not told from a write lock)
        #[cfg(target_os = "linux")]
        for (start, len) in read {
            set(m, abi::F_RDLCK, start, len);
        }
        SharedMap::Owned
    } else {
        let e = m.errno();
        if matches!(m.ld::<i32>(e), abi::EAGAIN | abi::EACCES) {
            for (start, len) in read {
                set(m, abi::F_UNLCK, start, len);
            }
            SharedMap::Refused
        } else {
            was
        }
    };
    m.release(va);
    m.posix.holds.entry(key).or_default().shared_map = now;
    if now == SharedMap::Owned {
        let maps: Vec<(Ptr, usize, i64)> =
            m.posix.maps.iter().filter(|e| e.shared && e.id == key).map(|e| (e.at, e.len, e.off)).collect();
        for (at, len, off) in maps {
            m.bytes_mut(at, len).fill(0);
            plat::pwrite64(m, fd, at, len as u64, off);
        }
    }
    now
}

pub fn unlink(mem: &mut [u8], m: &mut Core, p: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if m.is_dead() {
        return fail(m, abi::EIO);
    }
    plat::unlink(m, p)
}
pub fn access(mem: &mut [u8], m: &mut Core, p: Ptr, mode: i32) -> i32 {
    let m = &mut M { mem, core: m };
    plat::access(m, p, mode)
}
pub fn mkdir(mem: &mut [u8], m: &mut Core, p: Ptr, mode: u32) -> i32 {
    let m = &mut M { mem, core: m };
    plat::mkdir(m, p, mode)
}
pub fn rmdir(mem: &mut [u8], m: &mut Core, p: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::rmdir(m, p)
}
pub fn utimes(mem: &mut [u8], m: &mut Core, p: Ptr, t: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::utimes(m, p, t)
}
pub fn readlink(mem: &mut [u8], m: &mut Core, p: Ptr, buf: Ptr, n: u64) -> i64 {
    let m = &mut M { mem, core: m };
    plat::readlink(m, p, buf, n)
}
pub fn getcwd(mem: &mut [u8], m: &mut Core, buf: Ptr, n: u64) -> Ptr {
    let m = &mut M { mem, core: m };
    match std::env::current_dir() {
        Ok(d) => {
            let mut v = from_host_path(&d);
            if v.len() as u64 >= n {
                m.set_errno(abi::ERANGE);
                return Ptr::NULL;
            }
            v.push(0);
            m.bytes_mut(buf, v.len()).copy_from_slice(&v);
            buf
        }
        Err(e) => {
            m.set_errno(errno_of(&e));
            Ptr::NULL
        }
    }
}
pub fn opendir(mem: &mut [u8], m: &mut Core, p: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    plat::opendir(m, p)
}
pub fn readdir64(mem: &mut [u8], m: &mut Core, d: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    plat::readdir64(m, d)
}
pub fn readdir(mem: &mut [u8], m: &mut Core, d: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    plat::readdir64(m, d)
}
pub fn closedir(mem: &mut [u8], m: &mut Core, d: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let i = m.ld::<u32>(d) as usize;
    let Some((_, ent)) = m.posix.dirs.get_mut(i).and_then(Option::take) else {
        panic!("closedir of a closed DIR*");
    };
    m.release(ent);
    m.release(d);
    0
}

// ---- processes and the environment

pub fn getpid(_mem: &mut [u8], _m: &mut Core) -> i32 {
    std::process::id() as i32
}
pub fn geteuid(mem: &mut [u8], m: &mut Core) -> u32 {
    let m = &mut M { mem, core: m };
    plat::geteuid(m)
}
pub fn sysconf(mem: &mut [u8], m: &mut Core, n: i32) -> i64 {
    let m = &mut M { mem, core: m };
    plat::sysconf(m, n)
}
pub fn gettimeofday(mem: &mut [u8], m: &mut Core, tv: Ptr, _tz: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    if !tv.is_null() {
        m.st(tv, now.as_secs() as i64);
        m.st(tv.add(8), now.subsec_micros() as i64);
    }
    0
}
pub fn nanosleep(mem: &mut [u8], m: &mut Core, req: Ptr, _rem: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let (s, ns): (i64, i64) = (m.ld(req), m.ld(req.add(8)));
    if s < 0 || !(0..1_000_000_000).contains(&ns) {
        return fail(m, abi::EINVAL);
    }
    std::thread::sleep(std::time::Duration::new(s as u64, ns as u32));
    0
}
pub fn usleep(_mem: &mut [u8], _m: &mut Core, us: u32) -> i32 {
    std::thread::sleep(std::time::Duration::from_micros(us as u64));
    0
}
pub fn sleep(_mem: &mut [u8], _m: &mut Core, s: u32) -> u32 {
    std::thread::sleep(std::time::Duration::from_secs(s as u64));
    0
}

/// localtime: a struct tm (56 bytes) the C library keeps.
pub fn localtime(mem: &mut [u8], m: &mut Core, t: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let secs: i64 = m.ld(t);
    let Some((f, gmtoff, zone)) = local_fields(m, secs) else {
        m.set_errno(abi::EOVERFLOW);
        return Ptr::NULL;
    };
    if m.posix.tm.is_null() {
        m.posix.tm = m.block(56, Kind::Global);
    }
    if m.posix.tm_zone.is_null() || m.posix.tm_zone_bytes != zone {
        if !m.posix.tm_zone.is_null() {
            let old = m.posix.tm_zone;
            m.free(old);
        }
        m.posix.tm_zone = m.new_cstr(&zone);
        m.posix.tm_zone_bytes = zone;
    }
    let tm = m.posix.tm;
    for (i, v) in f.iter().enumerate() {
        m.st(tm.add(4 * i as i64), *v);
    }
    m.st(tm.add(40), gmtoff);
    let z = m.posix.tm_zone;
    m.st(tm.add(48), z);
    tm
}
pub fn localtime_r(mem: &mut [u8], m: &mut Core, t: Ptr, out: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    let p = localtime(m.mem, m.core, t);
    if p.is_null() {
        return p;
    }
    m.memcpy(out, p, 56);
    out
}
/// The time zone of localtime.
struct Zone {
    /// what TZ (None: not set) was when the zone was read
    of: Option<Vec<u8>>,
    tz: jiff::tz::TimeZone,
    /// for a summer time that TZ names without its dates: the zone of
    /// glibc's file `posixrules`, whose dates it has, and by how many seconds
    /// later than there it starts and ends
    dates: Option<(jiff::tz::TimeZone, i64, i64)>,
}
/// The dates C has for a summer time without any (the United States').
const DATES: &str = ",M3.2.0,M11.1.0";
/// A time in January and one in July: with `DATES`, out of summer time and in it.
const WINTER: jiff::Timestamp = jiff::Timestamp::constant(1_705_276_800, 0);
const SUMMER: jiff::Timestamp = jiff::Timestamp::constant(1_721_001_600, 0);

/// An environment variable as the instance has it.
fn env_var(m: &Core, key: &str) -> Option<Vec<u8>> {
    match m.posix.env.get(key.as_bytes()) {
        Some(v) => v.clone(),
        None => std::env::var_os(key).map(|v| os_str_to_bytes(&v)),
    }
}
/// The time zone file C reads for a name: a path, or a file of the
/// directory TZDIR.
fn zone_file(m: &Core, name: &[u8]) -> Option<jiff::tz::TimeZone> {
    let dir = env_var(m, "TZDIR").filter(|d| !d.is_empty()).unwrap_or_else(|| b"/usr/share/zoneinfo".to_vec());
    #[cfg(unix)]
    let host = |b: &[u8]| Some(std::path::PathBuf::from(bytes_to_os_string(b)));
    // (Windows' own form of a path, or this runtime's, `/C:/...`)
    #[cfg(windows)]
    let host = |b: &[u8]| match to_host_path(b) {
        WinPath::Host(p) => Some(p),
        WinPath::Urandom | WinPath::VirtualRoot => None,
    };
    // (an absolute name replaces the directory)
    let path = host(&dir)?.join(host(name)?);
    let mut data = Vec::new();
    // (zone files have some kB: no more is read of what is none, as /dev/zero)
    File::open(path).ok()?.take(1 << 20).read_to_end(&mut data).ok()?;
    jiff::tz::TimeZone::tzif("", &data).ok()
}
/// The time zone for a value of TZ, as glibc finds it: a zone file, else a
/// POSIX rule, else UTC. (Windows and Android keep their zones in other
/// places, which jiff knows.)
fn read_zone(m: &Core, of: Option<Vec<u8>>) -> Zone {
    use jiff::tz::TimeZone;
    let elsewhere = cfg!(any(windows, target_os = "android"));
    let mut dates = None;
    let tz = match of.as_deref() {
        None if elsewhere => TimeZone::try_system().ok(),
        None => zone_file(m, b"/etc/localtime"),
        Some(v) => {
            let v = v.strip_prefix(b":").unwrap_or(v);
            let rule = std::str::from_utf8(v).unwrap_or("");
            let known = if elsewhere { TimeZone::get(rule).ok() } else { None };
            known.or_else(|| zone_file(m, v)).or_else(|| TimeZone::posix(rule).ok()).or_else(|| {
                let rule = rule.strip_suffix(',').unwrap_or(rule);
                let tz = TimeZone::posix(&format!("{rule}{DATES}")).ok()?;
                dates = zone_file(m, b"posixrules").and_then(|file| {
                    let std = [WINTER, SUMMER].map(|t| file.to_offset_info(t)).into_iter().find(|i| i.dst().is_std())?;
                    // (glibc's own sums, not the same hour of the day as there; its
                    // one fault not taken over: after the file's last change, in
                    // 2037, it has the offsets of the United States)
                    let start = tz.to_offset(WINTER).seconds() - std.offset().seconds();
                    let end = tz.to_offset(SUMMER).seconds();
                    Some((file, start as i64, end as i64))
                });
                Some(tz)
            })
        }
    };
    Zone { of, tz: tz.unwrap_or(TimeZone::UTC), dates }
}
/// The time zone C's localtime would use, read again when TZ changes.
fn time_zone(m: &mut Core) -> &Zone {
    let tz = env_var(m, "TZ");
    let zone = match m.posix.zone.take() {
        Some(z) if z.of == tz => z,
        _ => read_zone(m, tz),
    };
    m.posix.zone.insert(zone)
}
/// localtime's struct tm fields (sec, min, hour, mday, mon, year, wday,
/// yday, isdst), tm_gmtoff and tm_zone's name, as glibc's.
fn local_fields(m: &mut Core, secs: i64) -> Option<([i32; 9], i64, Vec<u8>)> {
    let zone = time_zone(m);
    let ts = jiff::Timestamp::from_second(secs).ok()?;
    let mut at = ts;
    if let Some((file, start, end)) = &zone.dates {
        // (summer time between a start and an end moved by different times)
        let dst = |by| Some(file.to_offset_info(jiff::Timestamp::from_second(secs - by).ok()?).dst().is_dst());
        let (a, b) = (dst(start)?, dst(end)?);
        at = if a && b || (a || b) && start < end { SUMMER } else { WINTER };
    }
    let info = zone.tz.to_offset_info(at);
    let dt = info.offset().to_datetime(ts);
    let f = [
        dt.second() as i32,
        dt.minute() as i32,
        dt.hour() as i32,
        dt.day() as i32,
        dt.month() as i32 - 1,
        dt.year() as i32 - 1900,
        dt.weekday().to_sunday_zero_offset() as i32,
        dt.day_of_year() as i32 - 1,
        info.dst().is_dst() as i32,
    ];
    Some((f, info.offset().seconds() as i64, info.abbreviation().as_bytes().to_vec()))
}
pub fn setenv(mem: &mut [u8], m: &mut Core, k: Ptr, v: Ptr, over: i32) -> i32 {
    let m = &mut M { mem, core: m };
    if k.is_null() {
        m.set_errno(abi::EINVAL);
        return -1;
    }
    let key = path(m, k);
    if key.is_empty() || key.contains(&b'=') {
        m.set_errno(abi::EINVAL);
        return -1;
    }
    let val = path(m, v);
    if over == 0 {
        let present = match m.posix.env.get(&key) {
            Some(Some(_)) => true,
            Some(None) => false,
            None => std::env::var_os(bytes_to_os_string(&key)).is_some(),
        };
        if present {
            return 0;
        }
    }
    if let Some((_, old)) = m.posix.env_ptrs.remove(&key) {
        if !old.is_null() {
            m.free(old);
        }
    }
    m.posix.env.insert(key, Some(val));
    0
}
pub fn unsetenv(mem: &mut [u8], m: &mut Core, k: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if k.is_null() {
        m.set_errno(abi::EINVAL);
        return -1;
    }
    let key = path(m, k);
    if key.is_empty() || key.contains(&b'=') {
        m.set_errno(abi::EINVAL);
        return -1;
    }
    if let Some((_, old)) = m.posix.env_ptrs.remove(&key) {
        if !old.is_null() {
            m.free(old);
        }
    }
    m.posix.env.insert(key, None);
    0
}
pub fn system(mem: &mut [u8], m: &mut Core, cmd: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    super::c::flush_all(m.mem, m.core);
    if cmd.is_null() {
        return 1;
    }
    let raw = m.cstr(cmd).to_vec();
    let mut k = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C");
        c
    } else {
        let mut c = std::process::Command::new("/bin/sh");
        c.arg("-c");
        c
    };
    match k.arg(bytes_to_os_string(&raw)).status() {
        Ok(s) => exit_status_raw(s),
        Err(_) => -1,
    }
}
pub fn atexit(mem: &mut [u8], m: &mut Core, f: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    m.posix.atexit.push(f);
    0
}
/// The functions atexit registered, last first (exit runs them).
pub(super) fn run_atexit(mem: &mut [u8], m: &mut super::Runtime) {
    while let Some(f) = m.posix.atexit.pop() {
        if let Some(call) = m.hooks.void0 {
            call(mem, m, f);
        }
    }
}
/// signal: handlers are not installed (SIG_DFL is returned).
pub fn signal(_mem: &mut [u8], _m: &mut Core, _sig: i32, _h: Ptr) -> Ptr {
    Ptr::NULL
}
pub fn raise(mem: &mut [u8], m: &mut Core, sig: i32) -> i32 {
    let m = &mut M { mem, core: m };
    super::c::flush_all(m.mem, m.core);
    if sig == abi::SIGABRT || sig == abi::SIGSEGV || sig == abi::SIGILL {
        std::process::abort();
    }
    0
}

// ---- threads: one thread

pub fn pthread_mutex_init(_mem: &mut [u8], _m: &mut Core, _mu: Ptr, _a: Ptr) -> i32 {
    0
}
pub fn pthread_mutex_destroy(_mem: &mut [u8], _m: &mut Core, _mu: Ptr) -> i32 {
    0
}
pub fn pthread_mutex_lock(_mem: &mut [u8], _m: &mut Core, _mu: Ptr) -> i32 {
    0
}
pub fn pthread_mutex_trylock(_mem: &mut [u8], _m: &mut Core, _mu: Ptr) -> i32 {
    0
}
pub fn pthread_mutex_unlock(_mem: &mut [u8], _m: &mut Core, _mu: Ptr) -> i32 {
    0
}
pub fn pthread_mutexattr_init(_mem: &mut [u8], _m: &mut Core, _a: Ptr) -> i32 {
    0
}
pub fn pthread_mutexattr_destroy(_mem: &mut [u8], _m: &mut Core, _a: Ptr) -> i32 {
    0
}
pub fn pthread_mutexattr_settype(_mem: &mut [u8], _m: &mut Core, _a: Ptr, _t: i32) -> i32 {
    0
}
/// Declines (EAGAIN): SQLite then runs the task in the calling thread.
pub fn pthread_create(_mem: &mut [u8], _m: &mut Core, _t: Ptr, _a: Ptr, _f: Ptr, _arg: Ptr) -> i32 {
    abi::EAGAIN
}
pub fn pthread_join(_mem: &mut [u8], _m: &mut Core, _t: u64, _r: Ptr) -> i32 {
    abi::ESRCH
}

// ---- dynamic loading: not supported

/// dlopen fails; dlerror then says why as glibc would for a missing file,
/// else that loading is not supported.
pub fn dlopen(mem: &mut [u8], m: &mut Core, p: Ptr, _f: i32) -> Ptr {
    let m = &mut M { mem, core: m };
    let name = if p.is_null() { Vec::new() } else { m.cstr(p).to_vec() };
    let exists = plat::dlopen_exists(&name);
    let mut msg = name.clone();
    if exists || name.is_empty() {
        msg.extend_from_slice(b": dynamic loading is not supported in safe Rust");
    } else {
        msg.extend_from_slice(b": cannot open shared object file: No such file or directory");
    }
    if !m.posix.dlerr_alloc.is_null() {
        let old = m.posix.dlerr_alloc;
        m.posix.dlerr_alloc = Ptr::NULL;
        m.free(old);
    }
    let ptr = m.new_cstr(&msg);
    m.posix.dlerr_alloc = ptr;
    m.posix.dlerr = ptr;
    Ptr::NULL
}
pub fn dlerror(mem: &mut [u8], m: &mut Core) -> Ptr {
    let m = &mut M { mem, core: m };
    std::mem::replace(&mut m.posix.dlerr, Ptr::NULL)
}
pub fn dlsym(_mem: &mut [u8], _m: &mut Core, _h: Ptr, _n: Ptr) -> Ptr {
    Ptr::NULL
}
pub fn dlclose(_mem: &mut [u8], _m: &mut Core, _h: Ptr) -> i32 {
    0
}

// ---- memory maps: copies (MapEntry); a MAP_SHARED one is a writable one of
// a scratch file kept from everyone else (`own_file`), or it is refused (D50)

pub fn mmap64(mem: &mut [u8], m: &mut Core, _a: Ptr, n: u64, prot: i32, flags: i32, fd: i32, off: i64) -> Ptr {
    let m = &mut M { mem, core: m };
    let failed = Ptr::from_addr(u64::MAX);
    let shared = flags & abi::MAP_SHARED != 0;
    if fd < 0 || n == 0 || n > u32::MAX as u64 || shared && (prot & abi::PROT_WRITE == 0 || !m.posix.scratch_fds.contains(&fd)) {
        m.set_errno(abi::ENODEV);
        return failed;
    }
    let Some(id) = file_id(m, fd) else {
        m.set_errno(abi::EBADF);
        return failed;
    };
    let len = n as usize;
    if shared {
        // (two maps of the same bytes would each have their own)
        let overlaps = |e: &MapEntry| e.shared && e.id == id && e.off < off + len as i64 && off < e.off + e.len as i64;
        if m.posix.maps.iter().any(overlaps) || own_file(m, fd, id) == SharedMap::None {
            m.set_errno(abi::ENODEV);
            return failed;
        }
    }
    let at = m.try_block(len, super::Kind::Map);
    if at.is_null() {
        m.set_errno(abi::ENOMEM);
        return failed;
    }
    let mut v = Vec::new();
    if v.try_reserve_exact(len).is_err() {
        m.release(at);
        m.set_errno(abi::ENOMEM);
        return failed;
    }
    v.resize(len, 0);
    if shared {
        m.bytes_mut(at, len).fill(0);
        if m.posix.holds.get(&id).is_some_and(|h| h.shared_map == SharedMap::Owned) {
            plat::pwrite64(m, fd, at, n, off);
        }
    } else if let Ok(got) = plat::pread_raw(m, fd, &mut v, off.max(0) as u64) {
        m.bytes_mut(at, got).copy_from_slice(&v[..got]);
    }
    m.posix.maps.push(MapEntry { at, len, id, off, shared });
    at
}
pub fn mmap(mem: &mut [u8], m: &mut Core, a: Ptr, n: u64, p: i32, f: i32, fd: i32, o: i64) -> Ptr {
    let m = &mut M { mem, core: m };
    mmap64(m.mem, m.core, a, n, p, f, fd, o)
}
pub fn munmap(mem: &mut [u8], m: &mut Core, a: Ptr, _n: u64) -> i32 {
    let m = &mut M { mem, core: m };
    let Some(i) = m.posix.maps.iter().position(|e| e.at == a) else {
        m.set_errno(abi::EINVAL);
        return -1;
    };
    let e = m.posix.maps.remove(i);
    m.release(e.at);
    0
}
/// msync: nothing to write back (`mmap64`).
pub fn msync(_mem: &mut [u8], _m: &mut Core, _a: Ptr, _n: u64, _f: i32) -> i32 {
    0
}
/// mremap: declined (callers unmap and map again).
pub fn mremap(mem: &mut [u8], m: &mut Core, _a: Ptr, _o: u64, _n: u64, _f: i32, _va: Ptr) -> Ptr {
    let m = &mut M { mem, core: m };
    m.set_errno(abi::ENOMEM);
    Ptr::from_addr(u64::MAX)
}

// ---- qsort (through the program's comparison dispatch)

pub fn qsort(mem: &mut [u8], m: &mut super::Runtime, base: Ptr, n: u64, size: u64, cmp: Ptr) {
    if n < 2 || size == 0 {
        return;
    }
    let call = m.hooks.cmp.expect("qsort: the program registered no comparison dispatch");
    let (n, size) = (n as usize, size as usize);
    let at = |i: usize| base.add((i * size) as i64);
    let mut idx: Vec<usize> = (0..n).collect();
    let mut tmp: Vec<usize> = vec![0; n];
    let mut width = 1;
    while width < n {
        let mut lo = 0;
        while lo < n {
            let mid = (lo + width).min(n);
            let hi = (lo + 2 * width).min(n);
            let (mut i, mut j, mut k) = (lo, mid, lo);
            while i < mid && j < hi {
                if call(mem, m, cmp, at(idx[j]), at(idx[i])) < 0 {
                    tmp[k] = idx[j];
                    j += 1;
                } else {
                    tmp[k] = idx[i];
                    i += 1;
                }
                k += 1;
            }
            tmp[k..k + (mid - i)].copy_from_slice(&idx[i..mid]);
            k += mid - i;
            tmp[k..k + (hi - j)].copy_from_slice(&idx[j..hi]);
            lo = hi;
        }
        std::mem::swap(&mut idx, &mut tmp);
        width *= 2;
    }
    let copy = m.malloc(mem, (n * size) as u64);
    for (k, &i) in idx.iter().enumerate() {
        mem.memcpy(copy.add((k * size) as i64), at(i), size as u64);
    }
    mem.memcpy(base, copy, (n * size) as u64);
    m.free(mem, copy);
}

// ---- math (std's, which calls the system libm)

macro_rules! math1 { ($($f:ident),*) => {$( pub fn $f(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 { x.$f() } )*}; }
math1!(acos, acosh, asin, asinh, atan, cos, cosh, exp, sin, sinh, sqrt, tan, tanh, trunc, floor, ceil);
/// atanh: glibc's formula (std's own loses digits below zero).
pub fn atanh(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 {
    let a = x.abs();
    let t = a + a;
    let r = if a < 0.5 { t + t * a / (1.0 - a) } else { t / (1.0 - a) };
    (0.5 * r.ln_1p()).copysign(x)
}
pub fn log(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 {
    x.ln()
}
pub fn log10(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 {
    x.log10()
}
pub fn log2(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 {
    x.log2()
}
pub fn pow(_mem: &mut [u8], _m: &mut Core, x: f64, y: f64) -> f64 {
    x.powf(y)
}
pub fn atan2(_mem: &mut [u8], _m: &mut Core, y: f64, x: f64) -> f64 {
    y.atan2(x)
}
pub fn fmod(_mem: &mut [u8], _m: &mut Core, x: f64, y: f64) -> f64 {
    x % y
}

// ---- sscanf (the conversions C programs use: d i u x ld lld f lf s c n %[)

pub fn __isoc99_sscanf(mem: &mut [u8], m: &mut Core, s: Ptr, fmt: Ptr, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    let input = m.cstr(s).to_vec();
    let f = m.cstr(fmt).to_vec();
    let mut args = va;
    let mut next = |m: &mut M| -> Ptr {
        let p: Ptr = m.ld(args);
        args = args.add(8);
        p
    };
    let (mut i, mut k, mut assigned) = (0usize, 0usize, 0i32);
    let ws = |c: u8| matches!(c, 9..=13 | 32);
    while k < f.len() {
        let c = f[k];
        if ws(c) {
            while i < input.len() && ws(input[i]) {
                i += 1;
            }
            k += 1;
            continue;
        }
        if c != b'%' {
            if i < input.len() && input[i] == c {
                i += 1;
                k += 1;
                continue;
            }
            break;
        }
        k += 1;
        let skip = k < f.len() && f[k] == b'*';
        if skip {
            k += 1;
        }
        let mut width = 0usize;
        while k < f.len() && f[k].is_ascii_digit() {
            width = width * 10 + (f[k] - b'0') as usize;
            k += 1;
        }
        let mut long = 0;
        let mut short = 0;
        while k < f.len() && matches!(f[k], b'l' | b'h' | b'z' | b'j' | b'L') {
            match f[k] {
                b'h' => short += 1,
                b'l' | b'z' | b'j' | b'L' => long += 1,
                _ => {}
            }
            k += 1;
        }
        if k >= f.len() {
            break;
        }
        let conv = f[k];
        k += 1;
        if conv != b'c' && conv != b'[' && conv != b'n' {
            while i < input.len() && ws(input[i]) {
                i += 1;
            }
        }
        let lim = if width == 0 { usize::MAX } else { width };
        match conv {
            b'd' | b'i' | b'u' | b'x' => {
                let start = i;
                let mut j = i;
                if j < input.len() && (input[j] == b'-' || input[j] == b'+') {
                    j += 1;
                }
                let mut base = if conv == b'x' { 16 } else { 10 };
                if (conv == b'i' || conv == b'x')
                    && j + 2 < input.len()
                    && (j + 2 - start) < lim
                    && input[j] == b'0'
                    && (input[j + 1] | 32) == b'x'
                    && (input[j + 2] as char).is_ascii_hexdigit()
                {
                    base = 16;
                    j += 2;
                } else if conv == b'i' && j < input.len() && (j - start) < lim && input[j] == b'0' {
                    base = 8;
                }
                let dstart = j;
                while j < input.len() && j - start < lim && (input[j] as char).is_digit(base) {
                    j += 1;
                }
                if j == dstart {
                    break;
                }
                let digits = std::str::from_utf8(&input[dstart..j]).unwrap_or("");
                let neg = input[start] == b'-';
                let v = i128::from_str_radix(digits, base).unwrap_or(0) * if neg { -1 } else { 1 };
                i = j;
                if !skip {
                    let p = next(m);
                    if short >= 2 {
                        m.st(p, v as i8);
                    } else if short == 1 {
                        m.st(p, v as i16);
                    } else if long > 0 {
                        m.st(p, v as i64);
                    } else {
                        m.st(p, v as i32);
                    }
                    assigned += 1;
                }
            }
            b'f' | b'e' | b'g' => {
                let end = i.saturating_add(lim).min(input.len());
                let (v, used) = super::fmt::parse_double(&input[i..end]);
                if used == 0 {
                    break;
                }
                i += used;
                if !skip {
                    let p = next(m);
                    if long > 0 { m.st(p, v) } else { m.st(p, v as f32) }
                    assigned += 1;
                }
            }
            b's' => {
                let start = i;
                while i < input.len() && !ws(input[i]) && i - start < lim {
                    i += 1;
                }
                if i == start {
                    break;
                }
                if !skip {
                    let p = next(m);
                    let mut v = input[start..i].to_vec();
                    v.push(0);
                    m.bytes_mut(p, v.len()).copy_from_slice(&v);
                    assigned += 1;
                }
            }
            b'c' => {
                let n = if width == 0 { 1 } else { width };
                if i + n > input.len() {
                    break;
                }
                if !skip {
                    let p = next(m);
                    m.bytes_mut(p, n).copy_from_slice(&input[i..i + n]);
                    assigned += 1;
                }
                i += n;
            }
            b'n' => {
                if !skip {
                    let p = next(m);
                    m.st(p, i as i32);
                }
            }
            b'%' => {
                if i < input.len() && input[i] == b'%' {
                    i += 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    if assigned == 0 && i >= input.len() && !input.is_empty() {
        return assigned;
    }
    if input.is_empty() { -1 } else { assigned }
}
pub fn sscanf(mem: &mut [u8], m: &mut Core, s: Ptr, fmt: Ptr, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    __isoc99_sscanf(m.mem, m.core, s, fmt, va)
}

/// alarm: no signal is delivered (signal handlers are not installed).
pub fn alarm(_mem: &mut [u8], _m: &mut Core, _s: u32) -> u32 {
    0
}

/// rdtsc for inline assembly: a monotonic count of nanoseconds (lo, hi).
pub fn rdtsc(_mem: &mut [u8], _m: &mut Core) -> (u32, u32) {
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let t = START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64;
    (t as u32, (t >> 32) as u32)
}
