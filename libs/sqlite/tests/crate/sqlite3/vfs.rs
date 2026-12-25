//! A VFS in safe Rust through Level 1 (`capi`): C's `sqlite3_vfs`
//! and `sqlite3_io_methods` are structs of closures `Library::table` builds
//! into the library's memory; a file is the library's `sqlite3_file`, its
//! `pMethods` set through its view. The files are Rust vectors. Safe code
//! only.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::{Arc, Mutex};

const OK: i32 = SQLITE_OK;

/// The VFS's files by name, the open files' names by handle.
#[derive(Default)]
struct State {
    files: HashMap<String, Vec<u8>>,
    open: HashMap<Handle<sqlite3_file>, String>,
    temp: u32,
    /// the journals' databases (sqlite3_database_file_object)
    journals: Vec<(String, String)>,
}

type St = Arc<Mutex<State>>;

fn io_methods(st: &St) -> sqlite3_io_methods {
    let s = || st.clone();
    let (s1, s2, s3, s4, s5) = (s(), s(), s(), s(), s());
    sqlite3_io_methods {
        iVersion: 1,
        xClose: Some(Arc::new(move |_l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            s1.lock().unwrap().open.remove(&f.unwrap());
            OK
        })),
        xRead: Some(Arc::new(move |_l: &mut Library, f: Option<Handle<sqlite3_file>>, buf: &mut [u8], off: i64| {
            let g = s2.lock().unwrap();
            let data = &g.files[&g.open[&f.unwrap()]];
            let off = off as usize;
            let n = data.len().saturating_sub(off).min(buf.len());
            if n > 0 {
                buf[..n].copy_from_slice(&data[off..off + n]);
            }
            if n < buf.len() {
                buf[n..].fill(0);
                SQLITE_IOERR_SHORT_READ
            } else {
                OK
            }
        })),
        xWrite: Some(Arc::new(move |_l: &mut Library, f: Option<Handle<sqlite3_file>>, buf: &[u8], off: i64| {
            let mut g = s3.lock().unwrap();
            let name = g.open[&f.unwrap()].clone();
            let data = g.files.get_mut(&name).unwrap();
            let (off, end) = (off as usize, off as usize + buf.len());
            if data.len() < end {
                data.resize(end, 0);
            }
            data[off..end].copy_from_slice(buf);
            OK
        })),
        xTruncate: Some(Arc::new(move |_l: &mut Library, f: Option<Handle<sqlite3_file>>, size: i64| {
            let mut g = s4.lock().unwrap();
            let name = g.open[&f.unwrap()].clone();
            g.files.get_mut(&name).unwrap().truncate(size as usize);
            OK
        })),
        xSync: Some(Arc::new(|_l: &mut Library, _f: Option<Handle<sqlite3_file>>, _flags: i32| OK)),
        xFileSize: Some(Arc::new(move |_l: &mut Library, f: Option<Handle<sqlite3_file>>, size: &mut i64| {
            let g = s5.lock().unwrap();
            *size = g.files[&g.open[&f.unwrap()]].len() as i64;
            OK
        })),
        xLock: Some(Arc::new(|_l: &mut Library, _f: Option<Handle<sqlite3_file>>, _lock: i32| OK)),
        xUnlock: Some(Arc::new(|_l: &mut Library, _f: Option<Handle<sqlite3_file>>, _lock: i32| OK)),
        xCheckReservedLock: Some(Arc::new(|_l: &mut Library, _f: Option<Handle<sqlite3_file>>, out: &mut i32| {
            *out = 0;
            OK
        })),
        xFileControl: Some(Arc::new(|_l: &mut Library, _f: Option<Handle<sqlite3_file>>, _op: i32, _arg: Option<Handle<Void>>| SQLITE_NOTFOUND)),
        xSectorSize: Some(Arc::new(|_l: &mut Library, _f: Option<Handle<sqlite3_file>>| 512)),
        xDeviceCharacteristics: Some(Arc::new(|_l: &mut Library, _f: Option<Handle<sqlite3_file>>| 0)),
        ..Default::default()
    }
}

fn mem_vfs(st: &St, io: Handle<sqlite3_io_methods>) -> sqlite3_vfs {
    let s = || st.clone();
    let (s1, s2, s3) = (s(), s(), s());
    sqlite3_vfs {
        iVersion: 1,
        szOsFile: <sqlite3_file as Struct>::SIZE as i32,
        mxPathname: 512,
        zName: Some(c"mem".to_owned()),
        xOpen: Some(Arc::new(
            move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, zname: Option<Handle<sqlite3_filename>>, f: Option<Handle<sqlite3_file>>, flags: i32, out: &mut i32| {
                let f = f.unwrap();
                let mut g = s1.lock().unwrap();
                let name = match zname {
                    Some(n) => l.filename_text(n).to_str().unwrap().to_owned(),
                    None => {
                        g.temp += 1;
                        format!("temp-{}", g.temp)
                    }
                };
                if flags & SQLITE_OPEN_MAIN_JOURNAL != 0 {
                    // the journal's database: the library's file object, found from the name it gave
                    let db = l.sqlite3_database_file_object(zname.unwrap()).unwrap();
                    let db = g.open[&db].clone();
                    g.journals.push((name.clone(), db));
                }
                g.files.entry(name.clone()).or_default();
                g.open.insert(f, name);
                l.view_mut(f).set_pMethods(Some(io));
                *out = flags;
                OK
            },
        )),
        xDelete: Some(Arc::new(move |_l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, _sync: i32| {
            s2.lock().unwrap().files.remove(name.unwrap().to_str().unwrap());
            OK
        })),
        xAccess: Some(Arc::new(move |_l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, _flags: i32, out: &mut i32| {
            *out = s3.lock().unwrap().files.contains_key(name.unwrap().to_str().unwrap()) as i32;
            OK
        })),
        xFullPathname: Some(Arc::new(|_l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, out: &mut [u8]| {
            let b = name.unwrap().to_bytes_with_nul();
            out[..b.len()].copy_from_slice(b);
            OK
        })),
        xRandomness: Some(Arc::new(|_l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, out: &mut [u8]| {
            for (i, b) in out.iter_mut().enumerate() {
                *b = (i * 7 + 3) as u8;
            }
            out.len() as i32
        })),
        xSleep: Some(Arc::new(|_l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, us: i32| us)),
        xCurrentTime: Some(Arc::new(|_l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, t: &mut f64| {
            *t = 2440587.5 + 1.0e9 / 86400.0;
            OK
        })),
        xGetLastError: Some(Arc::new(|_l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, _buf: &mut [u8]| 0)),
        ..Default::default()
    }
}

