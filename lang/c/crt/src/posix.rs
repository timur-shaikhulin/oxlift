#![forbid(unsafe_code)]

//! POSIX and the rest of the C library over `Core` (re-exported in `c`):
//! files and directories, time, the environment, processes, threads (one
//! thread: mutexes always succeed, pthread_create declines so callers run
//! the task themselves), dynamic loading (not supported), math, sscanf.
//! The operating system through `std`, with no `unsafe`; by the feature
//! `byte_range_locks` the file lock on Linux through `nix`, on Windows through
//! `file-guard`. Guest arguments and return values use Linux x86-64 ABI
//! constants (`linux_abi`) on every host platform.

use super::linux_abi as abi;
use super::{zone, Core, Kind, Memory, Ptr, M};
use std::fs::File;
#[cfg(unix)]
use std::io::{Read, Seek, Write};
#[cfg(windows)]
use std::io::{Read, Write};
#[cfg(windows)]
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Default)]
#[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
enum LockMode {
    #[default]
    None,
    Shared,
    Exclusive,
}

#[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
fn apply_std_lock(file: &File, cur: LockMode, want: LockMode) -> Result<(), i32> {
    if cur == want {
        return Ok(());
    }
    // (Windows exchanges no lock for another: `State::alone`)
    if cfg!(windows) && cur != LockMode::None && want != LockMode::None {
        apply_std_lock(file, cur, LockMode::None)?;
        return apply_std_lock(file, LockMode::None, want);
    }
    let map_try = |r: Result<(), std::fs::TryLockError>| match r {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => Err(abi::EAGAIN),
        Err(std::fs::TryLockError::Error(e)) => Err(abi::errno_from_io(&e)),
    };
    match (cur, want) {
        // (Windows refuses it only where there is no lock; Wine says so also
        // when it has given one back, since std does that twice)
        #[cfg(windows)]
        (_, LockMode::None) => Ok(drop(file.unlock())),
        #[cfg(not(windows))]
        (_, LockMode::None) => file.unlock().map_err(|e| abi::errno_from_io(&e)),
        (LockMode::None, LockMode::Shared) | (LockMode::Exclusive, LockMode::Shared) => {
            map_try(file.try_lock_shared())
        }
        (LockMode::None, LockMode::Exclusive) => map_try(file.try_lock()),
        // (flock(2) may give the shared one up when it refuses the other)
        (LockMode::Shared, LockMode::Exclusive) => {
            map_try(file.try_lock()).inspect_err(|_| drop(file.try_lock_shared()))
        }
        (LockMode::Shared, LockMode::Shared) | (LockMode::Exclusive, LockMode::Exclusive) => Ok(()),
    }
}

/// An open descriptor's file.
#[cfg(unix)]
struct FdFile {
    id: (u64, u64),
    /// what the instance shares of it (an index: by its database)
    key: shared::Key,
    writable: bool,
    /// what `F_GETFL` says of it (nothing changes it later)
    flags: i32,
    /// the process that opened it, as `State::apart` was
    apart: u64,
    /// the instance's use of its locks and shared memory: every descriptor
    /// of the file has it, so the locks go with the last
    used: Option<std::sync::Arc<shared::Use>>,
}

/// A file that instances of this process have open: by one handle for all of
/// them, since a lock by one is in the way of every other, also of this
/// process's, and a lock through std is the whole file's.
#[cfg(windows)]
pub struct Open {
    /// `plat::known`: the same for whoever opens the file, and never another's
    number: u64,
    /// the handle, and whether it can write
    file: std::sync::RwLock<(std::sync::Arc<File>, bool)>,
    /// the name it was opened by
    path: PathBuf,
    /// when it was made, as the system said then
    created: Option<std::time::SystemTime>,
    /// how many descriptors can write
    writers: std::sync::atomic::AtomicUsize,
    /// somebody else may have written the file while it was locked here
    /// (`State::alone`): nothing more is read, and nobody gets a lock, until
    /// all there are have been given back
    lost: std::sync::atomic::AtomicBool,
    /// a database whose log's index this process has for itself
    indexed: std::sync::atomic::AtomicBool,
    /// (after the handle: a file goes when it is closed)
    removed: Removed,
}

/// The names of a file that was removed while it was open.
#[cfg(windows)]
#[derive(Default)]
struct Removed(std::sync::Mutex<Vec<PathBuf>>);

#[cfg(windows)]
impl Drop for Removed {
    fn drop(&mut self) {
        let names = self.0.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner);
        names.drain(..).for_each(|p| drop(std::fs::remove_file(p)));
    }
}

#[cfg(windows)]
impl Open {
    fn handle(&self) -> (std::sync::Arc<File>, bool) {
        self.file.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
    fn file(&self) -> std::sync::Arc<File> {
        self.handle().0
    }
    fn read_at(&self, buf: &mut [u8], at: u64) -> Result<usize, i32> {
        // (held: nobody reads while `State::alone` has given the lock up, or
        // `plat::known` asks which file it is)
        let file = self.file.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.lost.load(std::sync::atomic::Ordering::Acquire) {
            return Err(abi::EIO);
        }
        std::os::windows::fs::FileExt::seek_read(&*file.0, buf, at).map_err(|e| errno_of(&e))
    }
    fn write_at(&self, buf: &[u8], at: u64) -> Result<usize, i32> {
        // (held: nobody writes while `plat::known` asks which file it is)
        let file = self.file.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        std::os::windows::fs::FileExt::seek_write(&*file.0, buf, at).map_err(|e| errno_of(&e))
    }
    fn set_len(&self, n: u64) -> Result<(), i32> {
        let file = self.file.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        file.0.set_len(n).map_err(|e| errno_of(&e))
    }
}

/// A descriptor that can write a file.
#[cfg(windows)]
struct Writer(std::sync::Arc<Open>);

#[cfg(windows)]
impl Writer {
    fn new(open: &std::sync::Arc<Open>) -> Writer {
        open.writers.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Writer(open.clone())
    }
}

#[cfg(windows)]
impl Drop for Writer {
    fn drop(&mut self) {
        self.0.writers.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

#[cfg(windows)]
enum WinFd {
    /// `used`: as `FdFile::used`
    File {
        used: Option<std::sync::Arc<shared::Use>>,
        pos: u64,
        append: bool,
        writer: Option<Writer>,
        open: std::sync::Arc<Open>,
    },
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
    /// files are opened to be kept to this process (`Runtime::keeping`)
    pub(super) keeping: bool,
    /// the descriptors opened so
    kept_fds: Vec<i32>,
    /// the instance's copies of the indexes it shares
    indexes: Vec<IndexCopy>,
    /// the memory had no room for a part of one (`Core::index_refused`)
    index_refused: bool,
    /// the open descriptor whose file the program asked about last (`fstat`)
    asked: Option<i32>,
    /// the descriptors opened since, each with that one (`index_of`)
    opened_after: Vec<(i32, i32)>,
    /// the name each open descriptor's file was opened by
    names: Vec<(i32, Vec<u8>)>,
    /// the descriptors of databases' logs
    logs: Vec<(i32, shared::Log)>,
    /// Per-instance environment overrides (avoids process-global `setenv`/`unsetenv` UB).
    pub(super) env: std::collections::HashMap<Vec<u8>, Option<Vec<u8>>>,
    pub(super) env_ptrs: std::collections::HashMap<Vec<u8>, (Vec<u8>, Ptr)>,
    /// folders in which this instance made or removed a file since it was
    /// synced (`fsync`)
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    changed: Vec<std::path::PathBuf>,
    /// the folder that was synced before SQLite asks for it (`journal_synced`)
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    synced: Option<std::path::PathBuf>,
    /// journals in a guard that another build left, by their names for SQLite
    #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
    journals: Vec<(Vec<u8>, std::path::PathBuf)>,
    #[cfg(unix)]
    /// open descriptors' files, each with its descriptor: few, whatever
    /// numbers the process's other files leave for them
    fd_files: Vec<(i32, FdFile)>,
    /// The instance's open files by their OS descriptor number (unique in
    /// the process, as C's); a number it did not open is EBADF here.
    #[cfg(unix)]
    files: std::collections::HashMap<i32, std::sync::Arc<File>>,
    /// the process that opened a file last
    #[cfg(unix)]
    process: u32,
    /// Not 0 in a child made by `fork`: makes the devices of the files it
    /// opens others than the parent's were to SQLite, which knows by device
    /// and number what it has locked of a file, and its index. In the child
    /// that is the parent's.
    #[cfg(unix)]
    apart: u64,
    #[cfg(windows)]
    win_fds: std::collections::HashMap<i32, WinFd>,
    #[cfg(windows)]
    win_next_fd: i32,
}

/// An emulated private memory map (`MAP_PRIVATE`): a block with a file
/// region's bytes. Writes the program makes through the file (pwrite,
/// write) are copied into it; its own changes stay its own, as POSIX has
/// them. (`MAP_SHARED`: `IndexCopy`.)
struct MapEntry {
    at: Ptr,
    len: usize,
    id: (u64, u64),
    off: i64,
}

// =========================================================================
// One file in several instances
// =========================================================================

/// Programs that lock files by `fcntl`, as SQLite in C does, on Linux, where
/// the lock `std` has (flock(2)'s) says nothing to them, nor theirs to us.
///
/// So a database that such a program has locked is refused (`locks`), and one
/// this process uses is kept from it by a guard (`Guard`). SQLite looks for a
/// journal left by a crash, the database's name and `-journal`, each time it
/// begins to read, in every mode. While the database is used here a folder has
/// that name: SQLite takes it for a journal, cannot read it, and gives up
/// ("disk I/O error"); nor can it remove it. The library's own journal is a
/// file in the folder (`Name`). First the guard is there, then this process
/// looks for `fcntl`'s locks; SQLite locks first, then looks for the journal:
/// one of the two sees the other.
///
/// Every process that relies on the guard has a shared lock on the folder. Who
/// gives it back and gets an exclusive one is the last, and removes it. After
/// a crash the folder stays, and keeps such programs from a database that may
/// be half written, until this library has rolled it back.
///
/// The feature `byte_range_locks` does without: the lock is `fcntl`'s then. It
/// only makes way for the database where a guard was left (`make_way`).
#[cfg(target_os = "linux")]
#[cfg_attr(feature = "byte_range_locks", allow(dead_code))]
pub(super) mod foreign {
    use super::{abi, bytes_to_os_string};
    use std::ffi::OsStr;
    use std::fs::{File, Metadata};
    use std::io::{ErrorKind, Read, Result};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileExt, MetadataExt};
    use std::path::{Path, PathBuf};

    /// What /proc/locks says; nothing, where there is none. An error: no
    /// descriptor is left, say.
    fn proc_locks() -> Result<String> {
        let all = match read_whole(|| File::open("/proc/locks")) {
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) => return Ok(String::new()),
            all => all?,
        };
        Ok(String::from_utf8_lossy(&all).into_owned())
    }

    /// The list of locks, which the system gives in pieces of a page at most, each
    /// as the list is then. If a lock goes that stood before the cut, the next
    /// piece begins one lock too late, and one that is held all the time is in
    /// neither, nor is it to be seen that one is missing: a piece may be short,
    /// or the last, for other reasons. But the list is another one then. So it is
    /// read until it is the same twice in a row; and if it never is, as others
    /// lock files all the time, what any reading has counts.
    ///
    /// The lock that went may be back, and go again at the same moment of the next
    /// reading: with the same cuts that is the same list, twice without the one
    /// that is held. So no two readings have the same cuts: the first piece is of
    /// another length in each (`FIRST`), and there is room for the rest, as
    /// `read_to_end` cuts by the room it finds.
    pub fn read_whole<F: Read>(open: impl Fn() -> Result<F>) -> Result<Vec<u8>> {
        let (mut all, mut last) = (Vec::new(), 0..0);
        for i in 0..READINGS {
            let begins = all.len();
            all.reserve(ROOM);
            let mut f = open()?;
            f.by_ref().take(FIRST * (READINGS - i) as u64).read_to_end(&mut all)?;
            f.read_to_end(&mut all)?;
            if i > 0 && all[last] == all[begins..] {
                all.truncate(begins);
                break;
            }
            last = begins..all.len();
        }
        Ok(all)
    }
    /// How often it is read at most. Measured, with lists of 4 to 25 kB and up to
    /// 60 programs that did nothing but lock files, on a busy machine: 1 to 15 of
    /// 100 readings were without a lock that was held, and in a row as many as
    /// chance has it, at most 3 of 20 000. So all eight are in one of some millions
    /// of looks at the very worst. (That was with cuts left to `read_to_end`. None
    /// was then the same as the last; but it could have been.)
    const READINGS: usize = 8;
    /// More than two lines, so that the cuts are at others, and all eight times
    /// less than the smallest page, after which they would be the same again. (The
    /// longest first: a lock and those who wait for it are not cut, and where that
    /// is the first, shorter pieces than it would end with it alike.)
    const FIRST: u64 = 400;
    const ROOM: usize = 32 << 10;

    /// What one of the next says, or the errno with which it could not look: no
    /// descriptor is left, say. Then nobody goes on as if there were no lock;
    /// but it is no lock either, for which SQLite would wait.
    type Known = std::result::Result<bool, i32>;

    /// Whether another program has a lock by `fcntl` on the file, one that
    /// writes or (`any`) also one that reads. Not known where there is no
    /// /proc, and not of programs whose processes this one cannot see.
    #[cold]
    pub fn locks(f: &File, any: bool) -> Known {
        let md = f.metadata().map_err(not_seen)?;
        locks_of((md.dev(), md.ino()), any)
    }

    /// `locks` on the file `id`.
    #[cold]
    pub fn locks_of(id: (u64, u64), any: bool) -> Known {
        let all = proc_locks().map_err(not_seen)?;
        Ok(found(&all, id.0, id.1, std::process::id(), any))
    }

    /// Whether another process of this library's has a lock on the file, of
    /// which this one has one to read.
    #[cold]
    pub fn shares(f: &File) -> Known {
        let md = f.metadata().map_err(not_seen)?;
        let all = proc_locks().map_err(not_seen)?;
        let own = format!(" {} ", std::process::id());
        let ours = |l: &&str| l.contains(" FLOCK ") && l.contains(&format!(":{} ", md.ino()));
        Ok(all.lines().filter(ours).any(|l| !l.contains(&own)))
    }

    /// Whether a folder can be changed, by what the system said to that. Without
    /// a descriptor that is not known; and a full disk is no reason not to.
    fn is_changeable(r: Result<()>) -> Known {
        match r {
            Err(e) if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => Ok(false),
            Err(e) if matches!(abi::errno_from_io(&e), abi::EMFILE | abi::ENFILE) => Err(not_seen(e)),
            _ => Ok(true),
        }
    }
    /// The errno of `Known`: none that says that a lock was refused.
    fn not_seen(e: std::io::Error) -> i32 {
        match abi::errno_from_io(&e) {
            abi::EMFILE => abi::EMFILE,
            abi::ENFILE => abi::ENFILE,
            _ => abi::EIO,
        }
    }

    /// `locks` in the text of /proc/locks, whose lines are
    /// `1: POSIX  ADVISORY  WRITE 3204234 08:01:26275 0 EOF`.
    pub fn found(all: &str, dev: u64, ino: u64, process: u32, any: bool) -> bool {
        let line = |l: &'_ str| -> Option<(bool, bool, u32, String)> {
            // (`->`: one that waits)
            let w: Vec<_> = l.split_whitespace().filter(|w| *w != "->").collect();
            let [_, by, _, ty, pid, at, ..] = w[..] else { return None };
            let (dev, i) = at.rsplit_once(':')?;
            (i.parse() == Ok(ino)).then(|| (by != "FLOCK", ty == "WRITE", pid.parse().unwrap_or(0), dev.to_owned()))
        };
        let lines: Vec<_> = all.lines().filter_map(line).collect();
        // The kernel's name for the file's device is not the one `stat` gives
        // on btrfs and overlayfs; but there this process's own lock has it.
        let major = dev >> 8 & 0xfff | dev >> 32 & !0xfff;
        let minor = dev & 0xff | dev >> 12 & !0xff;
        let name = format!("{major:02x}:{minor:02x}");
        let own = |l: &&(bool, bool, u32, String)| !l.0 && l.2 == process;
        let known = lines.iter().any(|l| l.3 == name);
        let is_file = |d: &str| d == name || !known && lines.iter().filter(own).any(|l| l.3 == d);
        lines.iter().any(|(fcntl, write, _, d)| *fcntl && (*write || any) && is_file(d))
    }

    /// The bytes SQLite locks of a database (PENDING_BYTE and what follows),
    /// by which a database is known.
    const DATABASE: std::ops::Range<i64> = 0x4000_0000..0x4000_0200;

    /// Whether a lock is one of a database.
    pub fn is_database(start: i64, end: i64) -> bool {
        DATABASE.contains(&start) && end <= DATABASE.end
    }

    pub const JOURNAL: &str = "-journal";
    /// What the library calls files it needs for a moment beside the database
    /// (none longer than `JOURNAL`, so there is room for them): the link and,
    /// with a digit, the folder that take a journal's place.
    const LINK: &str = "-ox-link";
    const FOLDER: &str = "-ox-jrn";
    /// The guard of versions 0.2.23 to 0.2.25, a link that says this, and what
    /// their journal's name had more.
    const OLD: &str = "././.";
    const OLD_OWN: &str = "-ox";

    fn with(p: &Path, end: &str) -> PathBuf {
        PathBuf::from(bytes_to_os_string(&[p.as_os_str().as_bytes(), end.as_bytes()].concat()))
    }

    /// The database a journal is named after.
    fn database(at: &Path) -> PathBuf {
        let b = at.as_os_str().as_bytes();
        PathBuf::from(OsStr::from_bytes(b.strip_suffix(JOURNAL.as_bytes()).unwrap_or(b)))
    }

    /// Whether the name is one of the file `id`.
    fn is_at(p: &Path, id: (u64, u64)) -> bool {
        std::fs::metadata(p).is_ok_and(|md| (md.dev(), md.ino()) == id)
    }

    fn is_same(p: &Path, f: &Metadata) -> bool {
        is_at(p, (f.dev(), f.ino()))
    }

    /// The names in the folder of `p` are on the disk.
    fn sync_beside(p: &Path) -> Result<()> {
        let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        File::open(dir)?.sync_all()
    }

    /// Where an open file is now. None: nowhere, or /proc does not say.
    fn now_at(f: &File) -> Option<PathBuf> {
        use std::os::fd::AsRawFd;
        let p = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()?;
        is_same(&p, &f.metadata().ok()?).then_some(p)
    }

    /// Where the open database `f`, the file `id`, is: `known`, if it is still
    /// there. None: it has no name now, or /proc does not say.
    pub fn place(f: &File, id: (u64, u64), known: Option<PathBuf>) -> Option<(PathBuf, Metadata)> {
        let its = |p: PathBuf| {
            let md = std::fs::symlink_metadata(&p).ok()?;
            ((md.dev(), md.ino()) == id).then_some((p, md))
        };
        known.and_then(its).or_else(|| its(now_at(f)?))
    }

    /// A file's number, and when it was made (0: the system does not say): a
    /// number is given again when its file is gone.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Id(u64, u64);

    impl Id {
        pub fn of(md: &Metadata) -> Id {
            let made = md.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            Id(md.ino(), made.map_or(0, |d| d.as_nanos() as u64))
        }

        /// Whether it may be the same file: where one side does not know when it
        /// was made (musl never does), as far as the number says.
        fn may_be(&self, is: &Id) -> bool {
            self.0 == is.0 && (self.1 == is.1 || self.1 == 0 || is.1 == 0)
        }
    }

    /// The name of a journal in the folder: whose it is.
    #[derive(Clone, PartialEq, Eq, Debug)]
    pub struct Name {
        db: Id,
        /// the folder it was made in
        folder: Id,
        /// SQLite's count of the database's changes when it was made (None:
        /// not known, or there were no pages)
        count: Option<u32>,
    }

