#![forbid(unsafe_code)]

//! Linux x86-64 guest ABI constants and error/flag conversions.
//!
//! The translated C engine was compiled against glibc headers for
//! `x86_64-unknown-linux-gnu`, so every `O_*`, `F_*`, `errno`, `S_IF*`,
//! `_SC_*`, `MAP_*`, `SEEK_*`, and `SIG*` integer inside the engine is a
//! Linux x86-64 value. `crt` matches guest arguments against these constants
//! and converts to and from the host OS so the same engine runs unchanged on
//! Linux (`x86_64` and `aarch64`), macOS (`aarch64`), and Windows.

// ---- open flags (Linux x86-64)
pub const O_ACCMODE: i32 = 0o3;
pub const O_RDONLY: i32 = 0;
pub const O_WRONLY: i32 = 1;
pub const O_RDWR: i32 = 2;
pub const O_CREAT: i32 = 0o100;
pub const O_EXCL: i32 = 0o200;
pub const O_TRUNC: i32 = 0o1000;
pub const O_APPEND: i32 = 0o2000;
pub const O_NONBLOCK: i32 = 0o4000;
pub const O_DSYNC: i32 = 0o10000;
pub const O_LARGEFILE: i32 = 0o100000;
pub const O_DIRECTORY: i32 = 0o200000;
pub const O_NOFOLLOW: i32 = 0o400000;
pub const O_CLOEXEC: i32 = 0o2000000;
pub const O_SYNC: i32 = 0o4010000;
pub const O_TMPFILE: i32 = 0o20200000;

// ---- fcntl commands and lock types (Linux x86-64)
pub const F_DUPFD: i32 = 0;
pub const F_GETFD: i32 = 1;
pub const F_SETFD: i32 = 2;
pub const F_GETFL: i32 = 3;
pub const F_SETFL: i32 = 4;
pub const F_GETLK: i32 = 5;
pub const F_SETLK: i32 = 6;
pub const F_SETLKW: i32 = 7;
pub const FD_CLOEXEC: i32 = 1;
pub const F_RDLCK: i32 = 0;
pub const F_WRLCK: i32 = 1;
pub const F_UNLCK: i32 = 2;

// ---- seek whence
pub const SEEK_SET: i32 = 0;
pub const SEEK_CUR: i32 = 1;
pub const SEEK_END: i32 = 2;

// ---- stat mode bits
pub const S_IFMT: u32 = 0o170000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFLNK: u32 = 0o120000;

// ---- access(2) mode bits
pub const F_OK: i32 = 0;
pub const X_OK: i32 = 1;
pub const W_OK: i32 = 2;
pub const R_OK: i32 = 4;

// ---- sysconf names (Linux x86-64)
pub const _SC_PAGESIZE: i32 = 30;
pub const _SC_NPROCESSORS_CONF: i32 = 83;
pub const _SC_NPROCESSORS_ONLN: i32 = 84;

// ---- mmap / msync flags (Linux x86-64)
pub const MAP_SHARED: i32 = 1;
pub const MAP_PRIVATE: i32 = 2;
pub const PROT_READ: i32 = 1;
pub const PROT_WRITE: i32 = 2;
pub const MS_SYNC: i32 = 4;

// ---- signals (Linux x86-64)
pub const SIGILL: i32 = 4;
pub const SIGABRT: i32 = 6;
pub const SIGSEGV: i32 = 11;

// ---- errno values (Linux x86-64)
pub const EPERM: i32 = 1;
pub const ENOENT: i32 = 2;
pub const ESRCH: i32 = 3;
pub const EINTR: i32 = 4;
pub const EIO: i32 = 5;
pub const ENXIO: i32 = 6;
pub const EBADF: i32 = 9;
pub const EAGAIN: i32 = 11;
pub const ENOMEM: i32 = 12;
pub const EACCES: i32 = 13;
pub const EFAULT: i32 = 14;
pub const EBUSY: i32 = 16;
pub const EEXIST: i32 = 17;
pub const EXDEV: i32 = 18;
pub const ENODEV: i32 = 19;
pub const ENOTDIR: i32 = 20;
pub const EISDIR: i32 = 21;
pub const EINVAL: i32 = 22;
pub const ENFILE: i32 = 23;
pub const EMFILE: i32 = 24;
pub const ENOTTY: i32 = 25;
pub const EFBIG: i32 = 27;
pub const ENOSPC: i32 = 28;
pub const ESPIPE: i32 = 29;
pub const EROFS: i32 = 30;
pub const EPIPE: i32 = 32;
pub const ERANGE: i32 = 34;
pub const EDEADLK: i32 = 35;
pub const ENAMETOOLONG: i32 = 36;
pub const ENOLCK: i32 = 37;
pub const ENOSYS: i32 = 38;
pub const ENOTEMPTY: i32 = 39;
pub const ELOOP: i32 = 40;
pub const EOVERFLOW: i32 = 75;
pub const EOPNOTSUPP: i32 = 95;