fn exec(l: &mut Library, db: Handle<sqlite3>, sql: &CStr) {
    let rc = l.sqlite3_exec(db, sql, None);
    let err = rc.as_ref().err().and_then(|e| e.message.clone());
    assert_eq!(rc, Ok(()), "{sql:?}: {err:?}");
}

fn count(l: &mut Library, db: Handle<sqlite3>) -> i64 {
    let (stmt, _) = l.sqlite3_prepare_v2(db, Some(b"SELECT count(*), sum(length(b)) FROM t\0")).unwrap();
    assert_eq!(l.sqlite3_step(stmt.unwrap()), Ok(Step::Row));
    let n = l.sqlite3_column_int64(stmt.unwrap(), 0);
    assert_eq!(l.sqlite3_finalize(stmt.unwrap()), Ok(()));
    n
}

#[test]
fn a_vfs_in_safe_rust() {
    let mut l = Library::new();
    let st: St = Default::default();
    let io = l.table(io_methods(&st));
    let vfs = l.table(mem_vfs(&st, io));
    assert_eq!(l.sqlite3_vfs_register(vfs, 0), Ok(()));
    assert_eq!(l.sqlite3_vfs_find(Some("mem")), Some(vfs));
    // the default VFS is the library's own (a table it gives: read through its view)
    let unix = l.sqlite3_vfs_find(None).unwrap();
    assert_ne!(unix, vfs);
    let z = l.view(unix).zName();
    assert_eq!(z.map(|z| l.text(z)), Some(c"unix-excl")); // D50: the safe engine's default, one process per file
    // a database in the Rust files: pages, a journal, a reopen
    let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
    let db = l.sqlite3_open_v2(c"test.db", OpenFlags(flags), Some("mem")).unwrap();
    exec(&mut l, db, c"CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)");
    exec(&mut l, db, c"BEGIN; WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500) INSERT INTO t(b) SELECT printf('%0100d', i) FROM n; COMMIT");
    assert_eq!(count(&mut l, db), 500);
    assert_eq!(l.sqlite3_close(db), Ok(()));
    {
        let g = st.lock().unwrap();
        let file = &g.files["test.db"];
        assert!(file.len() > 50_000);
        assert_eq!(&file[..16], b"SQLite format 3\0");
        assert!(g.open.is_empty());
        // (a journal per transaction: the file object of each found from its name)
        assert!(!g.journals.is_empty());
        assert!(g.journals.iter().all(|j| *j == ("test.db-journal".to_owned(), "test.db".to_owned())));
    }
    let db = Some(l.sqlite3_open_v2(c"test.db", OpenFlags::SQLITE_OPEN_READONLY, Some("mem")).unwrap());
    assert_eq!(count(&mut l, db.unwrap()), 500);
    assert_eq!(l.sqlite3_close(db.unwrap()), Ok(()));
    // unregistered: not found
    assert_eq!(l.sqlite3_vfs_unregister(vfs), Ok(()));
    assert_eq!(l.sqlite3_vfs_find(Some("mem")), None);
}

// ---- Safe iVersion: 2 shim VFS wrapping unix (WAL SHM callbacks + I/O fault injection)

#[derive(Default)]
struct ShimState {
    unix: Option<Handle<sqlite3_vfs>>,
    shim_io: Option<Handle<sqlite3_io_methods>>,
    orig_io: HashMap<Handle<sqlite3_file>, Handle<sqlite3_io_methods>>,
    names: HashMap<Handle<sqlite3_file>, String>,
    mem_temp: HashMap<Handle<sqlite3_file>, Vec<u8>>,
    shm_map_calls: usize,
    shm_lock_calls: usize,
    shm_barrier_calls: usize,
    shm_unmap_calls: usize,
    fail_suffix: &'static str,
    fail_write_rc: Option<i32>,
}

type ShimSt = Arc<Mutex<ShimState>>;

fn with_orig<F, R>(l: &mut Library, st: &ShimSt, f: Handle<sqlite3_file>, body: F) -> R
where
    F: FnOnce(&mut Library, Handle<sqlite3_io_methods>) -> R,
{
    let (orig, shim) = {
        let g = st.lock().unwrap();
        (g.orig_io[&f], g.shim_io.unwrap())
    };
    l.view_mut(f).set_pMethods(Some(orig));
    let r = body(l, orig);
    l.view_mut(f).set_pMethods(Some(shim));
    r
}