    impl std::fmt::Display for Name {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{:x}-{:x}-{:x}-{:x}-", self.db.0, self.db.1, self.folder.0, self.folder.1)?;
            self.count.map_or(Ok(()), |n| write!(f, "{n:x}"))
        }
    }

    impl Name {
        pub fn new(db: &File, folder: &File) -> Result<Name> {
            Ok(Name { db: Id::of(&db.metadata()?), folder: Id::of(&folder.metadata()?), count: count(db) })
        }

        pub fn parse(s: &str) -> Option<Name> {
            let mut parts = s.split('-');
            let mut next = || u64::from_str_radix(parts.next()?, 16).ok();
            let (db, folder) = (Id(next()?, next()?), Id(next()?, next()?));
            let count = match parts.next()? {
                "" => None,
                n => Some(u32::from_str_radix(n, 16).ok()?),
            };
            parts.next().is_none().then_some(Name { db, folder, count })
        }

        /// Whether the journal, found in the folder `is.folder`, is one of the
        /// database `is.db`, which has another number now. Yes, if the folder
        /// is not the one it was made in: both were copied, or restored. No, if
        /// it is: the database was replaced, by a backup say. But not if it
        /// has as many changes as the one the journal was made for (one more
        /// in the middle of the transaction): then it is a copy of that.
        pub fn came_along(&self, is: &Name) -> bool {
            !self.folder.may_be(&is.folder) || self.fits(is)
        }

        /// Whether the file has fewer changes than when the journal was made for
        /// it: it is another state of the database, a backup that was copied over
        /// it, or that got the number of the one that was removed; or the journal
        /// came along with a later state, or was copied after the file in the middle
        /// of the work. Rolled back into that, the journal would damage it. (No
        /// transaction takes a change back but by its journal, whose count that is;
        /// so not the journal's own database nor a copy of both, unless
        /// `synchronous` was off and the system crashed. The count goes round. Not
        /// told of a journal made for a file without pages.)
        pub fn is_later(&self, is: &Name) -> bool {
            self.count.zip(is.count).is_some_and(|(was, now)| (now.wrapping_sub(was) as i32) < 0)
        }

        fn fits(&self, is: &Name) -> bool {
            self.count.zip(is.count).is_some_and(|(was, now)| now.wrapping_sub(was) < 2)
        }
    }

    /// SQLite's count of a database's changes, in its header.
    fn count(db: &File) -> Option<u32> {
        let mut b = [0; 4];
        db.read_exact_at(&mut b, 24).ok()?;
        Some(u32::from_be_bytes(b))
    }

    /// Whether SQLite takes the journal for one to be rolled back: something is
    /// at its start. (Not known: it does.)
    fn is_hot(p: &Path) -> bool {
        match File::open(p) {
            Ok(f) => is_hot_file(&f),
            Err(e) => e.kind() != ErrorKind::NotFound,
        }
    }
    fn is_hot_file(f: &File) -> bool {
        let mut b = [0];
        f.read_at(&mut b, 0).map_or(true, |n| n > 0 && b[0] != 0)
    }

    /// SQLite in C gives what it opened as the journal and finds empty the mode
    /// of the database (`robust_open`). An empty folder's size is 0 on some file
    /// systems, btrfs one of them, and without the right to search nobody can
    /// use what is in it. So that is set again. An error: it cannot be, and what
    /// is in the folder is not known.
    fn enter(folder: &File) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mode = folder.metadata()?.mode();
        if mode & 0o100 == 0 {
            folder.set_permissions(std::fs::Permissions::from_mode(mode & 0o7777 | (mode & 0o444) >> 2))?;
        }
        Ok(())
    }

    /// Gives back what is locked by the file when this goes. Closing the file is
    /// not enough: a process that is made meanwhile, by another thread, has a
    /// copy of it, and the lock with it.
    struct Unlocks<'a>(&'a File);
    impl Drop for Unlocks<'_> {
        fn drop(&mut self) {
            let _ = self.0.unlock();
        }
    }

    /// Does `f` with the file `p`, the library's journal: where that is refused,
    /// again, after `enter`. (Of any other file only once.)
    pub fn entered<T>(p: &Path, mut f: impl FnMut() -> Result<T>) -> Result<T> {
        let mut r = f();
        for _ in 0..5 {
            if !r.as_ref().is_err_and(|e| e.kind() == ErrorKind::PermissionDenied) {
                break;
            }
            // (a journal of a process that was killed as it took it over: who
            // does that has the database locked)
            if p.as_os_str().as_bytes().ends_with(JOURNAL.as_bytes())
                && File::open(database(p)).is_ok_and(|db| {
                    let _ends = Unlocks(&db);
                    db.try_lock().is_ok() && unbar(p, &db)
                })
            {
                r = f();
                continue;
            }
            let guard = p.parent().filter(|d| d.as_os_str().as_bytes().ends_with(JOURNAL.as_bytes()));
            if guard.is_none_or(|d| File::open(d).and_then(|d| enter(&d)).is_err()) {
                break;
            }
            r = f();
        }
        r
    }

    /// The journals in the folder `at` leads to.
    #[derive(Default)]
    struct Found {
        /// the one of the database
        its: Option<PathBuf>,
        /// those of it that another state of it had: a crashed database was
        /// copied, and copied back over one that crashed later, say. Only as
        /// long as `its` is there does something say which is which.
        past: Vec<PathBuf>,
        /// those nobody needs if nobody else relies on the folder
        others: Vec<PathBuf>,
    }

    /// Finds the journals of `db`. An error: there are some of which nothing
    /// says which is the database's now, or the one there is belongs to a later
    /// state of it.
    fn look(at: &Path, db: &File, folder: &File) -> Result<Found> {
        enter(folder)?;
        let is = Name::new(db, folder)?;
        // (the database was renamed, and another one may have the name: what
        // is not `db`'s for certain may be that one's)
        let named = is_same(&database(at), &db.metadata()?);
        let (mut hot, mut cold, mut found) = (Vec::new(), None, Found::default());
        for e in std::fs::read_dir(at)? {
            let e = e?.file_name();
            let Some(e) = e.to_str() else { continue };
            let p = at.join(e);
            let Some(name) = Name::parse(e) else { continue };
            let own = name.db.may_be(&is.db);
            // (in the folder nobody is at work with it any more)
            unbar(&p, db);
            match is_hot(&p) {
                _ if !own && !named => {}
                true if own || name.came_along(&is) => hot.push((name.fits(&is), own, name.is_later(&is), p)),
                false if own => cold = Some(p),
                _ => found.others.push(p),
            }
        }
        // (one is it, whatever its count says: that may be an old one)
        if hot.len() > 1 {
            let fits: Vec<_> = hot.iter().map(|(fits, ..)| *fits).collect();
            let one = |f: &dyn Fn(&(bool, bool, bool, PathBuf)) -> bool| hot.iter().filter(|h| f(h)).count() == 1;
            let of = if one(&|h| h.0) {
                fits
            } else if one(&|h| h.1) && !fits.contains(&true) {
                hot.iter().map(|h| h.1).collect()
            } else {
                return Err(ErrorKind::InvalidData.into());
            };
            let mut is_it = of.into_iter();
            let (its, past): (Vec<_>, Vec<_>) = hot.into_iter().partition(|_| is_it.next() == Some(true));
            found.past = past.into_iter().map(|h| h.3).collect();
            hot = its;
        }
        if hot.iter().any(|h| h.2) {
            return Err(ErrorKind::InvalidData.into());
        }
        found.its = hot.pop().map(|h| h.3).or(cold);
        Ok(found)
    }

    /// Removes the journals from the folder that nobody needs: for who has it
    /// alone. The one that is left is to be rolled back. (The past ones first,
    /// and on the disk: only as long as it is there does it say that they are.)
    fn clear(at: &Path, db: &File, folder: &File) -> Result<Option<PathBuf>> {
        let found = look(at, db, folder)?;
        for p in &found.past {
            std::fs::remove_file(p)?;
        }
        if !found.past.is_empty() {
            folder.sync_all()?;
        }
        found.others.iter().for_each(|p| drop(std::fs::remove_file(p)));
        Ok(found.its.filter(|p| is_hot(p) || std::fs::remove_file(p).is_err()))
    }

    /// The library's journal of a database that this instance has not locked, a
    /// part of a transaction over several say. `at`: its name for SQLite.
    #[cold]
    pub fn by_name(at: PathBuf) -> PathBuf {
        let Ok(md) = std::fs::symlink_metadata(&at) else { return at };
        if md.is_symlink() && is_old(&at) {
            return with(&at, OLD_OWN);
        }
        let (Ok(folder), Ok(db)) = (File::open(&at), File::open(database(&at))) else { return at };
        if !folder.metadata().is_ok_and(|md| md.is_dir()) {
            return at;
        }
        // (an error: the folder, which SQLite takes for one it cannot read)
        match (look(&at, &db, &folder), Name::new(&db, &folder)) {
            (Ok(Found { its: Some(p), .. }), _) => p,
            (Ok(_), Ok(name)) => at.join(name.to_string()),
            _ => at,
        }
    }

    /// Whether the name is a guard of an older version.
    fn is_old(at: &Path) -> bool {
        std::fs::read_link(at).is_ok_and(|to| to.as_os_str() == OLD)
    }

    /// The folder to which the name is a link that has taken a journal's place
    /// (`exchange`). None: it is another link. An error: it is none (now).
    fn linked_to(at: &Path) -> Result<Option<PathBuf>> {
        let digit = |b: &[u8]| b.last().is_some_and(u8::is_ascii_digit) && b[..b.len() - 1].ends_with(FOLDER.as_bytes());
        let to = std::fs::read_link(at)?;
        Ok((to.parent() == Some(Path::new("")) && digit(to.as_os_str().as_bytes())).then(|| at.with_file_name(to)))
    }
    #[cfg(feature = "byte_range_locks")]
    fn is_link(at: &Path) -> bool {
        linked_to(at).is_ok_and(|to| to.is_some())
    }

    /// The journal of an older version gets its name back, in one step, or the
    /// link goes. (That was looked at right before. A program in C can open
    /// neither, and removes the link of a database without pages only.)
    fn old_goes(at: &Path) {
        if std::fs::rename(with(at, OLD_OWN), at).is_err() {
            let _ = std::fs::remove_file(at);
        }
        let _ = sync_beside(at);
    }

    /// The guard of a database, as this process relies on it.
    pub struct Guard {
        /// the name of the journal, where it is
        at: PathBuf,
        /// the folder, with this process's shared lock. None: an older
        /// version's, which only who has the database for itself may touch
        folder: Option<File>,
        /// the folder's
        id: (u64, u64),
        /// it is a link to the folder: it took the place of a journal
        pub linked: bool,
        /// the library's journal
        pub journal: Option<PathBuf>,
        /// what was found in the folder was looked at by one who had the
        /// database for itself
        pub settled: bool,
        /// the folder's name was on the disk since
        pub lasting: bool,
    }

    /// How often a guard is tried that others put and remove meanwhile.
    const TRIES: u32 = 2000;
    /// How long one waits at most for a journal that is taken over (`Barred`).
    const BARRED: std::time::Duration = std::time::Duration::from_millis(50);

    impl Guard {
        /// Puts the guard at the name `at` of the journal of `db`, or finds it
        /// there: another process of this library's has the database too, or one
        /// ended. `alone`: this process can write the database and has it for
        /// itself. Ok(None): there is none, since it cannot be made, or a
        /// journal is there that this process is to leave.
        pub fn take(db: &File, md: &Metadata, at: &Path, alone: bool) -> std::result::Result<Option<Guard>, i32> {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            // (who may write the database may write its journal, as in C)
            let mode = md.mode() & 0o666 | (md.mode() & 0o444) >> 2;
            let until = std::time::Instant::now() + BARRED;
            for i in 0..TRIES {
                if i > 20 {
                    std::thread::sleep(std::time::Duration::from_micros(100));
                }
                let new = match std::fs::DirBuilder::new().mode(mode).create(at) {
                    Ok(()) => true,
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
                    Err(_) => return Ok(None),
                };
                let (mut linked, mut link) = (false, None);
                if !new {
                    let Ok(is) = std::fs::symlink_metadata(at) else { continue };
                    if is.is_file() {
                        if !replace(db, at, alone, until)? {
                            return Ok(None);
                        }
                        continue;
                    }
                    linked = is.is_symlink();
                    if linked && is_old(at) {
                        if !alone {
                            let journal = Some(with(at, OLD_OWN)).filter(|p| p.exists());
                            return Ok(Some(Guard { at: at.into(), folder: None, id: (0, 0), linked, journal, settled: false, lasting: true }));
                        }
                        old_goes(at);
                        continue;
                    }
                    // (somebody else's: a pipe is not to be opened)
                    if !linked && !is.is_dir() {
                        return Ok(None);
                    }
                    if linked {
                        // (an error: it was changed since)
                        match linked_to(at) {
                            Ok(Some(folder)) => link = Some(folder),
                            Ok(None) => return Ok(None),
                            Err(_) => continue,
                        }
                    }
                    step("take: found");
                }
                let folder = match File::open(at) {
                    Ok(f) => f,
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        // The link's folder is gone: it is made again. Never is
                        // the name removed for that: it may be the journal of a
                        // program by now, which came as another process of this
                        // library's had just given the guard back.
                        step("take: gone");
                        if let Some(folder) = link
                            && std::fs::create_dir(&folder).is_ok()
                            && linked_to(at).ok().flatten() != Some(folder.clone())
                        {
                            let _ = std::fs::remove_dir(&folder);
                        }
                        continue;
                    }
                    Err(e) if e.kind() == ErrorKind::PermissionDenied => return Ok(None),
                    // (no descriptor is left)
                    Err(e) => {
                        if new {
                            let _ = std::fs::remove_dir(at);
                        }
                        return Err(abi::errno_from_io(&e));
                    }
                };
                let Ok(is) = folder.metadata() else { return Ok(None) };
                if !is.is_dir() {
                    continue;
                }
                match folder.try_lock_shared() {
                    Ok(()) => {}
                    // (it is being removed)
                    Err(std::fs::TryLockError::WouldBlock) => continue,
                    Err(_) => return Ok(None),
                }
                if !is_same(at, &is) {
                    continue;
                }
                if new || linked {
                    if is.mode() & 0o777 != mode {
                        let _ = folder.set_permissions(std::fs::Permissions::from_mode(is.mode() & 0o7000 | mode));
                    }
                    if is.uid() == 0 && md.uid() != 0 {
                        let _ = std::os::unix::fs::fchown(&folder, Some(md.uid()), Some(md.gid()));
                    }
                }
                let mut g = Guard { at: at.into(), folder: Some(folder), id: (is.dev(), is.ino()), linked, journal: None, settled: new, lasting: false };
                if new {
                    return Ok(Some(g));
                }
                if g.look(db, alone)? {
                    // (one that nobody needs is made anew, as this user's)
                    if alone && g.journal.is_none() && (g.removed(db) || !g.relied_on()) {
                        continue;
                    }
                    return Ok(Some(g));
                }
            }
            Err(abi::EAGAIN)
        }

        /// Finds the library's journal in the folder and, `alone`, removes what
        /// nobody needs. false: it is not the guard any more.
        pub fn look(&mut self, db: &File, alone: bool) -> std::result::Result<bool, i32> {
            let Some(folder) = &self.folder else { return Ok(!alone) };
            if alone && folder.try_lock().is_ok() {
                clear(&self.at, db, folder).map_err(|_| abi::EIO)?;
            }
            // (refused, a lock is given up, and the folder may have gone)
            if alone && !self.relied_on() {
                return Ok(false);
            }
            self.journal = look(&self.at, db, folder).map_err(|_| abi::EIO)?.its;
            self.settled = alone;
            Ok(true)
        }

        /// The library's journal. If there is none, a name that nothing has. For
        /// a transaction that begins (`make`) the name of one to be made, which
        /// one that was kept from the last gets (journal_mode=PERSIST).
        pub fn journal(&mut self, db: &File, make: bool) -> PathBuf {
            let Some(folder) = &self.folder else { return with(&self.at, OLD_OWN) };
            if make {
                let _ = enter(folder);
            }
            if make && let Ok(name) = Name::new(db, folder) {
                let new = self.at.join(name.to_string());
                match &self.journal {
                    Some(old) if *old != new && std::fs::rename(old, &new).is_ok() => self.journal = Some(new),
                    Some(_) => {}
                    None => return new,
                }
            }
            // (`join` would take the whole path apart, at each read transaction)
            self.journal.clone().unwrap_or_else(|| with(&self.at, "/-"))
        }

        /// The process's shared lock on it again, whatever it had. false: it
        /// is not the guard any more.
        fn relied_on(&self) -> bool {
            self.folder.as_ref().is_some_and(|f| f.try_lock_shared().is_ok()) && self.is_there()
        }

        /// Whether it is where it was put. (C removes a link, but no folder.)
        pub fn is_there(&self) -> bool {
            self.folder.is_none() || is_at(&self.at, self.id)
        }

        /// `is_there`, also under another name: the folder that the database and
        /// it are in was renamed.
        pub fn is_found(&mut self, db: &File) -> bool {
            if self.is_there() {
                return true;
            }
            let Some(p) = self.folder.as_ref().and_then(now_at) else { return false };
            if !db.metadata().is_ok_and(|md| is_same(&database(&p), &md)) {
                return false;
            }
            self.journal = self.journal.take().and_then(|j| Some(p.join(j.file_name()?)));
            self.at = p;
            true
        }

        pub fn is_beside(&self, dir: &Path) -> bool {
            self.at.parent() == Some(dir)
        }

        /// This process relies on it no more: it goes, if no other does and
        /// there is nothing in it that somebody needs.
        pub fn give_back(self, db: &File) {
            self.removed(db);
            self.let_go();
        }

        /// Only the lock goes. (Explicitly: a process made by `fork` has a copy
        /// of the open folder.)
        pub fn let_go(&self) {
            if let Some(f) = &self.folder {
                let _ = f.unlock();
            }
        }

        /// Removes it, if this process is the last that relies on it. (Its lock
        /// is another one then, or none.)
        fn removed(&self, db: &File) -> bool {
            let Some(folder) = &self.folder else { return false };
            if folder.try_lock().is_err() {
                return false;
            }
            if !self.linked && self.is_there() && std::fs::remove_dir(&self.at).is_ok() {
                return true;
            }
            // (it has a journal, or another name by now)
            let gone = || {
                let p = now_at(folder)?;
                let at = if self.linked { p.with_file_name(self.at.file_name()?) } else { p.clone() };
                if !is_at(&at, self.id) || clear(&at, db, folder).ok()?.is_some() {
                    return None;
                }
                if self.linked {
                    if std::fs::read_dir(&p).ok()?.next().is_some() {
                        return None;
                    }
                    // (looked at right before: a program in C removes the link
                    // of a database without pages, and its journal is there then)
                    if linked_to(&at).ok()?.as_ref() != Some(&p) {
                        return None;
                    }
                    std::fs::remove_file(&at).ok()?;
                }
                std::fs::remove_dir(&p).ok()
            };
            gone().is_some()
        }

        /// By an open file of this process's own: the one there is is another's
        /// too (`fork`). false: it is not the guard any more.
        pub fn reopen(&mut self) -> bool {
            let Some(old) = &self.folder else { return true };
            let new = now_at(old).and_then(|p| File::open(p).ok()).filter(|f| f.try_lock_shared().is_ok());
            let Some(new) = new.filter(|_| self.is_there()) else { return false };
            self.let_go();
            self.folder = Some(new);
            true
        }
    }

    /// A file is where the guard is to be: a journal of a program in C, or of
    /// this library with `byte_range_locks`. Of a program that uses the
    /// database: the database is busy, and the journal stays. Else a crash left
    /// it, or the program keeps it for its next transaction. One that is to be
    /// rolled back is only taken by who has the database for itself (`alone`),
    /// and is there at every moment. Ok(false): it stays.
    ///
    /// A program may come, roll the journal back, commit and be gone between
    /// two looks at its locks. It has written the database then, whose time of
    /// that is another one, if it was not written just before (`stamp`).
    #[cold]
    fn replace(db: &File, at: &Path, alone: bool, until: std::time::Instant) -> std::result::Result<bool, i32> {
        use std::os::unix::fs::OpenOptionsExt;
        let Some(was) = stamp(db) else { return Ok(true) };
        if locks(db, true)? {
            return Err(abi::EAGAIN);
        }
        let mut o = std::fs::OpenOptions::new();
        let journal = match o.read(true).custom_flags(abi::host::O_NOFOLLOW).open(at) {
            Ok(f) => f,
            Err(e) if matches!(abi::errno_from_io(&e), abi::ENOENT | abi::ELOOP) => return Ok(true),
            // `Barred`, by one that is at work with it, or was. `alone`: nobody
            // is. Else that is waited for: whoever goes on now would do so
            // without a guard, though there is to be one in a moment.
            // (One that is `Barred` for long is so by a process that was stopped or
            // killed: who waits for that waits as for a lock.)
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                step("replace: denied");
                if alone && unbar(at, db) {
                    return Ok(true);
                }
                return match std::fs::symlink_metadata(at) {
                    Ok(md) if md.mode() & 0o777 == 0 && !alone => {
                        if std::time::Instant::now() > until {
                            return Err(abi::EAGAIN);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        Ok(true)
                    }
                    // (it may have been given back since)
                    Ok(_) => Ok(o.open(at).is_ok()),
                    Err(_) => Ok(true),
                };
            }
            Err(e) => return Err(abi::errno_from_io(&e)),
        };
        // (of this library's processes one at a time)
        let _ends = Unlocks(&journal);
        if journal.try_lock().is_err() || !journal.metadata().is_ok_and(|md| md.is_file() && is_same(at, &md)) {
            return Ok(true);
        }
        // (it is judged by the open file: another one may have its name by now)
        step("replace: open");
        match is_hot_file(&journal) && has_pages(db) {
            // (it stays; if it is another one by now, that is looked at)
            true if !alone => Ok(!journal.metadata().is_ok_and(|md| is_same(at, &md))),
            true => exchange(db, at, &journal, was),
            false => replace_cold(db, at, &journal, was),
        }
    }

    /// When the database was last written; None: so lately that the next time
    /// may be the same. The system's clock for that goes by steps, of some
    /// milliseconds, or where a file system knows no parts of a second, as it
    /// seems then, of one or two seconds.
    fn stamp(db: &File) -> Option<std::time::SystemTime> {
        use std::time::{Duration, SystemTime};
        let md = db.metadata().ok()?;
        let t = md.modified().ok()?;
        let step = if md.mtime_nsec() == 0 { Duration::from_millis(2100) } else { Duration::from_millis(20) };
        // (to either side: a clock may have been set back)
        let now = SystemTime::now();
        let since = now.duration_since(t).unwrap_or_else(|e| e.duration());
        (since >= step).then_some(t)
    }

    /// (A database without pages needs no journal: SQLite removes it.)
    fn has_pages(db: &File) -> bool {
        !db.metadata().is_ok_and(|md| md.len() == 0)
    }

    /// A journal nobody can open: SQLite takes one like that for one that is to
    /// be rolled back, cannot, and gives up, before it reads the database,
    /// changes it, or removes the journal. So no program that comes now does
    /// anything to the journal or makes another one in its place; one that has
    /// it open has a lock on the database (`locks`). Root's programs open it all
    /// the same, and nobody but its owner can do that to a journal.
    struct Barred<'a> {
        journal: &'a File,
        mode: u32,
        /// it is so for programs like this one
        holds: bool,
    }

    impl Barred<'_> {
        fn new<'a>(journal: &'a File, at: &Path) -> Result<Barred<'a>> {
            use std::os::unix::fs::PermissionsExt;
            let mode = journal.metadata()?.mode() & 0o7777;
            let is_set = journal.set_permissions(std::fs::Permissions::from_mode(0)).is_ok();
            let holds = is_set && File::open(at).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied);
            Ok(Barred { journal, mode, holds })
        }
    }

    impl Drop for Barred<'_> {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = self.journal.set_permissions(std::fs::Permissions::from_mode(self.mode));
        }
    }

    /// A journal of `db` that a process left `Barred` when it was killed can be
    /// opened again. Only by who is certain that none is at work with it.
    fn unbar(p: &Path, db: &File) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let is = std::fs::symlink_metadata(p).is_ok_and(|md| md.is_file() && md.mode() & 0o777 == 0);
        let Ok(md) = db.metadata() else { return false };
        is && std::fs::set_permissions(p, std::fs::Permissions::from_mode(md.mode() & 0o666)).is_ok()
    }

    /// `replace` for a journal without which nothing is lost: it is removed.
    fn replace_cold(db: &File, at: &Path, journal: &File, was: std::time::SystemTime) -> std::result::Result<bool, i32> {
        let is_it = || journal.metadata().is_ok_and(|md| is_same(at, &md));
        // (it stays where nobody may change the folder: then nothing is done to
        // it, which others would see at each of these reads)
        let folder = at.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        if !is_changeable(super::plat::may(folder, abi::W_OK))? {
            return Ok(false);
        }
        let Ok(barred) = Barred::new(journal, at) else { return Ok(true) };
        step("cold: barred");
        if !is_it() {
            return Ok(true);
        }
        if !barred.holds {
            // (a program may open it at any moment, and is not to lose it)
            drop(barred);
            let r = exchange(db, at, journal, was)?;
            // (no links, as on FAT)
            let goes = !r && !locks(db, true)? && !(is_hot_file(journal) && has_pages(db)) && is_it();
            return Ok(r || goes && std::fs::remove_file(at).is_ok());
        }
        if locks(db, true)? {
            return Err(abi::EAGAIN);
        }
        // (one that is gone by now may have used it: then it is not cold any
        // more, or not there, and is looked at anew)
        if (is_hot_file(journal) && has_pages(db)) || !is_it() {
            return Ok(true);
        }
        // (it stays where the system refuses it)
        Ok(std::fs::remove_file(at).map_or_else(|e| e.kind() == ErrorKind::NotFound, |()| true))
    }

    /// The file `from` gets the name `at`, if that is free. Whether it has it;
    /// else it has its own still.
    fn back(from: &Path, at: &Path) -> bool {
        match std::fs::hard_link(from, at) {
            Ok(()) => {
                let _ = std::fs::remove_file(from);
                true
            }
            Err(e) => e.kind() != ErrorKind::AlreadyExists && std::fs::rename(from, at).is_ok(),
        }
    }

    /// `replace` for a journal that is to be rolled back, or that a program may
    /// begin to use: a link to a folder that has it takes its place in one step.
    /// Where there are no links SQLite rolls it back where it is, and the guard
    /// is made after that.
    ///
    /// The rename that does it takes the place of whatever has the name then.
    /// That is the journal, as long as it is `Barred`. Where that does not hold
    /// (a program of root's, a journal of another user's) a program may, between
    /// the last look and the rename, roll the journal back and make its own: that
    /// one is gone then, and what the program has written stays half done if it
    /// is killed before it commits.
    fn exchange(db: &File, at: &Path, journal: &File, was: std::time::SystemTime) -> std::result::Result<bool, i32> {
        let base = database(at);
        let link = with(&base, LINK);
        let ours = db.metadata().map(|md| Id::of(&md));
        let mut all = (0..10).map(|i| with(&base, &format!("{FOLDER}{i}")));
        for p in all.clone().filter(|p| p.exists()) {
            let _ = is_left(&p, journal, ours.as_ref().ok());
        }
        let Some(folder) = all.find(|p| std::fs::create_dir(p).is_ok()) else { return Ok(false) };
        let own = File::open(&folder).and_then(|f| Name::new(db, &f)).map(|n| Name { count: None, ..n });
        let own = match own {
            Ok(n) => folder.join(n.to_string()),
            // (no descriptor is left)
            Err(e) => {
                let _ = std::fs::remove_dir(&folder);
                return Err(abi::errno_from_io(&e));
            }
        };
        let _ = std::fs::remove_file(&link);
        // (each step on the disk before the next)
        let ready = std::fs::hard_link(at, &own)
            .and_then(|()| std::os::unix::fs::symlink(folder.file_name().unwrap_or_default(), &link))
            .and_then(|()| std::fs::File::open(&folder)?.sync_all())
            .and_then(|()| sync_beside(at));
        // (that took a while. First nobody can come any more, then it is looked
        // who has: until the end of this function)
        let barred = Barred::new(journal, at);
        step("hot: barred");
        // (not known: one may have)
        let came = || locks(db, true).unwrap_or(true) || stamp(db) != Some(was);
        let before = came();
        let is_it = journal.metadata().is_ok_and(|md| is_same(at, &md));
        step("hot: looked");
        let done = ready.is_ok() && !before && is_it && std::fs::rename(&link, at).is_ok();
        step("hot: done");
        let after = done && came();
        let mut needless = !done;
        if after {
            // It is as it was, but not if the program had removed the journal
            // before the link took its name (that changes both files' times).
            // None has while it was `Barred`.
            let time = |md: Metadata| (md.ctime(), md.ctime_nsec());
            let gone = match (journal.metadata(), std::fs::symlink_metadata(at)) {
                (Ok(j), Ok(l)) => l.is_symlink() && time(j) < time(l),
                _ => false,
            };
            let gone = gone && !barred.as_ref().is_ok_and(|b| b.holds);
            needless = undo(at, &own, &folder, gone);
            step("hot: undone");
        }
        // (else the guard is there, with the journal in it, for who comes next:
        // that may be the only name it has)
        if needless {
            let _ = (std::fs::remove_file(&link), std::fs::remove_file(&own), std::fs::remove_dir(&folder));
        }
        let _ = sync_beside(at);
        if before && is_it || after { Err(abi::EAGAIN) } else { Ok(done || !is_it) }
    }

    /// The journal, `own` in the `folder`, takes the place of the link at `at`
    /// again, in one step: at no moment is there none, for which a program would
    /// take the database, half written, for a whole one. If it is `gone`, rolled
    /// back by who had it, the link goes. (What has the name is looked at right
    /// before: somebody may have made something there. A program in C removes the
    /// link of a database without pages only.) Whether the folder is of no use any
    /// more: not if the system refused it. (One that is `gone` is not to be found
    /// there: it would be rolled back once more.)
    fn undo(at: &Path, own: &Path, folder: &Path, gone: bool) -> bool {
        if gone {
            let _ = std::fs::remove_file(own);
        }
        match std::fs::read_link(at).is_ok_and(|to| Some(to.as_os_str()) == folder.file_name()) {
            true if gone => std::fs::remove_file(at).is_ok(),
            true => std::fs::rename(own, at).is_ok(),
            false => gone || back(own, at),
        }
    }

    /// The tests do something here, between two steps.
    #[cfg(not(test))]
    fn step(_: &str) {}
    #[cfg(test)]
    fn step(at: &str) {
        STEP.with_borrow_mut(|f| f.as_mut().map(|f| f(at)));
    }
    #[cfg(test)]
    type Step = Box<dyn FnMut(&str)>;
    #[cfg(test)]
    thread_local! {
        static STEP: std::cell::RefCell<Option<Step>> = const { std::cell::RefCell::new(None) };
    }

    /// Whether the folder was left by a crash in `exchange`: nobody relies on
    /// it, and it has nothing but names of the journal, and older ones of the
    /// same database, `ours`. Then it is removed.
    fn is_left(p: &Path, journal: &File, ours: Option<&Id>) -> bool {
        let (Ok(f), Ok(md), Ok(all)) = (File::open(p), journal.metadata(), std::fs::read_dir(p)) else { return false };
        let all: Vec<_> = all.filter_map(|e| Some(e.ok()?.path())).collect();
        let is_ours = |p: &PathBuf| p.file_name().and_then(|n| Name::parse(n.to_str()?)).is_some_and(|n| Some(&n.db) == ours);
        let _ends = Unlocks(&f);
        if !f.metadata().is_ok_and(|md| md.is_dir()) || f.try_lock().is_err() || !all.iter().all(|e| is_same(e, &md) || is_ours(e)) {
            return false;
        }
        all.iter().for_each(|e| drop(std::fs::remove_file(e)));
        std::fs::remove_dir(p).is_ok()
    }

    /// With the locks by `fcntl` a build without them has left its guard at the
    /// name `at` of a journal. Where the library's journal is now: in the
    /// folder, if it is to be rolled back, else at `at`, and the guard is
    /// gone. None: a process relies on it.
    #[cfg(feature = "byte_range_locks")]
    #[cold]
    pub fn make_way(at: &Path) -> Option<PathBuf> {
        let db = File::open(database(at)).ok()?;
        let _ends = Unlocks(&db);
        if is_old(at) {
            db.try_lock().ok()?;
            old_goes(at);
            return Some(at.into());
        }
        let folder = File::open(at).ok()?;
        let _ends = Unlocks(&folder);
        folder.try_lock().ok()?;
        if !is_same(at, &folder.metadata().ok()?) {
            return None;
        }
        if let Some(p) = clear(at, &db, &folder).ok()? {
            return Some(p);
        }
        if is_link(at) {
            let p = std::fs::canonicalize(at).ok()?;
            std::fs::remove_file(at).ok()?;
            let _ = std::fs::remove_dir(p);
        } else {
            std::fs::remove_dir(at).ok()?;
        }
        Some(at.into())
    }

    #[cfg(feature = "host")]
    #[cfg(test)]
    mod tests {
        // (they lock as C does, which std cannot: with nix, by `host`)
        use super::*;

        /// A folder of the test's own with a database `a` of a page whose count
        /// of changes is 7.
        struct Dir(PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        fn dir(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("crt-guard-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir(&d).unwrap();
            database_of(&d.join("a"), 7);
            Dir(d)
        }
        fn database_of(p: &Path, count: u32) {
            let mut page = [0; 512];
            page[24..28].copy_from_slice(&count.to_be_bytes());
            std::fs::write(p, page).unwrap();
        }
        fn open(p: &Path) -> File {
            std::fs::OpenOptions::new().read(true).write(true).open(p).unwrap()
        }
        /// A lock of a program in C on the database `p`, for as long as the file
        /// is open.
        fn c_locks(p: &Path, ty: i32) -> File {
            let f = open(p);
            let fl = nix::libc::flock { l_type: ty as i16, l_whence: 0, l_start: DATABASE.start, l_len: 1, l_pid: 0 };
            nix::fcntl::fcntl(&f, nix::fcntl::FcntlArg::F_OFD_SETLK(&fl)).unwrap();
            f
        }
        const HOT: &[u8] = b"\xd9\xd5\x05\xf9 a journal";

        /// SQLite in C takes the right to search from an empty folder whose size
        /// is 0, as on btrfs: the journal is made, found and removed all the same.
        #[test]
        fn a_folder_that_lost_its_mode_is_entered() {
            use std::os::unix::fs::PermissionsExt;
            let d = dir("mode");
            let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
            let db = std::fs::OpenOptions::new().read(true).write(true).open(&a).unwrap();
            let mut g = Guard::take(&db, &db.metadata().unwrap(), &at, true).unwrap().unwrap();
            let as_c = || std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o644)).unwrap();
            let j = g.journal(&db, true);
            as_c();
            entered(&j, || std::fs::write(&j, b"hot")).unwrap();
            as_c();
            assert_eq!(by_name(at.clone()), j);
            as_c();
            assert_eq!(g.look(&db, true), Ok(true));
            assert_eq!(g.journal.as_ref(), Some(&j));
            as_c();
            entered(&j, || std::fs::remove_file(&j)).unwrap();
            as_c();
            g.give_back(&db);
            assert!(!at.exists());
        }

        #[test]
        fn names_of_journals_say_whose_they_are() {
            let name = |db: u64, folder: u64, count| Name { db: Id(db, 5), folder: Id(folder, 6), count };
            for n in [name(1, 2, Some(0xffff_ffff)), name(u64::MAX, 0, None)] {
                assert_eq!(Name::parse(&n.to_string()), Some(n));
            }
            for s in ["", "1-2-3-4", "1-2-3-4-5-6", "app.db-journal", "1-2-3-x-5"] {
                assert_eq!(Name::parse(s), None, "{s}");
            }
            let was = name(1, 2, Some(7));
            // (both copied; the database replaced, by another and by its copy)
            assert!(was.came_along(&name(3, 4, Some(90))) && !was.came_along(&name(3, 2, Some(90))));
            assert!(was.came_along(&name(3, 2, Some(7))) && was.came_along(&name(3, 2, Some(8))));
            assert!(!was.came_along(&name(3, 2, Some(6))) && !was.came_along(&name(3, 2, Some(9))) && !was.came_along(&name(3, 2, None)));
            assert!(!name(1, 2, None).came_along(&name(3, 2, Some(1))));
            // (a time that one side does not know, or neither)
            for (a, b, may) in [(5, 5, true), (5, 0, true), (0, 5, true), (0, 0, true), (5, 6, false)] {
                assert_eq!(Id(1, a).may_be(&Id(1, b)), may);
                assert!(!Id(1, a).may_be(&Id(2, b)));
                let is = |db, count| Name { db: Id(db, 5), folder: Id(2, b), count };
                assert_eq!(Name { db: Id(1, 5), folder: Id(2, a), count: Some(7) }.came_along(&is(3, Some(90))), !may);
            }
            // (fewer changes than the journal has seen; the count goes round)
            for (was, now, later) in [(Some(5), Some(5), false), (Some(5), Some(6), false), (Some(5), Some(9), false), (Some(u32::MAX), Some(0), false),
                (Some(5), Some(4), true), (Some(5), Some(1), true), (Some(0), Some(u32::MAX), true), (None, None, false), (None, Some(3), false), (Some(5), None, false)]
            {
                assert_eq!(name(1, 2, was).is_later(&name(1, 2, now)), later, "{was:?} {now:?}");
            }
        }

        /// The list of locks as the system gives it: whole records from the one on
        /// whose turn it is, as the list is then, a page of them, or one that is
        /// larger (a lock and those who wait for it). `moves`: what happens to the
        /// list before each page, and which record is the first of that.
        struct Pages<'a, M: FnMut(&mut Vec<String>, usize)> {
            list: &'a std::cell::RefCell<(Vec<String>, M, u32)>,
            page: usize,
            next: usize,
            rest: Vec<u8>,
        }
        impl<M: FnMut(&mut Vec<String>, usize)> std::io::Read for Pages<'_, M> {
            fn read(&mut self, to: &mut [u8]) -> Result<usize> {
                // (what is left of the last page first, then a new one, but no more
                // records than fill the request)
                let mut left = to.len().min(self.rest.len());
                to[..left].copy_from_slice(&self.rest[..left]);
                self.rest.drain(..left);
                if left < to.len() {
                    let (list, moves, n) = &mut *self.list.borrow_mut();
                    moves(list, self.next);
                    *n += 1;
                    for l in list.iter().skip(self.next) {
                        let has = self.rest.len();
                        if has > 0 && (has + l.len() > self.page || has >= to.len() - left) {
                            break;
                        }
                        self.rest.extend_from_slice(l.as_bytes());
                        self.next += 1;
                    }
                    let n = (to.len() - left).min(self.rest.len());
                    to[left..left + n].copy_from_slice(&self.rest[..n]);
                    self.rest.drain(..n);
                    left += n;
                }
                Ok(left)
            }
        }
        fn reads(list: Vec<String>, page: usize, moves: impl FnMut(&mut Vec<String>, usize)) -> (String, u32) {
            let list = std::cell::RefCell::new((list, moves, 0));
            let all = read_whole(|| Ok(Pages { list: &list, page, next: 0, rest: Vec::new() })).unwrap();
            (String::from_utf8(all).unwrap(), list.into_inner().2)
        }

        /// A lock that is held all the time is seen, whatever the list has before
        /// it, and whichever others go meanwhile.
        #[test]
        fn a_lock_at_the_cut_is_seen() {
            let line = |i: usize| format!("1: FLOCK  ADVISORY  WRITE {} 08:01:{} 0 EOF\n", 100_000 + i, 26_000_000 + i);
            let waits = |n: usize| line(3) + &(0..n).map(|i| line(i).replace(": ", ": -> ")).collect::<String>();
            let others = |n: usize| (0..n).map(line).collect::<Vec<_>>();
            let alike = |n: usize| (0..n).map(|_| line(1)).collect::<Vec<_>>();
            let ours = line(400_000);
            for page in [4096, 65536] {
                for before in [others(0), others(90), others(600), alike(300), [others(50), vec![waits(20)]].concat(),
                    [others(50), vec![waits(45)]].concat(), [vec![waits(200)], alike(100)].concat()]
                {
                    for (at, behind) in (0..=before.len()).rev().step_by(7).flat_map(|at| [0, 80].map(|b| (at, b))) {
                        let mut list = [before.clone(), others(behind)].concat();
                        list.insert(at, ours.clone());
                        let len: usize = list.iter().map(String::len).sum();
                        let what = format!("page {page}, {} before, at {at}, {behind} behind", before.len());
                        let (all, n) = reads(list.clone(), page, |_, _| {});
                        assert!(all == list.concat() && n as usize <= 2 * (4 + len / 2000), "{what}: {n} pages");
                        // one that goes, or some, before the second page, the third ...
                        for (gone, when) in [1, 2, 30].into_iter().flat_map(|g| [1, 2, 3].map(|w| (g, w))) {
                            let mut n = 0;
                            let (all, _) = reads(list.clone(), page, |l, _| {
                                if n == when {
                                    l.drain(..gone.min(l.iter().position(|l| *l == ours).unwrap()));
                                }
                                n += 1;
                            });
                            assert!(all.contains(&ours), "{what}: {gone} go before page {when}");
                        }
                    }
                }
            }
            // It never holds still: others come and go all the time, by chance.
            let (mut x, mut most) = (1u64, 0);
            for _ in 0..3000 {
                let mut list = others(75);
                list.push(ours.clone());
                let (all, n) = reads(list, 4096, |l, _| {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    if x >> 63 == 0 && l.len() < 90 { l.insert(0, line(9000)) } else if l.len() > 60 { drop(l.remove(0)) }
                });
                most = most.max(n);
                assert!(all.contains(&ours));
            }
            assert!(most <= 8 * READINGS as u32, "{most}");
        }

        /// The worst that others can do: a lock before the held one goes just before
        /// the page that would begin with that, and is back for the next reading.
        /// Two readings with the same cuts are the same then, and both without it.
        #[test]
        fn a_lock_at_the_same_cut_twice_is_seen() {
            let line = |i: usize| format!("1: FLOCK  ADVISORY  WRITE {} 08:01:{} 0 EOF\n", 100_000 + i, 26_000_000 + i);
            let lists = (20..400).step_by(9).map(|n| (4096, n, 0)).chain([(4096, 1000, 0), (16384, 300, 0), (16384, 700, 0), (65536, 1500, 0), (4096, 200, 20), (4096, 201, 35)]);
            let mut cuts = 0;
            for (page, many, wait) in lists {
                // (the second is in the way of others, and it is the first that goes)
                let mut list: Vec<_> = (0..many).map(line).collect();
                (0..wait).for_each(|i| list[1] += &line(5000 + i).replace(": ", ": -> "));
                for held in 1..many {
                    let (all, _) = reads(list.clone(), page, |l, first| {
                        if first == 0 {
                            l.clone_from(&list);
                        } else if first == held && l.len() == many {
                            l.remove(0);
                            cuts += 1;
                        }
                    });
                    assert!(all.contains(&list[held]), "page {page}, {many} locks, at {held}");
                }
            }
            // (it was missed that often in one reading)
            assert!(cuts > 200, "{cuts}");
        }

        #[test]
        fn a_folder_is_changeable() {
            let of = |errno: i32| is_changeable(Err(std::io::Error::from_raw_os_error(errno)));
            assert_eq!((is_changeable(Ok(())), of(abi::EACCES), of(abi::EPERM), of(abi::EROFS)), (Ok(true), Ok(false), Ok(false), Ok(false)));
            assert_eq!((of(abi::EMFILE), of(abi::ENFILE), of(abi::ENOSPC)), (Err(abi::EMFILE), Err(abi::ENFILE), Ok(true)));
        }

        /// A program that has one file locked many times is in nobody's way.
        #[test]
        fn many_locks_alike() {
            let d = std::env::temp_dir().join(format!("crt-alike-{}", std::process::id()));
            std::fs::write(&d, "").unwrap();
            let all: Vec<_> = (0..200).map(|_| File::open(&d).unwrap()).collect();
            all.iter().for_each(|f| f.lock_shared().unwrap());
            let r: Vec<_> = (0..5).map(|_| locks(&all[0], true)).collect();
            std::fs::remove_file(&d).unwrap();
            assert_eq!(r, [Ok(false); 5]);
        }

        /// /proc/locks is read to its end: it gives a page of the system's at a
        /// time.
        #[test]
        fn a_lock_among_many_is_found() {
            let d = dir("many-locks");
            let a = d.0.join("a");
            let held: Vec<File> = (0..200)
                .map(|i| {
                    let f = File::create(d.0.join(i.to_string())).unwrap();
                    f.lock().unwrap();
                    f
                })
                .collect();
            assert!(proc_locks().unwrap().len() > 2 * 4096 && locks(&open(&a), true) == Ok(false));
            let c = c_locks(&a, nix::libc::F_RDLCK);
            assert_eq!((locks(&open(&a), true), locks(&open(&a), false)), (Ok(true), Ok(false)));
            // (given back, not only closed: a process that another test starts
            // just then has a copy for a moment)
            let none = nix::libc::flock { l_type: nix::libc::F_UNLCK as i16, l_whence: 0, l_start: 0, l_len: 0, l_pid: 0 };
            nix::fcntl::fcntl(&c, nix::fcntl::FcntlArg::F_OFD_SETLK(&none)).unwrap();
            drop((c, held));
            assert_eq!(locks(&open(&a), true), Ok(false));
        }

        /// The name says of a file whose number was given again that it is
        /// another one, and longest names have room.
        #[test]
        fn names_are_of_one_file() {
            let d = dir("names");
            let long = d.0.join("n".repeat(247));
            for p in [d.0.join("a"), long] {
                database_of(&p, 1);
                let first = Id::of(&std::fs::metadata(&p).unwrap());
                std::fs::remove_file(&p).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(20));
                database_of(&p, 1);
                let md = std::fs::metadata(&p).unwrap();
                assert_ne!(Id::of(&md), first);
                for end in [JOURNAL, LINK, &format!("{FOLDER}0")] {
                    std::fs::write(with(&p, end), HOT).unwrap();
                    std::fs::remove_file(with(&p, end)).unwrap();
                }
                std::fs::write(with(&p, JOURNAL), HOT).unwrap();
                let f = open(&p);
                #[cfg(not(feature = "byte_range_locks"))]
                assert!(Guard::take(&f, &md, &with(&p, JOURNAL), true).unwrap().unwrap().journal.is_some());
                let _ = f;
            }
        }

        #[cfg(not(feature = "byte_range_locks"))]
        mod guards {
            use super::*;

            fn take(db: &Path, alone: bool) -> std::result::Result<Option<Guard>, i32> {
                Guard::take(&open(db), &std::fs::metadata(db).unwrap(), &with(db, JOURNAL), alone)
            }
            fn some(db: &Path, alone: bool) -> Guard {
                take(db, alone).unwrap().unwrap()
            }
            /// The names in the folder.
            fn names(d: &Path) -> Vec<String> {
                let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
                v.sort();
                v
            }

            /// The last that relies on a guard removes it, whoever made it, and
            /// one that nobody relied on is taken over.
            #[test]
            fn the_last_removes_it() {
                let d = dir("last");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                let (one, two) = (some(&a, false), some(&a, false));
                assert!(at.is_dir());
                one.give_back(&open(&a));
                assert!(at.is_dir());
                two.give_back(&open(&a));
                assert_eq!(names(&d.0), ["a"]);
                // (left by a crash)
                std::fs::create_dir(&at).unwrap();
                for alone in [false, true] {
                    let g = some(&a, alone);
                    assert!(g.journal.is_none() && at.is_dir());
                    g.give_back(&open(&a));
                    assert_eq!(names(&d.0), ["a"]);
                }
            }

            /// Readers that come and go at once are never refused and leave
            /// nothing; while one has it, it is there.
            #[test]
            fn many_at_once() {
                let d = dir("many");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                std::thread::scope(|s| {
                    for _ in 0..8 {
                        s.spawn(|| {
                            for _ in 0..300 {
                                let g = some(&a, false);
                                assert!(at.is_dir() && g.is_there() && g.journal.is_none());
                                g.give_back(&open(&a));
                            }
                        });
                    }
                });
                assert_eq!(names(&d.0), ["a"]);
            }

            /// Which journal of those in the folder is the database's.
            #[test]
            fn a_journal_found() {
                let d = dir("found");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                let leave = |db: &Path| {
                    let mut g = some(db, true);
                    let p = g.journal(&open(db), true);
                    std::fs::write(&p, HOT).unwrap();
                    g.give_back(&open(db));
                    p
                };
                // its own, by who may write and who only reads; and under the
                // database's next name
                let p = leave(&a);
                assert_eq!(some(&a, false).journal, Some(p.clone()));
                assert_eq!(some(&a, true).journal, Some(p.clone()));
                assert_eq!(by_name(at.clone()), p);
                let (b, b_at) = (d.0.join("b"), d.0.join("b-journal"));
                std::fs::rename(&a, &b).unwrap();
                std::fs::rename(&at, &b_at).unwrap();
                let found = some(&b, true).journal.unwrap();
                assert_eq!(found, b_at.join(p.file_name().unwrap()));

                // both copied
                std::fs::create_dir(d.0.join("copy")).unwrap();
                let (c, c_at) = (d.0.join("copy/b"), d.0.join("copy/b-journal"));
                database_of(&c, 99);
                std::fs::create_dir(&c_at).unwrap();
                std::fs::copy(&found, c_at.join(p.file_name().unwrap())).unwrap();
                for alone in [false, true] {
                    assert_eq!(some(&c, alone).journal, Some(c_at.join(p.file_name().unwrap())));
                }

                // (an older one beside it, of a copy that was made before; two
                // that nothing tells apart)
                let older = c_at.join("9-9-9-9-5");
                std::fs::write(&older, HOT).unwrap();
                assert_eq!(take(&c, true).err(), Some(abi::EIO));
                assert!(older.exists() && c_at.join(p.file_name().unwrap()).exists());
                database_of(&c, 7);
                assert_eq!(some(&c, true).journal, Some(c_at.join(p.file_name().unwrap())));

                // the database replaced by a copy of what it is, by none and by
                // another: not while somebody relies on the folder
                std::fs::rename(&b, d.0.join("old")).unwrap();
                database_of(&b, 8);
                assert_eq!(some(&b, true).journal, Some(found.clone()));
                database_of(&b, 90);
                let other = some(&b, false);
                assert_eq!(other.journal, None);
                assert!(some(&b, true).journal.is_none() && found.exists());
                other.give_back(&open(&d.0.join("old")));
                assert!(found.exists());
                let g = some(&b, true);
                assert!(g.journal.is_none() && !found.exists());
                g.give_back(&open(&b));
                assert!(!b_at.exists());
            }

            /// Two journals of one database, which was copied and copied back:
            /// the one of the state it has now is taken, and the other one
            /// never, also if the process ends in between. Where nothing tells
            /// them apart nothing is changed.
            #[test]
            fn two_journals_of_one_database() {
                let d = dir("two");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                std::fs::create_dir(&at).unwrap();
                let (db, folder) = (Id::of(&std::fs::metadata(&a).unwrap()), Id::of(&std::fs::metadata(&at).unwrap()));
                let [now, later, much_later] = [7, 8, 40].map(|n| Name { db, folder, count: Some(n) }.to_string());
                std::fs::write(at.join(&now), HOT).unwrap();
                std::fs::write(at.join(&later), HOT).unwrap();
                for alone in [false, true] {
                    let g = some(&a, alone);
                    assert_eq!(g.journal, Some(at.join(&now)));
                    assert!(alone || at.join(&later).exists());
                    g.give_back(&open(&a));
                    assert!(at.join(&now).exists());
                }
                // (rolled back, and the process has ended)
                std::fs::remove_file(at.join(&now)).unwrap();
                let g = some(&a, true);
                assert!(g.journal.is_none());
                g.give_back(&open(&a));
                assert_eq!(names(&d.0), ["a"]);

                for (count, both) in [(8, [&now, &later]), (7, [&later, &much_later])] {
                    database_of(&a, count);
                    std::fs::create_dir(&at).unwrap();
                    both.iter().for_each(|n| std::fs::write(at.join(n), HOT).unwrap());
                    let before = names(&at);
                    for alone in [false, true] {
                        assert_eq!(take(&a, alone).err(), Some(abi::EIO));
                    }
                    assert_eq!(names(&at), before);
                    std::fs::remove_dir_all(&at).unwrap();
                }
            }

            /// A database that was written in the future, by a clock that was
            /// set back since, is one as any other; and where a file system
            /// knows only seconds a time is waited for that is another one.
            #[test]
            fn times_of_a_database() {
                let d = dir("times");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                let now = std::time::SystemTime::now();
                let set = |t| open(&a).set_modified(t).unwrap();
                for journal in [HOT, &[0; 28]] {
                    std::fs::write(&at, journal).unwrap();
                    set(now + std::time::Duration::from_secs(3600));
                    let g = some(&a, true);
                    assert_eq!(g.journal.is_some(), journal == HOT);
                    g.journal.iter().for_each(|p| std::fs::remove_file(p).unwrap());
                    g.give_back(&open(&a));
                }
                let seconds = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
                let at = |s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s);
                // (asked within the two seconds, which a busy machine may miss)
                let fresh = || {
                    let t = at(seconds());
                    set(t);
                    let is = stamp(&open(&a));
                    (t.elapsed().unwrap().as_secs() < 2).then_some(is)
                };
                assert_eq!((0..50).find_map(|_| fresh()), Some(None));
                let seconds = seconds();
                set(at(seconds - 3));
                assert_eq!(stamp(&open(&a)), Some(at(seconds - 3)));
            }

            /// The database was copied over by an older state of it, or that has
            /// the number of the one removed: its journal is not rolled back, nor
            /// is the database used without it, and nothing is changed. Its own
            /// state is, also by who does not know when the files were made.
            #[test]
            fn a_journal_of_a_later_state() {
                let d = dir("later");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                std::fs::create_dir(&at).unwrap();
                let (db, folder) = (Id::of(&std::fs::metadata(&a).unwrap()), Id::of(&std::fs::metadata(&at).unwrap()));
                for (db, folder) in [(db, folder), (Id(db.0, 0), Id(folder.0, 0)), (db, Id(folder.0, 0))] {
                    let journal = at.join(Name { db, folder, count: Some(7) }.to_string());
                    std::fs::write(&journal, HOT).unwrap();
                    for (now, refused) in [(7, false), (8, false), (6, true), (1, true)] {
                        database_of(&a, now);
                        let was = std::fs::read(&a).unwrap();
                        for alone in [false, true] {
                            match take(&a, alone) {
                                Err(e) => assert!(refused && e == abi::EIO, "{now}"),
                                Ok(g) => {
                                    let g = g.unwrap();
                                    assert!(!refused && g.journal.as_ref() == Some(&journal), "{now}");
                                    g.give_back(&open(&a));
                                }
                            }
                            assert_eq!((std::fs::read(&a).unwrap(), std::fs::read(&journal).unwrap()), (was.clone(), HOT.to_vec()));
                        }
                        assert_eq!(by_name(at.clone()), if refused { at.clone() } else { journal.clone() });
                    }
                    std::fs::remove_file(&journal).unwrap();
                }
            }

            /// A folder that cannot go (a file of somebody else's is in it) is
            /// relied on by a shared lock, as any other.
            #[test]
            fn one_that_cannot_go() {
                let d = dir("stays");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                std::fs::create_dir(&at).unwrap();
                std::fs::write(at.join("x"), HOT).unwrap();
                let g = some(&a, true);
                assert!(g.journal.is_none());
                let f = File::open(&at).unwrap();
                assert!(f.try_lock().is_err() && f.try_lock_shared().is_ok());
                g.give_back(&open(&a));
                assert_eq!(names(&at), ["x"]);
            }

            /// A journal that is not to be rolled back goes with the guard, and
            /// one of another file does not.
            #[test]
            fn cold_journals_go() {
                let d = dir("cold");
                let a = d.0.join("a");
                for cold in [&b""[..], &[0; 28]] {
                    let mut g = some(&a, true);
                    std::fs::write(g.journal(&open(&a), true), cold).unwrap();
                    g.give_back(&open(&a));
                    assert_eq!(names(&d.0), ["a"]);
                }
            }

            /// A journal that is kept for the next transaction says of which it
            /// is then.
            #[test]
            fn a_kept_journal_has_the_next_name() {
                let d = dir("kept");
                let a = d.0.join("a");
                let mut g = some(&a, true);
                let first = g.journal(&open(&a), true);
                std::fs::write(&first, [0; 28]).unwrap();
                g.journal = Some(first.clone());
                database_of(&a, 8);
                assert_eq!(g.journal(&open(&a), false), first);
                let next = g.journal(&open(&a), true);
                assert!(next != first && next.exists() && !first.exists() && g.journal(&open(&a), false) == next);
            }

            /// The database's folder was renamed while the guard was there; the
            /// database was, and another one has its name.
            #[test]
            fn renamed_meanwhile() {
                let d = dir("renamed");
                let (one, two) = (d.0.join("one"), d.0.join("two"));
                std::fs::create_dir(&one).unwrap();
                database_of(&one.join("a"), 1);
                let db = open(&one.join("a"));
                let g = some(&one.join("a"), true);
                std::fs::rename(&one, &two).unwrap();
                g.give_back(&db);
                assert_eq!(names(&two), ["a"]);

                let a = d.0.join("a");
                let (old, g) = (open(&a), some(&a, true));
                std::fs::rename(&a, d.0.join("a.1")).unwrap();
                database_of(&a, 3);
                let mut new = some(&a, true);
                let journal = new.journal(&open(&a), true);
                std::fs::write(&journal, HOT).unwrap();
                g.give_back(&old);
                assert!(journal.exists() && new.is_there());
                // (and if the new one's process ends without a word)
                let g = some(&a, false);
                new.let_go();
                g.give_back(&old);
                assert!(journal.exists());
            }

            /// The journal of a program in C that a crash left: it is there at
            /// every moment, and in the guard then.
            #[test]
            fn a_journal_of_c_is_taken_over() {
                let d = dir("c-hot");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                std::fs::write(&at, HOT).unwrap();
                // (one that only reads leaves it)
                assert!(take(&a, false).unwrap().is_none() && at.is_file());
                // (the folder of one that was killed before the exchange)
                std::fs::create_dir(d.0.join("a-ox-jrn0")).unwrap();
                std::fs::hard_link(&at, d.0.join("a-ox-jrn0/x")).unwrap();
                // (and an empty one)
                std::fs::create_dir(d.0.join("a-ox-jrn7")).unwrap();
                let older = Name { db: Id::of(&std::fs::metadata(&a).unwrap()), folder: Id(1, 1), count: None };
                std::fs::write(d.0.join("a-ox-jrn0").join(older.to_string()), HOT).unwrap();
                let g = some(&a, true);
                assert!(g.linked && at.is_dir() && at.is_symlink());
                let journal = g.journal.clone().unwrap();
                assert_eq!(std::fs::read(&journal).unwrap(), HOT);
                assert_eq!(names(&d.0), ["a", "a-journal", "a-ox-jrn0"]);
                let mode = |p: &str| std::fs::metadata(d.0.join(p)).unwrap().mode();
                assert_eq!(mode("a-ox-jrn0") & 0o666, mode("a") & 0o666);
                // given back it stays, and is found under another name too
                g.give_back(&open(&a));
                std::fs::rename(&a, d.0.join("b")).unwrap();
                std::fs::rename(&at, d.0.join("b-journal")).unwrap();
                let b = d.0.join("b");
                let g = some(&b, true);
                std::fs::remove_file(g.journal.as_ref().unwrap()).unwrap();
                g.give_back(&open(&b));
                assert_eq!(names(&d.0), ["b"]);
            }

            /// A program in C that uses the database keeps its journal
            /// (ox-sqlite issue 237); one that only reads keeps out who writes.
            #[test]
            fn a_journal_in_use_is_left() {
                let d = dir("c-live");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                std::fs::write(&at, HOT).unwrap();
                let c = c_locks(&a, nix::libc::F_WRLCK);
                for alone in [false, true] {
                    assert_eq!(take(&a, alone).err(), Some(abi::EAGAIN));
                }
                drop(c);
                let _c = c_locks(&a, nix::libc::F_RDLCK);
                assert_eq!(take(&a, true).err(), Some(abi::EAGAIN));
                assert_eq!((std::fs::read(&at).unwrap(), names(&d.0)), (HOT.to_vec(), vec!["a".into(), "a-journal".into()]));
            }

            /// It came between the two looks: its journal is there again, but
            /// not if it has removed it itself.
            #[test]
            fn a_program_that_comes_meanwhile() {
                let d = dir("c-comes");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                let db = open(&a);
                std::fs::write(&at, HOT).unwrap();
                let was = db.metadata().unwrap().modified().unwrap();
                let ino = std::fs::metadata(&at).unwrap().ino();
                let is_there = || (std::fs::metadata(&at).unwrap().ino(), names(&d.0).len()) == (ino, 2);
                let c = c_locks(&a, nix::libc::F_WRLCK);
                assert_eq!(exchange(&db, &at, &open(&at), was), Err(abi::EAGAIN));
                assert!(is_there());
                assert_eq!(replace_cold(&db, &at, &open(&at), was), Err(abi::EAGAIN));
                assert!(is_there());
                // (it was here and has gone: it has written the database)
                drop(c);
                std::thread::sleep(std::time::Duration::from_millis(30));
                database_of(&a, 9);
                assert_eq!(exchange(&db, &at, &open(&at), was), Err(abi::EAGAIN));
                assert!(is_there());
                // (it was killed, and has left a journal where a cold one was)
                assert!(matches!(replace_cold(&db, &at, &open(&at), was), Ok(true) | Err(abi::EAGAIN)));
                assert!(is_there());
                // (it has removed the journal, and made one)
                let old = open(&at);
                std::fs::remove_file(&at).unwrap();
                std::fs::write(&at, HOT).unwrap();
                let ino = std::fs::metadata(&at).unwrap().ino();
                assert_eq!(exchange(&db, &at, &old, was), Ok(true));
                assert_eq!((std::fs::metadata(&at).unwrap().ino(), names(&d.0).len()), (ino, 2));
                // (`back` takes no name that somebody has by now)
                std::fs::write(d.0.join("x"), "old").unwrap();
                assert!(!back(&d.0.join("x"), &at));
                assert_eq!((std::fs::metadata(&at).unwrap().ino(), names(&d.0).len()), (ino, 3));
            }

            /// Does `f` at each step of `g` (`step`).
            fn at_steps<T>(f: impl FnMut(&str) + 'static, g: impl FnOnce() -> T) -> T {
                STEP.set(Some(Box::new(f)));
                let r = g();
                STEP.set(None);
                r
            }
            /// Whether this process opens any file (root's does).
            fn opens_all(d: &Path) -> bool {
                use std::os::unix::fs::PermissionsExt;
                std::fs::write(d.join("no"), "").unwrap();
                std::fs::set_permissions(d.join("no"), std::fs::Permissions::from_mode(0)).unwrap();
                let r = File::open(d.join("no")).is_ok();
                std::fs::remove_file(d.join("no")).unwrap();
                r
            }

            /// While a journal is taken over it is there at each step, and no
            /// program that comes can open it, and so none makes its own in its
            /// place, which would be lost: until it is where it was, or in the
            /// guard.
            #[test]
            fn nobody_opens_a_journal_that_is_taken_over() {
                use std::cell::RefCell;
                use std::rc::Rc;
                let d = dir("c-barred");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                let all = opens_all(&d.0);
                for (journal, comes) in [(HOT, false), (HOT, true), (&[0; 512][..], false), (&[0; 512][..], true)] {
                    std::fs::write(&at, journal).unwrap();
                    let was = std::fs::metadata(&at).unwrap();
                    let (seen, c) = (Rc::new(RefCell::new(Vec::new())), Rc::new(RefCell::new(None)));
                    let (to, lock, p, db) = (seen.clone(), c.clone(), at.clone(), a.clone());
                    let steps = move |step: &str| {
                        if step.starts_with("take") || step.starts_with("replace") {
                            return;
                        }
                        // (after the exchange it is the folder)
                        let is = File::open(&p).map_or_else(|e| e.kind().to_string(), |f| if f.metadata().unwrap().is_dir() { "folder" } else { "open" }.into());
                        to.borrow_mut().push(format!("{step}, {is}"));
                        // a program that got a lock, as the last look has been
                        if comes && step == "hot: looked" {
                            *lock.borrow_mut() = Some(c_locks(&db, nix::libc::F_RDLCK));
                        }
                    };
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    let r = at_steps(steps, || take(&a, true));
                    let closed = if all { "open" } else { "permission denied" };
                    let hot = [("barred", closed), ("looked", closed), ("done", "folder"), ("undone", closed)].map(|(s, is)| format!("hot: {s}, {is}"));
                    match (journal == HOT, comes) {
                        (true, false) => {
                            assert_eq!(*seen.borrow(), hot[..3]);
                            let g = r.unwrap().unwrap();
                            let p = g.journal.clone().unwrap();
                            assert_eq!((std::fs::read(&p).unwrap(), std::fs::metadata(&p).unwrap().mode()), (HOT.to_vec(), was.mode()));
                            std::fs::remove_file(p).unwrap();
                            g.give_back(&open(&a));
                        }
                        (true, true) => {
                            assert_eq!(*seen.borrow(), hot);
                            assert_eq!(r.err(), Some(abi::EAGAIN));
                            let md = std::fs::metadata(&at).unwrap();
                            assert_eq!((std::fs::read(&at).unwrap(), md.ino(), md.mode()), (HOT.to_vec(), was.ino(), was.mode()));
                            std::fs::remove_file(&at).unwrap();
                        }
                        // (exchanged as one that is needed, if any program opens it)
                        (false, true) if all => {
                            assert_eq!(r.err(), Some(abi::EAGAIN));
                            std::fs::remove_file(&at).unwrap();
                        }
                        _ => {
                            assert!(seen.borrow().iter().all(|s| all || s == "cold: barred, permission denied"), "{seen:?}");
                            let g = r.unwrap().unwrap();
                            assert!(all || g.journal.is_none() && !g.linked);
                            g.give_back(&open(&a));
                        }
                    }
                    c.take();
                    assert_eq!(names(&d.0), ["a"]);
                }
            }

            /// The guard is a link, and is given back by another process while
            /// this one takes it: a program in C may have its journal there then,
            /// at any step, and keeps it.
            #[test]
            fn a_journal_in_the_place_of_a_link_is_left() {
                let d = dir("link-gone");
                let (a, at, folder) = (d.0.join("a"), d.0.join("a-journal"), d.0.join("a-ox-jrn0"));
                for when in ["take: found", "take: gone"] {
                    std::os::unix::fs::symlink("a-ox-jrn0", &at).unwrap();
                    if when == "take: found" {
                        std::fs::create_dir(&folder).unwrap();
                    }
                    let (p, f, db) = (at.clone(), folder.clone(), a.clone());
                    let c = std::rc::Rc::new(std::cell::RefCell::new(None));
                    let lock = c.clone();
                    let comes = move |step: &str| {
                        if step == when && lock.borrow().is_none() {
                            std::fs::remove_file(&p).unwrap();
                            let _ = std::fs::remove_dir(&f);
                            *lock.borrow_mut() = Some(c_locks(&db, nix::libc::F_WRLCK));
                            std::fs::write(&p, HOT).unwrap();
                        }
                    };
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    let r = at_steps(comes, || take(&a, false));
                    assert!(c.borrow().is_some(), "{when}");
                    assert_eq!((r.err(), std::fs::read(&at).ok()), (Some(abi::EAGAIN), Some(HOT.to_vec())), "{when}");
                    assert_eq!(names(&d.0), ["a", "a-journal"]);
                    std::fs::remove_file(&at).unwrap();
                }
                // (nobody has it: the folder is made again)
                std::os::unix::fs::symlink("a-ox-jrn0", &at).unwrap();
                let g = some(&a, false);
                assert!(g.linked && folder.is_dir());
                g.give_back(&open(&a));
                assert_eq!(names(&d.0), ["a"]);
            }

            /// One that only reads waits while another one takes the journal over,
            /// and has a guard then: it never reads on without.
            #[test]
            fn a_reader_waits_for_one_that_takes_a_journal_over() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("two-readers");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                if opens_all(&d.0) {
                    return;
                }
                let mode = |m| std::fs::set_permissions(&at, std::fs::Permissions::from_mode(m)).unwrap();
                std::fs::write(&at, [0; 28]).unwrap();
                mode(0);
                std::thread::sleep(std::time::Duration::from_millis(25));
                let (p, mut n) = (at.clone(), 0);
                let other = move |step: &str| {
                    n += (step == "replace: denied") as u32;
                    if n == 1 {
                        std::fs::remove_file(&p).unwrap();
                        n += 1;
                    }
                };
                let g = at_steps(other, || some(&a, false));
                assert!(at.is_dir() && !g.linked);
                g.give_back(&open(&a));
                // (one that nobody of this library's has closed to it)
                std::fs::write(&at, [0; 28]).unwrap();
                mode(0o200);
                assert!(take(&a, false).unwrap().is_none() && at.is_file());
            }

            /// Readers of a database in a folder that may not be changed are in
            /// nobody's way, nor in each other's: nothing is done to the journal.
            #[test]
            fn readers_in_a_folder_that_may_not_be_changed() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("readers");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                if opens_all(&d.0) {
                    return;
                }
                std::fs::write(&at, [0; 28]).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(25));
                let mode = |m| std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(m)).unwrap();
                mode(0o555);
                let was = std::fs::metadata(&at).unwrap();
                let all = std::thread::scope(|s| {
                    let one = || (0..200).all(|_| File::open(&at).is_ok() && take(&a, false).is_ok_and(|g| g.is_none()));
                    let all: Vec<_> = (0..4).map(|_| s.spawn(one)).collect();
                    all.into_iter().all(|t| t.join().unwrap())
                });
                let is = std::fs::metadata(&at).unwrap();
                mode(0o755);
                assert!(all && (is.ctime(), is.ctime_nsec()) == (was.ctime(), was.ctime_nsec()));
            }

            /// Where the folder may not be changed a journal stays, and that is
            /// said at once.
            #[test]
            fn a_folder_that_may_not_be_changed() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("not-changed");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                if opens_all(&d.0) {
                    return;
                }
                let mode = |m| std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(m)).unwrap();
                for journal in [HOT, &[0; 28]] {
                    std::fs::write(&at, journal).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    let was = std::fs::metadata(&at).unwrap().mode();
                    mode(0o555);
                    let r = [false, true].map(|alone| take(&a, alone).map(|g| g.is_none()));
                    mode(0o755);
                    assert_eq!(r, [Ok(true); 2]);
                    assert_eq!((std::fs::read(&at).unwrap(), std::fs::metadata(&at).unwrap().mode()), (journal.to_vec(), was));
                }
            }

            /// Who was stopped while it took a journal over is not waited for long.
            #[test]
            fn a_journal_that_stays_barred() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("stays-barred");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                if opens_all(&d.0) {
                    return;
                }
                std::fs::write(&at, [0; 28]).unwrap();
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0)).unwrap();
                let n = std::rc::Rc::new(std::cell::Cell::new(0));
                let looks = n.clone();
                let r = at_steps(move |step| looks.set(looks.get() + (step == "replace: denied") as u32), || take(&a, false));
                assert!(r.err() == Some(abi::EAGAIN) && (1..60).contains(&n.get()), "{}", n.get());
            }

            /// A journal that was rolled back meanwhile is not kept, also where the
            /// link to it cannot be removed.
            #[test]
            fn a_journal_that_is_gone_is_not_found_again() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("gone");
                let (at, folder) = (d.0.join("a-journal"), d.0.join("f"));
                if opens_all(&d.0) {
                    return;
                }
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("j"), HOT).unwrap();
                std::os::unix::fs::symlink("f", &at).unwrap();
                let mode = |m| std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(m)).unwrap();
                mode(0o555);
                let needless = undo(&at, &folder.join("j"), &folder, true);
                mode(0o755);
                assert!(!needless && at.is_symlink() && !folder.join("j").exists());
            }

            /// The exchange is to be undone, and the system refuses that, or says
            /// strange times of the files: the journal is there all the same.
            #[test]
            fn a_journal_that_cannot_go_back_is_kept() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("not-back");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                if opens_all(&d.0) {
                    return;
                }
                for refused in [true, false] {
                    std::fs::write(&at, HOT).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    let c = std::rc::Rc::new(std::cell::RefCell::new(None));
                    let (lock, dir, db, p) = (c.clone(), d.0.clone(), a.clone(), at.clone());
                    let steps = move |step: &str| match step {
                        "hot: looked" => *lock.borrow_mut() = Some(c_locks(&db, nix::libc::F_RDLCK)),
                        "hot: done" if refused => std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap(),
                        // (the link is younger than what was done to the journal)
                        "hot: done" => {
                            std::thread::sleep(std::time::Duration::from_millis(25));
                            std::fs::rename(&p, dir.join("x")).unwrap();
                            std::fs::rename(dir.join("x"), &p).unwrap();
                        }
                        _ => {}
                    };
                    let r = at_steps(steps, || take(&a, true));
                    std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(0o755)).unwrap();
                    assert_eq!(r.err(), Some(abi::EAGAIN));
                    c.take();
                    assert_eq!(at.is_symlink(), refused);
                    let g = some(&a, true);
                    let p = g.journal.clone().expect("the journal");
                    assert_eq!(std::fs::read(&p).unwrap(), HOT);
                    std::fs::remove_file(p).unwrap();
                    g.give_back(&open(&a));
                    let _ = std::fs::remove_file(d.0.join("a-ox-link"));
                    assert_eq!(names(&d.0), ["a"]);
                }
            }

            /// While a cold journal is looked at, its program ends its transaction
            /// and begins the next: the journal at the name is another one, and
            /// live, and stays.
            #[test]
            fn the_next_journal_is_not_taken_for_the_last() {
                let d = dir("next");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                for (last, when) in [(HOT, "replace: open"), (&[0; 28][..], "replace: open"), (&[0; 28], "cold: barred")] {
                    std::fs::write(&at, last).unwrap();
                    let c = std::rc::Rc::new(std::cell::RefCell::new(None));
                    let (lock, p, db) = (c.clone(), at.clone(), a.clone());
                    let next = move |step: &str| {
                        if step == when && lock.borrow().is_none() {
                            let c = c_locks(&db, nix::libc::F_WRLCK);
                            std::fs::remove_file(&p).unwrap();
                            std::fs::write(&p, [HOT, b"next"].concat()).unwrap();
                            *lock.borrow_mut() = Some((c, std::fs::metadata(&p).unwrap().ino()));
                        }
                    };
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    let r = at_steps(next, || take(&a, false));
                    let ino = c.take().unwrap().1;
                    assert_eq!((r.err(), std::fs::metadata(&at).unwrap().ino()), (Some(abi::EAGAIN), ino), "{when}");
                    assert_eq!(names(&d.0), ["a", "a-journal"]);
                    std::fs::remove_file(&at).unwrap();
                }
            }

            /// A process was killed as it took a journal over, and nobody can
            /// open that: the next one can, but not one that only reads.
            #[test]
            fn a_journal_left_barred_is_opened_again() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("left-barred");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                let bar = |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0)).unwrap();
                std::fs::write(&at, HOT).unwrap();
                bar(&at);
                std::thread::sleep(std::time::Duration::from_millis(25));
                assert!(opens_all(&d.0) || take(&a, false).err() == Some(abi::EAGAIN) && at.is_file());
                // (before the exchange, and after it)
                for _ in 0..2 {
                    let g = some(&a, true);
                    let p = g.journal.clone().unwrap();
                    assert_eq!(std::fs::read(&p).unwrap(), HOT);
                    bar(&p);
                    g.give_back(&open(&a));
                }
                let g = some(&a, true);
                std::fs::remove_file(g.journal.as_ref().unwrap()).unwrap();
                g.give_back(&open(&a));
                assert_eq!(names(&d.0), ["a"]);
            }

            /// A journal that a program keeps for its next transaction is in
            /// nobody's way, also of who only reads.
            #[test]
            fn a_cold_journal_of_c_goes() {
                let d = dir("c-cold");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                for (alone, cold) in [(false, &b""[..]), (true, &[0; 512]), (false, &[0; 512])] {
                    std::fs::write(&at, cold).unwrap();
                    let g = some(&a, alone);
                    assert!(at.is_dir() && (opens_all(&d.0) || !g.linked && g.journal.is_none()));
                    g.give_back(&open(&a));
                    assert_eq!(names(&d.0), ["a"]);
                }
                // (that of a database without pages, whatever it says)
                std::fs::write(&a, "").unwrap();
                std::fs::write(&at, HOT).unwrap();
                assert!(some(&a, false).journal.is_none() || opens_all(&d.0));
            }

            /// What versions 0.2.23 to 0.2.25 left.
            #[test]
            fn guards_of_older_versions() {
                let d = dir("old");
                let (a, at, own) = (d.0.join("a"), d.0.join("a-journal"), d.0.join("a-journal-ox"));
                for hot in [false, true] {
                    std::os::unix::fs::symlink(OLD, &at).unwrap();
                    if hot {
                        std::fs::write(&own, HOT).unwrap();
                    }
                    let g = some(&a, false);
                    assert_eq!(g.journal, hot.then(|| own.clone()));
                    g.give_back(&open(&a));
                    assert!(is_old(&at) && own.exists() == hot);
                    let g = some(&a, true);
                    assert_eq!((g.journal.is_some(), own.exists()), (hot, false));
                    if let Some(p) = &g.journal {
                        assert_eq!(std::fs::read(p).unwrap(), HOT);
                        std::fs::remove_file(p).unwrap();
                    }
                    g.give_back(&open(&a));
                    assert_eq!(names(&d.0), ["a"]);
                }
            }

            /// A process made by `fork` takes the guard by a lock of its own,
            /// and what the parent's open file has goes (a copy of it here).
            #[test]
            fn a_copy_of_a_guard() {
                let d = dir("copy");
                let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
                let parent = some(&a, true);
                let mut child = some(&a, true);
                // (its own is given back, not only closed: a process that another
                // test starts just then has a copy for a moment)
                child.let_go();
                child.folder = Some(parent.folder.as_ref().unwrap().try_clone().unwrap());
                assert!(child.reopen());
                // (the lock of the open file they had both is gone)
                assert!(!child.removed(&open(&a)) || !at.exists());
                assert!(!at.exists());
            }

            /// Who may write the database may make a journal in the folder.
            #[test]
            fn the_folder_is_for_who_writes_the_database() {
                use std::os::unix::fs::PermissionsExt;
                let d = dir("mode");
                let a = d.0.join("a");
                for (db, folder) in [(0o644, 0o755), (0o600, 0o700), (0o666, 0o777), (0o664, 0o775)] {
                    std::fs::set_permissions(&a, std::fs::Permissions::from_mode(db)).unwrap();
                    let g = some(&a, true);
                    assert_eq!(std::fs::metadata(d.0.join("a-journal")).unwrap().mode() & 0o777, folder);
                    g.give_back(&open(&a));
                }
            }
        }

        /// The other build finds a journal that was left as it was taken over.
        #[cfg(feature = "byte_range_locks")]
        #[test]
        fn a_journal_left_barred_is_opened() {
            use std::os::unix::fs::PermissionsExt;
            let d = dir("way-barred");
            let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
            let journal = || {
                std::fs::write(&at, HOT).unwrap();
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0)).unwrap();
            };
            journal();
            assert_eq!(entered(&at, || std::fs::read(&at)).unwrap(), HOT);
            std::fs::remove_file(&at).unwrap();
            journal();
            // (one is at work with it)
            let f = open(&a);
            f.try_lock().unwrap();
            let r = entered(&at, || std::fs::read(&at));
            assert!(r.is_err() || std::fs::metadata(&at).unwrap().mode() & 0o777 == 0);
        }

        /// The other build finds a guard: who relies on it is not disturbed,
        /// and a journal is found in it.
        #[cfg(feature = "byte_range_locks")]
        #[test]
        fn a_guard_left_makes_way() {
            let d = dir("way");
            let (a, at) = (d.0.join("a"), d.0.join("a-journal"));
            let folder = |at: &Path| {
                std::fs::create_dir(at).unwrap();
                File::open(at).unwrap()
            };
            let f = folder(&at);
            f.try_lock_shared().unwrap();
            assert_eq!(make_way(&at), None);
            // (not only closed: a process that is being started has a copy)
            f.unlock().unwrap();
            assert_eq!(make_way(&at), Some(at.clone()));
            assert!(!at.exists());
            // a journal, in the folder and by a link to it
            for link in [false, true] {
                let at_folder = if link { with(&a, "-ox-jrn0") } else { at.clone() };
                let name = Name::new(&open(&a), &folder(&at_folder)).unwrap().to_string();
                std::fs::write(at_folder.join(&name), HOT).unwrap();
                if link {
                    std::os::unix::fs::symlink("a-ox-jrn0", &at).unwrap();
                }
                assert_eq!(make_way(&at), Some(at.join(&name)));
                std::fs::remove_file(at.join(&name)).unwrap();
                // (it was given back by closing it: a process that another test
                // starts just then has a copy for a moment)
                let again = || make_way(&at).or_else(|| Some(std::thread::sleep(std::time::Duration::from_millis(1))).and(None));
                assert_eq!((0..5000).find_map(|_| again()), Some(at.clone()));
                assert!(!at.is_symlink() && !at.exists() && !at_folder.exists());
            }
            // an older version's
            std::os::unix::fs::symlink(OLD, &at).unwrap();
            std::fs::write(with(&at, OLD_OWN), HOT).unwrap();
            let db = open(&a);
            db.try_lock_shared().unwrap();
            assert_eq!(make_way(&at), None);
            db.unlock().unwrap();
            assert_eq!(make_way(&at), Some(at.clone()));
            assert_eq!(std::fs::read(&at).unwrap(), HOT);
        }
    }
}