/// The flags of open(2) that `std` has no name for, as this system has them.
/// They are part of the system's binary interface, so they never change; a
/// build for each system compares them with `libc`'s (`host::same_numbers`).
#[cfg(target_os = "linux")]
pub mod host {
    pub const O_NONBLOCK: i32 = super::O_NONBLOCK;
    pub const O_DSYNC: i32 = super::O_DSYNC;
    pub const O_SYNC: i32 = super::O_SYNC;
    pub const O_CLOEXEC: i32 = super::O_CLOEXEC;
    // (ARM64 has numbers of its own for these two)
    pub const O_DIRECTORY: i32 = if cfg!(target_arch = "aarch64") { 0o40000 } else { super::O_DIRECTORY };
    pub const O_NOFOLLOW: i32 = if cfg!(target_arch = "aarch64") { 0o100000 } else { super::O_NOFOLLOW };
    pub const O_TMPFILE: i32 = 0o20000000 | O_DIRECTORY;
}
#[cfg(target_os = "macos")]
pub mod host {
    pub const O_NONBLOCK: i32 = 0x4;
    pub const O_DSYNC: i32 = 0x40_0000;
    pub const O_SYNC: i32 = 0x80;
    pub const O_CLOEXEC: i32 = 0x100_0000;
    pub const O_DIRECTORY: i32 = 0x10_0000;
    pub const O_NOFOLLOW: i32 = 0x100;
}

/// This system's error number as Linux has it. (Linux's own are the same on
/// x86-64 and ARM64.)
#[cfg(target_os = "linux")]
pub const fn errno_from_host(raw: i32) -> i32 {
    raw
}
#[cfg(target_os = "macos")]
pub const fn errno_from_host(raw: i32) -> i32 {
    // (to 34 the two agree but for 11)
    match raw {
        11 => EDEADLK,
        35 => EAGAIN,
        45 | 102 => EOPNOTSUPP,
        62 => ELOOP,
        63 => ENAMETOOLONG,
        66 => ENOTEMPTY,
        77 => ENOLCK,
        78 => ENOSYS,
        84 => EOVERFLOW,
        other => other,
    }
}

#[cfg(unix)]
pub fn errno_from_io(e: &std::io::Error) -> i32 {
    match e.raw_os_error() {
        Some(raw) => errno_from_host(raw),
        None => errno_from_kind(e.kind()),
    }
}

#[cfg(windows)]
pub fn errno_from_io(e: &std::io::Error) -> i32 {
    match e.raw_os_error() {
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
        Some(2 | 3) => ENOENT,
        // ERROR_TOO_MANY_OPEN_FILES
        Some(4) => EMFILE,
        // ERROR_ACCESS_DENIED
        Some(5) => EACCES,
        // ERROR_INVALID_HANDLE
        Some(6) => EBADF,
        // ERROR_NOT_ENOUGH_MEMORY, ERROR_OUTOFMEMORY
        Some(8 | 14) => ENOMEM,
        // ERROR_WRITE_PROTECT
        Some(19) => EROFS,
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        Some(32 | 33) => EAGAIN,
        // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL
        Some(39 | 112) => ENOSPC,
        // ERROR_FILE_EXISTS, ERROR_ALREADY_EXISTS
        Some(80 | 183) => EEXIST,
        // ERROR_INVALID_PARAMETER, ERROR_INVALID_NAME
        Some(87 | 123) => EINVAL,
        // ERROR_BROKEN_PIPE
        Some(109) => EPIPE,
        // ERROR_DIR_NOT_EMPTY
        Some(145) => ENOTEMPTY,
        // ERROR_FILENAME_EXCED_RANGE
        Some(206) => ENAMETOOLONG,
        // ERROR_DIRECTORY
        Some(267) => ENOTDIR,
        // ERROR_BUSY
        Some(170) => EBUSY,
        // ERROR_NOT_SAME_DEVICE
        Some(17) => EXDEV,
        _ => errno_from_kind(e.kind()),
    }
}

#[cfg(not(any(unix, windows)))]
pub fn errno_from_io(e: &std::io::Error) -> i32 {
    errno_from_kind(e.kind())
}

fn errno_from_kind(kind: std::io::ErrorKind) -> i32 {
    use std::io::ErrorKind::*;
    match kind {
        NotFound => ENOENT,
        PermissionDenied => EACCES,
        AlreadyExists => EEXIST,
        WouldBlock => EAGAIN,
        InvalidInput => EINVAL,
        Interrupted => EINTR,
        OutOfMemory => ENOMEM,
        BrokenPipe => EPIPE,
        IsADirectory => EISDIR,
        NotADirectory => ENOTDIR,
        DirectoryNotEmpty => ENOTEMPTY,
        ReadOnlyFilesystem => EROFS,
        StorageFull => ENOSPC,
        ResourceBusy => EBUSY,
        Unsupported => EOPNOTSUPP,
        _ => EIO,
    }
}