fn shim_io_methods(st: &ShimSt) -> sqlite3_io_methods {
    let s = || st.clone();
    let (s_close, s_read, s_write, s_trunc, s_sync, s_size) = (s(), s(), s(), s(), s(), s());
    let (s_lock, s_unlock, s_chk, s_fctl, s_sec, s_dev) = (s(), s(), s(), s(), s(), s());
    let (s_smap, s_slock, s_sbar, s_sunmap) = (s(), s(), s(), s());
    sqlite3_io_methods {
        iVersion: 2,
        xClose: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            let orig_opt = {
                let mut g = s_close.lock().unwrap();
                g.names.remove(&f);
                g.mem_temp.remove(&f);
                g.orig_io.remove(&f)
            };
            if let Some(orig) = orig_opt {
                l.view_mut(f).set_pMethods(Some(orig));
                return l.sqlite3_io_methods_xClose(orig, f);
            }
            OK
        })),
        xRead: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, buf: &mut [u8], off: i64| {
            let f = f.unwrap();
            {
                let g = s_read.lock().unwrap();
                if let Some(data) = g.mem_temp.get(&f) {
                    let off = off as usize;
                    let n = data.len().saturating_sub(off).min(buf.len());
                    if n > 0 {
                        buf[..n].copy_from_slice(&data[off..off + n]);
                    }
                    if n < buf.len() {
                        buf[n..].fill(0);
                        return SQLITE_IOERR_SHORT_READ;
                    }
                    return OK;
                }
            }
            with_orig(l, &s_read, f, |l, orig| l.sqlite3_io_methods_xRead(orig, f, buf, off))
        })),
        xWrite: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, buf: &[u8], off: i64| {
            let f = f.unwrap();
            {
                let mut g = s_write.lock().unwrap();
                if let (Some(rc), Some(name)) = (g.fail_write_rc, g.names.get(&f))
                    && name.ends_with(g.fail_suffix)
                {
                    return rc;
                }
                if let Some(data) = g.mem_temp.get_mut(&f) {
                    let (off, end) = (off as usize, off as usize + buf.len());
                    if data.len() < end {
                        data.resize(end, 0);
                    }
                    data[off..end].copy_from_slice(buf);
                    return OK;
                }
            }
            with_orig(l, &s_write, f, |l, orig| l.sqlite3_io_methods_xWrite(orig, f, buf, off))
        })),
        xTruncate: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, size: i64| {
            let f = f.unwrap();
            {
                let mut g = s_trunc.lock().unwrap();
                if let Some(data) = g.mem_temp.get_mut(&f) {
                    data.truncate(size as usize);
                    return OK;
                }
            }
            with_orig(l, &s_trunc, f, |l, orig| l.sqlite3_io_methods_xTruncate(orig, f, size))
        })),
        xSync: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, flags: i32| {
            let f = f.unwrap();
            if s_sync.lock().unwrap().mem_temp.contains_key(&f) {
                return OK;
            }
            with_orig(l, &s_sync, f, |l, orig| l.sqlite3_io_methods_xSync(orig, f, flags))
        })),
        xFileSize: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, size: &mut i64| {
            let f = f.unwrap();
            {
                let g = s_size.lock().unwrap();
                if let Some(data) = g.mem_temp.get(&f) {
                    *size = data.len() as i64;
                    return OK;
                }
            }
            with_orig(l, &s_size, f, |l, orig| {
                let (rc, v) = l.sqlite3_io_methods_xFileSize(orig, f);
                *size = v;
                rc
            })
        })),
        xLock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, lock: i32| {
            let f = f.unwrap();
            if s_lock.lock().unwrap().mem_temp.contains_key(&f) {
                return OK;
            }
            with_orig(l, &s_lock, f, |l, orig| l.sqlite3_io_methods_xLock(orig, f, lock))
        })),
        xUnlock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, lock: i32| {
            let f = f.unwrap();
            if s_unlock.lock().unwrap().mem_temp.contains_key(&f) {
                return OK;
            }
            with_orig(l, &s_unlock, f, |l, orig| l.sqlite3_io_methods_xUnlock(orig, f, lock))
        })),
        xCheckReservedLock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, out: &mut i32| {
            let f = f.unwrap();
            if s_chk.lock().unwrap().mem_temp.contains_key(&f) {
                *out = 0;
                return OK;
            }
            with_orig(l, &s_chk, f, |l, orig| {
                let (rc, v) = l.sqlite3_io_methods_xCheckReservedLock(orig, f);
                *out = v;
                rc
            })
        })),
        xFileControl: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, op: i32, arg: Option<Handle<Void>>| {
            let f = f.unwrap();
            if s_fctl.lock().unwrap().mem_temp.contains_key(&f) {
                return SQLITE_NOTFOUND;
            }
            with_orig(l, &s_fctl, f, |l, orig| l.sqlite3_io_methods_xFileControl(orig, f, op, arg))
        })),
        xSectorSize: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            if s_sec.lock().unwrap().mem_temp.contains_key(&f) {
                return 4096;
            }
            with_orig(l, &s_sec, f, |l, orig| l.sqlite3_io_methods_xSectorSize(orig, f))
        })),
        xDeviceCharacteristics: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            if s_dev.lock().unwrap().mem_temp.contains_key(&f) {
                return 0;
            }
            with_orig(l, &s_dev, f, |l, orig| l.sqlite3_io_methods_xDeviceCharacteristics(orig, f))
        })),
        xShmMap: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, pg: i32, pgsz: i32, extend: i32, pp: Option<Handle<Handle<Void>>>| {
            let f = f.unwrap();
            s_smap.lock().unwrap().shm_map_calls += 1;
            with_orig(l, &s_smap, f, |l, orig| l.sqlite3_io_methods_xShmMap(orig, f, pg, pgsz, extend, pp))
        })),
        xShmLock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, ofst: i32, n: i32, flags: i32| {
            let f = f.unwrap();
            s_slock.lock().unwrap().shm_lock_calls += 1;
            with_orig(l, &s_slock, f, |l, orig| l.sqlite3_io_methods_xShmLock(orig, f, ofst, n, flags))
        })),
        xShmBarrier: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            s_sbar.lock().unwrap().shm_barrier_calls += 1;
            with_orig(l, &s_sbar, f, |l, orig| l.sqlite3_io_methods_xShmBarrier(orig, f));
        })),
        xShmUnmap: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, delete_flag: i32| {
            let f = f.unwrap();
            s_sunmap.lock().unwrap().shm_unmap_calls += 1;
            with_orig(l, &s_sunmap, f, |l, orig| l.sqlite3_io_methods_xShmUnmap(orig, f, delete_flag))
        })),
        ..Default::default()
    }
}