/// What a kernel gives the processes that have one file open, given to the
/// instances (`Core`s) of this process: byte-range locks (`fcntl`'s), and
/// shared memory for the one use a library makes of it (`Index`). Each
/// instance is a process to the others (D31); to other processes they are
/// one, with the locks of all of them.
///
/// A file opened to be kept (`Runtime::keeping`) is this process's alone from
/// when an instance has it until the last such descriptor is closed (D40). An
/// instance has it when it gives a lock back while it has another one: SQLite
/// locks a byte (PENDING) to ask for the file, then its range, and gives the
/// byte back. Every lock through such a descriptor is one no other process
/// may have, not even to read; but until then a lock given back is given
/// back, so who was refused the range is in nobody's way.
///
/// Memory is not shared with another process, so none may use an index
/// meanwhile (D50): the first lock takes all of it (`State::own`).
///
/// A child made by `fork` is another process, but has a copy of all this, and
/// the parent's open files, whose locks are the files' and so count as its own
/// (ox-sqlite issue 111). So a process has tables of its own (`tables`), and
/// what the child opens locks by its own files; the copy it leaves alone
/// (`Use::is_copy`). When the parent has ended the child gives back the locks
/// it has by the copy, if it opens the file anew and they are in its way
/// (`let_go_of`), or takes the file over before it writes by the copy
/// (`Use::take_over`).
pub(super) mod shared {
    use super::abi;
    use std::collections::HashMap;
    use std::fs::File;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

    pub type Id = (u64, u64);
    /// What instances share: a file, or the index of a database's log. That
    /// is found by the database's id, as SQLite finds it in a process: the
    /// -shm file may have been removed, or have another name for each of the
    /// database's. An id is one file's for as long as the state found by it
    /// is there, which has the file open; and a file is only one of these at
    /// a time (`Use::new`).
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Key {
        File(Id),
        Index(Id),
    }
    pub type OsFile = Arc<File>;
    /// What keeps a file's id.
    #[cfg(unix)]
    pub type Held = OsFile;
    #[cfg(windows)]
    pub type Held = Arc<super::Open>;

    fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct Range {
        owner: u64,
        start: i64,
        end: i64,
        write: bool,
        /// no other process may have the range, whatever the instance does
        /// with it (a file to be kept)
        alone: bool,
    }

    impl Range {
        /// The process has the range by an exclusive lock.
        fn exclusive(&self) -> bool {
            self.write || self.alone
        }
        fn meets(&self, start: i64, end: i64) -> bool {
            self.start < end && start < self.end
        }
    }

    /// The bytes of an index in each of the parts it is mapped by.
    pub const PART: usize = 32768;
    /// The bytes before the first part's page numbers.
    pub const HEAD: usize = 136;
    /// The first of the header's two copies.
    const HEADER: std::ops::Range<usize> = 0..48;
    /// The byte of an index's file that whoever uses it has a read lock on
    /// (SQLite's UNIX_SHM_DMS): who gets a write lock on it is the first.
    pub const MARK: (i64, i64) = (128, 129);
    /// The byte whoever adds to the log has an exclusive lock on
    /// (WAL_WRITE_LOCK).
    pub const WRITER: i64 = 120;
    /// The byte whoever copies the log into the database has one on
    /// (WAL_CKPT_LOCK).
    #[cfg(target_os = "linux")]
    #[cfg_attr(feature = "byte_range_locks", allow(dead_code))]
    pub const COPIER: i64 = 121;
    /// The bytes who reads the log has a shared lock on one of (WAL_READ_LOCK).
    const READERS: (i64, i64) = (123, 128);
    /// Page numbers in a part; the hash table's slots are after them.
    const PAGES: usize = 4096;
    const SLOTS: usize = 8192;

    /// The memory of SQLite's index of a write-ahead log (the -shm file),
    /// which its instances share: each has a copy in its own memory
    /// (`IndexCopy`), and this one is what they bring theirs together by.
    /// The file itself has a header of zeros while it is used (`State::own`),
    /// and the index when the last instance has gone (`State::leave`).
    ///
    /// The format is SQLite's documented one ("WAL-File Format", version
    /// 3007000): a header (the last frame at 16, the log's salts at 32),
    /// twice, and what checkpoints and readers note, `HEAD` bytes in all;
    /// then, for each frame of the log in turn, its page's number, and in
    /// each part a hash table that finds a page's frames in the part.
    #[derive(Default)]
    pub struct Index {
        parts: Vec<Box<[u8]>>,
        /// an instance is gone with stores in its copy that nobody got
        lost: bool,
        /// another database has the name of this one's (`Use::new`)
        displaced: bool,
        /// `State::lapses` when it was made. (None: nobody has made it from the log
        /// yet.)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        as_of: Option<u64>,
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
    }

    /// Whether a log is as the header `h` of its index says: the salts are the
    /// same, and no commit follows the last one. (Frames without one may: of a
    /// transaction that was rolled back, or whose process ended. SQLite writes
    /// over them.) `read`: eight bytes of it.
    #[cfg(target_os = "linux")]
    pub fn is_logs(h: &[u8], read: impl Fn(u64) -> Option<[u8; 8]>) -> bool {
        let page = h[14] as u64 | (h[15] as u64) << 8;
        let frame = (page & 0xfe00) + ((page & 1) << 16) + 24;
        let last = u32_at(h, 16) as u64;
        let salts = |at| read(at).is_some_and(|b| b == h[32..40]);
        // (no log: it was copied into the database and cut)
        // (a frame: its page, 0 or, at a commit, the database's size, the salts)
        let commits = |at| read(at).is_none_or(|b| b[4..] != [0; 4]);
        (salts(16) || last == 0 && read(0).is_none())
            && !(last..).map(|n| 32 + n * frame).take_while(|at| salts(at + 8)).any(commits)
    }

    /// Which frames an index of header `new` has that one of header `old`
    /// has not, as places (part * PAGES + page number in the part). An index
    /// only grows while its log's salts are the same.
    fn news(old: &[u8], new: &[u8]) -> std::ops::Range<usize> {
        let last = |h| u32_at(h, 16) as usize;
        let first = if old[32..40] == new[32..40] && last(old) <= last(new) { last(old) } else { 0 };
        // (the first frame, 1, is after the header)
        let place = |frame: usize| frame + HEAD / 4 - 1;
        place(first + 1)..place(last(new) + 1)
    }

    /// Adds to a part of an index the frames of `new` (places in the part)
    /// that `from` has, as SQLite does (walIndexAppend). The whole part is
    /// copied where SQLite clears it, or something of it: at its first
    /// frame, and where there is a number from before.
    pub fn append(to: &mut [u8], from: &[u8], first_part: bool, new: std::ops::Range<usize>) {
        let begin = if first_part { HEAD / 4 } else { 0 };
        for place in new {
            let n = (place - begin + 1) as u16;
            let at = place * 4;
            let slot = |k: usize| PAGES * 4 + k % SLOTS * 2;
            let mut found = None;
            if place != begin && u32_at(to, at) == 0 {
                let hash = u32_at(from, at) as usize * 383;
                for k in hash..hash + SLOTS {
                    let v = u16::from_le_bytes([from[slot(k)], from[slot(k) + 1]]);
                    if v == n {
                        found = Some(slot(k));
                    }
                    if v == n || v == 0 {
                        break;
                    }
                }
            }
            let Some(slot) = found else {
                to[begin * 4..].copy_from_slice(&from[begin * 4..]);
                return;
            };
            to[at..at + 4].copy_from_slice(&from[at..at + 4]);
            to[slot..slot + 2].copy_from_slice(&n.to_le_bytes());
        }
    }

    /// Calls `copy` for each part that has some of `places`: the part, and
    /// the places in it.
    fn by_part(places: std::ops::Range<usize>, mut copy: impl FnMut(usize, std::ops::Range<usize>)) {
        let mut at = places.start;
        while at < places.end {
            let part = at / PAGES;
            let end = places.end.min((part + 1) * PAGES);
            copy(part, at - part * PAGES..end - part * PAGES);
            at = end;
        }
    }

    struct State {
        /// whose locks they are (`Shared::process`)
        process: u32,
        /// the descriptor this process locks the file by, and whether it can write
        os: OsFile,
        writable: bool,
        /// the instances' locks
        locks: Vec<Range>,
        /// the instances that have the file, for whom this process keeps it
        keepers: Vec<u64>,
        /// the ranges it keeps
        kept: Vec<(i64, i64)>,
        /// it may have others from the system, only while an instance has them
        lent: bool,
        index: Index,
        /// a database's file, not an index's
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        database: bool,
        /// the lock the instances' ones come to (`mode`: what the process has
        /// for it)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        needs: super::LockMode,
        /// the file
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        id: Id,
        /// where it was last
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        name: Option<std::path::PathBuf>,
        /// what keeps other programs from the database while this process has a
        /// lock on it (`keep_out`)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        guard: Option<super::foreign::Guard>,
        /// there is none, but a journal that is to be rolled back, by another
        /// process: this one may only read
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        left: bool,
        /// the instances that had a lock when the guard was found to be gone:
        /// another program may have written since they read, so they write no
        /// more until they have given their locks back
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        outdated: Vec<u64>,
        /// how often that was found: an index from before says nothing of its
        /// log any more, also to an instance that comes later (`Index::as_of`)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        lapses: u64,
        /// the guard was gone and is there again, but whether the log is as the
        /// index says is not known yet: an instance was adding to it
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        unsure: bool,
        /// another program was found to use the database
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        met: bool,
        /// the database has pages (`keep_out`)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        begun: bool,
        /// the instances with a descriptor that can write the file
        #[cfg(target_os = "linux")]
        writers: Vec<u64>,
        #[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
        mode: super::LockMode,
        #[cfg(all(windows, feature = "byte_range_locks"))]
        guards: Vec<Guard>,
        /// (after `os`: a file that was removed goes when it is closed)
        #[cfg(windows)]
        #[cfg_attr(feature = "byte_range_locks", allow(dead_code))]
        open: Held,
    }

    /// A lock the system gave this process: its range, whether it is
    /// exclusive, and what gives it back.
    #[cfg(all(windows, feature = "byte_range_locks"))]
    pub type Guard = (i64, i64, bool, file_guard::FileGuard<Arc<File>>);

    #[cfg(all(windows, feature = "byte_range_locks"))]
    fn guard(os: &OsFile, start: i64, end: i64, exclusive: bool) -> Result<Guard, i32> {
        use file_guard::Lock;
        let len = if end == i64::MAX { 1usize << 40 } else { (end - start) as usize };
        let lock = if exclusive { Lock::Exclusive } else { Lock::Shared };
        file_guard::try_lock(os.clone(), lock, start as usize, len)
            .map(|g| (start, end, exclusive, g))
            .map_err(|e| abi::errno_from_io(&e))
    }

    /// `[start, end)` without `holes`.
    fn outside(start: i64, end: i64, holes: impl Iterator<Item = (i64, i64)>) -> Vec<(i64, i64)> {
        let mut left = vec![(start, end)];
        for (a, b) in holes {
            left = left
                .into_iter()
                .flat_map(|(s, e)| if b <= s || a >= e { [(s, e), (0, 0)] } else { [(s, a), (b, e)] })
                .filter(|(s, e)| s < e)
                .collect();
        }
        left
    }

    impl State {
        /// Takes (or, `F_UNLCK`, gives back) a range from other processes.
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        fn os_lock(&mut self, start: i64, end: i64, ty: i32) -> Result<(), i32> {
            use nix::fcntl::{FcntlArg, fcntl};
            fcntl(&self.os, FcntlArg::F_OFD_SETLK(&flock(start, end, ty))).map(|_| ()).map_err(|e| abi::errno_from_host(e as i32))
        }
        /// The type of another process's lock in the way (`F_UNLCK`: none).
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        fn os_test(&mut self, start: i64, end: i64, ty: i32, _index: bool) -> Result<i32, i32> {
            use nix::{fcntl::{FcntlArg, fcntl}, libc};
            let mut fl = flock(start, end, ty);
            fcntl(&self.os, FcntlArg::F_OFD_GETLK(&mut fl)).map_err(|e| abi::errno_from_host(e as i32))?;
            Ok(match fl.l_type as i32 {
                libc::F_RDLCK => abi::F_RDLCK,
                libc::F_WRLCK => abi::F_WRLCK,
                _ => abi::F_UNLCK,
            })
        }

        // (std's lock, flock(2)'s: the whole file, by what the strictest of
        // the locks needs, those asked for and those there are. On macOS it is
        // in the way of `fcntl`'s, on Linux not: `foreign`; on Windows of every
        // other handle that reads or writes the file)
        #[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
        fn os_lock(&mut self, start: i64, end: i64, ty: i32) -> Result<(), i32> {
            use super::LockMode;
            #[cfg(not(target_os = "linux"))]
            let _ = (start, end);
            let want = if ty == abi::F_WRLCK || !self.kept.is_empty() || self.locks.iter().any(Range::exclusive) {
                LockMode::Exclusive
            } else if ty == abi::F_RDLCK || !self.locks.is_empty() {
                LockMode::Shared
            } else {
                LockMode::None
            };
            #[cfg(target_os = "linux")]
            let (needs, want) = {
                // Linux gives a shared lock up when it refuses to make it an
                // exclusive one, and another process could write what this one
                // is in the middle of reading. So who can write a database has
                // it for itself from the start, also to read; and one that a
                // reader has is asked for only if nobody else has it.
                if self.mode == LockMode::Shared && want == LockMode::Exclusive && super::foreign::shares(&self.os)? {
                    return Err(abi::EAGAIN);
                }
                if want == LockMode::None {
                    self.let_in();
                }
                (want, if self.database && self.writable && want == LockMode::Shared { LockMode::Exclusive } else { want })
            };
            #[cfg(windows)]
            let want = {
                // Windows exchanges no lock for another: the one there is goes
                // first. So who can write a file has it for itself from the
                // start, also to read, and until no instance has a lock.
                if want == LockMode::None {
                    self.open.lost.store(false, Ordering::Release);
                } else if self.open.lost.load(Ordering::Acquire) {
                    // (one who goes on with what it has read would write old
                    // pages over what somebody else has committed)
                    return if ty == abi::F_UNLCK { Ok(()) } else { Err(abi::EAGAIN) };
                }
                if self.mode == LockMode::None && want != LockMode::None {
                    // (by the handle the instances read by: `plat::opened`)
                    (self.os, self.writable) = self.open.handle();
                }
                match (self.mode, want) {
                    (LockMode::Shared, LockMode::Exclusive) => return self.alone(),
                    (LockMode::None, LockMode::Shared) if self.open.writers.load(Ordering::Acquire) > 0 => LockMode::Exclusive,
                    (LockMode::Exclusive, LockMode::Shared) => LockMode::Exclusive,
                    _ => want,
                }
            };
            super::apply_std_lock(&self.os, self.mode, want)?;
            #[cfg(target_os = "linux")]
            {
                // (what is asked for, not what is had for it, is in the way of
                // another program that reads. A database's first lock: after
                // the guard is there, `keep_out`)
                let later = self.database && self.guard.is_none() && super::foreign::is_database(start, end);
                if needs > self.needs && !later {
                    let r = super::foreign::locks(&self.os, needs == LockMode::Exclusive);
                    if r != Ok(false) {
                        let _ = super::apply_std_lock(&self.os, want, self.mode);
                        return Err(r.err().unwrap_or(abi::EAGAIN));
                    }
                }
                self.needs = needs;
            }
            self.mode = want;
            Ok(())
        }
        #[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
        fn os_test(&mut self, start: i64, end: i64, ty: i32, index: bool) -> Result<i32, i32> {
            use super::LockMode;
            #[cfg(not(target_os = "linux"))]
            let _ = (start, end);
            let had = self.mode;
            // (no guard could be made, and a program may have come since: the
            // journal may be the one it writes, and is not to be rolled back)
            #[cfg(target_os = "linux")]
            if self.database && self.guard.is_none() && had != LockMode::None && super::foreign::is_database(start, end)
                && super::foreign::locks(&self.os, false)?
            {
                return Err(abi::EIO);
            }
            // Where this process reads a database, nobody has a part of it
            // locked for writing. That others read it too is no conflict:
            // SQLite asks here whether a writer is alive (the RESERVED byte,
            // which is never locked for reading), and would take a crashed
            // one's journal for a live one's and not roll it back.
            if had == LockMode::Exclusive || (had == LockMode::Shared && (ty == abi::F_RDLCK || !index)) {
                return Ok(abi::F_UNLCK);
            }
            // (Windows has to give up what there is to try for more. This is
            // an index's, by one who only reads it: what keeps others from
            // writing is the lock of the database)
            #[cfg(windows)]
            if had == LockMode::Shared {
                let _ = self.os.unlock();
                let free = self.os.try_lock().is_ok();
                let _ = self.os.unlock();
                self.mode = if self.os.try_lock_shared().is_ok() { had } else { LockMode::None };
                return Ok(if free && self.mode == had { abi::F_UNLCK } else { abi::F_RDLCK });
            }
            let want = if ty == abi::F_RDLCK { LockMode::Shared } else { LockMode::Exclusive };
            #[cfg(target_os = "linux")]
            if super::foreign::locks(&self.os, want == LockMode::Exclusive)? {
                return Ok(abi::F_WRLCK);
            }
            match super::apply_std_lock(&self.os, had, want) {
                Ok(()) => super::apply_std_lock(&self.os, want, had).map(|()| abi::F_UNLCK),
                Err(abi::EAGAIN) => Ok(abi::F_WRLCK),
                Err(e) => Err(e),
            }
        }

        /// The file for this process alone, which has a lock on it with others,
        /// since instances only read it. That lock goes first, and another
        /// process may write the file before this one has it again. So it is
        /// refused while an instance reads, as SQLite in C is refused its
        /// commit then. But who reads a database in WAL mode has a lock all
        /// the time; there others may not write, since the index is this
        /// process's (`own`). Should somebody have written all the same, what
        /// is read next would not fit what has been read: there are only errors
        /// then (`Open::lost`).
        #[cfg(all(windows, not(feature = "byte_range_locks")))]
        #[cold]
        fn alone(&mut self) -> Result<(), i32> {
            use super::LockMode;
            // (SQLite counts the changes of a database in its first bytes)
            let version = |f: &File| {
                let mut b = [0; 100];
                let n = std::os::windows::fs::FileExt::seek_read(f, &mut b, 0).ok()?;
                Some((f.metadata().ok()?.len(), n, b))
            };
            if !self.locks.is_empty() && !self.open.indexed.load(Ordering::Acquire) {
                return Err(abi::EAGAIN);
            }
            let open = self.open.clone();
            let _nobody_reads = open.file.write().unwrap_or_else(PoisonError::into_inner);
            let before = version(&self.os);
            super::apply_std_lock(&self.os, self.mode, LockMode::None)?;
            self.mode = LockMode::None;
            let r = super::apply_std_lock(&self.os, LockMode::None, LockMode::Exclusive);
            if r.is_ok() {
                self.mode = LockMode::Exclusive;
            } else if super::apply_std_lock(&self.os, LockMode::None, LockMode::Shared).is_ok() {
                self.mode = LockMode::Shared;
            }
            if !self.locks.is_empty() && (self.mode == LockMode::None || before.is_none() || version(&self.os) != before) {
                self.open.lost.store(true, Ordering::Release);
                return Err(abi::EAGAIN);
            }
            r
        }

        #[cfg(all(windows, feature = "byte_range_locks"))]
        fn os_lock(&mut self, start: i64, end: i64, ty: i32) -> Result<(), i32> {
            let write = ty == abi::F_WRLCK;
            let has: Vec<(i64, i64, bool)> =
                self.guards.iter().filter(|g| g.0 < end && start < g.1).map(|g| (g.0, g.1, g.2)).collect();
            if ty == abi::F_UNLCK {
                return self.unlock(start, end, has);
            }
            // What the process has it keeps, and asks only for the rest: a
            // lock given back to be asked for again is one that another
            // process may get meanwhile.
            let enough = has.iter().filter(|g| !write || g.2).map(|g| (g.0, g.1));
            let missing = outside(start, end, enough);
            let reads: Vec<_> = has.iter().filter(|g| !g.2).map(|g| (g.0, g.1)).collect();
            // Windows has no exchange of a shared lock for an exclusive one:
            // the shared one must go first. So nobody may ask for the range
            // meanwhile, which SQLite's lock on PENDING, two bytes before
            // it, is for: whoever wants to read a database or to have it
            // alone locks that first. (SQLite's own Windows VFS has it for
            // each exclusive lock, its unix VFS not when it goes from
            // reading straight to that, as a log is closed; and for the mark
            // of an index that is one of the bytes `own` has by then.) One that
            // this process has already will do, also a shared one of another
            // instance, which would be in the way: nobody else can have the
            // range for itself then, so what was given up is there to be had
            // again.
            let _pending = match write && !reads.is_empty() && start >= 2 {
                true if !self.guards.iter().any(|g| g.0 <= start - 2 && start - 1 <= g.1) => {
                    Some(guard(&self.os, start - 2, start - 1, true)?)
                }
                _ => None,
            };
            if write {
                self.guards.retain(|g| g.2 || g.1 <= start || end <= g.0);
            }
            let new: Result<Vec<_>, i32> = missing.into_iter().map(|(s, e)| guard(&self.os, s, e, write)).collect();
            if write {
                for (s, e) in reads {
                    for (s, e) in outside(s, e, new.is_ok().then_some((start, end)).into_iter()) {
                        self.guards.extend(guard(&self.os, s, e, false));
                    }
                }
            }
            self.guards.extend(new?);
            if !write {
                // (to read only, what was locked for writing)
                for g in self.guards.iter_mut().filter(|g| g.2 && start <= g.0 && g.1 <= end) {
                    g.3.downgrade().map_err(|e| abi::errno_from_io(&e))?;
                    g.2 = false;
                }
            }
            Ok(())
        }

        /// Gives a range back to other processes; `has`: the locks on it.
        /// One that is on more goes on with the rest.
        #[cfg(all(windows, feature = "byte_range_locks"))]
        fn unlock(&mut self, start: i64, end: i64, has: Vec<(i64, i64, bool)>) -> Result<(), i32> {
            let more = |g: &(i64, i64, bool)| g.0 < start || end < g.1;
            let mut rest = Vec::new();
            for (s, e, _) in has.iter().filter(|g| more(g) && !g.2) {
                for (s, e) in outside(*s, *e, [(start, end)].into_iter()) {
                    rest.push(guard(&self.os, s, e, false)?);
                }
            }
            self.guards.retain(|g| g.1 <= start || end <= g.0);
            // (an exclusive one is in its own way, so it goes first: SQLite
            // gives such a lock back as it took it)
            for (s, e, _) in has.iter().filter(|g| more(g) && g.2) {
                for (s, e) in outside(*s, *e, [(start, end)].into_iter()) {
                    rest.push(guard(&self.os, s, e, true)?);
                }
            }
            self.guards.extend(rest);
            Ok(())
        }
        #[cfg(all(windows, feature = "byte_range_locks"))]
        fn os_test(&mut self, start: i64, end: i64, ty: i32, _index: bool) -> Result<i32, i32> {
            let shared = |g: &Guard| g.0 <= start && end <= g.1;
            if ty == abi::F_RDLCK && self.guards.iter().any(shared) {
                return Ok(abi::F_UNLCK);
            }
            match self.os_lock(start, end, ty) {
                Ok(()) => {
                    self.lent = true;
                    self.settle(start, end, true);
                    Ok(abi::F_UNLCK)
                }
                Err(abi::EAGAIN) => Ok(abi::F_WRLCK),
                Err(e) => Err(e),
            }
        }

        /// Takes from the system, by a new open file, what the state says this
        /// process has.
        #[cfg(target_os = "linux")]
        fn retake(&mut self) -> Result<(), i32> {
            #[cfg(feature = "byte_range_locks")]
            {
                let kept = self.kept.iter().map(|(s, e)| (*s, *e, abi::F_WRLCK));
                let ty = |r: &Range| if r.exclusive() { abi::F_WRLCK } else { abi::F_RDLCK };
                let of = |r: &Range| self.not_kept(r.start, r.end).into_iter().map(|(s, e)| (s, e, ty(r))).collect::<Vec<_>>();
                // (those that write last: one range may be read by others too)
                let mut has: Vec<_> = self.locks.iter().flat_map(of).collect();
                has.sort_by_key(|(_, _, ty)| *ty == abi::F_WRLCK);
                let has: Vec<_> = kept.chain(has).collect();
                has.into_iter().try_for_each(|(s, e, ty)| self.os_lock(s, e, ty))
            }
            #[cfg(not(feature = "byte_range_locks"))]
            {
                use super::{foreign, LockMode};
                super::apply_std_lock(&self.os, LockMode::None, self.mode)?;
                self.guard.take_if(|g| !g.reopen());
                if self.needs != LockMode::None {
                    let r = foreign::locks(&self.os, true);
                    if r != Ok(false) {
                        let _ = self.os.unlock();
                        return Err(r.err().unwrap_or(abi::EAGAIN));
                    }
                }
                Ok(())
            }
        }

        /// Whether it is a child's copy of its parent's. The child asks the
        /// system for nothing by it: the open file is the parent's too, and so
        /// each lock it got or gave back (ox-sqlite issue 213).
        fn is_copy(&self) -> bool {
            self.process != this_process()
        }

        /// Gives other processes what no instance needs of a range and this
        /// process does not keep: all of what no instance has locked, and
        /// (`read`: an exclusive lock went) reading what they only read.
        fn settle(&mut self, start: i64, end: i64, read: bool) {
            if !self.lent || self.is_copy() {
                return;
            }
            for (s, e) in self.not_kept(start, end) {
                let only_read = |r: &&Range| read && !r.exclusive() && r.meets(s, e);
                let some: Vec<_> = self.locks.iter().filter(only_read).map(|r| (r.start.max(s), r.end.min(e))).collect();
                for (a, b) in some {
                    for (a, b) in outside(a, b, self.locks.iter().filter(|r| r.exclusive()).map(|r| (r.start, r.end))) {
                        let _ = self.os_lock(a, b, abi::F_RDLCK);
                    }
                }
                for (a, b) in outside(s, e, self.locks.iter().map(|r| (r.start, r.end))) {
                    let _ = self.os_lock(a, b, abi::F_UNLCK);
                }
            }
            self.lent &= !self.locks.is_empty();
        }

        fn is_kept(&self, start: i64, end: i64) -> bool {
            self.kept.iter().any(|(s, e)| *s <= start && end <= *e)
        }

        /// The parts of a range this process does not keep.
        fn not_kept(&self, start: i64, end: i64) -> Vec<(i64, i64)> {
            outside(start, end, self.kept.iter().copied())
        }

        /// This process keeps the range (`kept`: apart from each other).
        fn keep(&mut self, mut start: i64, mut end: i64) {
            self.kept.retain(|(s, e)| {
                let apart = *e < start || end < *s;
                if !apart {
                    (start, end) = (start.min(*s), end.max(*e));
                }
                apart
            });
            self.kept.push((start, end));
        }

        /// The instance `owner` has no lock in the range, or this one.
        fn set(&mut self, owner: u64, start: i64, end: i64, ty: i32, alone: bool) {
            let mut i = 0;
            while let Some(r) = self.locks.get_mut(i) {
                if r.owner != owner || r.end <= start || end <= r.start {
                    i += 1;
                    continue;
                }
                let (first, last, write, alone) = (r.start, r.end, r.write, r.alone);
                match (first < start, end < last) {
                    (false, false) => {
                        self.locks.swap_remove(i);
                        continue;
                    }
                    (false, true) => r.start = end,
                    (true, more) => {
                        r.end = start;
                        if more {
                            self.locks.push(Range { owner, start: end, end: last, write, alone });
                        }
                    }
                }
                i += 1;
            }
            if ty != abi::F_UNLCK {
                self.locks.push(Range { owner, start, end, write: ty == abi::F_WRLCK, alone });
            }
        }

        fn conflict(&self, owner: u64, start: i64, end: i64, ty: i32) -> Option<&Range> {
            self.locks.iter().find(|r| r.owner != owner && r.meets(start, end) && (r.write || ty == abi::F_WRLCK))
        }

        /// Whether the instance has a write lock in the range.
        fn writing(&self, owner: u64, start: i64, end: i64) -> bool {
            self.locks.iter().any(|r| r.owner == owner && r.write && r.meets(start, end))
        }

        /// Takes a range from other processes, `alone`: also from who reads it.
        #[cold]
        fn take(&mut self, start: i64, end: i64, ty: i32, alone: bool) -> Result<(), i32> {
            if self.is_copy() {
                return Err(abi::EAGAIN);
            }
            for (s, e) in self.not_kept(start, end) {
                let had = self.locks.iter().filter(|r| r.alone).map(|r| (r.start, r.end));
                for (s, e) in outside(s, e, had) {
                    self.lent = true;
                    if let Err(code) = self.os_lock(s, e, if alone { abi::F_WRLCK } else { ty }) {
                        self.settle(start, end, true);
                        return Err(code);
                    }
                }
                if !self.keepers.is_empty() {
                    self.keep(s, e);
                }
            }
            Ok(())
        }

        /// The instance `owner` has the file now, to be kept: what it has
        /// locked, and `[start, end)`, which it gives back.
        #[cold]
        fn keep_for(&mut self, owner: u64, start: i64, end: i64) {
            self.keepers.push(owner);
            self.keep(start, end);
            let has: Vec<_> = self.locks.iter().filter(|r| r.owner == owner && r.alone).map(|r| (r.start, r.end)).collect();
            for (s, e) in has {
                self.keep(s, e);
            }
        }