fn shim_vfs(st: &ShimSt, _unix: Handle<sqlite3_vfs>, sz_os_file: i32) -> sqlite3_vfs {
    let s = || st.clone();
    let (s_open, s_del, s_acc, s_full, s_rand, s_sleep, s_time, s_err, s_time64) = (s(), s(), s(), s(), s(), s(), s(), s(), s());
    sqlite3_vfs {
        iVersion: 2,
        szOsFile: sz_os_file,
        mxPathname: 512,
        zName: Some(c"shim".to_owned()),
        xOpen: Some(Arc::new(
            move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, zname: Option<Handle<sqlite3_filename>>, f: Option<Handle<sqlite3_file>>, flags: i32, out: &mut i32| {
                let f = f.unwrap();
                let (unix, shim_io) = {
                    let g = s_open.lock().unwrap();
                    (g.unix.unwrap(), g.shim_io.unwrap())
                };
                if let Some(n) = zname {
                    let path = l.filename_text(n).to_string_lossy().into_owned();
                    let (rc, o) = l.sqlite3_vfs_xOpen(unix, unix, n, f, flags);
                    *out = o;
                    if rc == OK {
                        let pmethods = l.view(f).pMethods();
                        if let Some(orig) = pmethods {
                            let mut g = s_open.lock().unwrap();
                            g.orig_io.insert(f, orig);
                            g.names.insert(f, path);
                            l.view_mut(f).set_pMethods(Some(shim_io));
                        }
                    }
                    rc
                } else {
                    s_open.lock().unwrap().mem_temp.insert(f, Vec::new());
                    l.view_mut(f).set_pMethods(Some(shim_io));
                    *out = flags;
                    OK
                }
            },
        )),
        xDelete: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, sync: i32| {
            let unix = s_del.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xDelete(unix, unix, name.unwrap(), sync)
        })),
        xAccess: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, flags: i32, out: &mut i32| {
            let unix = s_acc.lock().unwrap().unix.unwrap();
            let (rc, v) = l.sqlite3_vfs_xAccess(unix, unix, name.unwrap(), flags);
            *out = v;
            rc
        })),
        xFullPathname: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, out: &mut [u8]| {
            let unix = s_full.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xFullPathname(unix, unix, name.unwrap(), out)
        })),
        xRandomness: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, out: &mut [u8]| {
            let unix = s_rand.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xRandomness(unix, unix, out)
        })),
        xSleep: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, us: i32| {
            let unix = s_sleep.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xSleep(unix, unix, us)
        })),
        xCurrentTime: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, t: &mut f64| {
            let unix = s_time.lock().unwrap().unix.unwrap();
            let (rc, v) = l.sqlite3_vfs_xCurrentTime(unix, unix);
            *t = v;
            rc
        })),
        xGetLastError: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, buf: &mut [u8]| {
            let unix = s_err.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xGetLastError(unix, unix, buf)
        })),
        xCurrentTimeInt64: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, t: &mut i64| {
            let unix = s_time64.lock().unwrap().unix.unwrap();
            if l.view(unix).xCurrentTimeInt64().is_some() {
                let (rc, v) = l.sqlite3_vfs_xCurrentTimeInt64(unix, unix);
                *t = v;
                rc
            } else {
                let (rc, f) = l.sqlite3_vfs_xCurrentTime(unix, unix);
                *t = (f * 86_400_000.0) as i64;
                rc
            }
        })),
        ..Default::default()
    }
}

fn integrity_ok(l: &mut Library, db: Handle<sqlite3>) -> String {
    let (stmt, _) = l.sqlite3_prepare_v2(db, Some(b"PRAGMA integrity_check\0")).unwrap();
    assert_eq!(l.sqlite3_step(stmt.unwrap()), Ok(Step::Row));
    let txt = l.sqlite3_column_text(stmt.unwrap(), 0).unwrap().to_str().unwrap().to_owned();
    assert_eq!(l.sqlite3_finalize(stmt.unwrap()), Ok(()));
    txt
}