        /// The instance `owner` has no descriptor any more for which the
        /// file is kept: other processes get what no instance has locked, if
        /// it was the last one.
        fn unkeep(&mut self, owner: u64) {
            self.locks.iter_mut().filter(|r| r.owner == owner).for_each(|r| r.alone = false);
            let had = self.keepers.len();
            self.keepers.retain(|o| *o != owner);
            // (no keepers: an index, kept while any instance uses it)
            if had > 0 && self.keepers.is_empty() {
                self.lent |= !self.kept.is_empty();
                self.kept.clear();
            }
            self.settle(0, i64::MAX, true);
        }

        /// Keeps an index from other processes until no instance uses it,
        /// but for `MARK`, a lock as any other: so others see that the index
        /// is in use, and wait for the locks they need. Only when no other
        /// process has it. Refused, the process has no lock on `MARK` either
        /// until it asks again: two that wait for each other would never end.
        #[cold]
        fn own(&mut self) -> Result<(), i32> {
            if self.is_copy() {
                return Err(abi::EAGAIN);
            }
            let rest = [(0, MARK.0), (MARK.1, i64::MAX)];
            let mut r = Ok(());
            for (s, e) in [rest[0], MARK, rest[1]] {
                r = r.and_then(|()| self.os_lock(s, e, abi::F_WRLCK));
            }
            if !self.index.parts.is_empty() {
                r = r.and_then(|()| self.zeros());
            }
            if r.is_err() {
                let locks = std::mem::take(&mut self.locks);
                for (s, e) in [rest[0], MARK, rest[1]] {
                    let _ = self.os_lock(s, e, abi::F_UNLCK);
                }
                self.locks = locks;
                return r;
            }
            self.kept.extend(rest);
            let marked = self.locks.iter().any(|r| r.start < MARK.1 && MARK.0 < r.end);
            self.lent = marked;
            // (it only tells others that the index is in use)
            let _ = self.os_lock(MARK.0, MARK.1, if marked { abi::F_RDLCK } else { abi::F_UNLCK });
            Ok(())
        }

        /// The file of an index gets a header of zeros, which is none, once
        /// this process keeps it and an instance has mapped it (before, it
        /// may not be one): so another process that maps it meanwhile, and
        /// goes on when this one is gone, makes the index again from the log.
        /// Only that, up to `MARK`, and the file stays as long as it is:
        /// another process may have it mapped by now, waiting for the locks,
        /// and dies where a page of its memory has no file any more.
        #[cold]
        fn zeros(&self) -> Result<(), i32> {
            let len = self.os.metadata().map_err(|e| abi::errno_from_io(&e))?.len().min(MARK.0 as u64);
            write_at(&self.os, &[0; MARK.0 as usize][..len as usize], 0).map_err(|e| abi::errno_from_io(&e))
        }

        /// No instance uses the index any more: its file has it from now on, as
        /// in C, where it is the memory. Only what is certain to be the index,
        /// and only while no other process uses the file, which else has seen
        /// zeros and makes the index again. (SQLite removes the file first, if
        /// it does: there is nothing to write then. Whoever opens it next cuts
        /// it, so nothing relies on what is here.)
        #[cold]
        fn leave(&mut self) {
            if self.index.parts.is_empty() || self.index.lost || self.kept.is_empty() {
                return;
            }
            let Ok(d) = self.os.metadata() else { return };
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&d) == 0 {
                return;
            }
            self.lent = true;
            if self.os_lock(MARK.0, MARK.1, abi::F_WRLCK).is_err() {
                return;
            }
            let parts = self.index.parts.iter().enumerate();
            let r = parts.map(|(i, p)| (i * PART, p)).take_while(|(at, _)| (*at as u64) < d.len()).try_for_each(|(at, p)| {
                write_at(&self.os, &p[..PART.min(d.len() as usize - at)], at as u64)
            });
            if r.is_err() {
                let _ = self.zeros();
            }
        }

        /// `F_SETLK`; `keep`: this process keeps the file; `index`: it is one.
        fn lock(&mut self, owner: u64, start: i64, end: i64, ty: i32, keep: bool, index: bool) -> Result<(), i32> {
            if ty != abi::F_UNLCK {
                let ended = self.index.displaced && ty == abi::F_WRLCK && start <= WRITER && WRITER < end;
                if ended || self.conflict(owner, start, end, ty).is_some() {
                    return Err(abi::EAGAIN);
                }
                if index && self.kept.is_empty() && (start, end) != MARK {
                    self.own()?;
                }
                // To read on what it reads already, as after a transaction,
                // is never refused: the file is the process's the next time.
                let reads = |r: &Range| r.owner == owner && !r.alone && r.start <= start && end <= r.end;
                let keep = keep && !(ty == abi::F_RDLCK && self.locks.iter().any(reads));
                if !self.is_kept(start, end) {
                    self.take(start, end, ty, keep || !self.keepers.is_empty())?;
                }
                self.set(owner, start, end, ty, keep);
                return Ok(());
            }
            let was = |f: fn(&Range) -> bool| self.locks.iter().any(|r| r.owner == owner && f(r) && r.meets(start, end));
            let (alone, exclusive) = (was(|r| r.alone), was(Range::exclusive));
            self.set(owner, start, end, ty, false);
            if keep && alone && !self.keepers.contains(&owner) && self.locks.iter().any(|r| r.owner == owner && r.alone) {
                self.keep_for(owner, start, end);
            }
            if self.lent && !self.is_kept(start, end) {
                self.settle(start, end, exclusive);
            }
            Ok(())
        }

        /// Other programs than this library's are kept from the database as
        /// long as this process has a lock on it: the instance `owner` just got
        /// one, to write or not, its first at all or not (`begins`), and had one to
        /// write or not (`wrote`). An error: it is to give that back. Where the
        /// guard is there, only who begins to write looks whether it still is, and
        /// there are a few cases more (`guard`).
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        #[inline]
        fn keep_out(&mut self, owner: u64, begins: bool, wrote: bool, write: bool) -> Result<(), i32> {
            if write && self.outdated.contains(&owner) {
                return Err(abi::EAGAIN);
            }
            let alone = self.writable && self.mode == super::LockMode::Exclusive;
            match &self.guard {
                Some(g) if (g.settled || !alone) && !g.linked && (self.begun || !write && !begins) && write == wrote => Ok(()),
                _ => self.guard(owner, begins, wrote, write, alone),
            }
        }
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        #[cold]
        fn guard(&mut self, owner: u64, begins: bool, wrote: bool, write: bool, alone: bool) -> Result<(), i32> {
            use super::foreign;
            let first = write && !wrote;
            // (one that is a link is made anew for the next transaction: a
            // program that finds a database without pages removes it. Not sooner:
            // SQLite may have the journal open that it has just rolled back, and
            // write to it next (journal_mode=TRUNCATE), and it is removed here)
            if begins && self.locks.len() == 1 && let Some(g) = self.guard.take_if(|g| g.linked && alone) {
                g.give_back(&self.os);
            }
            if first && !self.is_guarded() {
                self.lapse();
                let _ = self.guard_anew(alone);
                return Err(abi::EAGAIN);
            }
            // (the last one that closes the database copies the log by this lock)
            if first && self.unsure {
                return Err(abi::EAGAIN);
            }
            match &mut self.guard {
                Some(g) => {
                    if g.linked && !g.is_there() {
                        return Err(abi::EAGAIN);
                    }
                    // (put there by one that only reads)
                    if alone && !g.settled && !g.look(&self.os, alone)? {
                        self.guard = None;
                        return Err(abi::EAGAIN);
                    }
                    let linked = g.linked;
                    if wrote && !write {
                        self.begun = self.has_pages();
                    } else if !self.begun {
                        return self.guard_without_pages(owner, begins, write);
                    }
                    if write && linked && foreign::locks_of(self.id, true)? { Err(abi::EAGAIN) } else { Ok(()) }
                }
                None => self.guard_anew(alone),
            }
        }

        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        fn has_pages(&self) -> bool {
            self.os.metadata().is_ok_and(|md| md.len() > 0)
        }

        /// `guard`, while the database had no pages when that was last looked at:
        /// a program that comes then is not kept out in every journal mode. One
        /// that has a lock is seen; one that has written and is gone, by the pages
        /// (so they are looked at last): an instance that had a lock meanwhile has
        /// read that there are none, and would write its own over them. (None of
        /// this process's wrote them: that takes a lock nobody has another beside,
        /// and who gives it back looks at the pages.)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        #[cold]
        fn guard_without_pages(&mut self, owner: u64, begins: bool, write: bool) -> Result<(), i32> {
            let came = write && super::foreign::locks_of(self.id, true)?;
            self.begun = self.has_pages();
            if self.begun {
                self.outdated = self.locks.iter().map(|r| r.owner).filter(|o| !begins || *o != owner).collect();
            }
            if came || self.begun && !begins { Err(abi::EAGAIN) } else { Ok(()) }
        }

        /// Whether the instance `owner` writes to a database that has no pages.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        fn begins_pages(&self, owner: u64) -> bool {
            self.guard.is_some() && !self.begun && self.writing(owner, 0, i64::MAX)
        }

        /// The instance `owner` has its journal on the disk, which took a while,
        /// and is about to write to the database. If that had no pages a program
        /// may have come since the lock (`guard_without_pages`). An error then: no
        /// wait helps, as SQLite has gone too far.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        fn may_begin(&mut self, owner: u64) -> Result<(), i32> {
            if !self.begins_pages(owner) {
                return Ok(());
            }
            let came = super::foreign::locks_of(self.id, true)?;
            if came || self.has_pages() { Err(abi::EIO) } else { Ok(()) }
        }

        /// Puts the guard there, and looks for programs that began before: also
        /// for those that only read, which have looked for the journal already
        /// and may write next. Refused, there is none: it would be taken for
        /// one that such a program has seen.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        #[cold]
        fn guard_anew(&mut self, alone: bool) -> Result<(), i32> {
            use super::foreign;
            // (a program that writes would be in trouble by a guard that comes
            // and goes: where there was one, it is looked for first)
            if self.met && foreign::locks_of(self.id, true)? {
                return Err(abi::EAGAIN);
            }
            // (no name: no other program opens it)
            if let Some((db, md)) = foreign::place(&self.os, self.id, self.name.take()) {
                let mut at = db.clone().into_os_string();
                at.push(foreign::JOURNAL);
                (self.name, self.begun) = (Some(db), md.len() > 0);
                self.guard = foreign::Guard::take(&self.os, &md, at.as_ref(), alone).inspect_err(|_| self.met = true)?;
                self.left = self.guard.is_none() && !alone && std::path::Path::new(&at).is_file();
            }
            let known = foreign::locks_of(self.id, true);
            self.met = known != Ok(false);
            if self.met {
                self.let_in();
                return Err(known.err().unwrap_or(abi::EAGAIN));
            }
            // (one may have written them and gone since)
            if !self.begun {
                self.begun = self.has_pages();
            }
            Ok(())
        }

        /// Another program may have written while there was no guard.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        fn lapse(&mut self) {
            self.outdated = self.locks.iter().map(|r| r.owner).collect();
            self.lapses += 1;
            self.unsure = false;
        }

        /// Whether the guard is there, if there is to be one. (It is an empty
        /// folder most of the time: one who tidies up may have removed it.)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        fn is_guarded(&mut self) -> bool {
            if self.guard.as_mut().is_none_or(|g| g.linked || g.is_found(&self.os)) {
                return true;
            }
            self.guard.take().iter().for_each(|g| g.let_go());
            false
        }

        /// This process gives its lock on the database back.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        fn let_in(&mut self) {
            if let Some(g) = self.guard.take() {
                g.give_back(&self.os);
            }
        }

        /// The instance `owner` has no descriptor any more that can write the
        /// file. The last one: this process only reads it from now on, as others
        /// may too.
        #[cfg(target_os = "linux")]
        fn only_reads(&mut self, owner: u64) {
            self.writers.retain(|o| *o != owner);
            if self.writers.is_empty() && self.writable {
                self.writable = false;
                self.lent = true;
                self.settle(0, i64::MAX, true);
            }
        }

        /// Locks the file from now on by `os`, which can write, not by a
        /// descriptor that cannot (so all its locks only read): `os` has
        /// them too before the other one gives them back.
        #[cold]
        fn lock_by(&mut self, os: OsFile) -> Result<(), i32> {
            if self.is_copy() {
                return Err(abi::EAGAIN);
            }
            let old = std::mem::replace(&mut self.os, os);
            #[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
            let mode = std::mem::take(&mut self.mode);
            #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
            let needs = std::mem::take(&mut self.needs);
            #[cfg(all(windows, feature = "byte_range_locks"))]
            let guards = std::mem::take(&mut self.guards);
            let all: Vec<_> = self.locks.iter().map(|r| (r.start, r.end)).collect();
            let r = all.into_iter().try_for_each(|(s, e)| self.os_lock(s, e, abi::F_RDLCK));
            let other = if r.is_ok() { old } else { std::mem::replace(&mut self.os, old) };
            // (closing it is not enough: it is an instance's descriptor too)
            #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
            let _ = nix::fcntl::fcntl(&other, nix::fcntl::FcntlArg::F_OFD_SETLK(&flock(0, i64::MAX, abi::F_UNLCK)));
            #[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
            {
                let _ = other.unlock();
                self.mode = if r.is_ok() { self.mode } else { mode };
                #[cfg(target_os = "linux")]
                {
                    self.needs = if r.is_ok() { self.needs } else { needs };
                }
            }
            #[cfg(all(windows, feature = "byte_range_locks"))]
            {
                self.guards = if r.is_ok() { std::mem::take(&mut self.guards) } else { guards };
                drop(other);
            }
            self.writable = r.is_ok();
            r
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    mod tests {
        /// Only a process that is certain to have ended has: not one whose
        /// number is another namespace's (ox-sqlite issue 163).
        #[test]
        fn a_process_is_gone_when_it_has_ended() {
            let here = super::space();
            let gone = |p: u32| super::is_gone(p, &here);
            assert!(!gone(std::process::id()) && !gone(std::os::unix::process::parent_id()));
            let mut c = std::process::Command::new("sleep").arg("60").spawn().unwrap();
            assert!(!gone(c.id()));
            c.kill().unwrap();
            // (ended, but nobody has asked for its end yet)
            let since = std::time::Instant::now();
            while !gone(c.id()) && since.elapsed().as_secs() < 20 {
                std::thread::yield_now();
            }
            assert!(gone(c.id()));
            c.wait().unwrap();
            assert!(gone(c.id()));
            assert!(!super::is_gone(c.id(), &None) && !super::is_gone(c.id(), &Some("pid:[1]".into())));
        }

        /// A log with more, or less, than its index knows is not as the
        /// index says (ox-sqlite issue 211).
        #[test]
        fn a_log_that_has_changed_is_not_its_indexs() {
            let (salts, page) = ([1, 2, 3, 4, 5, 6, 7, 8], 512);
            let mut header = [0; super::HEAD];
            header[14..16].copy_from_slice(&(page as u16).to_le_bytes());
            header[32..40].copy_from_slice(&salts);
            // (each frame one that commits)
            let log = |frames: usize, salts: [u8; 8]| {
                let mut all = vec![0; 32 + frames * (page + 24)];
                all[16..24].copy_from_slice(&salts);
                for i in 0..frames {
                    let frame = &mut all[32 + i * (page + 24)..];
                    frame[7] = 1;
                    frame[8..16].copy_from_slice(&salts);
                }
                all
            };
            let mut is = |last: u32, log: &[u8]| {
                header[16..20].copy_from_slice(&last.to_le_bytes());
                super::is_logs(&header, |at| log.get(at as usize..)?.first_chunk().copied())
            };
            assert!(is(2, &log(2, salts)) && is(0, &log(0, salts)) && is(0, &[]));
            // (more; begun again; cut)
            assert!(!is(2, &log(3, salts)) && !is(2, &log(2, [9; 8])) && !is(2, &[]));
            // (begun again over a longer one: the old frames are not its)
            let mut again = log(4, [9; 8]);
            again[..32 + 2 * (page + 24)].copy_from_slice(&log(2, salts));
            assert!(is(2, &again));
            // (rolled back: no commit is among what follows; and one is, last)
            let mut rolled_back = log(5, salts);
            (2..5).for_each(|i| rolled_back[32 + i * (page + 24) + 7] = 0);
            assert!(is(2, &rolled_back) && !is(1, &rolled_back));
            rolled_back[32 + 4 * (page + 24) + 7] = 1;
            assert!(!is(2, &rolled_back));
        }
    }

    #[cfg(unix)]
    fn write_at(f: &File, b: &[u8], at: u64) -> std::io::Result<()> {
        std::os::unix::fs::FileExt::write_all_at(f, b, at)
    }
    #[cfg(windows)]
    fn write_at(f: &File, b: &[u8], at: u64) -> std::io::Result<()> {
        let n = std::os::windows::fs::FileExt::seek_write(f, b, at)?;
        if n == b.len() { Ok(()) } else { Err(std::io::ErrorKind::WriteZero.into()) }
    }

    #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
    fn flock(start: i64, end: i64, ty: i32) -> nix::libc::flock {
        use nix::libc;
        let l_type = match ty {
            abi::F_RDLCK => libc::F_RDLCK,
            abi::F_WRLCK => libc::F_WRLCK,
            _ => libc::F_UNLCK,
        } as i16;
        let l_len = if end == i64::MAX { 0 } else { end - start };
        libc::flock { l_type, l_whence: libc::SEEK_SET as i16, l_start: start, l_len, l_pid: 0 }
    }

    /// What a process knows of the files its instances share.
    struct Tables {
        process: u32,
        /// the namespace its number is one of
        #[cfg(target_os = "linux")]
        space: Option<std::path::PathBuf>,
        all: Mutex<All>,
        logs: Mutex<Logs>,
        /// (in a child made by `fork`) the child's own
        child: OnceLock<Box<Tables>>,
    }

    static FIRST: OnceLock<Tables> = OnceLock::new();

    #[cfg(test)]
    thread_local! {
        /// how often this thread has asked the system which process it is
        pub static ASKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// This process's number: a call of the system each time.
    #[inline]
    fn this_process() -> u32 {
        #[cfg(test)]
        ASKED.set(ASKED.get() + 1);
        std::process::id()
    }

    /// This process's tables. A child never touches its copy of the parent's:
    /// another thread may have had one locked at the fork, for ever then.
    fn tables() -> &'static Tables {
        let process = std::process::id();
        let new = || Tables {
            process,
            #[cfg(target_os = "linux")]
            space: space(),
            all: Default::default(),
            logs: Default::default(),
            child: OnceLock::new(),
        };
        let mut t = FIRST.get_or_init(new);
        while t.process != process {
            t = t.child.get_or_init(|| Box::new(new()));
        }
        t
    }

    #[cfg(target_os = "linux")]
    fn space() -> Option<std::path::PathBuf> {
        std::fs::read_link("/proc/self/ns/pid").ok()
    }

    /// The tables this process has by `fork` from others, each made by the one
    /// before.
    #[cfg(target_os = "linux")]
    fn copied_tables() -> impl Iterator<Item = &'static Tables> {
        let process = std::process::id();
        std::iter::successors(FIRST.get(), |t| t.child.get().map(|t| &**t)).take_while(move |t| t.process != process)
    }

    /// Whether the process of the tables `t` has ended. False where that is
    /// not certain: its files are in use then.
    #[cfg(target_os = "linux")]
    #[cold]
    fn has_ended(t: &Tables) -> bool {
        is_gone(t.process, &t.space)
    }

    /// `has_ended`, of a process by its number in a namespace.
    #[cfg(target_os = "linux")]
    fn is_gone(process: u32, in_space: &Option<std::path::PathBuf>) -> bool {
        // (a child whose parent ends gets another one)
        if std::os::unix::process::parent_id() == process {
            return false;
        }
        // Its number says nothing in another namespace, nor /proc if it is not
        // this one's, or hides others' processes.
        let own = std::fs::read_link("/proc/self").is_ok_and(|p| p.as_os_str() == &*std::process::id().to_string());
        let hides = |l: &str| l.split(' ').nth(1) == Some("/proc") && l.contains("hidepid=");
        if !own
            || in_space.is_none()
            || *in_space != space()
            || !std::fs::read_to_string("/proc/self/mounts").is_ok_and(|all| !all.lines().any(hides))
        {
            return false;
        }
        // (it may go while it is asked about: a file of /proc that is open then
        // says that there is no such process)
        let none = |e: std::io::Error| e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(abi::ESRCH);
        match std::fs::read_to_string(format!("/proc/{process}/stat")) {
            // (`123 (name) Z ...`: ended, but its parent has not asked yet. So
            // it is said of a process, too, whose first thread has ended)
            Ok(l) => {
                l.rsplit_once(") ").is_some_and(|(_, l)| l.starts_with(['Z', 'X']))
                    && std::fs::read_dir(format!("/proc/{process}/task")).map_or_else(none, |all| all.count() < 2)
            }
            Err(e) => none(e),
        }
    }

    /// Gives back the locks on a file that this process has only by its copies
    /// of the open files of one that has ended, whose locks SQLite takes to
    /// have ended with it (ox-sqlite issue 163). Whether there were any.
    #[cfg(target_os = "linux")]
    #[cold]
    fn let_go_of(file: Id) -> bool {
        let mut any = false;
        for t in copied_tables() {
            // (locked: by a thread there was at the fork, for ever)
            let Ok(all) = t.all.try_lock() else { continue };
            let is_its = |f: &Arc<Shared>| f.file == file && f.process.load(Ordering::Relaxed) == t.process;
            let its: Vec<_> = all.values().filter_map(|(f, _)| f.upgrade()).filter(is_its).collect();
            drop(all);
            let its = its.iter().filter(|f| !f.let_go.load(Ordering::Relaxed));
            for f in its.filter(|_| has_ended(t)) {
                if let Ok(mut st) = f.state.try_lock() {
                    f.lets_go(&mut st);
                    any |= give_back(&st.os);
                    #[cfg(not(feature = "byte_range_locks"))]
                    st.guard.iter().for_each(|g| g.let_go());
                }
            }
        }
        any
    }

    /// Gives back all locks an open file has.
    #[cfg(target_os = "linux")]
    fn give_back(f: &File) -> bool {
        #[cfg(feature = "byte_range_locks")]
        return nix::fcntl::fcntl(f, nix::fcntl::FcntlArg::F_OFD_SETLK(&flock(0, i64::MAX, abi::F_UNLCK))).is_ok();
        #[cfg(not(feature = "byte_range_locks"))]
        f.unlock().is_ok()
    }

    /// Whether a lock on the database, by another open file than `f`, keeps
    /// others from reading it.
    #[cfg(target_os = "linux")]
    fn is_kept_whole(f: &File) -> bool {
        #[cfg(feature = "byte_range_locks")]
        {
            let mut fl = flock(0x4000_0002, 0x4000_0200, abi::F_RDLCK);
            let r = nix::fcntl::fcntl(f, nix::fcntl::FcntlArg::F_OFD_GETLK(&mut fl));
            r.is_ok() && fl.l_type as i32 != nix::libc::F_UNLCK
        }
        #[cfg(not(feature = "byte_range_locks"))]
        {
            f.try_lock_shared().is_err() || f.unlock().is_err()
        }
    }

    /// A file whose locks or shared memory an instance has used.
    struct Shared {
        /// the process that made it, or has taken it over (`Use::take_over`)
        process: AtomicU32,
        /// its locks have been given back by a child of that process, which
        /// has ended: they are nobody's now, whatever `state` says
        let_go: AtomicBool,
        /// the one its locks are on, open in `state` (an index: the first
        /// -shm file it was found by)
        file: Id,
        /// an index's database, open for its id's sake
        _db: Option<Held>,
        state: Mutex<State>,
        /// counts the changes to the state's index
        changes: AtomicU64,
    }

    #[cfg(target_os = "linux")]
    impl Shared {
        /// Its locks are nobody's from now on. An index is none any more: who
        /// is refused the locks to make it again is told at once that the
        /// database is locked, not after ten seconds of asking for one to read.
        fn lets_go(&self, st: &mut State) {
            self.let_go.store(true, Ordering::Relaxed);
            self.no_index(st);
        }

        fn no_index(&self, st: &mut State) {
            if let Some(p) = st.index.parts.first_mut() {
                p[..HEAD].fill(0);
                self.changes.fetch_add(1, Ordering::Release);
            }
        }
    }

    /// A database's log that an instance has open, or that was left when the
    /// last one closed it.
    struct OpenLog {
        /// its database's file
        db: Id,
        /// (of use only while it is open: a closed file has no id on Windows)
        log: Id,
        /// the name of the database the log is named after
        name: Vec<u8>,
        uses: usize,
    }

    /// The logs, and how many there are when they are next all looked at.
    type Logs = (Vec<OpenLog>, usize);

    fn logs() -> MutexGuard<'static, Logs> {
        locked(&tables().logs)
    }

    /// What the system says of files by their names.
    pub struct Names {
        /// the id of a file; who has it open knows it by the same
        pub id: fn(&[u8]) -> Option<Id>,
        /// whether a file that is closed has the same id when it is open again
        pub lasting: bool,
        /// (0: there is none)
        pub size: fn(&[u8]) -> u64,
        /// whether two names are one file's
        pub same: fn(&[u8], &[u8]) -> bool,
    }

    /// An instance's descriptor of a database's log: the file by the
    /// database's name and `-wal`.
    pub struct Log {
        db: Id,
        process: u32,
    }

    impl Log {
        /// `open`s the log of the database `db` by the database's name, unless
        /// the database has another one (None): then it has a second name, a
        /// hard link, or was renamed, or its log removed, while it is open. A
        /// library finds the index by the database, so one index would be for
        /// both logs: by one log's frames the other's are read, and copied
        /// into the database, as pages they are not (C does that).
        ///
        /// A log may be left when it is closed, with commits the database has
        /// not got: SQLite copies them only if nobody else reads the
        /// database. Written by another name meanwhile, the database would be
        /// damaged when that log is read again. So a log counts until it is
        /// gone or empty; while its database has not got the name, it is
        /// nobody's.
        ///
        /// Of the logs that were left only `db`'s is looked at: a file that is
        /// open for a moment, for that, is in the way of who removes it.
        pub fn open(
            db: Id, name: &[u8], names: &Names, open: impl FnOnce() -> Option<(i32, Id)>,
        ) -> Option<(i32, Option<Log>)> {
            let log_of = |name: &[u8]| [name, b"-wal"].concat();
            let (logs, next_sweep) = &mut *logs();
            // the one that is open, else those that were left (another file may
            // have the name of one by now: its log is none of `db`'s)
            let known = logs.iter().position(|l| l.uses > 0 && l.db == db);
            if let Some(l) = known.map(|i| &logs[i]) {
                if (names.id)(&log_of(name)) != Some(l.log) {
                    return None;
                }
            } else {
                let mut other = false;
                // Where ids last only `db`'s are asked about, and now and then
                // all, to forget those that are gone: else each open would be
                // slower by every log that was left (ox-sqlite issue 122).
                let all = !names.lasting || logs.len() >= *next_sweep;
                logs.retain(|l| {
                    if l.uses > 0 || !all && l.db != db {
                        return true;
                    }
                    let now = (names.id)(&l.name);
                    let its = now == Some(db) && (l.db == db || !names.lasting);
                    if now.is_some() && !its {
                        return true;
                    }
                    // (a name that is gone may come back)
                    let left = (names.size)(&log_of(&l.name)) > 0;
                    other |= left && its && !(names.same)(&log_of(&l.name), &log_of(name));
                    left
                });
                if all {
                    *next_sweep = 2 * logs.len() + 8;
                }
                if other {
                    return None;
                }
            }
            let Some((fd, log)) = open() else { return Some((-1, None)) };
            match known.map(|i| &mut logs[i]) {
                Some(l) => {
                    l.uses += 1;
                    // (the directory was renamed)
                    if (names.id)(&l.name) != Some(db) {
                        l.name = name.to_vec();
                    }
                }
                None => {
                    logs.retain(|l| l.uses > 0 || l.name != name);
                    logs.push(OpenLog { db, log, name: name.to_vec(), uses: 1 });
                }
            }
            Some((fd, Some(Log { db, process: std::process::id() })))
        }

        /// Whether it is the log of `db`.
        #[cfg(target_os = "linux")]
        pub fn is_of(&self, db: Id) -> bool {
            self.db == db
        }

        /// A child's copy is its own now (`Use::take_over`): `log` by `name`.
        #[cfg(target_os = "linux")]
        pub fn take_over(&mut self, log: Id, name: &[u8]) {
            self.process = std::process::id();
            let name = name.strip_suffix(b"-wal").unwrap_or(name).to_vec();
            logs().0.push(OpenLog { db: self.db, log, name, uses: 1 });
        }

        /// The file by this name was removed: none is left, if it was a log.
        pub fn removed(file: &[u8]) {
            if let Some(name) = file.strip_suffix(b"-wal") {
                logs().0.retain(|l| l.uses > 0 || l.name != name);
            }
        }
    }

    impl Drop for Log {
        fn drop(&mut self) {
            if self.process != std::process::id() {
                return; // (a child's copy)
            }
            if let Some(l) = logs().0.iter_mut().find(|l| l.uses > 0 && l.db == self.db) {
                l.uses -= 1;
            }
        }
    }

    /// (weak: a child that closes its copies of the files has them no more)
    type All = HashMap<Key, (Weak<Shared>, usize)>;

    /// The files' shared states, each with the number of instances that use it.
    fn all() -> MutexGuard<'static, All> {
        locked(&tables().all)
    }

    /// An instance's use of a file's locks and shared memory, from its first
    /// to when the instance has the file open no more.
    pub struct Use {
        key: Key,
        /// the file it came with (`Shared::file`: an index's may be another)
        came_with: Id,
        owner: u64,
        file: Arc<Shared>,
    }

    /// The memory of an instance that has a copy of an index.
    pub trait Copied {
        fn part(&mut self, i: usize) -> Option<&mut [u8]>;
    }

    /// What a copy of an index was when it was last brought together with
    /// the shared one: its first bytes, and the count of changes.
    pub struct Seen {
        pub head: [u8; HEAD],
        changes: u64,
    }

    impl Use {
        /// Of `file`, which `key` finds. `os`, if no instance uses it yet: a
        /// descriptor to lock the file by, whether it can write, and an
        /// index's database. Refused where the file is in use as another
        /// thing: an index as a database, or as the index of another one,
        /// which has the name of the first now, and may have its log too.
        /// Nothing says whether it has, so neither one index for both is
        /// right, nor two. The first one writes no more then: where the new
        /// database was empty, SQLite has removed the log by that name, and
        /// what is still added to it is in no file when it is closed. (It
        /// can still copy its log into the database by a checkpoint, which
        /// keeps what it had. In C the new one cuts the index, and the first
        /// gets errors, for that too.) But it writes on if it is this one that
        /// has the name no more (`named`): a connection to a file that was
        /// replaced, which had no log and finds the new one's by the name.
        pub fn new(
            key: Key, file: Id, owner: u64, named: bool, os: impl FnOnce() -> Result<(OsFile, bool, Option<Held>), i32>,
        ) -> Result<Use, i32> {
            let mut all = all();
            let others = all.iter().filter(|(k, _)| **k != key).filter_map(|(k, (f, _))| Some((k, f.upgrade()?)));
            if let Some((other, f)) = others.into_iter().find(|(_, f)| f.file == file) {
                if let (Key::Index(_), Key::Index(_), true) = (other, key, named) {
                    locked(&f.state).index.displaced = true;
                }
                return Err(abi::EAGAIN);
            }
            let came_with = file;
            if let Some((file, uses)) = all.get_mut(&key)
                && let Some(file) = file.upgrade()
            {
                *uses += 1;
                return Ok(Use { key, came_with, owner, file });
            }
            let (os, writable, _db) = os()?;
            let process = std::process::id();
            let state = State {
                process,
                os,
                writable,
                keepers: Vec::new(),
                locks: Vec::new(),
                kept: Vec::new(),
                lent: false,
                index: Index::default(),
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                database: matches!(key, Key::File(_)),
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                needs: super::LockMode::None,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                id: file,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                name: None,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                guard: None,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                left: false,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                outdated: Vec::new(),
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                lapses: 0,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                unsure: false,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                met: false,
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                begun: false,
                #[cfg(target_os = "linux")]
                writers: Vec::new(),
                #[cfg(not(all(any(target_os = "linux", windows), feature = "byte_range_locks")))]
                mode: super::LockMode::None,
                #[cfg(all(windows, feature = "byte_range_locks"))]
                guards: Vec::new(),
                #[cfg(windows)]
                open: super::plat::by_number(file.1).ok_or(abi::EBADF)?,
            };
            let file = Arc::new(Shared {
                process: process.into(),
                let_go: false.into(),
                file,
                _db,
                state: Mutex::new(state),
                changes: AtomicU64::new(0),
            });
            all.insert(key, (Arc::downgrade(&file), 1));
            Ok(Use { key, came_with, owner, file })
        }

        /// Whether both are uses of the same (a key may find another one in a
        /// child made by `fork`).
        pub fn is_with(&self, other: &Use) -> bool {
            Arc::ptr_eq(&self.file, &other.file)
        }

        /// Whether another instance uses the file too.
        pub fn is_shared(&self) -> bool {
            Arc::strong_count(&self.file) > 1
        }

        /// Whether this is a child's copy of its parent's: the locks are the
        /// parent's, who may be there no more (a daemon's).
        pub fn is_copy(&self) -> bool {
            self.file.process.load(Ordering::Relaxed) != this_process()
        }

        /// Whether this is a copy, and the process that opened the file has
        /// ended.
        #[cfg(target_os = "linux")]
        #[cold]
        pub fn is_orphan(&self) -> bool {
            let process = self.file.process.load(Ordering::Relaxed);
            self.is_copy() && copied_tables().any(|t| t.process == process && has_ended(t))
        }

        /// Whether its locks were given back (`let_go_of`).
        pub fn is_let_go(&self) -> bool {
            self.file.let_go.load(Ordering::Relaxed)
        }

        /// Whether the use is one of the database's file, or its index.
        #[cfg(target_os = "linux")]
        pub fn is_of(&self, db: Id) -> bool {
            matches!(self.key, Key::File(id) | Key::Index(id) if id == db)
        }

        /// The database.
        pub fn database(&self) -> Id {
            match self.key {
                Key::File(id) | Key::Index(id) => id,
            }
        }

        /// A child's copy becomes its own, if its parent has ended and nobody
        /// else has the file. `open`s the file anew, to write or not, for a
        /// lock that is this process's: the one of the copy is any other
        /// child's too. `same`: whether a database's log is still as the
        /// header of its index says (`logged`: it has one open). Else SQLite is to make the index again,
        /// and finds what others have committed since the fork; by the old one
        /// it would copy the wrong pages into the database (ox-sqlite issue
        /// 211).
        #[cfg(target_os = "linux")]
        #[cold]
        pub fn take_over(
            &self, open: impl FnOnce(bool) -> Option<File>, logged: bool, same: impl FnOnce(&[u8]) -> bool,
        ) -> Result<(), i32> {
            use std::os::unix::fs::MetadataExt;
            if !self.is_orphan() {
                return Err(abi::EAGAIN);
            }
            // (locked: by a thread there was at the fork)
            let mut st = self.file.state.try_lock().map_err(|_| abi::EAGAIN)?;
            // (the child may have opened the file for itself)
            let mut all = all();
            if all.get(&self.key).is_some_and(|(f, _)| f.strong_count() > 0) {
                return Err(abi::EAGAIN);
            }
            let os = open(st.writable).ok_or(abi::EAGAIN)?;
            if os.metadata().map(|md| (md.dev(), md.ino())).ok() != Some(self.file.file) {
                return Err(abi::EAGAIN);
            }
            // In the middle of a transaction without a log: nothing says what
            // others wrote if its lock was given back meanwhile. It was not, if
            // nobody can read the file now. (If that is another's lock, it is
            // in the way of this process's next.)
            let in_transaction = !logged && !self.is_index() && !st.locks.is_empty();
            if in_transaction && st.writable && !is_kept_whole(&os) {
                return Err(abi::EAGAIN);
            }
            let same = st.index.parts.first().is_none_or(|p| same(&p[..HEAD]));
            let old = std::mem::replace(&mut st.os, Arc::new(os));
            give_back(&old);
            let ready = st.retake().and_then(|()| if self.is_index() && !st.kept.is_empty() { st.zeros() } else { Ok(()) });
            if let Err(e) = ready {
                give_back(&st.os);
                self.file.lets_go(&mut st);
                return Err(e);
            }
            if !same {
                self.file.no_index(&mut st);
            }
            st.process = std::process::id();
            self.file.process.store(st.process, Ordering::Relaxed);
            self.file.let_go.store(false, Ordering::Relaxed);
            all.insert(self.key, (Arc::downgrade(&self.file), Arc::strong_count(&self.file)));
            Ok(())
        }

        /// The process that made it (`undo`).
        #[cfg(target_os = "linux")]
        pub fn process(&self) -> u32 {
            self.file.process.load(Ordering::Relaxed)
        }

        /// Undoes `take_over`: it is `process`'s again, with no locks.
        #[cfg(target_os = "linux")]
        #[cold]
        pub fn undo(&self, process: u32) {
            let mut all = all();
            let mut st = locked(&self.file.state);
            self.file.lets_go(&mut st);
            st.process = process;
            self.file.process.store(process, Ordering::Relaxed);
            all.remove(&self.key);
            give_back(&st.os);
            #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
            st.guard.iter().for_each(|g| g.let_go());
        }

        /// `F_SETLK`. `writable`: through a descriptor that can write; one
        /// that cannot never takes away what the instance has locked for
        /// writing through another: a program that keeps a file for itself
        /// (SQLite's unix-excl) keeps it while it also reads it through one
        /// of its own (D50). `os`: the descriptor, for this process to lock
        /// the file by.
        pub fn lock(
            &self, start: i64, end: i64, ty: i32, writable: bool, keep: bool, os: impl FnOnce() -> Result<OsFile, i32>,
        ) -> Result<(), i32> {
            let mut st = locked(&self.file.state);
            if !writable {
                if ty == abi::F_WRLCK {
                    // (in a process SQLite asks its own connections first)
                    let taken = st.conflict(self.owner, start, end, ty).is_some();
                    return Err(if taken { abi::EAGAIN } else { abi::EBADF });
                }
                if st.writing(self.owner, start, end) {
                    return Ok(());
                }
            } else if !st.writable && ty != abi::F_UNLCK {
                if self.came_with != self.file.file {
                    return Err(abi::EAGAIN);
                }
                st.lock_by(os()?)?;
            }
            let index = writable && self.is_index();
            // (who can write has the file for itself, also to read: Windows lets
            // nobody write what is locked with others, SQLite's checkpoint does)
            #[cfg(all(windows, not(feature = "byte_range_locks")))]
            if writable && !index && ty == abi::F_RDLCK && st.mode == super::LockMode::Shared {
                st.alone()?;
            }
            #[cfg(target_os = "linux")]
            if writable && !st.writers.contains(&self.owner) {
                st.writers.push(self.owner);
            }
            // (what it has, if this is refused: a part of the range, read)
            #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
            let had = st.locks.iter().find(|r| r.owner == self.owner && r.start <= start && end <= r.end).map_or((abi::F_UNLCK, false), |r| (if r.write { abi::F_WRLCK } else { abi::F_RDLCK }, r.alone));
            #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
            let wrote = st.writing(self.owner, 0, i64::MAX);
            #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
            let begins = !st.locks.iter().any(|r| r.owner == self.owner);
            let r = st.lock(self.owner, start, end, ty, keep, index);
            #[cfg(target_os = "linux")]
            let r = match r {
                Err(abi::EAGAIN) if st.conflict(self.owner, start, end, ty).is_none() && let_go_of(self.file.file) => {
                    st.lock(self.owner, start, end, ty, keep, index)
                }
                r => r,
            };
            #[cfg(windows)]
            if let Some(db) = self.file._db.as_ref().filter(|_| index && !st.kept.is_empty()) {
                db.indexed.store(true, Ordering::Release);
            }
            #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
            let r = r.and_then(|()| {
                if ty == abi::F_UNLCK && !st.outdated.is_empty() && !st.locks.iter().any(|r| r.owner == self.owner) {
                    st.outdated.retain(|o| *o != self.owner);
                }
                if ty == abi::F_UNLCK || self.is_index() || !super::foreign::is_database(start, end) {
                    return Ok(());
                }
                let write = ty == abi::F_WRLCK;
                st.keep_out(self.owner, begins, wrote, write).inspect_err(|_| {
                    st.set(self.owner, start, end, had.0, had.1);
                    st.lent = true;
                    st.settle(start, end, true);
                })
            });
            match r {
                Err(abi::EAGAIN) if ty == abi::F_RDLCK && self.marks(start, end) && st.conflict(self.owner, start, end, ty).is_none() => {
                    st.set(self.owner, start, end, ty, false);
                    Ok(())
                }
                r => r,
            }
        }

        /// Whether the range is an index's `MARK` and the system does not say
        /// who has what (all but `fcntl` on Linux: only that a lock is refused). Another
        /// process that has it uses the index then: the instance shall have
        /// the mark too, and be refused what it locks next (`State::own`).
        /// SQLite would wait for one that makes the file, ten seconds.
        fn marks(&self, start: i64, end: i64) -> bool {
            cfg!(not(all(target_os = "linux", feature = "byte_range_locks"))) && self.is_index() && (start, end) == MARK
        }

        /// The memory of an index, not a file (`Key`).
        pub fn is_index(&self) -> bool {
            matches!(self.key, Key::Index(_))
        }

        /// Whether the instance has a lock on the file, a database's.
        pub fn has_database(&self) -> bool {
            !self.is_index() && locked(&self.file.state).locks.iter().any(|r| r.owner == self.owner)
        }

        /// The instance closes the last descriptor for which the file is kept.
        pub fn unkeep(&self) {
            if self.is_copy() {
                return;
            }
            locked(&self.file.state).unkeep(self.owner);
        }

        /// The instance closed its last descriptor that can write the file.
        #[cfg(target_os = "linux")]
        pub fn only_reads(&self) {
            if !self.is_copy() && !self.is_index() {
                locked(&self.file.state).only_reads(self.owner);
            }
        }

        /// Whether other programs were kept from the database, in WAL mode, by
        /// the guard. If it is gone it is made anew, and the instance goes on if
        /// no program came since (`same`: the log is as it was). While another
        /// instance is adding to the log (`written`) that cannot be told: this one
        /// is refused, and the next one asks again.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn is_guarded(&self, written: impl FnOnce() -> bool, same: impl FnOnce() -> Option<()>) -> bool {
            let mut st = locked(&self.file.state);
            if self.is_copy() || st.outdated.contains(&self.owner) {
                return self.is_copy();
            }
            if !st.is_guarded() {
                let alone = st.writable && st.mode == super::LockMode::Exclusive;
                if st.guard_anew(alone).is_err() {
                    st.lapse();
                    return false;
                }
                st.unsure = true;
            }
            if st.unsure {
                if written() {
                    return false;
                }
                if same().is_none() {
                    st.lapse();
                    return false;
                }
                st.unsure = false;
            }
            true
        }

        /// Whether no other program has a lock on the file. (Not known: false.)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        #[cold]
        pub fn is_ours(&self) -> bool {
            super::foreign::locks_of(locked(&self.file.state).id, true) == Ok(false)
        }

        /// How often the guard of the database was gone, and another program may
        /// have written.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn lapses(&self) -> u64 {
            locked(&self.file.state).lapses
        }

        /// Whether nothing was so since the index was made: `lapses`, now.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn is_as_of(&self, lapses: u64) -> bool {
            *locked(&self.file.state).index.as_of.get_or_insert(lapses) == lapses
        }

        /// Whether another instance is adding to the log of the index.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn is_written(&self) -> bool {
            locked(&self.file.state).locks.iter().any(|r| r.owner != self.owner && r.write && r.meets(WRITER, WRITER + 1))
        }

        /// Whether the log is as the index says (`is_logs`). (Zeros: nobody has
        /// read the log yet.)
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn is_of_log(&self, read: impl Fn(u64) -> Option<[u8; 8]>) -> bool {
            locked(&self.file.state).index.parts.first().is_none_or(|p| p[..HEAD].iter().all(|b| *b == 0) || is_logs(&p[..HEAD], read))
        }

        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn begins_pages(&self) -> bool {
            !self.is_copy() && locked(&self.file.state).begins_pages(self.owner)
        }

        /// `State::may_begin`.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn may_begin(&self) -> Result<(), i32> {
            if self.is_copy() { Ok(()) } else { locked(&self.file.state).may_begin(self.owner) }
        }

        /// The instance has written to the file: the pages of a database are its
        /// own.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn has_written(&self) {
            if !self.is_index() {
                locked(&self.file.state).begun = true;
            }
        }

        /// Where the library's journal of the database is, whose name for
        /// SQLite is `at`: in the guard, while there is one.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn journal(&self, at: std::path::PathBuf, make: bool) -> std::path::PathBuf {
            let st = &mut *locked(&self.file.state);
            match &mut st.guard {
                Some(g) => g.journal(&st.os, make),
                // (rolled back since, by a program that may write next, and
                // there is no guard: an error, not a database without a journal)
                None if st.left && !at.is_file() => at.parent().map_or(at.clone(), |d| d.into()),
                None => at,
            }
        }

        /// The library's journal was made (`made`) or removed. Whether the name
        /// of the folder it is in is on the disk.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn has_journal(&self, made: Option<std::path::PathBuf>) -> bool {
            let mut st = locked(&self.file.state);
            st.guard.as_mut().is_none_or(|g| {
                g.journal = made;
                g.lasting
            })
        }

        /// The names in the folder `dir` are on the disk.
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        pub fn is_lasting(&self, dir: &std::path::Path) {
            if let Some(g) = locked(&self.file.state).guard.as_mut().filter(|g| g.is_beside(dir)) {
                g.lasting = true;
            }
        }

        /// `F_GETLK`: the type of a lock in the way (`F_UNLCK`: none).
        pub fn test(&self, start: i64, end: i64, ty: i32) -> Result<i32, i32> {
            let mut st = locked(&self.file.state);
            // (only SQLITE_FCNTL_EXTERNAL_READER asks who reads the log, and
            // means other processes: ox-sqlite issue 128)
            let others_only = self.is_index() && (start, end) == READERS;
            if let Some(r) = st.conflict(self.owner, start, end, ty).filter(|_| !others_only) {
                return Ok(if r.write { abi::F_WRLCK } else { abi::F_RDLCK });
            }
            if st.is_copy() {
                return Ok(if ty == abi::F_RDLCK { abi::F_UNLCK } else { abi::F_RDLCK });
            }
            for (s, e) in st.not_kept(start, end) {
                let other = st.os_test(s, e, ty, self.is_index())?;
                if other != abi::F_UNLCK && self.marks(start, end) {
                    return Ok(abi::F_RDLCK);
                }
                if other != abi::F_UNLCK {
                    return Ok(other);
                }
            }
            Ok(abi::F_UNLCK)
        }

        /// Part `i` of the index, for a new copy: only to an instance that
        /// has a lock on the file, and only what this process can own.
        pub fn part(&self, i: usize, to: &mut [u8]) -> Result<(), i32> {
            let st = &mut *locked(&self.file.state);
            if !st.locks.iter().any(|r| r.owner == self.owner) {
                return Err(abi::ENODEV);
            }
            if !st.writable {
                // (another process has the index: SQLite is to ask for a lock
                // on it, which a header of zeros, that is none, makes it do.
                // It is refused that and says "busy", not an I/O error:
                // ox-sqlite issue 170)
                if st.os_test(WRITER, WRITER + 1, abi::F_RDLCK, true)? == abi::F_UNLCK {
                    return Err(abi::ENODEV);
                }
                to.fill(0);
                return Ok(());
            }
            if st.index.parts.is_empty() && !st.kept.is_empty() {
                st.zeros()?;
            }
            while st.index.parts.len() <= i {
                let mut part = Vec::new();
                part.try_reserve_exact(PART).map_err(|_| abi::ENOMEM)?;
                part.resize(PART, 0);
                st.index.parts.push(part.into());
            }
            to.copy_from_slice(&st.index.parts[i]);
            Ok(())
        }

        /// The instance goes and its copy with it, whatever it stored there.
        pub fn lose(&self) {
            locked(&self.file.state).index.lost = true;
        }

        /// Whether another instance has changed the index since `seen`.
        pub fn changed(&self, seen: &Seen) -> bool {
            self.file.changes.load(Ordering::Acquire) != seen.changes
        }

        /// The bytes the instances' index has: a -shm file made anew, or one
        /// of another name, has fewer.
        pub fn size(&self) -> usize {
            locked(&self.file.state).index.parts.len() * PART
        }

        /// Brings the copy up to what other instances made of the index.
        pub fn catch_up(&self, copy: &mut dyn Copied, seen: &mut Seen) {
            self.exchange(&mut locked(&self.file.state).index, copy, seen, false);
        }

        /// Gives the others what this instance did to its copy (see `exchange`).
        pub fn publish(&self, copy: &mut dyn Copied, seen: &mut Seen) {
            if copy.part(0).is_some_and(|p| p[..HEAD] != seen.head) {
                self.exchange(&mut locked(&self.file.state).index, copy, seen, true);
            }
        }

        /// Brings the instance's copy and the shared index together: what
        /// others changed is copied in and, to `publish`, what this one did
        /// is copied out, both only as much as there is of it: the changed
        /// words of the first `HEAD` bytes, and the frames the header says
        /// are new. That is all a reader looks at.
        ///
        /// The rule: what an instance stored in its copy is given to the
        /// others before its next call by which they can see that it went on
        /// (`posix::publish`): any lock or unlock of any file, a write, a
        /// file made, cut, closed or removed, the end of the map. So no one
        /// sees something an instance did after a store and not the store,
        /// and that is all that processors promise of shared memory: an
        /// instance that has not published yet is one whose stores the
        /// others do not see yet. It asks nothing of SQLite's locks, which
        /// are not always on this file: in locking_mode=EXCLUSIVE, and while
        /// it closes a log, SQLite changes an index by the lock of the
        /// database file alone. (An index in one connection's own memory,
        /// where the mode was set before the log was opened, or where a VFS
        /// has no shared memory, is not here at all.)
        ///
        /// The other way, an instance sees what others published after each
        /// lock it gets, on any file, and at a memory barrier: SQLite reads
        /// again after it has a lock what it read before (walTryBeginRead).
        fn exchange(&self, index: &mut Index, copy: &mut dyn Copied, seen: &mut Seen, publish: bool) {
            let changes = self.file.changes.load(Ordering::Relaxed);
            let news_in = changes != seen.changes;
            if !news_in && !publish {
                return;
            }
            let Some(mine) = copy.part(0).and_then(|p| p.first_chunk::<HEAD>()) else { return };
            let mut mine = *mine;
            let news_out = publish && mine != seen.head;
            if !news_in && !news_out {
                return;
            }
            let Some(theirs) = index.parts.first().and_then(|p| p.first_chunk::<HEAD>()) else { return };
            let mut theirs = *theirs;
            if news_out && mine[HEADER] != seen.head[HEADER] {
                by_part(news(&theirs, &mine), |i, new| {
                    if let (Some(to), Some(from)) = (index.parts.get_mut(i), copy.part(i)) {
                        append(to, from, i == 0, new);
                    }
                });
            } else if news_in && theirs[HEADER] != seen.head[HEADER] {
                by_part(news(&seen.head, &theirs), |i, new| {
                    if let (Some(to), Some(from)) = (copy.part(i), index.parts.get(i)) {
                        append(to, from, i == 0, new);
                    }
                });
            }
            let words = mine.chunks_exact_mut(4).zip(theirs.chunks_exact_mut(4)).zip(seen.head.chunks_exact_mut(4));
            for ((mine, theirs), seen) in words {
                if mine == seen {
                    mine.copy_from_slice(theirs);
                    seen.copy_from_slice(theirs);
                } else if publish {
                    theirs.copy_from_slice(mine);
                    seen.copy_from_slice(mine);
                }
            }
            if let Some(p) = copy.part(0) {
                p[..HEAD].copy_from_slice(&mine);
            }
            seen.changes = changes;
            if news_out {
                index.parts[0][..HEAD].copy_from_slice(&theirs);
                seen.changes = changes + 1;
                self.file.changes.store(seen.changes, Ordering::Release);
            }
        }

        /// A new copy's: its first bytes, just copied.
        pub fn seen(&self, head: [u8; HEAD]) -> Seen {
            Seen { head, changes: self.file.changes.load(Ordering::Acquire) }
        }

        /// The file now ends at `size`: what is shared of it past there is zero.
        pub fn truncated(&self, size: usize) {
            let st = &mut *locked(&self.file.state);
            for (i, p) in st.index.parts.iter_mut().enumerate() {
                p[size.saturating_sub(i * PART).min(PART)..].fill(0);
            }
            self.file.changes.fetch_add(1, Ordering::Release);
        }
    }

    impl Drop for Use {
        fn drop(&mut self) {
            // (its locks last until the parent gives them back, or nobody has
            // the files open any more)
            if self.is_copy() {
                return;
            }
            // (the list held: another instance finds the file in use, or not)
            let mut all = all();
            {
                let mut st = locked(&self.file.state);
                st.set(self.owner, 0, i64::MAX, abi::F_UNLCK, false);
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                st.outdated.retain(|o| *o != self.owner);
                st.unkeep(self.owner);
                let uses = all.get_mut(&self.key).map_or(0, |e| {
                    e.1 -= 1;
                    e.1
                });
                if uses == 0 {
                    #[cfg(windows)]
                    if let Some(db) = &self.file._db {
                        db.indexed.store(false, Ordering::Release);
                    }
                    st.leave();
                    // (now, not when the descriptor is closed: a process
                    // started meanwhile may have a copy of it for a moment)
                    st.lent |= !st.kept.is_empty();
                    st.kept.clear();
                    all.remove(&self.key);
                }
                st.settle(0, i64::MAX, true);
                #[cfg(target_os = "linux")]
                if uses > 0 && !self.is_index() {
                    st.only_reads(self.owner);
                }
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                if uses == 0 {
                    st.let_in();
                }
            }
        }
    }
}

/// An instance's copy of an index.
struct IndexCopy {
    used: std::sync::Arc<shared::Use>,
    /// where its parts are in the instance's memory
    parts: Vec<Option<Ptr>>,
    seen: shared::Seen,
}

struct Parts<'a> {
    mem: &'a mut [u8],
    at: &'a [Option<Ptr>],
}

impl shared::Copied for Parts<'_> {
    fn part(&mut self, i: usize) -> Option<&mut [u8]> {
        let at = (*self.at.get(i)?)?;
        Some(self.mem.bytes_mut(at, shared::PART))
    }
}

/// Brings the instance's copies up to what others made of the indexes.
#[cold]
#[inline(never)]
pub(super) fn catch_up(mem: &mut [u8], m: &mut Core) {
    for c in m.posix.indexes.iter_mut().filter(|c| c.used.changed(&c.seen)) {
        c.used.catch_up(&mut Parts { mem, at: &c.parts }, &mut c.seen);
    }
}

/// Gives the other instances what this one did to its copies of indexes:
/// called before each call by which others can see that it went on, which is
/// the rule that makes copies as good as shared memory
/// (`shared::Use::exchange`).
fn publish(mem: &mut [u8], m: &mut Core) {
    for c in m.posix.indexes.iter_mut() {
        c.used.publish(&mut Parts { mem, at: &c.parts }, &mut c.seen);
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.abandon();
    }
}

impl State {
    /// Whether others have changed an index since the instance's copy was made.
    /// It is brought up to date at the start of each call then (`Core::grown`),
    /// as if the call had looked at the index at once.
    /// Two things need it. SQLite reads an index again after a memory barrier,
    /// which only the mutex it takes there shows, and a program that turned
    /// mutexes off has none (ox-sqlite issue 130). And a reader compares the
    /// header's two copies with a barrier between: with a copy of the index as
    /// old as its last call, the first would be old and the second new after
    /// each commit of another instance, and it would take the writer's lock to
    /// read them again, so that a writer is refused though nobody writes.
    #[inline]
    pub(super) fn behind(&self) -> bool {
        self.indexes.iter().any(|c| c.used.changed(&c.seen))
    }

    /// Lets go of every file, as the end of a process does (`Core::stopped`, and
    /// the instance's end): what it did to its indexes since its last call is
    /// not published, its locks are gone, and its descriptors are no more. It
    /// needs nothing of the instance's memory (`Core::retire`). The indexes go
    /// first: nobody else uses one that was changed in
    /// locking_mode=EXCLUSIVE, and the next one that gets the database file
    /// makes it again from the log. (The one place that lets go of them.)
    pub(super) fn abandon(&mut self) {
        self.indexes.drain(..).for_each(|c| c.used.lose());
        // (first: a file that is closed gets another id on Windows)
        self.logs.clear();
        plat::close_all(self);
    }
}

/// The database that fd's file is the index of (`shared::Index`), if fd is an
/// index's: its id. SQLite's unixOpenSharedMemory asks about the database's
/// file (for its mode), opens the -shm file, and locks that at `MARK` before
/// anything else. So it is the file asked about last before fd was opened,
/// where the first lock is that one, and whoever opens an index reads the
/// database, that is, has a lock on it. Its name says nothing: a database may
/// have such a name, and another file the database's by now.
fn index_of(m: &Core, fd: i32) -> Option<i32> {
    let (_, db) = m.posix.opened_after.iter().find(|(f, _)| *f == fd)?;
    plat::in_use(&m.posix, *db)?.0.has_database().then_some(*db)
}

/// Whether the file of `fd` still has the name it was opened by.
fn is_named(m: &Core, fd: i32) -> bool {
    let name = m.posix.names.iter().find(|(f, _)| *f == fd);
    name.is_none_or(|(_, n)| (plat::NAMES.id)(n) == file_id(m, fd))
}

/// `fcntl`'s record locks: the instance's among this process's
/// (`shared`), this process's among the system's.
fn record_lock(m: &mut M, fd: i32, cmd: i32, p: Ptr) -> Result<i32, i32> {
    let ty = m.ld::<i16>(p) as i32;
    let (start, len): (i64, i64) = (m.ld(p.add(8)), m.ld(p.add(16)));
    let known = matches!(ty, abi::F_RDLCK | abi::F_WRLCK) || (ty == abi::F_UNLCK && cmd != abi::F_GETLK);
    if !known || m.ld::<i16>(p.add(2)) as i32 != abi::SEEK_SET || start < 0 || len < 0 {
        return Err(abi::EINVAL);
    }
    let end = if len == 0 { i64::MAX } else { start.saturating_add(len) };
    let db = if (start, end) == shared::MARK { index_of(m, fd) } else { None };
    match plat::in_use(&m.posix, fd) {
        None => plat::begin_use(m, fd, db)?,
        // (a database of the instance's own, as in `Use::new`)
        Some((used, _)) if db.is_some() && !used.is_index() => return Err(abi::EAGAIN),
        _ => {}
    }
    publish(m.mem, m.core);
    let mut refused = false;
    let r = loop {
        let Some((used, writable)) = plat::in_use(&m.core.posix, fd) else { break Err(abi::EBADF) };
        if cmd == abi::F_GETLK {
            break used.test(start, end, ty);
        }
        // (else a child that closes its copy of a connection copies the
        // parent's log into the database and removes it. Not asked for each
        // lock to read, which is to cost no call of the system)
        // But where the process that opened the file has ended, it may have
        // closed it before, and given its locks back: who begins to read is not
        // to rely on them, nor to write by what it has read then.
        let orphan = || {
            #[cfg(target_os = "linux")]
            return !used.is_index() && !used.has_database() && used.is_orphan();
            #[cfg(not(target_os = "linux"))]
            false
        };
        // (`is_copy` last: it asks the system)
        if (ty == abi::F_WRLCK || ty == abi::F_RDLCK && (used.is_let_go() || refused || orphan())) && used.is_copy() {
            let db = used.database();
            if let Err(e) = take_over(m.core, db) {
                break Err(e);
            }
            continue;
        }
        // (a file only read here is not kept from others who read it)
        let keep = writable && m.core.posix.kept_fds.contains(&fd);
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        let stale = ty == abi::F_WRLCK && !used.is_index() && !is_index_good(m.core, used);
        #[cfg(not(all(target_os = "linux", not(feature = "byte_range_locks"))))]
        let stale = false;
        let got = if stale { Err(abi::EAGAIN) } else { used.lock(start, end, ty, writable, keep, || plat::lock_file(m.core, fd)) };
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        let got = got.and_then(|()| {
            if ty != abi::F_WRLCK || !used.is_index() || is_writer_kept_out(m.core, used, start, end) {
                return Ok(());
            }
            let _ = used.lock(start, end, abi::F_UNLCK, writable, keep, || Err(abi::EBADF));
            Err(abi::EAGAIN)
        });
        match got {
            Err(abi::EAGAIN) if !refused && ty == abi::F_RDLCK && used.is_copy() => refused = true,
            Err(abi::EAGAIN) if cmd == abi::F_SETLKW => std::thread::sleep(std::time::Duration::from_millis(1)),
            r => break r.map(|()| 0),
        }
    };
    catch_up(m.mem, m.core);
    let other = r?;
    if cmd == abi::F_GETLK {
        m.st(p, other as i16);
        m.st(p.add(24), 0i32);
    }
    Ok(0)
}

/// Whether other programs are kept from a database in WAL mode by the guard
/// (`foreign`), asked by who just got the lock `[start, end)` on its index: to
/// add to the log, or to copy it into the database. A guard that is gone is made
/// anew. If a program came meanwhile, and the log is not as the index says, or
/// is another file, nobody writes by that index any more. But a database that
/// was deleted nobody opens, nor its log: who has them goes on, as in C, if the
/// log is the index's and nobody has a lock on the database.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
fn is_writer_kept_out(m: &Core, index: &shared::Use, start: i64, end: i64) -> bool {
    let (adds, copies) = (start <= shared::WRITER && shared::WRITER < end, start <= shared::COPIER && shared::COPIER < end);
    let db = index.database();
    let Some(u) = plat::uses(&m.posix).find(|u| !u.is_index() && u.is_of(db)).filter(|_| adds || copies) else { return true };
    let same = |named: bool| {
        let (fd, _) = m.posix.logs.iter().find(|(_, l)| l.is_of(db))?;
        let (log, name) = (m.posix.files.get(fd)?, &m.posix.names.iter().find(|(f, _)| f == fd)?.1);
        let same = !named || (plat::NAMES.id)(name) == file_id(m, *fd);
        let read = |at: u64| {
            let mut b = [0; 8];
            std::os::unix::fs::FileExt::read_exact_at(&**log, &mut b, at).ok().map(|()| b)
        };
        (same && index.is_of_log(read)).then_some(())
    };
    u.is_guarded(|| index.is_written(), || same(true)) && index.is_as_of(u.lapses())
        || is_deleted(m, db) && u.is_ours() && same(false).is_some()
}

/// Whether the database `db` and its log were deleted, as the instance has them.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[cold]
fn is_deleted(m: &Core, db: shared::Id) -> bool {
    use std::os::unix::fs::MetadataExt;
    let is = |fd: i32| {
        let md = m.posix.files.get(&fd).and_then(|f| f.metadata().ok());
        let name = m.posix.names.iter().find(|(f, _)| *f == fd);
        md.zip(name).is_some_and(|(md, (_, n))| {
            let named = std::fs::metadata(os_path_buf(n)).map(|now| (now.dev(), now.ino()));
            is_nameless(md.nlink(), (md.dev(), md.ino()), named)
        })
    };
    let log = m.posix.logs.iter().find(|(_, l)| l.is_of(db));
    let used = |fd: i32| plat::in_use(&m.posix, fd).is_some_and(|(u, _)| !u.is_index() && u.is_of(db));
    let mut dbs = m.posix.names.iter().map(|(fd, _)| *fd).filter(|fd| used(*fd)).peekable();
    dbs.peek().is_some() && dbs.all(is) && log.is_some_and(|(fd, _)| is(*fd))
}

/// Whether the file `id` has no name any more: it has no `links`, and what the
/// name it was opened by is now (`named`) is nothing, or another file. (A file
/// system in a program, FUSE, may say 0 links of each file. If it can't be told,
/// the file has a name.)
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
fn is_nameless(links: u64, id: (u64, u64), named: std::io::Result<(u64, u64)>) -> bool {
    links == 0 && named.map_or_else(|e| e.kind() == std::io::ErrorKind::NotFound, |n| n != id)
}

#[cfg(all(test, target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn a_file_without_a_name() {
    use std::io::{Error, ErrorKind::*};
    let no = |k| Err(Error::from(k));
    assert!(is_nameless(0, (1, 2), no(NotFound)));
    assert!(is_nameless(0, (1, 2), Ok((1, 3))) && is_nameless(0, (1, 2), Ok((3, 2))));
    // (a file system that counts no links)
    assert!(!is_nameless(0, (1, 2), Ok((1, 2))));
    assert!(!is_nameless(0, (1, 2), no(PermissionDenied)) && !is_nameless(0, (1, 2), no(NotADirectory)));
    assert!(!is_nameless(1, (1, 2), no(NotFound)) && !is_nameless(1, (1, 2), Ok((1, 3))));
}