#[test]
fn safe_vfs_v2_wal_and_ioerr_injection() {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-vfsv2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("shim.db");
    let db_c = CString::new(db_path.to_str().unwrap()).unwrap();

    let mut l = Library::new();
    let unix = l.sqlite3_vfs_find(None).unwrap();
    let sz_os_file = l.view(unix).szOsFile();
    let st: ShimSt = Arc::new(Mutex::new(ShimState { unix: Some(unix), ..Default::default() }));
    let io = l.table(shim_io_methods(&st));
    st.lock().unwrap().shim_io = Some(io);
    let vfs = l.table(shim_vfs(&st, unix, sz_os_file));
    assert_eq!(l.sqlite3_vfs_register(vfs, 0), Ok(()));

    // 1. WAL mode exercises iVersion=2 xShmMap/xShmLock/xShmBarrier/xShmUnmap through safe VFS closures.
    let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
    let db = l.sqlite3_open_v2(&db_c, OpenFlags(flags), Some("shim")).unwrap();
    exec(&mut l, db, c"PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL");
    exec(&mut l, db, c"CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)");
    exec(&mut l, db, c"BEGIN; WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200) INSERT INTO t(b) SELECT printf('%0120d', i) FROM n; COMMIT");
    exec(&mut l, db, c"PRAGMA wal_checkpoint(TRUNCATE)");
    assert_eq!(count(&mut l, db), 200);
    assert_eq!(integrity_ok(&mut l, db), "ok");
    assert_eq!(l.sqlite3_close(db), Ok(()));
    {
        let g = st.lock().unwrap();
        assert!(g.shm_map_calls > 0 && g.shm_lock_calls > 0 && g.shm_barrier_calls > 0 && g.shm_unmap_calls > 0,
            "shm calls: map={} lock={} bar={} unmap={}", g.shm_map_calls, g.shm_lock_calls, g.shm_barrier_calls, g.shm_unmap_calls);
    }

    // 2. Inject SQLITE_IOERR_WRITE and SQLITE_FULL during write transactions in DELETE journal mode.
    let db = l.sqlite3_open_v2(&db_c, OpenFlags(flags), Some("shim")).unwrap();
    exec(&mut l, db, c"PRAGMA journal_mode = DELETE");
    for &(fault_rc, label) in &[(SQLITE_IOERR_WRITE, "ioerr"), (SQLITE_FULL, "full")] {
        {
            let mut g = st.lock().unwrap();
            g.fail_suffix = "shim.db";
            g.fail_write_rc = Some(fault_rc);
        }
        let rc = l.sqlite3_exec(
            db,
            c"BEGIN; WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= 50) INSERT INTO t(b) SELECT printf('%0120d', i) FROM n; COMMIT",
            None);
        assert!(rc.is_err(), "expected write failure during {label}");
        st.lock().unwrap().fail_write_rc = None;
        let _ = l.sqlite3_exec(db, c"ROLLBACK", None);
        assert_eq!(count(&mut l, db), 200, "atomicity check after {label}");
        assert_eq!(integrity_ok(&mut l, db), "ok");
    }
    assert_eq!(l.sqlite3_close(db), Ok(()));
    assert_eq!(l.sqlite3_vfs_unregister(vfs), Ok(()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_wal_file_opened_read_only_and_by_the_unix_vfs() {
    // The -shm file cannot be shared with another process, so its memory is
    // the instances' of this process, which keep the file from others while
    // one has it (D50).
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-wal-ro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = CString::new(dir.join("a.db").to_str().unwrap()).unwrap();
    let rw = OpenFlags(SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE);
    let mut l = Library::new();
    let db = l.sqlite3_open_v2(&path, rw, Some("unix")).unwrap();
    exec(&mut l, db, c"PRAGMA journal_mode = WAL; CREATE TABLE t(b); INSERT INTO t VALUES ('a'), ('b')");
    assert_eq!(count(&mut l, db), 2);
    // another instance has the file as another process would: each sees what
    // the other wrote, and waits for its locks
    let mut other = Library::new();
    let b = other.sqlite3_open_v2(&path, rw, Some("unix")).unwrap();
    assert_eq!(count(&mut other, b), 2);
    exec(&mut l, db, c"BEGIN IMMEDIATE");
    assert_eq!(other.sqlite3_exec(b, c"INSERT INTO t VALUES ('c')", None).unwrap_err().code & 0xff, SQLITE_BUSY);
    exec(&mut l, db, c"ROLLBACK");
    exec(&mut other, b, c"INSERT INTO t VALUES ('c')");
    assert_eq!(count(&mut l, db), 3);
    assert_eq!(l.sqlite3_close(db), Ok(()));
    assert_eq!(count(&mut other, b), 3);
    assert_eq!(other.sqlite3_close(b), Ok(()));
    for vfs in [None, Some("unix")] {
        let db = l.sqlite3_open_v2(&path, OpenFlags::SQLITE_OPEN_READONLY, vfs).unwrap();
        assert_eq!(count(&mut l, db), 3, "{vfs:?}");
        assert_eq!(l.sqlite3_exec(db, c"DELETE FROM t", None).unwrap_err().code & 0xff, SQLITE_READONLY);
        // a connection of the same instance that writes
        let w = l.sqlite3_open_v2(&path, rw, vfs).unwrap();
        exec(&mut l, w, c"BEGIN; INSERT INTO t VALUES ('d')");
        assert_eq!(count(&mut l, db), 3, "{vfs:?}");
        exec(&mut l, w, c"ROLLBACK");
        assert_eq!(l.sqlite3_close(w), Ok(()));
        assert_eq!(count(&mut l, db), 3, "{vfs:?}");
        assert_eq!(l.sqlite3_close(db), Ok(()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run in another process by the test after it: reads the file and holds its
/// read lock until its input ends.
#[test]
fn child_reader() {
    let Ok(path) = std::env::var("OX_SQLITE_L1_READER") else { return };
    let mut l = Library::new();
    let db = l.sqlite3_open_v2(&CString::new(path).unwrap(), OpenFlags::SQLITE_OPEN_READWRITE, Some("unix")).unwrap();
    exec(&mut l, db, c"BEGIN; SELECT count(*) FROM t");
    println!("READING");
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Where the journal of a database is now: on Linux, while the database is
/// used, its name is a folder that keeps other programs out, and the journal is
/// in that, if there is one.
#[cfg(any(not(windows), feature = "byte_range_locks"))]
fn journal_of(db: &std::path::Path) -> std::path::PathBuf {
    let at = std::path::PathBuf::from(format!("{}-journal", db.display()));
    match std::fs::read_dir(&at) {
        Ok(mut all) => all.next().map_or(at.join("none"), |e| e.unwrap().path()),
        Err(_) => at,
    }
}

// (Windows lets nobody copy a file that is locked whole)
#[cfg(any(not(windows), feature = "byte_range_locks"))]
#[test]
fn a_crashed_transaction_is_not_read_beside_another_reader() {
    // A crash leaves a part of a transaction in the file and its journal
    // beside it. Whoever reads the file next rolls it back; while another
    // process has a read lock that cannot be done, and the file is not read.
    // (Where a file is only locked whole, on macOS, the other's read lock
    // was taken for a live writer's, and the crashed rows were read.)
    use std::io::{BufRead, BufReader, Write};
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-hot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.db");
    let path = CString::new(file.to_str().unwrap()).unwrap();
    let rw = OpenFlags(SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE);
    let mut l = Library::new();
    let db = l.sqlite3_open_v2(&path, rw, Some("unix")).unwrap();
    exec(&mut l, db, c"CREATE TABLE t(b, c); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000) INSERT INTO t SELECT '', randomblob(300) FROM n");
    // what a crash in the middle of a transaction leaves
    exec(&mut l, db, c"PRAGMA cache_size = 10; BEGIN; UPDATE t SET b = 'x'");
    let journal = journal_of(&file);
    let crashed = (std::fs::read(&file).unwrap(), std::fs::read(&journal).unwrap());
    exec(&mut l, db, c"ROLLBACK");
    assert!(!journal_of(&file).exists());
    assert_ne!(std::fs::read(&file).unwrap(), crashed.0);
    assert_eq!(l.sqlite3_close(db), Ok(()));

    // the other reader is there, then the crashed files are
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child_reader", "--exact", "--nocapture", "--test-threads=1"])
        .env("OX_SQLITE_L1_READER", &file)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(said.any(|l| l.unwrap().contains("READING")));
    std::fs::OpenOptions::new().write(true).open(&file).unwrap().write_all(&crashed.0).unwrap();
    // (the folder is there again, for the other reader)
    std::fs::write(&journal, &crashed.1).unwrap();

    let sql = c"SELECT sum(length(b)) FROM t";
    let db = l.sqlite3_open_v2(&path, rw, Some("unix")).unwrap();
    let r = l.sqlite3_exec(db, sql, None);
    assert_eq!(r.expect_err("the crashed rows were read").code & 0xff, SQLITE_BUSY);
    let ro = l.sqlite3_open_v2(&path, OpenFlags::SQLITE_OPEN_READONLY, None).unwrap();
    let r = l.sqlite3_exec(ro, sql, None);
    // (on Linux without `byte_range_locks` who can write has the file for itself)
    let code = r.expect_err("the crashed rows were read").code & 0xff;
    assert!(code == SQLITE_READONLY || cfg!(target_os = "linux") && code == SQLITE_BUSY, "{code}");
    assert_eq!(l.sqlite3_close(ro), Ok(()));

    // the other reader goes: rolled back, nothing of the crashed one is left
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    let (s, _) = l.sqlite3_prepare_v2(db, Some(b"SELECT count(*), sum(length(b)) FROM t")).unwrap();
    let s = s.unwrap();
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
    assert_eq!((l.sqlite3_column_int64(s, 0), l.sqlite3_column_int64(s, 1)), (1000, 0));
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    assert!(!journal_of(&file).exists());
    assert_eq!(integrity_ok(&mut l, db), "ok");
    assert_eq!(l.sqlite3_close(db), Ok(()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn libraries_share_a_file_opened_by_the_default_vfs() {
    // SQLite's unix-excl VFS keeps a WAL index in one library's memory; the
    // libraries of this process share it all the same, as SQLite's
    // connections in one process do.
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-libraries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let rw = OpenFlags(SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE);
    for mode in ["WAL", "DELETE"] {
        let path = CString::new(dir.join(format!("{mode}.db")).to_str().unwrap()).unwrap();
        let (mut a, mut b) = (Library::new(), Library::new());
        // (nothing here initializes the library before the program does)
        assert_eq!(a.sqlite3_config(Config::SQLITE_CONFIG_URI, &mut [Arg::Int(1)]), Ok(()));
        // the VFS's method taken before any file is opened
        let excl = b.sqlite3_vfs_find(Some("unix-excl")).unwrap();
        assert_eq!(b.sqlite3_vfs_find(None), Some(excl));
        let open = b.view(excl).xOpen().unwrap();
        let da = a.sqlite3_open(&path).unwrap();
        assert_eq!(b.view(excl).xOpen(), Some(open));
        let db = b.sqlite3_open_v2(&path, rw, Some("unix-excl")).unwrap();
        exec(&mut a, da, &CString::new(format!("PRAGMA journal_mode = {mode}; CREATE TABLE t(b); INSERT INTO t VALUES ('a')")).unwrap());
        assert_eq!(count(&mut b, db), 1);
        exec(&mut b, db, c"INSERT INTO t VALUES ('b')");
        assert_eq!(count(&mut a, da), 2);
        exec(&mut a, da, c"BEGIN IMMEDIATE");
        assert_eq!(b.sqlite3_exec(db, c"INSERT INTO t VALUES ('c')", None).unwrap_err().code & 0xff, SQLITE_BUSY);
        exec(&mut a, da, c"COMMIT");
        // also once the library has started again
        assert_eq!(b.sqlite3_close(db), Ok(()));
        assert_eq!(b.sqlite3_shutdown(), Ok(()));
        let db = b.sqlite3_open(&path).unwrap();
        exec(&mut b, db, c"INSERT INTO t VALUES ('c')");
        assert_eq!((count(&mut a, da), count(&mut b, db)), (3, 3));
        assert_eq!((a.sqlite3_close(da), b.sqlite3_close(db)), (Ok(()), Ok(())));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_library_that_goes_in_exclusive_locking_mode() {
    // It changes the WAL's index with no lock on the -shm file then: what it
    // committed is there for the next one, whether it closes the file, also
    // with the log to stay, is dropped with it open, or leaves the mode.
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-gone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for how in ["closed", "persistent", "dropped", "dropped in a transaction", "left", "left and dropped"] {
        let path = CString::new(dir.join(format!("{how}.db")).to_str().unwrap()).unwrap();
        let mut l = Library::new();
        let db = l.sqlite3_open(&path).unwrap();
        exec(&mut l, db, c"PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE t(b); INSERT INTO t VALUES (1)");
        exec(&mut l, db, c"PRAGMA locking_mode = EXCLUSIVE; INSERT INTO t VALUES (2); INSERT INTO t VALUES (3)");
        exec(&mut l, db, c"PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO t VALUES (4); INSERT INTO t VALUES (5)");
        let mut other = Library::new();
        let b = other.sqlite3_open(&path).unwrap();
        assert_eq!(other.sqlite3_exec(b, c"SELECT * FROM t", None).unwrap_err().code & 0xff, SQLITE_BUSY, "{how}");
        if how.starts_with("left") {
            exec(&mut l, db, c"PRAGMA locking_mode = NORMAL; SELECT count(*) FROM t");
        }
        let mut still = None;
        match how {
            "dropped in a transaction" => exec(&mut l, db, c"BEGIN; INSERT INTO t VALUES (6)"),
            "closed" => assert_eq!(l.sqlite3_close(db), Ok(())),
            "persistent" => {
                let mut on = 1i32.to_ne_bytes();
                assert_eq!(l.sqlite3_file_control(db, Some("main"), FileControl::SQLITE_FCNTL_PERSIST_WAL, &mut on), Ok(()));
                assert_eq!(l.sqlite3_close(db), Ok(()));
            }
            _ => {}
        }
        if how == "left" {
            still = Some(l);
        } else {
            drop(l);
        }
        assert_eq!(count(&mut other, b), 5, "{how}");
        exec(&mut other, b, c"INSERT INTO t VALUES (7)");
        if let Some(l) = &mut still {
            assert_eq!(count(l, db), 6, "{how}");
            exec(l, db, c"INSERT INTO t VALUES (8); DELETE FROM t WHERE b = 8");
        }
        assert_eq!(count(&mut other, b), 6, "{how}");
        assert_eq!(integrity_ok(&mut other, b), "ok", "{how}");
        assert_eq!(other.sqlite3_close(b), Ok(()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_library_ends_while_others_have_the_file_and_start() {
    // The memory of one that ended serves the next at once (`Runtime::retire`),
    // while its files are still being closed: nothing of it, an uncommitted
    // transaction with pages in the log or the database, reaches the ones that
    // have the file open or the one that starts on its memory. (Small pages: one
    // that used more than 1 MiB does not leave its memory.)
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-ends-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sql = |s: String| CString::new(s).unwrap();
    for mode in ["WAL", "DELETE"] {
        let path = CString::new(dir.join(format!("{mode}.db")).to_str().unwrap()).unwrap();
        let open = || {
            let mut l = Library::new();
            let db = l.sqlite3_open(&path).unwrap();
            assert_eq!(l.sqlite3_busy_timeout(db, 60_000), Ok(()));
            (l, db)
        };
        let (mut second, db) = open();
        exec(&mut second, db, &sql(format!("PRAGMA page_size = 1024; PRAGMA journal_mode = {mode}; PRAGMA wal_autocheckpoint = 20; CREATE TABLE t(b)")));
        let turns = 25;
        std::thread::scope(|s| {
            let ends: Vec<_> = (0..3)
                .map(|k| {
                    let open = &open;
                    s.spawn(move || {
                        for turn in 0..turns {
                            let (mut l, db) = open();
                            exec(&mut l, db, &sql(format!("BEGIN IMMEDIATE; INSERT INTO t VALUES ({k}); COMMIT")));
                            exec(&mut l, db, c"PRAGMA cache_size = 5; BEGIN IMMEDIATE; INSERT INTO t VALUES (randomblob(20000))");
                            if (turn + k) % 3 == 0 {
                                assert_eq!(l.sqlite3_close(db), Ok(()));
                            }
                        }
                    })
                })
                .collect();
            let mut seen = 0;
            while ends.iter().any(|t| !t.is_finished()) {
                let n = count(&mut second, db);
                assert!((seen..=3 * turns).contains(&n), "{mode}: {seen}, then {n}");
                seen = n;
                // (Rests as long as it wrote: a connection that waits only asks now
                // and then, in SQLite too, and never gets a file in use all the time.)
                let start = std::time::Instant::now();
                exec(&mut second, db, c"BEGIN IMMEDIATE; UPDATE t SET b = b; COMMIT");
                std::thread::sleep(start.elapsed());
            }
        });
        assert_eq!(count(&mut second, db), 3 * turns, "{mode}");
        assert_eq!(integrity_ok(&mut second, db), "ok", "{mode}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_index_left_behind_is_what_c_leaves() {
    // The -shm file stays where the last connection cannot remove it, one
    // that only reads, or shall not: it has the index then, as in C, whose
    // memory it is (ox-sqlite#31).
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-left-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.db");
    let path = CString::new(file.to_str().unwrap()).unwrap();
    let left = || std::fs::read(dir.join("a.db-shm")).ok().map(|b| {
        let words: Vec<u32> = b.chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
        assert_eq!((b.len(), &b[..48]), (32768, &b[48..96]));
        words
    });
    let mut l = Library::new();
    let db = l.sqlite3_open(&path).unwrap();
    exec(&mut l, db, c"PRAGMA page_size = 4096; PRAGMA journal_mode = WAL; CREATE TABLE t(b); INSERT INTO t VALUES (1), (2)");
    assert_eq!(l.sqlite3_close(db), Ok(()));
    assert_eq!(left(), None);
    // by one that only reads, beside another instance that does
    let mut other = Library::new();
    let ro = OpenFlags::SQLITE_OPEN_READONLY;
    let (db, b) = (l.sqlite3_open_v2(&path, ro, None).unwrap(), other.sqlite3_open_v2(&path, ro, None).unwrap());
    assert_eq!((count(&mut l, db), count(&mut other, b)), (2, 2));
    assert_eq!(l.sqlite3_close(db), Ok(()));
    if cfg!(target_os = "linux") {
        assert!(left().unwrap().iter().all(|w| *w == 0));
    }
    assert_eq!(other.sqlite3_close(b), Ok(()));
    let w = left().unwrap();
    // (the version, that it is made, no page size yet, no frame, the header's
    // sums, the readers' marks)
    assert_eq!((w[0], w[3], w[4]), (3007000, 1, 0));
    assert_eq!((w[10], w[11]), (0x06180738, 0x09db9335));
    assert_eq!(w[24..34], [0, 0, !0, !0, !0, !0, 0, 0, 0, 0]);
    assert!(w[34..].iter().all(|w| *w == 0));
    // by one that writes, and keeps the log and the index: a table's root
    // page and the first one, by frames, and where they are found
    let db = l.sqlite3_open(&path).unwrap();
    let mut on = 1i32.to_ne_bytes();
    assert_eq!(l.sqlite3_file_control(db, Some("main"), FileControl::SQLITE_FCNTL_PERSIST_WAL, &mut on), Ok(()));
    exec(&mut l, db, c"UPDATE t SET b = 3; CREATE TABLE u(b)");
    assert_eq!(l.sqlite3_close(db), Ok(()));
    let w = left().unwrap();
    assert_eq!((w[0], w[3], w[4], w[5]), (3007000, 4096 << 16 | 1, 3, 3));
    assert_eq!((w[24], w[32], &w[34..38]), (3, 3, &[2, 1, 3, 0][..]));
    // one that goes with the file open may not have said all it did: zeros,
    // which are no index
    let mut l = Library::new();
    let db = l.sqlite3_open(&path).unwrap();
    exec(&mut l, db, c"BEGIN; INSERT INTO t VALUES (4)");
    drop(l);
    assert!(left().unwrap().iter().all(|w| *w == 0));
    let db = other.sqlite3_open(&path).unwrap();
    assert_eq!((count(&mut other, db), integrity_ok(&mut other, db).as_str()), (2, "ok"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn single_thread_libraries_see_each_other_s_commits() {
    // SQLite takes no mutex then, where it otherwise sees that another
    // library changed the WAL's index (ox-sqlite issue 130).
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-single-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = CString::new(dir.join("a.db").to_str().unwrap()).unwrap();
    let single = || {
        let mut l = Library::new();
        assert_eq!(l.sqlite3_config(Config::SQLITE_CONFIG_SINGLETHREAD, &mut []), Ok(()));
        l
    };
    let (mut l, mut other) = (single(), single());
    let a = l.sqlite3_open(&path).unwrap();
    exec(&mut l, a, c"PRAGMA journal_mode = WAL; CREATE TABLE t(b); INSERT INTO t VALUES (1)");
    let (b, c) = (other.sqlite3_open(&path).unwrap(), other.sqlite3_open(&path).unwrap());
    assert_eq!((count(&mut other, b), count(&mut other, c)), (1, 1));
    // beside a connection with the same read lock, which costs no system call then
    exec(&mut other, b, c"BEGIN; SELECT count(*) FROM t");
    for n in [2, 4, 6] {
        exec(&mut l, a, c"INSERT INTO t VALUES (2)");
        assert_eq!((count(&mut other, c), count(&mut other, b)), (n, 1));
        exec(&mut l, a, c"INSERT INTO t VALUES (3)");
        assert_eq!(count(&mut other, c), n + 1);
        // (one that writes does not take what it reads for old)
        exec(&mut l, a, c"DELETE FROM t WHERE b = 3");
        exec(&mut other, c, c"INSERT INTO t VALUES (4)");
        assert_eq!(count(&mut l, a), n + 1);
    }
    exec(&mut other, b, c"COMMIT");
    assert_eq!(count(&mut other, b), 7);
    // a log that the other library copied is started again
    for _ in 0..2 {
        let (log, copied) = other.sqlite3_wal_checkpoint_v2(c, None, CheckpointMode::SQLITE_CHECKPOINT_PASSIVE).unwrap();
        assert_eq!(log, copied);
        exec(&mut l, a, c"INSERT INTO t VALUES (5)");
        assert_eq!(l.sqlite3_wal_checkpoint_v2(a, None, CheckpointMode::SQLITE_CHECKPOINT_PASSIVE), Ok((1, 1)));
        assert_eq!(l.sqlite3_wal_checkpoint_v2(a, None, CheckpointMode::SQLITE_CHECKPOINT_TRUNCATE), Ok((0, 0)));
        exec(&mut l, a, c"INSERT INTO t VALUES (6), (7)");
    }
    assert_eq!((count(&mut l, a), count(&mut other, b)), (13, 13));
    assert_eq!(integrity_ok(&mut other, c), "ok");
    drop((l, other));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_library_is_no_external_reader() {
    // That is one of another process (ox-sqlite issue 128), and none has a WAL
    // file at the same time (D50).
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l1-external-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = CString::new(dir.join("a.db").to_str().unwrap()).unwrap();
    let external = |l: &mut Library, db| {
        let mut is = 7i32.to_ne_bytes();
        assert_eq!(l.sqlite3_file_control(db, Some("main"), FileControl::SQLITE_FCNTL_EXTERNAL_READER, &mut is), Ok(()));
        i32::from_ne_bytes(is)
    };
    let (mut l, mut other) = (Library::new(), Library::new());
    let unix = |l: &mut Library| l.sqlite3_open_v2(&path, OpenFlags(SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE), Some("unix")).unwrap();
    let a = unix(&mut l);
    exec(&mut l, a, c"PRAGMA journal_mode = WAL; CREATE TABLE t(b); INSERT INTO t VALUES (1)");
    let b = unix(&mut other);
    assert_eq!(external(&mut l, a), 0);
    exec(&mut other, b, c"BEGIN; SELECT * FROM t");
    assert_eq!((external(&mut l, a), external(&mut other, b)), (0, 0));
    drop((l, other));
    let _ = std::fs::remove_dir_all(&dir);
}