/// Whether the index the instance has of its database `db`, if it has one, is
/// from after the guard was last gone: else who has the database for itself is
/// not to copy the log by it, as SQLite does when the last connection is closed.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
fn is_index_good(m: &Core, db: &shared::Use) -> bool {
    let index = plat::uses(&m.posix).find(|u| u.is_index() && u.is_of(db.database()));
    index.is_none_or(|i| i.is_as_of(db.lapses()))
}

/// What the instance has of the database `db` by a `fork`, from a process that
/// has ended, becomes this one's (`shared::Use::take_over`): SQLite forbids
/// its programs that, but one that closes the connection there, or goes on
/// with it, does nothing bad by it in C.
#[cfg(target_os = "linux")]
#[cold]
fn take_over(m: &mut Core, db: shared::Id) -> Result<(), i32> {
    use std::os::unix::fs::{FileExt, MetadataExt};
    let name = |fd: i32| m.posix.names.iter().find(|(f, _)| *f == fd).map(|(_, n)| n);
    let log = m.posix.logs.iter().position(|(_, l)| l.is_of(db));
    let (at, file) = match log.map(|i| m.posix.logs[i].0) {
        Some(fd) => (name(fd).cloned(), m.posix.files.get(&fd).cloned()),
        None => (None, None),
    };
    let id = |md: std::fs::Metadata| (md.dev(), md.ino());
    let log_id = file.as_ref().and_then(|f| f.metadata().ok()).map(id);
    // (one that was removed, or made anew: this is another database's now)
    if log_id.is_some() && at.as_ref().and_then(|n| (plat::NAMES.id)(n)) != log_id {
        return Err(abi::EAGAIN);
    }
    let read = |at: u64| {
        let mut b = [0; 8];
        file.as_ref()?.read_exact_at(&mut b, at).ok().map(|()| b)
    };
    // (the database first: the index is of use only to who has that)
    let mut uses: Vec<_> = plat::uses_by_fd(&m.posix).filter(|(_, u)| u.is_of(db) && u.is_copy()).collect();
    uses.sort_by_key(|(_, u)| u.is_index());
    let mut taken = Vec::new();
    for (fd, u) in uses {
        let open = |write| std::fs::OpenOptions::new().read(true).write(write).open(bytes_to_os_string(name(fd)?)).ok();
        // (another descriptor of the file may have the same use)
        if u.is_copy() {
            let process = u.process();
            // (all of them or none: SQLite asks for one lock to copy the log)
            if let Err(e) = u.take_over(open, log.is_some(), |h| shared::is_logs(h, read)) {
                taken.iter().for_each(|(u, process): &(&std::sync::Arc<shared::Use>, u32)| u.undo(*process));
                return Err(e);
            }
            taken.push((u, process));
        }
    }
    if let (Some(i), Some(id), Some(at)) = (log, log_id, at) {
        m.posix.logs[i].1.take_over(id, &at);
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn take_over(_m: &mut Core, _db: shared::Id) -> Result<(), i32> {
    // (nothing says whether the parent has ended)
    Err(abi::EAGAIN)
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
/// drive letters become `/C:/...`, and a share `/\\server\share/...`: SQLite's
/// `unixFullPathname` makes one of two slashes (ox-sqlite issue 178).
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
    if let Some(rest) = s.strip_prefix("//") {
        return format!(r"/\\{}", rest.replacen('/', "\\", 1)).into_bytes();
    }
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
    // A share, or a name from the drive's root, with the directory before it
    // that `unixFullPathname` puts there.
    if let Some(at) = s.rfind("/\\") {
        let name = s[at + 1..].replace('/', "\\");
        let name = name.strip_prefix(r"\\?\UNC\").map_or_else(|| name.clone(), |n| format!(r"\\{n}"));
        let share = name.strip_prefix(r"\\").is_some_and(|n| !n.starts_with(['?', '.', '\\']));
        if share {
            return WinPath::Host(PathBuf::from(name));
        }
        if !name.starts_with(r"\\") {
            let before = &s.as_bytes()[..at];
            let is = |d: &PathBuf| {
                let d = from_host_path(d);
                d == before || d.strip_suffix(b"/") == Some(before)
            };
            if let Some(dir) = std::env::current_dir().ok().filter(is) {
                return WinPath::Host(dir.join(name));
            }
        }
    }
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

/// After bytes were written to fd at off: the maps of that file see them.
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
/// where it has the file's size
const STAT_SIZE_AT: i64 = 48;
/// glibc's struct flock on x86-64 (32 bytes): l_type (i16), l_whence
/// (i16), l_start (i64 at 8), l_len (i64 at 16), l_pid (i32 at 24).
pub const FLOCK_SIZE: usize = 32;

// =========================================================================
// Unix backend (Linux x86-64 / aarch64, macOS aarch64)
// =========================================================================

#[cfg(unix)]
mod plat {
    use super::*;
    use super::abi::host;
    use std::sync::Arc;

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

    /// Does `f` with a file of the library's (`foreign::entered`).
    fn on<T>(p: &std::path::Path, mut f: impl FnMut(&std::path::Path) -> std::io::Result<T>) -> std::io::Result<T> {
        #[cfg(target_os = "linux")]
        return foreign::entered(p, || f(p));
        #[cfg(not(target_os = "linux"))]
        f(p)
    }

    /// The path of a file of the library's: a journal is where the guard says
    /// (`foreign`; `make`: it may be made there).
    fn own_path(m: &Core, b: &[u8], make: bool) -> std::path::PathBuf {
        let p = os_path_buf(b);
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        if let Some(db) = b.strip_suffix(foreign::JOURNAL.as_bytes()) {
            return match used_by_name(m, db) {
                Some(u) => u.journal(p, make),
                None => foreign::by_name(p),
            };
        }
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        if let Some((_, to)) = m.posix.journals.iter().find(|(n, _)| n == b) {
            return to.clone();
        }
        let _ = (m, make);
        p
    }

    /// The use of the database that the instance has open by a name, if it has
    /// locked it. (Two files, one renamed since: `database_of_log`.)
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    fn used_by_name<'a>(m: &'a Core, name: &[u8]) -> Option<&'a Arc<shared::Use>> {
        let mut all = m.posix.names.iter().filter(|(_, n)| n == name).filter_map(|(fd, _)| Some(in_use(&m.posix, *fd)?.0)).filter(|u| !u.is_index());
        let first = all.next()?;
        if all.all(|u| u.is_with(first)) {
            return Some(first);
        }
        let id = super::database_of_log(m, name)?;
        uses(&m.posix).find(|u| !u.is_index() && u.is_of(id))
    }

    /// The names in the folder of `p` have changed.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    fn changes(m: &mut Core, p: &std::path::Path) {
        if let Some(d) = p.parent().filter(|d| !m.posix.changed.iter().any(|c| c == d)) {
            m.posix.changed.push(d.into());
        }
    }

    /// The library's journal, SQLite's `b`, was made at `p`, or removed there.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    fn journal_changes(m: &mut Core, b: &[u8], p: &std::path::Path, made: bool) {
        changes(m, p);
        let Some(db) = b.strip_suffix(foreign::JOURNAL.as_bytes()) else { return };
        let lasting = used_by_name(m, db).is_none_or(|u| u.has_journal(made.then(|| p.into())));
        if !lasting {
            changes(m, &os_path_buf(b));
        }
    }

    fn id_at(p: &[u8]) -> Option<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(os_path_buf(p)).ok().map(|md| (md.dev(), md.ino()))
    }

    pub const NAMES: shared::Names = shared::Names {
        id: id_at,
        lasting: true,
        size: |p| std::fs::metadata(os_path_buf(p)).map_or(0, |md| md.len()),
        same: |a, b| id_at(a).is_some_and(|id| id_at(b) == Some(id)),
    };

    pub fn file_id(m: &Core, fd: i32) -> Option<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        with_file(m, fd, |f| f.metadata()).ok().map(|md| (md.dev(), md.ino()))
    }

    /// `State::apart`, for what is opened now.
    fn apart(s: &mut State) -> u64 {
        let process = std::process::id();
        let before = std::mem::replace(&mut s.process, process);
        if before != process && before != 0 {
            s.apart = (process as u64) << 32;
        }
        s.apart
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
        let host_path = own_path(m, &b, flags & abi::O_CREAT != 0);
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
                custom |= host::O_TMPFILE;
            }
        } else {
            if flags & abi::O_CREAT != 0 && flags & abi::O_EXCL != 0 {
                o.create_new(true);
            } else if flags & abi::O_CREAT != 0 {
                o.create(true);
            }
            if flags & abi::O_DIRECTORY != 0 {
                custom |= host::O_DIRECTORY;
            }
        }
        if flags & abi::O_TRUNC != 0 {
            o.truncate(true);
        }
        if flags & abi::O_APPEND != 0 {
            o.append(true);
        }
        if flags & abi::O_NONBLOCK != 0 {
            custom |= host::O_NONBLOCK;
        }
        if flags & abi::O_NOFOLLOW != 0 {
            custom |= host::O_NOFOLLOW;
        }
        if flags & abi::O_CLOEXEC != 0 {
            custom |= host::O_CLOEXEC;
        }
        if flags & abi::O_SYNC == abi::O_SYNC {
            custom |= host::O_SYNC;
        } else if flags & abi::O_DSYNC != 0 {
            custom |= host::O_DSYNC;
        }
        o.custom_flags(custom);
        if flags & abi::O_CREAT != 0 || is_tmpfile {
            o.mode(mode);
        }
        match on(&host_path, |p| o.open(p)) {
            Ok(f) => {
                let fd = f.as_raw_fd();
                m.posix.files.insert(fd, Arc::new(f));
                #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
                if flags & abi::O_CREAT != 0 {
                    journal_changes(m, &b, &host_path, true);
                }
                let apart = apart(&mut m.posix);
                if let Some(id) = file_id(m, fd) {
                    let files = &mut m.posix.fd_files;
                    let key = shared::Key::File(id);
                    let same = |f: &FdFile| f.key == key && f.apart == apart;
                    let used = files.iter().find(|(_, f)| same(f)).and_then(|(_, f)| f.used.clone());
                    let writable = flags & abi::O_ACCMODE != abi::O_RDONLY;
                    let flags = flags & (abi::O_ACCMODE | abi::O_APPEND | abi::O_NONBLOCK);
                    files.push((fd, FdFile { id, key, writable, flags, apart, used }));
                }
                fd
            }
            Err(e) => fail(m, errno_of(&e)),
        }
    }

    pub fn close(m: &mut M, fd: i32) -> i32 {
        if let Some(i) = m.posix.fd_files.iter().position(|(n, _)| *n == fd) {
            let (_, _f) = m.posix.fd_files.swap_remove(i);
            #[cfg(target_os = "linux")]
            if let Some(u) = _f.used.as_ref().filter(|_| _f.writable)
                && !m.posix.fd_files.iter().any(|(_, f)| f.writable && f.used.as_ref().is_some_and(|o| o.is_with(u)))
            {
                u.only_reads();
            }
        }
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

    /// The files the instance has locked or shared.
    pub fn uses(s: &State) -> impl Iterator<Item = &Arc<shared::Use>> {
        s.fd_files.iter().filter_map(|(_, f)| f.used.as_ref())
    }

    #[cfg(target_os = "linux")]
    pub fn uses_by_fd(s: &State) -> impl Iterator<Item = (i32, &Arc<shared::Use>)> {
        s.fd_files.iter().filter_map(|(fd, f)| Some((*fd, f.used.as_ref()?)))
    }

    /// The use of fd's file, if the instance has locked or shared it, and
    /// whether fd can write.
    pub fn in_use(s: &State, fd: i32) -> Option<(&Arc<shared::Use>, bool)> {
        let (_, f) = s.fd_files.iter().find(|(n, _)| *n == fd)?;
        Some((f.used.as_ref()?, f.writable))
    }

    /// The instance uses fd's file from now on (`in_use`), as the index of
    /// `db`'s, if there is one.
    pub fn begin_use(m: &mut Core, fd: i32, db: Option<i32>) -> Result<(), i32> {
        let file = |fd: i32| m.posix.fd_files.iter().find(|(n, _)| *n == fd).map(|(_, f)| f).ok_or(abi::EBADF);
        let f = file(fd)?;
        let (id, writable, apart) = (f.id, f.writable, f.apart);
        let key = match db {
            Some(db) => shared::Key::Index(file(db)?.id),
            None => f.key,
        };
        let u = Arc::new(shared::Use::new(key, id, m.id, db.is_none_or(|db| super::is_named(m, db)), || {
            Ok((lock_file(m, fd)?, writable, db.map(|db| lock_file(m, db)).transpose()?))
        })?);
        for (_, f) in m.posix.fd_files.iter_mut().filter(|(n, f)| *n == fd || f.key == key && f.apart == apart) {
            (f.key, f.used) = (key, Some(u.clone()));
        }
        Ok(())
    }

    /// Closes the instance's files, those of its indexes first (`State::abandon`).
    pub fn close_all(s: &mut State) {
        for f in s.fd_files.iter_mut().map(|(_, f)| f).filter(|f| f.used.as_ref().is_some_and(|u| u.is_index())) {
            f.used = None;
        }
        s.fd_files.clear();
        s.files.clear();
    }

    /// A descriptor to lock fd's file by: fd itself, which stays open for it
    /// when the instance closes it (a lock is the open file's, and one that
    /// can write gives exclusive ones; to open the file once more may be
    /// refused by now, and a second descriptor is one less for the program:
    /// ox-sqlite issue 110).
    pub fn lock_file(m: &Core, fd: i32) -> Result<Arc<File>, i32> {
        match m.posix.files.get(&fd) {
            Some(f) => Ok(f.clone()),
            None => std_stream(fd).map(Arc::new).ok_or(abi::EBADF),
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
            #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
            if let Some((u, _)) = in_use(&m.posix, fd) {
                u.has_written();
            }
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

    /// `apart`: `State::apart`, for the device.
    fn put_stat(m: &mut M, st: Ptr, r: Result<std::fs::Metadata, i32>, apart: u64) -> i32 {
        use std::os::unix::fs::MetadataExt;
        match r {
            Ok(md) => {
                m.bytes_mut(st, STAT_SIZE).copy_from_slice(&stat_bytes(&md));
                m.st(st, md.dev() ^ apart);
                0
            }
            Err(e) => fail(m, e),
        }
    }

    pub fn fstat64(m: &mut M, fd: i32, st: Ptr) -> i32 {
        let r = with_file(m, fd, |f| f.metadata());
        let apart = m.posix.fd_files.iter().find(|(n, _)| *n == fd).map_or(0, |(_, f)| f.apart);
        put_stat(m, st, r, apart)
    }

    pub fn stat64(m: &mut M, p: Ptr, st: Ptr) -> i32 {
        use std::os::unix::fs::MetadataExt;
        let b = path(m, p);
        let r = on(&own_path(m, &b, false), |p| std::fs::metadata(p));
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        let r = match r {
            Ok(md) if md.is_dir() => make_way(m, &b),
            Err(_) if !m.posix.journals.is_empty() => make_way(m, &b),
            r => r,
        };
        let r = r.map_err(|e| errno_of(&e));
        // (SQLite asks so whether it has a descriptor of the file to use again)
        let open = |md: &std::fs::Metadata| m.posix.fd_files.iter().any(|(_, f)| f.id == (md.dev(), md.ino()));
        let apart = if r.as_ref().is_ok_and(open) { apart(&mut m.posix) } else { 0 };
        put_stat(m, st, r, apart)
    }

    pub fn lstat64(m: &mut M, p: Ptr, st: Ptr) -> i32 {
        let b = path(m, p);
        let r = on(&own_path(m, &b, false), |p| std::fs::symlink_metadata(p)).map_err(|e| errno_of(&e));
        put_stat(m, st, r, 0)
    }

    pub fn ftruncate64(m: &mut M, fd: i32, n: i64) -> i32 {
        let r = if n < 0 { Err(abi::EINVAL) } else { with_file(m, fd, |f| f.set_len(n as u64)) };
        ret0(m, r)
    }

    pub fn fsync(m: &mut M, fd: i32) -> i32 {
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        if (!m.posix.changed.is_empty() || m.posix.synced.is_some())
            && let Some(dir) = m.posix.names.iter().find(|(f, _)| *f == fd).map(|(_, n)| os_path_buf(n))
            && with_file(m, fd, |f| f.metadata()).is_ok_and(|md| md.is_dir())
        {
            let early = m.posix.synced.take().is_some_and(|d| d == dir);
            let r = if early && m.posix.changed.is_empty() { Ok(()) } else { lock_file(m, fd).and_then(|f| sync_folder(m, &f, &dir)) };
            return ret0(m, r);
        }
        let r = with_file(m, fd, |f| f.sync_all()).and_then(|()| journal_synced(m, fd));
        ret0(m, r)
    }

    /// The file was synced. If it is the library's journal, the database is
    /// written next: not if another program has come (`shared::Use::may_begin`).
    /// The journal says then that the database had no pages, and is emptied: it is
    /// needed for nothing, and never to take the other program's away.
    ///
    /// SQLite syncs a new journal's folder after it, does not ask whether that
    /// failed, and writes the database next. So that is done before the look.
    fn journal_synced(m: &mut Core, fd: i32) -> Result<(), i32> {
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        if let Some((_, name)) = m.posix.names.iter().find(|(f, _)| *f == fd)
            && let Some(db) = name.strip_suffix(foreign::JOURNAL.as_bytes())
            && let Some(u) = used_by_name(m, db).filter(|u| u.begins_pages()).cloned()
        {
            if !m.posix.changed.is_empty()
                && let Some(dir) = os_path_buf(name).parent().map(|d| d.to_owned())
                && File::open(&dir).is_ok_and(|f| sync_folder(m, &f, &dir).is_ok())
            {
                m.posix.synced = Some(dir);
            }
            return u.may_begin().inspect_err(|_| {
                let _ = with_file(m, fd, |f| f.set_len(0));
            });
        }
        let _ = (m, fd);
        Ok(())
    }

    /// SQLite syncs the folder its journal is in, for the names in it. The
    /// journal is in a folder in that one (`foreign`): so that is synced, and
    /// the other one only if something changed there too.
    #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
    fn sync_folder(m: &mut Core, f: &File, dir: &std::path::Path) -> Result<(), i32> {
        let is_guard = |d: &std::path::Path| d.as_os_str().as_encoded_bytes().ends_with(foreign::JOURNAL.as_bytes());
        let mut only = false;
        for d in m.posix.changed.iter().filter(|d| is_guard(d)) {
            match File::open(d).and_then(|f| f.sync_all()) {
                Ok(()) => only |= d.parent() == Some(dir),
                // (a guard that was given back since)
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(errno_of(&e)),
            }
        }
        if !only || m.posix.changed.iter().any(|d| d == dir) {
            f.sync_all().map_err(|e| errno_of(&e))?;
            uses(&m.posix).for_each(|u| u.is_lasting(dir));
        }
        m.posix.changed.retain(|d| d != dir && !is_guard(d));
        Ok(())
    }

    pub fn fdatasync(m: &mut M, fd: i32) -> i32 {
        let r = with_file(m, fd, |f| f.sync_data()).and_then(|()| journal_synced(m, fd));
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

    pub fn fcntl64(m: &mut M, fd: i32, cmd: i32, va: Ptr) -> i32 {
        match cmd {
            abi::F_GETLK | abi::F_SETLK | abi::F_SETLKW => {
                let p: Ptr = m.ld(va);
                record_lock(m, fd, cmd, p).unwrap_or_else(|e| fail(m, e))
            }
            // What the runtime knows of its files: how it opened them, and that
            // `std` opens each so that a program started later has it not.
            // Of the standard streams, which it did not open, what they are for.
            abi::F_GETFL => match m.posix.fd_files.iter().find(|(n, _)| *n == fd) {
                Some((_, f)) => f.flags,
                None => match fd {
                    0 => abi::O_RDONLY,
                    1 | 2 => abi::O_WRONLY,
                    _ => fail(m, abi::EBADF),
                },
            },
            abi::F_GETFD if m.posix.files.contains_key(&fd) => abi::FD_CLOEXEC,
            abi::F_GETFD if (0..=2).contains(&fd) => 0,
            // (`std` cannot change it: only what is so already is done)
            abi::F_SETFD if m.posix.files.contains_key(&fd) || (0..=2).contains(&fd) => {
                let is = if m.posix.files.contains_key(&fd) { abi::FD_CLOEXEC } else { 0 };
                if m.ld::<i64>(va) as i32 & abi::FD_CLOEXEC == is { 0 } else { fail(m, abi::EINVAL) }
            }
            abi::F_GETFD | abi::F_SETFD => fail(m, abi::EBADF),
            _ => fail(m, abi::EINVAL),
        }
    }

    pub fn unlink(m: &mut M, p: Ptr) -> i32 {
        let b = path(m, p);
        let own = own_path(m, &b, false);
        let r = on(&own, |p| std::fs::remove_file(p));
        #[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
        if r.is_ok() {
            journal_changes(m, &b, &own, false);
        }
        #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
        if r.is_ok() && own != os_path_buf(&b) {
            let _ = make_way(m, &b);
        }
        ret_io(m, r)
    }

    /// Where a guard of a build without the feature is in the journal's place
    /// (`foreign::make_way`): SQLite asks for the journal by its name each time
    /// it begins to read. What it is told then.
    #[cfg(all(target_os = "linux", feature = "byte_range_locks"))]
    #[cold]
    fn make_way(m: &mut Core, b: &[u8]) -> std::io::Result<std::fs::Metadata> {
        let p = os_path_buf(b);
        m.posix.journals.retain(|(n, _)| n != b);
        if b.ends_with(foreign::JOURNAL.as_bytes())
            && std::fs::metadata(&p).is_ok_and(|md| md.is_dir())
            && let Some(to) = foreign::make_way(&p).filter(|to| *to != p)
        {
            m.posix.journals.push((b.to_vec(), to));
        }
        std::fs::metadata(own_path(m, b, false))
    }

    /// Whether the process may do with a path what `mode` says. `std` does not
    /// ask the system that, so it is tried: the answer then holds for groups,
    /// access lists and file systems that only read as well. (By the user the
    /// process acts as, where access(2) takes the one who started it: they
    /// differ in a set-user-id program only.)
    pub fn access(m: &mut M, p: Ptr, mode: i32) -> i32 {
        let b = path(m, p);
        match on(&own_path(m, &b, false), |p| may(p, mode)).map_err(|e| errno_of(&e)) {
            // (`may` opens what it is asked about, access(2) nothing: that there
            // is no descriptor left forbids nothing, and is said to who opens it)
            Ok(()) | Err(abi::EMFILE | abi::ENFILE) => 0,
            Err(e) => fail(m, e),
        }
    }

    pub fn may(p: &std::path::Path, mode: i32) -> std::io::Result<()> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let md = std::fs::metadata(p)?;
        let denied = || Err(std::io::ErrorKind::PermissionDenied.into());
        if md.is_dir() {
            if mode & abi::R_OK != 0 {
                std::fs::read_dir(p)?;
            }
            if mode & abi::X_OK != 0 {
                std::fs::metadata(p.join("."))?;
            }
            return if mode & abi::W_OK != 0 { makes_files(p) } else { Ok(()) };
        }
        // (nothing that is no file is opened: that may do something)
        let bits = md.permissions().mode();
        if mode & abi::X_OK != 0 && bits & 0o111 == 0 {
            return denied();
        }
        if !md.is_file() {
            let ok = |bit: i32, all: u32| mode & bit == 0 || bits & all != 0;
            return if ok(abi::R_OK, 0o444) && ok(abi::W_OK, 0o222) { Ok(()) } else { denied() };
        }
        let mut o = std::fs::OpenOptions::new();
        o.custom_flags(host::O_NONBLOCK);
        if mode & abi::R_OK != 0 {
            o.clone().read(true).open(p)?;
        }
        if mode & abi::W_OK != 0 {
            o.write(true).open(p)?;
        }
        Ok(())
    }

    /// Whether files can be made in the directory: one without a name, which
    /// nobody sees, where the system has them, else one that is removed.
    fn makes_files(dir: &std::path::Path) -> std::io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let r = std::fs::OpenOptions::new().write(true).mode(0o600).custom_flags(host::O_TMPFILE).open(dir);
            // (EISDIR: a kernel without them; EOPNOTSUPP: a file system)
            match r.map_err(|e| (errno_of(&e), e)) {
                Ok(_) => return Ok(()),
                Err((abi::EISDIR | abi::EOPNOTSUPP | abi::ENOENT, _)) => {}
                Err((_, e)) => return Err(e),
            }
        }
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        loop {
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = dir.join(format!(".oxlift-{}-{n}", std::process::id()));
            match File::create_new(&p) {
                Ok(_) => return std::fs::remove_file(&p),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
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

    /// (Through a descriptor, so the file has to be one the process can read
    /// or write; utimes(2) asks only that it owns the file.)
    pub fn utimes(m: &mut M, p: Ptr, t: Ptr) -> i32 {
        use std::os::unix::fs::OpenOptionsExt;
        let b = path(m, p);
        let p = os_path_buf(&b);
        let at = |s: i64, us: i64| {
            let d = std::time::Duration::from_secs(s.unsigned_abs());
            let t = if s < 0 { std::time::UNIX_EPOCH.checked_sub(d) } else { std::time::UNIX_EPOCH.checked_add(d) };
            let us = u32::try_from(us).ok().filter(|us| *us < 1_000_000)?;
            t?.checked_add(std::time::Duration::from_micros(us as u64))
        };
        let times = if t.is_null() {
            let now = std::time::SystemTime::now();
            Some((now, now))
        } else {
            at(m.ld(t), m.ld(t.add(8))).zip(at(m.ld(t.add(16)), m.ld(t.add(24))))
        };
        let Some((a, w)) = times else { return fail(m, abi::EINVAL) };
        let mut o = std::fs::OpenOptions::new();
        o.custom_flags(host::O_NONBLOCK);
        let f = o.clone().read(true).open(&p).or_else(|e| o.write(true).open(&p).map_err(|_| e));
        let r = f.and_then(|f| f.set_times(std::fs::FileTimes::new().set_accessed(a).set_modified(w)));
        ret_io(m, r)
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

    /// The user the process acts as: who owns its folder in /proc, or a pipe
    /// it makes (there is no /proc, or it says 0, which it also says of a
    /// program that may not be looked into). (65534, nobody, where neither
    /// tells.)
    pub fn geteuid(_m: &mut M) -> u32 {
        use std::os::unix::fs::MetadataExt;
        if let Some(uid) = std::fs::metadata("/proc/self").ok().map(|md| md.uid()).filter(|uid| *uid != 0) {
            return uid;
        }
        let pipe = std::io::pipe().map(|(r, _)| File::from(std::os::fd::OwnedFd::from(r)));
        pipe.and_then(|f| f.metadata()).map_or(65534, |md| md.uid())
    }

    pub fn sysconf(m: &mut M, n: i32) -> i64 {
        match n {
            // (no file is mapped, so the system's own is of no use)
            abi::_SC_PAGESIZE => 4096,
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

#[cfg(feature = "host")]
#[cfg(test)] pub(super) use plat::may;
#[cfg(all(windows, test))]
pub(super) use plat::open_files;
#[cfg(windows)]
mod plat {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const FILE_SHARE_ALL: u32 = 1 | 2 | 4; // FILE_SHARE_READ | WRITE | DELETE
    const FILE_SHARE_DELETE: u32 = 4;

    /// How a file is opened: a database so that nobody deletes or renames it
    /// meanwhile, as SQLite does on Windows (ox-sqlite issue 184). Its Unix code,
    /// which this is, deletes files that are open: those it makes itself, a
    /// temporary one or a super-journal, and by their names those by a database.
    fn share_of(p: &Path, made: bool) -> u32 {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        let is_super = name.rsplit_once("-mj").is_some_and(|(_, n)| n.len() == 9);
        let goes = made || is_super || ["-journal", "-wal", "-shm"].iter().any(|end| name.ends_with(end));
        if goes { FILE_SHARE_ALL } else { FILE_SHARE_ALL & !FILE_SHARE_DELETE }
    }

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

    /// The device of what has a number by its path: a directory, an entry of
    /// one. (Nothing is shared by it.)
    const BY_PATH: u64 = 2;

    /// The number of what is at a path, the same in every instance.
    fn alloc_inode(_m: &mut M, key: &str) -> u64 {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock, PoisonError};
        static ALL: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
        let mut all = ALL.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner);
        let next = all.len() as u64 + 2;
        *all.entry(key.to_owned()).or_insert(next)
    }

    /// The files the instances have open, by their numbers, and the last number.
    /// (Held, no `Open` ends elsewhere; and it is taken after `shared`'s.)
    pub type Numbers = (u64, Vec<(u64, std::sync::Weak<Open>)>);
    pub fn open_files() -> std::sync::MutexGuard<'static, Numbers> {
        static OPEN: std::sync::Mutex<Numbers> = std::sync::Mutex::new((0, Vec::new()));
        OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The open file of a number.
    pub fn by_number(number: u64) -> Option<Arc<Open>> {
        open_files().1.iter().find(|(n, _)| *n == number)?.1.upgrade()
    }

    fn created(f: &File) -> Option<SystemTime> {
        f.metadata().ok()?.created().ok()
    }

    /// The open file that `f`, by the name `p`, is another handle of. (Those by
    /// that name first, and of them those opened last, as a journal is.) It was
    /// made at the same time, which hardly any two were. When, is remembered of the open ones, since to ask
    /// the system for each costs much where they are many (ox-sqlite issue 181).
    /// But Windows gives a file that gets a name which another had just before
    /// that one's time, and a share may say another one later. So where none is
    /// found the system is asked.
    /// Meanwhile the process neither reads nor writes the file, since a write
    /// that makes it longer sets the time that tells (`marked`): a connection
    /// could not open the log that another one was adding to.
    fn known(open: &mut Numbers, f: &File, p: &Path) -> Option<Arc<Open>> {
        open.1.retain(|(_, o)| o.strong_count() > 0);
        let made = created(f);
        let all = || open.1.iter().rev().filter_map(|(_, o)| o.upgrade());
        let named = |o: &Arc<Open>| o.path == p;
        let likely = |o: &Arc<Open>| o.created == made;
        let is = |o: &Arc<Open>| {
            let its = o.file.write().unwrap_or_else(std::sync::PoisonError::into_inner);
            same(f, p, &its.0, &o.path)
        };
        let mut found = all().filter(named).find(is);
        found = found.or_else(|| all().filter(|o| !named(o) && likely(o)).find(is));
        found.or_else(|| all().filter(|o| !named(o) && !likely(o) && created(&o.file()) == made).find(is))
    }

    /// Whether two handles are one file's. std does not say, and a path may be
    /// another file's by now. So a time of access is set through one, and
    /// looked for through the other; what it was is set again. Where nobody may
    /// set it the files cannot be written either: then what is known of both
    /// has to do, and their names now. And where another process adds to the file
    /// all the time, what does not change by that: taken for two, one database
    /// would have two sets of locks.
    fn same(a: &File, p: &Path, b: &File, q: &Path) -> bool {
        marked(a, b).unwrap_or_else(|busy| {
            let (Ok(x), Ok(y)) = (a.metadata(), b.metadata()) else { return false };
            let names = || Some(std::fs::canonicalize(p).ok()? == std::fs::canonicalize(q).ok()?);
            let times = |md: &std::fs::Metadata| (md.len(), md.modified().ok());
            x.created().ok() == y.created().ok() && (busy || times(&x) == times(&y)) && names() == Some(true)
        })
    }

    /// Whether a time of access set through one handle is the other's too. (It
    /// cannot be set: Err(false); others set it all the time: Err(true).)
    fn marked(a: &File, b: &File) -> Result<bool, bool> {
        let time = |f: &File| f.metadata().and_then(|md| md.accessed()).ok();
        let set = |f: &File, t| f.set_times(std::fs::FileTimes::new().set_accessed(t)).ok();
        let (f, other) = match time(a).and_then(|t| set(a, t)) {
            Some(()) => (a, b),
            None => (b, a),
        };
        let was = time(f).ok_or(false)?;
        set(f, was).ok_or(false)?;
        // (a file system may keep no more than the day)
        const NEAR: Duration = Duration::from_secs(2 * 86400);
        let near = |t: SystemTime, u: SystemTime| t.duration_since(u).unwrap_or_else(|e| e.duration()) <= NEAR;
        // (that they are two is believed when it is said three times: another
        // process that sets back what it has changed may make it look so)
        let mut others = 0;
        let mut answer = Err(true);
        // (while a program adds to the file, one of about thirty goes well)
        for _ in 0..1000 {
            let mut random = [0; 8];
            fill_urandom(&mut random);
            // (a time between 1980 and 2017)
            let t = UNIX_EPOCH + Duration::from_micros(315_619_200_000_000 + u64::from_le_bytes(random) % (1 << 50));
            let Some(before) = time(other) else {
                answer = Err(false);
                break;
            };
            if near(before, t) {
                continue;
            }
            let _ = set(f, t);
            let (Some(first), Some(its), Some(again)) = (time(f), time(other), time(f)) else {
                answer = Err(false);
                break;
            };
            // (else another process asks the same of the file just now, or
            // somebody reads it)
            if first == again && near(first, t) {
                others += (its != first) as u32;
                if its == first || others == 3 {
                    answer = Ok(its == first);
                    break;
                }
            }
        }
        set(f, was);
        answer
    }

    #[cfg(test)]
    #[test]
    fn a_file_is_one_however_many_ask() {
        let d = std::env::temp_dir();
        let [p, q] = ["a", "b"].map(|n| d.join(format!("crt-mark-{}-{n}", std::process::id())));
        std::fs::write(&p, b"x").unwrap();
        std::fs::write(&q, b"x").unwrap();
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    let (a, b, c) = (look(&p).unwrap(), look(&p).unwrap(), look(&q).unwrap());
                    let wrong = (0..100).filter(|_| marked(&a, &b) == Ok(false) || marked(&a, &c) == Ok(true));
                    // (three asking all the time: some still go wrong, 1 of 170 did
                    // when it was believed at once)
                    assert!(wrong.count() <= 2);
                });
            }
        });
        let _ = (std::fs::remove_file(&p), std::fs::remove_file(&q));
    }

    /// A handle that neither reads nor writes, and is in nobody's way.
    fn look(p: &Path) -> Option<File> {
        const READ_ATTRIBUTES: u32 = 0x80;
        const WRITE_ATTRIBUTES: u32 = 0x100;
        let open = |access| std::fs::OpenOptions::new().access_mode(access).share_mode(FILE_SHARE_ALL).open(p).ok();
        open(READ_ATTRIBUTES | WRITE_ATTRIBUTES).or_else(|| open(READ_ATTRIBUTES))
    }

    /// The instances' open file at a path.
    fn open_at(p: &Path) -> Option<Arc<Open>> {
        let files = &mut *open_files();
        known(files, &look(p)?, p)
    }

    /// The file `f` was opened as, by the name `p`: with the handle there is,
    /// if there is one that can write or `f` cannot.
    fn opened(f: File, writable: bool, p: &Path) -> Arc<Open> {
        let files = &mut *open_files();
        if let Some(o) = known(files, &f, p) {
            let mut its = o.file.write().unwrap_or_else(std::sync::PoisonError::into_inner);
            if writable && !its.1 {
                *its = (Arc::new(f), true);
            }
            drop(its);
            return o;
        }
        add(files, f, writable, p)
    }

    /// A file nobody has open yet.
    fn add(files: &mut Numbers, f: File, writable: bool, p: &Path) -> Arc<Open> {
        files.0 += 1;
        let o = Arc::new(Open {
            number: files.0,
            created: created(&f),
            file: (Arc::new(f), writable).into(),
            path: p.to_path_buf(),
            writers: Default::default(),
            lost: Default::default(),
            indexed: Default::default(),
            removed: Default::default(),
        });
        files.1.push((o.number, Arc::downgrade(&o)));
        o
    }

    /// The file `o` makes at a path, to write, if there was none: no handle can
    /// be another one of it, so none is asked.
    fn new_file(o: &std::fs::OpenOptions, p: &Path) -> Option<Arc<Open>> {
        // (who opens it from now on finds it after this)
        let files = &mut *open_files();
        let f = o.clone().create_new(true).open(p).ok()?;
        Some(add(files, f, true, p))
    }

    pub const NAMES: shared::Names = shared::Names {
        id: |p| {
            let WinPath::Host(p) = to_host_path(p) else { return None };
            Some((1, number_at(&p))).filter(|id| id.1 != 0)
        },
        lasting: false,
        size: |p| match to_host_path(p) {
            WinPath::Host(p) => std::fs::metadata(p).map_or(0, |md| md.len()),
            _ => 0,
        },
        same: |a, b| {
            let (WinPath::Host(p), WinPath::Host(q)) = (to_host_path(a), to_host_path(b)) else { return false };
            // (one asks at a time)
            let _open = open_files();
            p == q || matches!((look(&p), look(&q)), (Some(f), Some(g)) if same(&f, &p, &g, &q))
        },
    };

    /// Makes `call` again while another program has the file for a moment (a
    /// virus scanner, a backup), as SQLite does on Windows (`winRetryIoerr`):
    /// for 1.4 seconds in all (ox-sqlite issue 179).
    fn patiently<T>(codes: &[i32], mut call: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
        for n in 1..=10 {
            match call() {
                Err(e) if e.raw_os_error().is_some_and(|c| codes.contains(&c)) => std::thread::sleep(std::time::Duration::from_millis(25 * n)),
                r => return r,
            }
        }
        call()
    }
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;

    /// The number of the file at a path (0: it cannot be opened). A file that
    /// is not open has a new one each time.
    fn number_at(p: &Path) -> u64 {
        let files = &mut *open_files();
        let Some(f) = look(p) else { return 0 };
        known(files, &f, p).map_or_else(
            || {
                files.0 += 1;
                files.0
            },
            |o| o.number,
        )
    }

    /// fd's file, and whether fd can write.
    fn entry(s: &State, fd: i32) -> Result<(&Arc<Open>, bool), i32> {
        match s.win_fds.get(&fd) {
            Some(WinFd::File { open, writer, .. }) => Ok((open, writer.is_some())),
            _ => Err(abi::EBADF),
        }
    }

    /// The files the instance has locked or shared.
    pub fn uses(s: &State) -> impl Iterator<Item = &Arc<shared::Use>> {
        s.win_fds.values().filter_map(|f| if let WinFd::File { used, .. } = f { used.as_ref() } else { None })
    }

    /// The use of fd's file, if the instance has locked or shared it, and
    /// whether fd can write.
    pub fn in_use(s: &State, fd: i32) -> Option<(&Arc<shared::Use>, bool)> {
        let WinFd::File { used, writer, .. } = s.win_fds.get(&fd)? else { return None };
        Some((used.as_ref()?, writer.is_some()))
    }

    /// The instance uses fd's file from now on (`in_use`), as the index of
    /// `db`'s, if there is one.
    pub fn begin_use(m: &mut Core, fd: i32, db: Option<i32>) -> Result<(), i32> {
        let named = db.is_none_or(|db| super::is_named(m, db));
        let open = entry(&m.posix, fd)?.0.clone();
        let db = db.map(|db| entry(&m.posix, db).map(|e| e.0.clone())).transpose()?;
        let id = (1, open.number);
        let key = db.as_ref().map_or(shared::Key::File(id), |db| shared::Key::Index((1, db.number)));
        let (file, writable) = open.handle();
        let u = Arc::new(shared::Use::new(key, id, m.id, named, || Ok((file, writable, db)))?);
        for (f, other) in m.posix.win_fds.iter_mut() {
            if let WinFd::File { open: o, used, .. } = other
                && (*f == fd || o.number == open.number && used.is_none() && !u.is_index())
            {
                *used = Some(u.clone());
            }
        }
        Ok(())
    }

    /// Closes the instance's files, those of its indexes first (`State::abandon`).
    pub fn close_all(s: &mut State) {
        for index in [true, false] {
            for f in s.win_fds.values_mut() {
                if let WinFd::File { used, .. } = f {
                    used.take_if(|u| u.is_index() || !index);
                }
            }
        }
        // (`open_files`: closed is closed, for who removes the file next)
        let _open = open_files();
        s.win_fds.clear();
    }

    /// A handle to lock fd's file by: the process's.
    pub fn lock_file(m: &Core, fd: i32) -> Result<Arc<File>, i32> {
        entry(&m.posix, fd).map(|(o, _)| o.file())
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
            WinFd::File { open, .. } => Some((1, open.number)),
            WinFd::Dir { dev, ino, .. } => Some((*dev, *ino)),
            WinFd::Urandom => Some((0, 0)),
        }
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
                return alloc_fd(m, WinFd::Dir { path: host, dev: BY_PATH, ino });
            }
        } else if (flags & abi::O_DIRECTORY) != 0 {
            return fail(m, abi::ENOENT);
        }

        let is_excl = (flags & abi::O_CREAT) != 0 && (flags & abi::O_EXCL) != 0;
        let is_creat = (flags & abi::O_CREAT) != 0;
        let is_trunc = (flags & abi::O_TRUNC) != 0;
        let share = share_of(&host, is_excl);

        // The shared handle is writable where it can be, also for a read-only
        // logical fd (which refuses writes itself): a later read-write one
        // could not replace it while it holds locks.
        let both = if want_write || is_creat || is_trunc {
            None
        } else {
            std::fs::OpenOptions::new().read(true).write(true).share_mode(share).open(&host).ok()
        };
        let handle_writable = want_write || both.is_some();
        let mut o = std::fs::OpenOptions::new();
        // Always open with read permission when writing so shared handles can serve
        // later read-only logical fds on the same file inside this Core.
        o.read(want_read || want_write).write(want_write).share_mode(share);
        if is_excl {
            o.create_new(true);
        } else if is_creat {
            o.create(true);
        }
        if is_trunc && !is_excl {
            o.truncate(true);
        }
        // (not for a refused access: a file that is only to read says so at once)
        let new = if is_creat && want_write { new_file(&o, &host) } else { None };
        let open = new.map_or_else(
            || {
                let f = both.map_or_else(|| patiently(&[SHARING_VIOLATION, LOCK_VIOLATION], || o.open(&host)), Ok)?;
                Ok(opened(f, handle_writable, &host))
            },
            Ok::<_, std::io::Error>,
        );
        match open {
            Ok(open) => {
                let used = m.posix.win_fds.values().find_map(|f| match f {
                    WinFd::File { open: o, used: Some(u), .. } if o.number == open.number && !u.is_index() => Some(u.clone()),
                    _ => None,
                });
                let writer = want_write.then(|| Writer::new(&open));
                alloc_fd(m, WinFd::File { used, pos: 0, append, writer, open })
            }
            Err(e) => fail(m, errno_of(&e)),
        }
    }

    pub fn close(m: &mut M, fd: i32) -> i32 {
        let Some(entry) = m.posix.win_fds.remove(&fd) else {
            return if (0..=2).contains(&fd) { 0 } else { fail(m, abi::EBADF) };
        };
        if let WinFd::File { used, writer, open, .. } = entry {
            drop(used);
            // (as in `close_all`)
            let _open = open_files();
            drop((writer, open));
        }
        0
    }

    pub fn read(m: &mut M, fd: i32, buf: Ptr, n: u64) -> i64 {
        let mut v = vec![0u8; n as usize];
        let r = match m.posix.win_fds.get_mut(&fd) {
            None if fd == 0 => std::io::stdin().lock().read(&mut v).map_err(|e| errno_of(&e)),
            None => Err(abi::EBADF),
            Some(WinFd::Urandom) => {
                fill_urandom(&mut v);
                Ok(v.len())
            }
            Some(WinFd::Dir { .. }) => Err(abi::EISDIR),
            Some(WinFd::File { open, pos, .. }) => {
                let r = open.read_at(&mut v, *pos);
                *pos += *r.as_ref().unwrap_or(&0) as u64;
                r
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
        let Some(WinFd::File { open, writer: Some(_), append, pos, .. }) = m.posix.win_fds.get_mut(&fd) else {
            return fail(m, abi::EBADF) as i64;
        };
        let end = if *append { open.file().metadata().ok().map(|md| md.len()) } else { None };
        let at = end.unwrap_or(*pos);
        let r = open.write_at(&v, at);
        if let Ok(k) = r {
            *pos = at.saturating_add(k as u64);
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
            Some(WinFd::File { open, used, .. }) => match open.read_at(buf, off) {
                // (SQLite reads a database's first 100 bytes before it asks for
                // a lock. Refused by another's, it would say that the disk has
                // a fault; as if there were none yet, it asks, and says that
                // the file is locked)
                Err(abi::EAGAIN) if off == 0 && buf.len() == 100 && !used.as_ref().is_some_and(|u| u.has_database()) => Ok(0),
                r => r,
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
        let r = match entry(&m.posix, fd) {
            Ok((open, true)) => open.write_at(&v, off as u64),
            _ => Err(abi::EBADF),
        };
        if let Ok(k) = r {
            sync_maps(m, fd, off, &v[..k]);
        }
        ret_n(m, r)
    }

    pub fn fstat64(m: &mut M, fd: i32, st: Ptr) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::File { open, .. }) => match open.file().metadata() {
                Ok(md) => {
                    let b = stat_bytes_win(1, open.number, &md);
                    m.bytes_mut(st, STAT_SIZE).copy_from_slice(&b);
                    0
                }
                Err(err) => fail(m, errno_of(&err)),
            },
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
                let (dev, ino) = match md.is_file() {
                    true => (1, number_at(&host)),
                    false => (BY_PATH, alloc_inode(m, &canonical_key(&host))),
                };
                let buf = stat_bytes_win(dev, ino, &md);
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
        let r = match entry(&m.posix, fd) {
            Ok((open, true)) => open.set_len(n as u64),
            _ => Err(abi::EBADF),
        };
        ret0(m, r)
    }

    pub fn fsync(m: &mut M, fd: i32) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::Dir { .. } | WinFd::Urandom) => 0,
            Some(WinFd::File { open, .. }) => {
                let r = open.file().sync_all();
                ret_io(m, r)
            }
            None => fail(m, abi::EBADF),
        }
    }

    pub fn fdatasync(m: &mut M, fd: i32) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::Dir { .. } | WinFd::Urandom) => 0,
            Some(WinFd::File { open, .. }) => {
                let r = open.file().sync_data();
                ret_io(m, r)
            }
            None => fail(m, abi::EBADF),
        }
    }

    pub fn fchmod(m: &mut M, fd: i32, mode: u32) -> i32 {
        match m.posix.win_fds.get(&fd) {
            Some(WinFd::File { open, .. }) => {
                let f = open.file();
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
        match cmd {
            abi::F_GETLK | abi::F_SETLK | abi::F_SETLKW => {
                let p: Ptr = m.ld(va);
                record_lock(m, fd, cmd, p).unwrap_or_else(|e| fail(m, e))
            }
            abi::F_GETFL => match m.posix.win_fds.get(&fd) {
                Some(WinFd::File { writer, append, .. }) => {
                    let mut fl = if writer.is_some() { abi::O_RDWR } else { abi::O_RDONLY };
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
        let open = open_at(&host);
        match patiently(&[ACCESS_DENIED, SHARING_VIOLATION, LOCK_VIOLATION], || remove(&host, open.is_some())) {
            Ok(None) => {}
            Ok(Some(trash)) => {
                if let Some(o) = open {
                    o.removed.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(trash);
                } else {
                    let _ = patiently(&[ACCESS_DENIED, SHARING_VIOLATION, LOCK_VIOLATION], || std::fs::remove_file(&trash));
                }
            }
            // (a directory is refused as a file that is held is)
            Err(_) if host.is_dir() => return fail(m, abi::EISDIR),
            Err(e) => return fail(m, errno_of(&e)),
        }
        0
    }

    /// Removes a file, which the instance has `open` or not. What is left of
    /// one that is open: under which name.
    fn remove(host: &Path, open: bool) -> std::io::Result<Option<PathBuf>> {
        if !open {
            match std::fs::remove_file(host) {
                // (another handle has it)
                Err(e) if matches!(e.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION)) => {}
                r => return r.map(|()| None),
            }
        }
        // Rename the open file out of the way in the same directory so Windows
        // STATUS_DELETE_PENDING never blocks recreating the same filename.
        if std::fs::metadata(host)?.is_dir() {
            return Err(std::io::ErrorKind::IsADirectory.into());
        }
        // (the process's: another instance's file may still have its name)
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = host.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        let trash = host.with_file_name(format!(".{name}.oxdel.{}.{seq}", std::process::id()));
        std::fs::rename(host, &trash)?;
        Ok(std::fs::remove_file(&trash).is_err().then_some(trash))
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

impl Core {
    /// Whether another instance of the process uses (has locked) a file that
    /// this one has open.
    pub fn shares_files(&self) -> bool {
        plat::uses(&self.posix).any(|u| u.is_shared())
    }

    /// Whether the memory had no room for a part of an index, since this was
    /// asked last. SQLite calls that an I/O error, as it would be in C.
    pub fn index_refused(&mut self) -> bool {
        std::mem::take(&mut self.posix.index_refused)
    }
}

// =========================================================================
// Public POSIX interface dispatching to `plat`
// =========================================================================

fn file_id(m: &Core, fd: i32) -> Option<(u64, u64)> {
    plat::file_id(m, fd)
}

/// The file was somebody else's for a moment (`shared::State::alone`).
#[cfg(all(test, windows, not(feature = "byte_range_locks")))]
pub fn lose(m: &Core, fd: i32) {
    let (_, number) = file_id(m, fd).unwrap();
    plat::by_number(number).unwrap().lost.store(true, std::sync::atomic::Ordering::Release);
}

/// The database whose log is the file by the database's `name` and `-wal`,
/// if the instance has it open. Of the files opened by that name it is the
/// one SQLite asked about last (for its size), else the one that has the name
/// now, else the one opened last.
fn database_of_log(m: &Core, name: &[u8]) -> Option<(u64, u64)> {
    let names = &m.posix.names;
    let by_name = |fd: &i32| names.iter().any(|(f, n)| f == fd && n == name);
    if let Some(fd) = m.posix.asked.filter(by_name) {
        return file_id(m, fd);
    }
    let open = |id| names.iter().any(|(fd, _)| file_id(m, *fd) == Some(id));
    let now = (plat::NAMES.id)(name).filter(|id| open(*id));
    now.or_else(|| file_id(m, names.iter().rfind(|(_, n)| n == name)?.0))
}

pub fn open64(mem: &mut [u8], m: &mut Core, p: Ptr, flags: i32, va: Ptr) -> i32 {
    publish(mem, m);
    let m = &mut M { mem, core: m };
    if m.is_dead() {
        return fail(m, abi::EIO);
    }
    let name = path(m, p);
    let fd = match name.strip_suffix(b"-wal").and_then(|db| Some((db, database_of_log(m, db)?))) {
        None => plat::open64(m, p, flags, va),
        Some((name, db)) => {
            let open = || {
                let fd = plat::open64(m, p, flags, va);
                Some((fd, file_id(m, fd)?))
            };
            // (after EISDIR SQLite does not try again, to read only)
            let Some((fd, log)) = shared::Log::open(db, name, &plat::NAMES, open) else { return fail(m, abi::EISDIR) };
            m.posix.logs.extend(log.map(|l| (fd, l)));
            fd
        }
    };
    if fd >= 0 {
        m.posix.names.push((fd, name));
    }
    if fd >= 0
        && let Some(asked) = m.posix.asked
    {
        m.posix.opened_after.push((fd, asked));
    }
    fd
}
pub fn open(mem: &mut [u8], m: &mut Core, p: Ptr, flags: i32, va: Ptr) -> i32 {
    open64(mem, m, p, flags, va)
}
pub fn close(mem: &mut [u8], m: &mut Core, fd: i32) -> i32 {
    publish(mem, m);
    m.posix.asked.take_if(|f| *f == fd);
    m.posix.opened_after.retain(|(f, asked)| *f != fd && *asked != fd);
    let kept = m.posix.kept_fds.len();
    m.posix.kept_fds.retain(|f| *f != fd);
    // (on Linux one that only reads keeps nothing: ox-sqlite issue 232)
    let keeps = |writable: bool| writable || !cfg!(target_os = "linux");
    if m.posix.kept_fds.len() < kept
        && let Some((used, _)) = plat::in_use(&m.posix, fd)
        && !m.posix.kept_fds.iter().any(|f| plat::in_use(&m.posix, *f).is_some_and(|(u, w)| keeps(w) && u.is_with(used)))
    {
        used.unkeep();
    }
    let m = &mut M { mem, core: m };
    // (first: a file that is closed gets another id on Windows)
    m.posix.logs.retain(|(f, _)| *f != fd);
    let r = plat::close(m, fd);
    m.posix.names.retain(|(f, _)| *f != fd);
    r
}
pub fn read(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64) -> i64 {
    let m = &mut M { mem, core: m };
    plat::read(m, fd, buf, n)
}
pub fn write(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64) -> i64 {
    publish(mem, m);
    let m = &mut M { mem, core: m };
    plat::write(m, fd, buf, n)
}
pub fn pread64(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
    let m = &mut M { mem, core: m };
    plat::pread64(m, fd, buf, n, off)
}
pub fn pwrite64(mem: &mut [u8], m: &mut Core, fd: i32, buf: Ptr, n: u64, off: i64) -> i64 {
    publish(mem, m);
    let m = &mut M { mem, core: m };
    plat::pwrite64(m, fd, buf, n, off)
}
pub fn fstat64(mem: &mut [u8], m: &mut Core, fd: i32, st: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    if m.posix.keeping {
        // (SQLite asks for a database's file id by the descriptor it will
        // lock it by, one just opened or one it had: findInodeInfo)
        if !m.posix.kept_fds.contains(&fd) {
            m.posix.kept_fds.push(fd);
        }
    }
    let r = plat::fstat64(m, fd, st);
    if r == 0 {
        m.posix.asked = Some(fd);
    }
    if r == 0
        && let Some((used, _)) = plat::in_use(&m.posix, fd)
        && used.is_index()
    {
        let size = used.size() as i64;
        let at = st.add(STAT_SIZE_AT);
        m.st(at, m.ld::<i64>(at).max(size));
    }
    r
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
    fstat64(mem, m, fd, st)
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
    publish(mem, m);
    let m = &mut M { mem, core: m };
    let r = plat::ftruncate64(m, fd, n);
    if r == 0
        && let Some((u, _)) = plat::in_use(&m.posix, fd)
    {
        u.truncated(n.max(0) as usize);
    }
    r
}
pub fn ftruncate(mem: &mut [u8], m: &mut Core, fd: i32, n: i64) -> i32 {
    ftruncate64(mem, m, fd, n)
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
    plat::fcntl64(m, fd, cmd, va)
}
pub fn fcntl(mem: &mut [u8], m: &mut Core, fd: i32, cmd: i32, va: Ptr) -> i32 {
    let m = &mut M { mem, core: m };
    plat::fcntl64(m, fd, cmd, va)
}
pub fn unlink(mem: &mut [u8], m: &mut Core, p: Ptr) -> i32 {
    publish(mem, m);
    let m = &mut M { mem, core: m };
    if m.is_dead() {
        return fail(m, abi::EIO);
    }
    let r = plat::unlink(m, p);
    if r == 0 {
        shared::Log::removed(&path(m, p));
    }
    r
}
pub fn access(mem: &mut [u8], m: &mut Core, p: Ptr, mode: i32) -> i32 {
    let m = &mut M { mem, core: m };
    plat::access(m, p, mode)
}
pub fn mkdir(mem: &mut [u8], m: &mut Core, p: Ptr, mode: u32) -> i32 {
    publish(mem, m);
    let m = &mut M { mem, core: m };
    if m.is_dead() {   // (a VFS's lock)
        return fail(m, abi::EIO);
    }
    plat::mkdir(m, p, mode)
}
pub fn rmdir(mem: &mut [u8], m: &mut Core, p: Ptr) -> i32 {
    publish(mem, m);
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
    /// None: the system does not say what its zone is
    zone: Option<zone::Zone>,
}

/// An environment variable as the instance has it.
fn env_var(m: &Core, key: &str) -> Option<Vec<u8>> {
    match m.posix.env.get(key.as_bytes()) {
        Some(v) => v.clone(),
        None => std::env::var_os(key).map(|v| os_str_to_bytes(&v)),
    }
}
/// The time zone file C reads for a name: a path, or a file of the
/// directory TZDIR.
fn zone_file(m: &Core, name: &[u8]) -> Option<zone::File> {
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
    zone::File::read(&data)
}
/// Windows has no zone files: a zone by its name (`Europe/Berlin`), from the
/// data of `jiff-tzdb`.
#[cfg(windows)]
fn windows_zone(name: &[u8]) -> Option<zone::File> {
    zone::File::read(jiff_tzdb::get(std::str::from_utf8(name).ok()?)?.1)
}
#[cfg(not(windows))]
fn windows_zone(_: &[u8]) -> Option<zone::File> {
    None
}
/// The system's own zone. Windows says it only to who calls it, which std does
/// not; its program `tzutil` does, and is asked once for the process. Where
/// that says no name, or one that is not known here, the registry has the zone
/// too, with the dates of its summer time (ox-sqlite issue 185).
#[cfg(windows)]
fn system_zone(_: &Core) -> Option<zone::Zone> {
    fn said(program: &str, args: &[&str]) -> Option<String> {
        use std::os::windows::process::CommandExt;
        // (by its path: a program of that name may be in the directory)
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut run = std::process::Command::new(PathBuf::from(root).join("System32").join(program));
        let out = run.args(args).creation_flags(CREATE_NO_WINDOW).stdin(std::process::Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    // (the user may have turned summer time off)
    fn named(name: &str, summer: bool) -> Option<zone::Zone> {
        let file = windows_zone(zone::of_windows(name)?.as_bytes())?;
        Some(if summer { zone::Zone::File(file) } else { file.without_summer() })
    }
    static ZONE: std::sync::OnceLock<Option<zone::Zone>> = std::sync::OnceLock::new();
    let zone = ZONE.get_or_init(|| {
        let name = said("tzutil.exe", &["/g"]);
        let standard = |name: &str| named(name.strip_suffix("_dstoff")?, false);
        name.and_then(|n| standard(&n).or_else(|| named(&n, true))).or_else(|| {
            let of = zone::Registry(said("reg.exe", &["query", r"HKLM\SYSTEM\CurrentControlSet\Control\TimeZoneInformation"])?);
            of.value("TimeZoneKeyName").and_then(|n| named(n, of.summer())).or_else(|| of.zone())
        })
    });
    zone.clone()
}
#[cfg(not(windows))]
fn system_zone(m: &Core) -> Option<zone::Zone> {
    Some(zone_file(m, b"/etc/localtime").map_or_else(zone::Zone::utc, zone::Zone::File))
}
/// The time zone for a value of TZ, as glibc finds it: a zone file, else
/// a rule, of which holds what can be read.
fn read_zone(m: &Core, of: Option<Vec<u8>>) -> Zone {
    let name = match of.as_deref() {
        // (glibc's name for it, a file that may count leap seconds:
        // ox-sqlite issue 127)
        Some(b"") => Some(&b"Universal"[..]),
        v => v.map(|v| v.strip_prefix(b":").unwrap_or(v)),
    };
    let zone = match name {
        None => system_zone(m),
        Some(name) => Some(match windows_zone(name).or_else(|| zone_file(m, name)) {
            Some(file) => zone::Zone::File(file),
            None if name.is_empty() => zone::Zone::utc(),
            None => zone::Zone::rule(name, || zone_file(m, b"posixrules")),
        }),
    };
    Zone { of, zone }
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
    let local = time_zone(m).zone.as_ref()?.at(secs);
    Some((local.fields(secs)?, local.offset, local.name.to_vec()))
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
/// (Taking a mutex shows what others did to shared memory, here other
/// instances to shared maps.)
pub fn pthread_mutex_lock(mem: &mut [u8], m: &mut Core, _mu: Ptr) -> i32 {
    if m.posix.behind() {
        catch_up(mem, m);
    }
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

// ---- memory maps: private copies (MapEntry), and copies of an index that the
// process's instances share (IndexCopy); another MAP_SHARED is refused (D50)

pub fn mmap64(mem: &mut [u8], m: &mut Core, _a: Ptr, n: u64, prot: i32, flags: i32, fd: i32, off: i64) -> Ptr {
    let m = &mut M { mem, core: m };
    let failed = Ptr::from_addr(u64::MAX);
    if fd < 0 || n == 0 || n > u32::MAX as u64 {
        m.set_errno(abi::ENODEV);
        return failed;
    }
    if flags & abi::MAP_SHARED != 0 {
        let at = map_index(m, n as usize, prot, fd, off).unwrap_or_else(|e| {
            m.set_errno(e);
            failed
        });
        return at;
    }
    let Some(id) = file_id(m, fd) else {
        m.set_errno(abi::EBADF);
        return failed;
    };
    let len = n as usize;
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
    if let Ok(got) = plat::pread_raw(m, fd, &mut v, off.max(0) as u64) {
        m.bytes_mut(at, got).copy_from_slice(&v[..got]);
    }
    m.posix.maps.push(MapEntry { at, len, id, off });
    at
}

/// Maps the next parts of an index: whole ones, each once, writable if fd is.
/// (Else SQLite only reads them, and stores nothing there: ox-sqlite issue 114.
/// `Use::part` has them where another instance can write.)
fn map_index(m: &mut M, len: usize, prot: i32, fd: i32, off: i64) -> Result<Ptr, i32> {
    use shared::{HEAD, PART};
    let whole = off >= 0 && off as usize % PART == 0 && len % PART == 0;
    let (used, writable) = plat::in_use(&m.posix, fd).ok_or(abi::ENODEV)?;
    let used = used.clone();
    if !whole || (prot & abi::PROT_WRITE != 0) != writable || !used.is_index() {
        return Err(abi::ENODEV);
    }
    let (first, n) = (off as usize / PART, len / PART);
    let i = m.posix.indexes.iter().position(|c| c.used.is_with(&used));
    if first != i.map_or(0, |i| m.posix.indexes[i].parts.len()) {
        return Err(abi::ENODEV);
    }
    let at = m.try_block(len, super::Kind::Map);
    if at.is_null() {
        m.posix.index_refused = true;
        return Err(abi::ENOMEM);
    }
    let part = |k: usize| at.add((k * PART) as i64);
    // (the count before the bytes: changes between are seen again)
    let mut seen = used.seen([0; HEAD]);
    for k in 0..n {
        if let Err(e) = used.part(first + k, m.bytes_mut(part(k), PART)) {
            m.release(at);
            return Err(e);
        }
    }
    let i = i.unwrap_or_else(|| {
        seen.head = m.ld_rec(at);
        m.posix.indexes.push(IndexCopy { used, parts: Vec::new(), seen });
        m.posix.indexes.len() - 1
    });
    m.posix.indexes[i].parts.extend((0..n).map(|k| Some(part(k))));
    Ok(at)
}

pub fn mmap(mem: &mut [u8], m: &mut Core, a: Ptr, n: u64, p: i32, f: i32, fd: i32, o: i64) -> Ptr {
    let m = &mut M { mem, core: m };
    mmap64(m.mem, m.core, a, n, p, f, fd, o)
}
pub fn munmap(mem: &mut [u8], m: &mut Core, a: Ptr, n: u64) -> i32 {
    let m = &mut M { mem, core: m };
    if let Some(i) = m.posix.maps.iter().position(|e| e.at == a) {
        m.posix.maps.remove(i);
    } else if let Some(i) = m.posix.indexes.iter().position(|c| c.parts.contains(&Some(a))) {
        publish(m.mem, m.core);
        let parts = &mut m.posix.indexes[i].parts;
        let first = parts.iter().position(|p| *p == Some(a)).unwrap_or(0);
        parts.iter_mut().skip(first).take((n as usize).div_ceil(shared::PART)).for_each(|p| *p = None);
        if parts.iter().all(Option::is_none) {
            m.posix.indexes.remove(i);
        }
    } else {
        m.set_errno(abi::EINVAL);
        return -1;
    }
    m.release(a);
    0
}
/// msync: nothing to write back (a private map, or an index).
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
math1!(acos, asin, atan, cos, cosh, exp, sin, sinh, sqrt, tan, tanh, trunc, floor, ceil);
// asinh, acosh, atanh: glibc's formulas. std's own are others, and not the same
// in every version of Rust: at 1.93 they overflow, and lose digits.
/// Where x * x + 1 is x * x to a double, and above it.
const LARGE: f64 = (1u64 << 28) as f64;
pub fn asinh(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 {
    let a = x.abs();
    // (glibc compares the high halves here, and in the others the numbers:
    // ox-sqlite issue 112)
    let above = |limit: f64| a.to_bits() >> 32 > limit.to_bits() >> 32;
    let r = if a < 1.0 / LARGE || !a.is_finite() {
        return x;
    } else if above(LARGE) {
        a.ln() + std::f64::consts::LN_2
    } else if above(2.0) {
        (2.0 * a + 1.0 / ((a * a + 1.0).sqrt() + a)).ln()
    } else {
        let t = a * a;
        (a + t / (1.0 + (1.0 + t).sqrt())).ln_1p()
    };
    r.copysign(x)
}
pub fn acosh(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 {
    if x >= LARGE {
        x.ln() + std::f64::consts::LN_2
    } else if x > 2.0 {
        (2.0 * x - 1.0 / (x + (x * x - 1.0).sqrt())).ln()
    } else {
        // (below 1 the root is no number)
        let t = x - 1.0;
        if t < 0.0 { f64::NAN } else { (t + (2.0 * t + t * t).sqrt()).ln_1p() }
    }
}
pub fn atanh(_mem: &mut [u8], _m: &mut Core, x: f64) -> f64 {
    let a = x.abs();
    if a < 1.0 / LARGE {
        return x;
    }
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
