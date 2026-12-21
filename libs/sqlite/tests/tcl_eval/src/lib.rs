//! Test-only external Tcl 8.6 extension (`libox_sqlite_tcl.so`)
//! driving `ox-sqlite` strictly through its public API (`Connection` + `capi`) so
//! `ox-sqlite` itself stays 100% `#![forbid(unsafe_code)]`.
#![allow(non_camel_case_types, non_snake_case, dead_code)]

use ox_sqlite::*;
use ox_rusqlite::{Connection, OpenFlags};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int, c_long, c_uchar, c_void};
use std::ptr;
use std::rc::Rc;

const TCL_OK: c_int = 0;
const TCL_ERROR: c_int = 1;
const TCL_RETURN: c_int = 2;
const TCL_BREAK: c_int = 3;
const TCL_CONTINUE: c_int = 4;
const TCL_GLOBAL_ONLY: c_int = 1;
const TCL_EVAL_GLOBAL: c_int = 0x020000;

#[repr(C)]
struct RawTclObjType {
    name: *const c_char,
}

#[repr(C)]
struct RawTclObj {
    ref_count: c_int,
    bytes: *mut c_char,
    length: c_int,
    type_ptr: *const RawTclObjType,
}

#[repr(C)]
pub struct Tcl_Interp {
    _private: [u8; 0],
}

#[repr(C)]
pub struct Tcl_Obj {
    _private: [u8; 0],
}

#[repr(C)]
pub struct Tcl_Command {
    _private: [u8; 0],
}

type Tcl_ObjCmdProc = unsafe extern "C" fn(*mut c_void, *mut Tcl_Interp, c_int, *const *mut Tcl_Obj) -> c_int;
type Tcl_CmdDeleteProc = unsafe extern "C" fn(*mut c_void);

#[derive(Clone, Copy)]
struct SendInterp(*mut Tcl_Interp);
unsafe impl Send for SendInterp {}
unsafe impl Sync for SendInterp {}
impl SendInterp {
    #[inline]
    fn get(&self) -> *mut Tcl_Interp {
        self.0
    }
}

unsafe extern "C" {
    fn Tcl_CreateObjCommand(
        interp: *mut Tcl_Interp,
        cmd_name: *const c_char,
        proc_fn: Option<Tcl_ObjCmdProc>,
        client_data: *mut c_void,
        delete_proc: Option<Tcl_CmdDeleteProc>,
    ) -> *mut Tcl_Command;
    fn Tcl_DeleteCommand(interp: *mut Tcl_Interp, cmd_name: *const c_char) -> c_int;
    fn Tcl_GetStringFromObj(obj: *mut Tcl_Obj, len: *mut c_int) -> *const c_char;
    fn Tcl_GetByteArrayFromObj(obj: *mut Tcl_Obj, len: *mut c_int) -> *const c_uchar;
    fn Tcl_GetIntFromObj(interp: *mut Tcl_Interp, obj: *mut Tcl_Obj, out: *mut c_int) -> c_int;
    fn Tcl_GetWideIntFromObj(interp: *mut Tcl_Interp, obj: *mut Tcl_Obj, out: *mut c_long) -> c_int;
    fn Tcl_GetDoubleFromObj(interp: *mut Tcl_Interp, obj: *mut Tcl_Obj, out: *mut c_double) -> c_int;
    fn Tcl_GetBooleanFromObj(interp: *mut Tcl_Interp, obj: *mut Tcl_Obj, out: *mut c_int) -> c_int;
    fn Tcl_NewStringObj(bytes: *const c_char, len: c_int) -> *mut Tcl_Obj;
    fn Tcl_NewByteArrayObj(bytes: *const c_uchar, len: c_int) -> *mut Tcl_Obj;
    fn Tcl_NewIntObj(v: c_int) -> *mut Tcl_Obj;
    fn Tcl_NewWideIntObj(v: c_long) -> *mut Tcl_Obj;
    fn Tcl_NewDoubleObj(v: c_double) -> *mut Tcl_Obj;
    fn Tcl_NewListObj(objc: c_int, objv: *const *mut Tcl_Obj) -> *mut Tcl_Obj;
    fn Tcl_ListObjAppendElement(interp: *mut Tcl_Interp, list: *mut Tcl_Obj, elem: *mut Tcl_Obj) -> c_int;
    fn Tcl_SetObjResult(interp: *mut Tcl_Interp, obj: *mut Tcl_Obj);
    fn Tcl_GetObjResult(interp: *mut Tcl_Interp) -> *mut Tcl_Obj;
    fn Tcl_SetVar2(
        interp: *mut Tcl_Interp,
        part1: *const c_char,
        part2: *const c_char,
        new_value: *const c_char,
        flags: c_int,
    ) -> *const c_char;
    fn Tcl_ObjSetVar2(
        interp: *mut Tcl_Interp,
        part1: *mut Tcl_Obj,
        part2: *mut Tcl_Obj,
        new_value: *mut Tcl_Obj,
        flags: c_int,
    ) -> *mut Tcl_Obj;
    fn Tcl_GetVar2Ex(
        interp: *mut Tcl_Interp,
        part1: *const c_char,
        part2: *const c_char,
        flags: c_int,
    ) -> *mut Tcl_Obj;
    fn Tcl_EvalEx(interp: *mut Tcl_Interp, script: *const c_char, num_bytes: c_int, flags: c_int) -> c_int;
    fn Tcl_EvalObjEx(interp: *mut Tcl_Interp, obj: *mut Tcl_Obj, flags: c_int) -> c_int;
    fn Tcl_DbIncrRefCount(obj: *mut Tcl_Obj, file: *const c_char, line: c_int);
    fn Tcl_DbDecrRefCount(obj: *mut Tcl_Obj, file: *const c_char, line: c_int);
}

#[inline]
unsafe fn Tcl_IncrRefCount(obj: *mut Tcl_Obj) {
    unsafe { Tcl_DbIncrRefCount(obj, c"safe_tcl_eval".as_ptr(), 1) }
}

#[inline]
unsafe fn Tcl_DecrRefCount(obj: *mut Tcl_Obj) {
    unsafe { Tcl_DbDecrRefCount(obj, c"safe_tcl_eval".as_ptr(), 1) }
}

struct DbEntry {
    id: u64,
    conn: Connection,
    db: Handle<sqlite3>,
    nullvalue: RefCell<String>,
    interp: *mut Tcl_Interp,
    authorizer: RefCell<Option<String>>,
    n_step: Cell<i32>,
    n_sort: Cell<i32>,
    n_autoindex: Cell<i32>,
    n_vmstep: Cell<i32>,
    n_transaction: Cell<i32>,
}

struct StmtEntry {
    db_id: u64,
    stmt: Handle<sqlite3_stmt>,
}

thread_local! {
    static DBS: RefCell<HashMap<u64, Rc<DbEntry>>> = RefCell::new(HashMap::new());
    static DB_NAMES: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
    static NEXT_DB_ID: RefCell<u64> = const { RefCell::new(1) };
    static STMTS: RefCell<HashMap<String, StmtEntry>> = RefCell::new(HashMap::new());
    static NEXT_STMT_ID: RefCell<u64> = const { RefCell::new(1) };
    static GLOBAL_LIB: RefCell<Library<'static>> = RefCell::new(Library::new());
    static ACTIVE_LIB: Cell<Option<(u64, *mut Library)>> = const { Cell::new(None) };
}

fn find_db_by_name(name: &str) -> Option<Rc<DbEntry>> {
    let id = DB_NAMES.with(|m| m.borrow().get(name).copied())?;
    DBS.with(|m| m.borrow().get(&id).cloned())
}

struct ActiveLibRestore(Option<(u64, *mut Library<'static>)>);
impl Drop for ActiveLibRestore {
    fn drop(&mut self) {
        ACTIVE_LIB.set(self.0);
    }
}

fn with_active_lib<R>(db_id: u64, l: &mut Library, f: impl FnOnce() -> R) -> R {
    let prev = ACTIVE_LIB.replace(Some((db_id, l as *mut Library<'_> as *mut Library<'static>)));
    let _guard = ActiveLibRestore(prev);
    f()
}

fn with_lib<R>(entry: &DbEntry, f: impl FnOnce(&mut Library, Handle<sqlite3>) -> R) -> R {
    if let Some((active_id, ptr)) = ACTIVE_LIB.get()
        && active_id == entry.id
    {
        let prev = ACTIVE_LIB.replace(None);
        let _guard = ActiveLibRestore(prev);
        let l = unsafe { &mut *ptr };
        return f(l, entry.db);
    }
    let (mut l, db) = entry.conn.capi();
    f(&mut l, db)
}

fn sqlite_err_name(orig_rc: i32) -> String {
    let mut rc = orig_rc;
    for _ in 0..2 {
        let name = match rc {
            0 => Some("SQLITE_OK"),
            1 => Some("SQLITE_ERROR"),
            257 => Some("SQLITE_ERROR_SNAPSHOT"),
            513 => Some("SQLITE_ERROR_RETRY"),
            769 => Some("SQLITE_ERROR_MISSING_COLLSEQ"),
            2 => Some("SQLITE_INTERNAL"),
            3 => Some("SQLITE_PERM"),
            4 => Some("SQLITE_ABORT"),
            516 => Some("SQLITE_ABORT_ROLLBACK"),
            5 => Some("SQLITE_BUSY"),
            261 => Some("SQLITE_BUSY_RECOVERY"),
            517 => Some("SQLITE_BUSY_SNAPSHOT"),
            6 => Some("SQLITE_LOCKED"),
            262 => Some("SQLITE_LOCKED_SHAREDCACHE"),
            7 => Some("SQLITE_NOMEM"),
            8 => Some("SQLITE_READONLY"),
            264 => Some("SQLITE_READONLY_RECOVERY"),
            520 => Some("SQLITE_READONLY_CANTINIT"),
            776 => Some("SQLITE_READONLY_ROLLBACK"),
            1032 => Some("SQLITE_READONLY_DBMOVED"),
            1544 => Some("SQLITE_READONLY_DIRECTORY"),
            9 => Some("SQLITE_INTERRUPT"),
            10 => Some("SQLITE_IOERR"),
            266 => Some("SQLITE_IOERR_READ"),
            522 => Some("SQLITE_IOERR_SHORT_READ"),
            778 => Some("SQLITE_IOERR_WRITE"),
            1034 => Some("SQLITE_IOERR_FSYNC"),
            1290 => Some("SQLITE_IOERR_DIR_FSYNC"),
            1546 => Some("SQLITE_IOERR_TRUNCATE"),
            1802 => Some("SQLITE_IOERR_FSTAT"),
            2058 => Some("SQLITE_IOERR_UNLOCK"),
            2314 => Some("SQLITE_IOERR_RDLOCK"),
            2570 => Some("SQLITE_IOERR_DELETE"),
            2826 => Some("SQLITE_IOERR_NOMEM"),
            3082 => Some("SQLITE_IOERR_ACCESS"),
            3338 => Some("SQLITE_IOERR_CHECKRESERVEDLOCK"),
            3594 => Some("SQLITE_IOERR_LOCK"),
            3850 => Some("SQLITE_IOERR_CLOSE"),
            4106 => Some("SQLITE_IOERR_DIR_CLOSE"),
            4362 => Some("SQLITE_IOERR_SHMOPEN"),
            4618 => Some("SQLITE_IOERR_SHMSIZE"),
            4874 => Some("SQLITE_IOERR_SHMLOCK"),
            5130 => Some("SQLITE_IOERR_SHMMAP"),
            5386 => Some("SQLITE_IOERR_SEEK"),
            5642 => Some("SQLITE_IOERR_DELETE_NOENT"),
            5898 => Some("SQLITE_IOERR_MMAP"),
            6154 => Some("SQLITE_IOERR_GETTEMPPATH"),
            6410 => Some("SQLITE_IOERR_CONVPATH"),
            11 => Some("SQLITE_CORRUPT"),
            267 => Some("SQLITE_CORRUPT_VTAB"),
            12 => Some("SQLITE_NOTFOUND"),
            13 => Some("SQLITE_FULL"),
            14 => Some("SQLITE_CANTOPEN"),
            270 => Some("SQLITE_CANTOPEN_NOTEMPDIR"),
            526 => Some("SQLITE_CANTOPEN_ISDIR"),
            782 => Some("SQLITE_CANTOPEN_FULLPATH"),
            1038 => Some("SQLITE_CANTOPEN_CONVPATH"),
            1550 => Some("SQLITE_CANTOPEN_SYMLINK"),
            15 => Some("SQLITE_PROTOCOL"),
            16 => Some("SQLITE_EMPTY"),
            17 => Some("SQLITE_SCHEMA"),
            18 => Some("SQLITE_TOOBIG"),
            19 => Some("SQLITE_CONSTRAINT"),
            275 => Some("SQLITE_CONSTRAINT_CHECK"),
            531 => Some("SQLITE_CONSTRAINT_COMMITHOOK"),
            787 => Some("SQLITE_CONSTRAINT_FOREIGNKEY"),
            1043 => Some("SQLITE_CONSTRAINT_FUNCTION"),
            1299 => Some("SQLITE_CONSTRAINT_NOTNULL"),
            1555 => Some("SQLITE_CONSTRAINT_PRIMARYKEY"),
            1811 => Some("SQLITE_CONSTRAINT_TRIGGER"),
            2067 => Some("SQLITE_CONSTRAINT_UNIQUE"),
            2323 => Some("SQLITE_CONSTRAINT_VTAB"),
            2579 => Some("SQLITE_CONSTRAINT_ROWID"),
            20 => Some("SQLITE_MISMATCH"),
            21 => Some("SQLITE_MISUSE"),
            22 => Some("SQLITE_NOLFS"),
            23 => Some("SQLITE_AUTH"),
            24 => Some("SQLITE_FORMAT"),
            25 => Some("SQLITE_RANGE"),
            26 => Some("SQLITE_NOTADB"),
            27 => Some("SQLITE_NOTICE"),
            283 => Some("SQLITE_NOTICE_RECOVER_WAL"),
            539 => Some("SQLITE_NOTICE_RECOVER_ROLLBACK"),
            795 => Some("SQLITE_NOTICE_RBU"),
            28 => Some("SQLITE_WARNING"),
            284 => Some("SQLITE_WARNING_AUTOINDEX"),
            100 => Some("SQLITE_ROW"),
            101 => Some("SQLITE_DONE"),
            _ => None,
        };
        if let Some(s) = name {
            return s.to_string();
        }
        rc &= 0xff;
    }
    format!("SQLITE_UNKNOWN({orig_rc})")
}

unsafe fn obj_bytes<'a>(obj: *mut Tcl_Obj) -> &'a [u8] {
    let mut len: c_int = 0;
    let p = unsafe { Tcl_GetStringFromObj(obj, &mut len) };
    if p.is_null() || len <= 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len as usize) }
    }
}

unsafe fn obj_str(obj: *mut Tcl_Obj) -> String {
    String::from_utf8_lossy(unsafe { obj_bytes(obj) }).into_owned()
}

unsafe fn set_str_result(interp: *mut Tcl_Interp, s: &str) {
    let len = i32::try_from(s.len()).unwrap_or(i32::MAX);
    let obj = unsafe { Tcl_NewStringObj(s.as_ptr().cast::<c_char>(), len) };
    unsafe { Tcl_SetObjResult(interp, obj) };
}

unsafe fn set_bytes_result(interp: *mut Tcl_Interp, b: &[u8]) {
    let len = i32::try_from(b.len()).unwrap_or(i32::MAX);
    let obj = unsafe { Tcl_NewStringObj(b.as_ptr().cast::<c_char>(), len) };
    unsafe { Tcl_SetObjResult(interp, obj) };
}

unsafe fn set_err(interp: *mut Tcl_Interp, msg: &str) -> c_int {
    unsafe { set_str_result(interp, msg) };
    TCL_ERROR
}

unsafe fn args_slice<'a>(objc: c_int, objv: *const *mut Tcl_Obj) -> &'a [*mut Tcl_Obj] {
    if objc <= 0 || objv.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(objv, objc as usize) }
    }
}

unsafe fn column_to_tcl_obj(l: &mut Library, stmt: Handle<sqlite3_stmt>, col: i32, nullvalue: &str) -> *mut Tcl_Obj {
    match l.sqlite3_column_type(stmt, col) {
        Datatype::SQLITE_NULL => unsafe {
            let len = i32::try_from(nullvalue.len()).unwrap_or(i32::MAX);
            Tcl_NewStringObj(nullvalue.as_ptr().cast::<c_char>(), len)
        },
        Datatype::SQLITE_INTEGER => unsafe { Tcl_NewWideIntObj(l.sqlite3_column_int64(stmt, col)) },
        Datatype::SQLITE_FLOAT => unsafe { Tcl_NewDoubleObj(l.sqlite3_column_double(stmt, col)) },
        Datatype::SQLITE_BLOB => {
            let b = l.sqlite3_column_blob(stmt, col).unwrap_or(&[]);
            let len = i32::try_from(b.len()).unwrap_or(i32::MAX);
            unsafe { Tcl_NewByteArrayObj(b.as_ptr(), len) }
        }
        _ => {
            let n = l.sqlite3_column_bytes(stmt, col).max(0) as usize;
            let txt = l.sqlite3_column_text(stmt, col).map(|c| c.to_bytes()).unwrap_or(&[]);
            let slice = if n <= txt.len() { &txt[..n] } else { txt };
            let len = i32::try_from(slice.len()).unwrap_or(i32::MAX);
            unsafe { Tcl_NewStringObj(slice.as_ptr().cast::<c_char>(), len) }
        }
    }
}

unsafe fn value_to_tcl_obj(l: &mut Library, v: Handle<sqlite3_value>) -> *mut Tcl_Obj {
    match l.sqlite3_value_type(v) {
        Datatype::SQLITE_NULL => unsafe { Tcl_NewStringObj(c"".as_ptr(), 0) },
        Datatype::SQLITE_INTEGER => unsafe { Tcl_NewWideIntObj(l.sqlite3_value_int64(v)) },
        Datatype::SQLITE_FLOAT => unsafe { Tcl_NewDoubleObj(l.sqlite3_value_double(v)) },
        Datatype::SQLITE_BLOB => {
            let b = l.sqlite3_value_blob(v).unwrap_or(&[]);
            let len = i32::try_from(b.len()).unwrap_or(i32::MAX);
            unsafe { Tcl_NewByteArrayObj(b.as_ptr(), len) }
        }
        _ => {
            let txt = l.sqlite3_value_text(v).map(|c| c.to_bytes()).unwrap_or(&[]);
            let len = i32::try_from(txt.len()).unwrap_or(i32::MAX);
            unsafe { Tcl_NewStringObj(txt.as_ptr().cast::<c_char>(), len) }
        }
    }
}

unsafe fn set_result_from_tcl(l: &mut Library, ctx: Option<Handle<sqlite3_context>>, interp: *mut Tcl_Interp, rc: c_int) {
    if rc == TCL_BREAK {
        l.sqlite3_result_null(ctx.unwrap());
        return;
    }
    if rc != TCL_OK && rc != TCL_RETURN {
        let msg = unsafe { obj_bytes(Tcl_GetObjResult(interp)) };
        l.sqlite3_result_error(ctx.unwrap(), Some(msg));
        return;
    }
    let res = unsafe { Tcl_GetObjResult(interp) };
    let raw = unsafe { &*(res.cast::<RawTclObj>()) };
    let type_name = if !raw.type_ptr.is_null() {
        let tp = unsafe { &*raw.type_ptr };
        if !tp.name.is_null() {
            unsafe { CStr::from_ptr(tp.name) }.to_str().unwrap_or("")
        } else {
            ""
        }
    } else {
        ""
    };
    if type_name == "bytearray" && raw.bytes.is_null() {
        let mut blen: c_int = 0;
        let bp = unsafe { Tcl_GetByteArrayFromObj(res, &mut blen) };
        let slice = if bp.is_null() || blen <= 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(bp, blen as usize) }
        };
        l.sqlite3_result_blob64(ctx.unwrap(), Some(slice));
    } else if (type_name == "boolean" || type_name == "booleanString") && raw.bytes.is_null() {
        let mut b = 0;
        let _ = unsafe { Tcl_GetBooleanFromObj(interp, res, &mut b) };
        l.sqlite3_result_int(ctx.unwrap(), b);
    } else if type_name == "double" {
        let mut d: c_double = 0.0;
        let _ = unsafe { Tcl_GetDoubleFromObj(interp, res, &mut d) };
        l.sqlite3_result_double(ctx.unwrap(), d);
    } else if type_name == "wideInt" || type_name == "int" {
        let mut w: c_long = 0;
        let _ = unsafe { Tcl_GetWideIntFromObj(interp, res, &mut w) };
        l.sqlite3_result_int64(ctx.unwrap(), w);
    } else {
        let mut len: c_int = 0;
        let p = unsafe { Tcl_GetStringFromObj(res, &mut len) };
        let b = if p.is_null() || len <= 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len as usize) }
        };
        l.sqlite3_result_text(ctx.unwrap(), Some(b));
    }
}

unsafe fn bind_tcl_params(interp: *mut Tcl_Interp, l: &mut Library, stmt: Handle<sqlite3_stmt>) {
    let n = l.sqlite3_bind_parameter_count(stmt);
    for idx in 1..=n {
        let Some(name_c) = l.sqlite3_bind_parameter_name(stmt, idx) else {
            continue;
        };
        let bytes = name_c.to_bytes();
        if bytes.len() < 2 {
            continue;
        }
        let prefix = bytes[0];
        if !matches!(prefix, b'$' | b':' | b'@') {
            continue;
        }
        let raw_name = &bytes[1..];
        let (part1, part2): (Vec<u8>, Option<Vec<u8>>) = if let Some(lparen) = raw_name.iter().position(|&b| b == b'(')
            && raw_name.ends_with(b")")
        {
            (raw_name[..lparen].to_vec(), Some(raw_name[lparen + 1..raw_name.len() - 1].to_vec()))
        } else {
            (raw_name.to_vec(), None)
        };
        let Ok(c1) = CString::new(part1) else {
            continue;
        };
        let c2 = part2.and_then(|v| CString::new(v).ok());
        let obj = unsafe { Tcl_GetVar2Ex(interp, c1.as_ptr(), c2.as_ref().map_or(ptr::null(), |s| s.as_ptr()), 0) };
        if obj.is_null() {
            let _ = l.sqlite3_bind_null(stmt, idx);
            continue;
        }
        if prefix == b'@' {
            let mut blen: c_int = 0;
            let bp = unsafe { Tcl_GetByteArrayFromObj(obj, &mut blen) };
            let slice = if bp.is_null() || blen <= 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(bp, blen as usize) }
            };
            let _ = l.sqlite3_bind_blob64(stmt, idx, Some(slice));
        } else {
            let raw = unsafe { &*(obj.cast::<RawTclObj>()) };
            let type_name = if !raw.type_ptr.is_null() {
                let tp = unsafe { &*raw.type_ptr };
                if !tp.name.is_null() {
                    unsafe { CStr::from_ptr(tp.name) }.to_str().unwrap_or("")
                } else {
                    ""
                }
            } else {
                ""
            };
            if type_name == "bytearray" && raw.bytes.is_null() {
                let mut blen: c_int = 0;
                let bp = unsafe { Tcl_GetByteArrayFromObj(obj, &mut blen) };
                let slice = if bp.is_null() || blen <= 0 {
                    &[]
                } else {
                    unsafe { std::slice::from_raw_parts(bp, blen as usize) }
                };
                let _ = l.sqlite3_bind_blob64(stmt, idx, Some(slice));
            } else if (type_name == "boolean" || type_name == "booleanString") && raw.bytes.is_null() {
                let mut b = 0;
                let _ = unsafe { Tcl_GetBooleanFromObj(interp, obj, &mut b) };
                let _ = l.sqlite3_bind_int(stmt, idx, b);
            } else if type_name == "double" {
                let mut d: c_double = 0.0;
                let _ = unsafe { Tcl_GetDoubleFromObj(interp, obj, &mut d) };
                let _ = l.sqlite3_bind_double(stmt, idx, d);
            } else if type_name == "wideInt" || type_name == "int" {
                let mut w: c_long = 0;
                let _ = unsafe { Tcl_GetWideIntFromObj(interp, obj, &mut w) };
                let _ = l.sqlite3_bind_int64(stmt, idx, w);
            } else {
                let sbytes = unsafe { obj_bytes(obj) };
                let _ = l.sqlite3_bind_text(stmt, idx, Some(sbytes));
            }
        }
    }
}

fn db_eval(
    entry: &DbEntry,
    interp: *mut Tcl_Interp,
    sql_bytes: &[u8],
    array_name: Option<String>,
    script_obj: Option<*mut Tcl_Obj>,
) -> c_int {
    entry.n_step.set(0);
    entry.n_sort.set(0);
    entry.n_autoindex.set(0);
    entry.n_vmstep.set(0);
    let nullvalue = entry.nullvalue.borrow().clone();
    let record_status = |l: &mut Library, stmt: Handle<sqlite3_stmt>| {
        entry.n_step.set(entry.n_step.get() + l.sqlite3_stmt_status(stmt, StmtStatus::SQLITE_STMTSTATUS_FULLSCAN_STEP, 0));
        entry.n_sort.set(entry.n_sort.get() + l.sqlite3_stmt_status(stmt, StmtStatus::SQLITE_STMTSTATUS_SORT, 0));
        entry.n_autoindex.set(entry.n_autoindex.get() + l.sqlite3_stmt_status(stmt, StmtStatus::SQLITE_STMTSTATUS_AUTOINDEX, 0));
        entry.n_vmstep.set(entry.n_vmstep.get() + l.sqlite3_stmt_status(stmt, StmtStatus::SQLITE_STMTSTATUS_VM_STEP, 0));
    };
    let mut rest_owned = sql_bytes.to_vec();
    rest_owned.push(0);
    let mut offset = 0usize;
    let out_list = if script_obj.is_none() {
        let p = unsafe { Tcl_NewListObj(0, ptr::null()) };
        unsafe { Tcl_IncrRefCount(p) };
        p
    } else {
        ptr::null_mut()
    };

    while offset < rest_owned.len() && rest_owned[offset] != 0 {
        let prep_res = with_lib(entry, |l, db| {
            let (stmt, tail) = match l.sqlite3_prepare_v2(db, Some(&rest_owned[offset..])) {
                Ok(st) => st,
                Err(e) => return Err(e.message.unwrap_or_else(|| format!("sqlite error {}", e.code))),
            };
            let consumed = rest_owned[offset..].len().saturating_sub(tail.len());
            if let Some(stmt) = stmt {
                unsafe { bind_tcl_params(interp, l, stmt) };
                let n_col = l.sqlite3_column_count(stmt);
                let col_names: Vec<String> = (0..n_col)
                    .map(|i| {
                        l.sqlite3_column_name(stmt, i)
                            .map(|c| c.to_string_lossy().into_owned())
                            .unwrap_or_else(|| format!("col{i}"))
                    })
                    .collect();
                Ok((Some((stmt, n_col, col_names)), consumed))
            } else {
                Ok((None, consumed))
            }
        });
        let (stmt_info, consumed) = match prep_res {
            Ok(v) => v,
            Err(msg) => {
                if !out_list.is_null() {
                    unsafe { Tcl_DecrRefCount(out_list) };
                }
                return unsafe { set_err(interp, &msg) };
            }
        };
        offset += consumed.max(1);

        let Some((stmt, n_col, col_names)) = stmt_info else {
            continue;
        };

        if n_col > 0
            && script_obj.is_some()
            && let Some(ref arr) = array_name
        {
            let p_arr = unsafe { Tcl_NewStringObj(arr.as_ptr().cast::<c_char>(), arr.len() as c_int) };
            let p_star = unsafe { Tcl_NewStringObj(c"*".as_ptr(), 1) };
            let p_col_list = unsafe { Tcl_NewListObj(0, ptr::null()) };
            unsafe {
                Tcl_IncrRefCount(p_arr);
                Tcl_IncrRefCount(p_star);
                Tcl_IncrRefCount(p_col_list);
            }
            for col in &col_names {
                let col_obj = unsafe { Tcl_NewStringObj(col.as_ptr().cast::<c_char>(), col.len() as c_int) };
                unsafe { Tcl_ListObjAppendElement(interp, p_col_list, col_obj) };
            }
            unsafe {
                Tcl_ObjSetVar2(interp, p_arr, p_star, p_col_list, 0);
                Tcl_DecrRefCount(p_col_list);
                Tcl_DecrRefCount(p_star);
                Tcl_DecrRefCount(p_arr);
            }
        }

        if let Some(script) = script_obj {
            loop {
                let step_res = with_lib(entry, |l, db| {
                    let s_rc = l.sqlite3_step(stmt);
                    if s_rc == Ok(Step::Row) {
                        let mut objs = Vec::with_capacity(n_col as usize);
                        for i in 0..n_col {
                            let o = unsafe { column_to_tcl_obj(l, stmt, i, &nullvalue) };
                            unsafe { Tcl_IncrRefCount(o) };
                            objs.push(o);
                        }
                        Ok(Some(objs))
                    } else if s_rc == Ok(Step::Done) {
                        Ok(None)
                    } else {
                        let msg = l
                            .sqlite3_errmsg(db)
                            .map(|c| c.to_string_lossy().into_owned())
                            .unwrap_or_else(|| format!("sqlite step error {s_rc:?}"));
                        Err(msg)
                    }
                });
                let row_objs = match step_res {
                    Ok(Some(objs)) => objs,
                    Ok(None) => break,
                    Err(msg) => {
                        with_lib(entry, |l, _| {
                            record_status(l, stmt);
                            let _ = l.sqlite3_finalize(stmt);
                        });
                        return unsafe { set_err(interp, &msg) };
                    }
                };
                if let Some(ref arr) = array_name {
                    for (i, &val_obj) in row_objs.iter().enumerate() {
                        let col = &col_names[i];
                        let p1 = unsafe { Tcl_NewStringObj(arr.as_ptr().cast::<c_char>(), arr.len() as c_int) };
                        let p2 = unsafe { Tcl_NewStringObj(col.as_ptr().cast::<c_char>(), col.len() as c_int) };
                        unsafe {
                            Tcl_IncrRefCount(p1);
                            Tcl_IncrRefCount(p2);
                            Tcl_ObjSetVar2(interp, p1, p2, val_obj, 0);
                            Tcl_DecrRefCount(val_obj);
                            Tcl_DecrRefCount(p1);
                            Tcl_DecrRefCount(p2);
                        }
                    }
                } else {
                    for (i, &val_obj) in row_objs.iter().enumerate() {
                        let nm = &col_names[i];
                        let name_obj = unsafe { Tcl_NewStringObj(nm.as_ptr().cast::<c_char>(), nm.len() as c_int) };
                        unsafe {
                            Tcl_IncrRefCount(name_obj);
                            Tcl_ObjSetVar2(interp, name_obj, ptr::null_mut(), val_obj, 0);
                            Tcl_DecrRefCount(val_obj);
                            Tcl_DecrRefCount(name_obj);
                        }
                    }
                }
                let eval_rc = unsafe { Tcl_EvalObjEx(interp, script, 0) };
                if eval_rc == TCL_CONTINUE {
                    continue;
                }
                if eval_rc == TCL_BREAK {
                    break;
                }
                if eval_rc != TCL_OK {
                    with_lib(entry, |l, _| {
                        record_status(l, stmt);
                        let _ = l.sqlite3_finalize(stmt);
                    });
                    return eval_rc;
                }
            }
        } else {
            let step_err = with_lib(entry, |l, db| loop {
                let s_rc = l.sqlite3_step(stmt);
                if s_rc == Ok(Step::Row) {
                    for i in 0..n_col {
                        let obj = unsafe { column_to_tcl_obj(l, stmt, i, &nullvalue) };
                        unsafe { Tcl_ListObjAppendElement(interp, out_list, obj) };
                    }
                } else if s_rc == Ok(Step::Done) {
                    break Ok(());
                } else {
                    let msg = l
                        .sqlite3_errmsg(db)
                        .map(|c| c.to_string_lossy().into_owned())
                        .unwrap_or_else(|| format!("sqlite step error {s_rc:?}"));
                    break Err(msg);
                }
            });
            if let Err(msg) = step_err {
                with_lib(entry, |l, _| {
                    record_status(l, stmt);
                    let _ = l.sqlite3_finalize(stmt);
                });
                unsafe { Tcl_DecrRefCount(out_list) };
                return unsafe { set_err(interp, &msg) };
            }
        }

        let fin_res = with_lib(entry, |l, db| {
            record_status(l, stmt);
            let f_rc = l.sqlite3_finalize(stmt);
            if f_rc != Ok(()) {
                Err(l
                    .sqlite3_errmsg(db)
                    .map(|c| c.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("sqlite finalize error {f_rc:?}")))
            } else {
                Ok(())
            }
        });
        if let Err(msg) = fin_res {
            if !out_list.is_null() {
                unsafe { Tcl_DecrRefCount(out_list) };
            }
            return unsafe { set_err(interp, &msg) };
        }
    }

    if !out_list.is_null() {
        unsafe {
            Tcl_SetObjResult(interp, out_list);
            Tcl_DecrRefCount(out_list);
        }
    } else {
        unsafe { set_str_result(interp, "") };
    }
    TCL_OK
}

unsafe extern "C" fn db_obj_cmd(
    client_data: *mut c_void,
    interp: *mut Tcl_Interp,
    objc: c_int,
    objv: *const *mut Tcl_Obj,
) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() < 2 {
        return unsafe { set_err(interp, "wrong # args: should be \"db SUBCOMMAND ...\"") };
    }
    let cmd_name = unsafe { obj_str(args[0]) };
    let sub = unsafe { obj_str(args[1]) };
    if client_data.is_null() {
        return unsafe { set_err(interp, &format!("database handle '{cmd_name}' is closed")) };
    }
    let (db_id, _) = unsafe { &*(client_data.cast::<(u64, String)>()) };
    let Some(rc_entry) = DBS.with(|m| m.borrow().get(db_id).cloned()) else {
        return unsafe { set_err(interp, &format!("database handle '{cmd_name}' is closed")) };
    };

    const SUBS: &[&str] = &[
        "authorizer", "changes", "close", "collate", "complete",
        "enable_load_extension", "errorcode", "erroroffset", "eval", "exists",
        "function", "interrupt", "last_insert_rowid", "nullvalue", "onecolumn",
        "progress", "status", "timeout", "total_changes", "transaction", "version",
    ];
    let resolved = if SUBS.contains(&sub.as_str()) {
        sub.as_str()
    } else {
        let mut hits = SUBS.iter().copied().filter(|s| s.starts_with(sub.as_str()));
        match (hits.next(), hits.next()) {
            (Some(canon), None) => canon,
            _ => sub.as_str(),
        }
    };

    match resolved {
        "close" => {
            DBS.with(|m| m.borrow_mut().remove(db_id));
            DB_NAMES.with(|m| {
                let mut map = m.borrow_mut();
                if map.get(&cmd_name) == Some(db_id) {
                    map.remove(&cmd_name);
                }
            });
            drop(rc_entry);
            if let Ok(c) = CString::new(cmd_name) {
                unsafe { Tcl_DeleteCommand(interp, c.as_ptr()) };
            }
            TCL_OK
        }
        "eval" => {
            if args.len() < 3 || args.len() > 5 {
                return unsafe { set_err(interp, "wrong # args: db eval SQL ?ARRAY? ?SCRIPT?") };
            }
            let sql = unsafe { obj_bytes(args[2]) };
            let (arr, script) = match args.len() {
                3 => (None, None),
                4 => (None, Some(args[3])),
                5 => {
                    let a = unsafe { obj_str(args[3]) };
                    (if a.is_empty() { None } else { Some(a) }, Some(args[4]))
                }
                _ => unreachable!(),
            };
            db_eval(&rc_entry, interp, sql, arr, script)
        }
        "exists" => {
            if args.len() != 3 {
                return unsafe { set_err(interp, "wrong # args: db exists SQL") };
            }
            let sql = unsafe { obj_bytes(args[2]) };
            let res = with_lib(&rc_entry, |l, db| {
                let mut s = sql.to_vec();
                s.push(0);
                let stmt = match l.sqlite3_prepare_v2(db, Some(&s)) {
                    Ok((stmt, _)) => stmt,
                    Err(e) => return Err(e.message.unwrap_or_default()),
                };
                let Some(stmt) = stmt else {
                    return Ok(0);
                };
                unsafe { bind_tcl_params(interp, l, stmt) };
                let found = if l.sqlite3_step(stmt) == Ok(Step::Row) { 1 } else { 0 };
                let _ = l.sqlite3_finalize(stmt);
                Ok(found)
            });
            match res {
                Ok(found) => {
                    unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(found)) };
                    TCL_OK
                }
                Err(msg) => unsafe { set_err(interp, &msg) },
            }
        }
        "onecolumn" => {
            if args.len() != 3 {
                return unsafe { set_err(interp, "wrong # args: db onecolumn SQL") };
            }
            let sql = unsafe { obj_bytes(args[2]) };
            let nullval = rc_entry.nullvalue.borrow().clone();
            let res = with_lib(&rc_entry, |l, db| {
                let mut s = sql.to_vec();
                s.push(0);
                let stmt = match l.sqlite3_prepare_v2(db, Some(&s)) {
                    Ok((stmt, _)) => stmt,
                    Err(e) => return Err(e.message.unwrap_or_default()),
                };
                if let Some(stmt) = stmt {
                    unsafe { bind_tcl_params(interp, l, stmt) };
                    let out = if l.sqlite3_step(stmt) == Ok(Step::Row) && l.sqlite3_column_count(stmt) > 0 {
                        Some(unsafe { column_to_tcl_obj(l, stmt, 0, &nullval) })
                    } else {
                        None
                    };
                    let _ = l.sqlite3_finalize(stmt);
                    Ok(out)
                } else {
                    Ok(None)
                }
            });
            match res {
                Ok(Some(obj)) => {
                    unsafe { Tcl_SetObjResult(interp, obj) };
                    TCL_OK
                }
                Ok(None) => {
                    unsafe { set_str_result(interp, "") };
                    TCL_OK
                }
                Err(msg) => unsafe { set_err(interp, &msg) },
            }
        }
        "changes" => {
            let n = with_lib(&rc_entry, |l, db| l.sqlite3_changes(db));
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(n)) };
            TCL_OK
        }
        "total_changes" => {
            let n = with_lib(&rc_entry, |l, db| l.sqlite3_total_changes(db));
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(n)) };
            TCL_OK
        }
        "last_insert_rowid" => {
            let v = with_lib(&rc_entry, |l, db| l.sqlite3_last_insert_rowid(db));
            unsafe { Tcl_SetObjResult(interp, Tcl_NewWideIntObj(v)) };
            TCL_OK
        }
        "errorcode" => {
            let n = with_lib(&rc_entry, |l, db| l.sqlite3_errcode(db));
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj((n).0)) };
            TCL_OK
        }
        "erroroffset" => {
            let n = with_lib(&rc_entry, |l, db| l.sqlite3_error_offset(db));
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(n)) };
            TCL_OK
        }
        "version" => {
            unsafe { set_str_result(interp, ox_rusqlite::version()) };
            TCL_OK
        }
        "complete" => {
            if args.len() != 3 {
                return unsafe { set_err(interp, "wrong # args: db complete SQL") };
            }
            let s = unsafe { obj_str(args[2]) };
            let ok = CString::new(s).ok().map_or(0, |c| with_lib(&rc_entry, |l, _| l.sqlite3_complete(&c)));
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(ok)) };
            TCL_OK
        }
        "nullvalue" => {
            if args.len() == 3 {
                *rc_entry.nullvalue.borrow_mut() = unsafe { obj_str(args[2]) };
            }
            let nv = rc_entry.nullvalue.borrow().clone();
            unsafe { set_str_result(interp, &nv) };
            TCL_OK
        }
        "cache" => {
            if args.len() >= 4 && unsafe { obj_str(args[2]) } == "size" {
                let n = unsafe { obj_str(args[3]) }.parse::<i64>().unwrap_or(0);
                if let Ok(c) = CString::new(format!("PRAGMA cache_size = {n};")) {
                    let _ = with_lib(&rc_entry, |l, db| l.sqlite3_exec(db, &c, None));
                }
            }
            TCL_OK
        }
        "timeout" => {
            if args.len() != 3 {
                return unsafe { set_err(interp, "wrong # args: db timeout MS") };
            }
            let mut ms: c_int = 0;
            if unsafe { Tcl_GetIntFromObj(interp, args[2], &mut ms) } != TCL_OK {
                return TCL_ERROR;
            }
            let _ = with_lib(&rc_entry, |l, db| l.sqlite3_busy_timeout(db, ms.max(0)));
            TCL_OK
        }
        "interrupt" => {
            with_lib(&rc_entry, |l, db| l.sqlite3_interrupt(db));
            TCL_OK
        }
        "enable_load_extension" => {
            if args.len() != 3 {
                return unsafe { set_err(interp, "wrong # args: db enable_load_extension BOOL") };
            }
            let mut on: c_int = 0;
            if unsafe { Tcl_GetBooleanFromObj(interp, args[2], &mut on) } != TCL_OK {
                return TCL_ERROR;
            }
            let rc = with_lib(&rc_entry, |l, db| l.sqlite3_enable_load_extension(db, on));
            if rc == Ok(()) {
                TCL_OK
            } else {
                unsafe { set_err(interp, "enable_load_extension failed") }
            }
        }
        "function" => {
            if args.len() < 4 {
                return unsafe { set_err(interp, "wrong # args: db function NAME ?opts? SCRIPT") };
            }
            let fn_name = unsafe { obj_str(args[2]) };
            let Ok(fn_c) = CString::new(fn_name) else {
                return unsafe { set_err(interp, "invalid function name") };
            };
            let mut n_arg: i32 = -1;
            let mut enc: i32 = SQLITE_UTF8;
            let mut i = 3;
            while i + 1 < args.len() {
                match unsafe { obj_str(args[i]) }.as_str() {
                    "-argcount" => {
                        i += 1;
                        if unsafe { Tcl_GetIntFromObj(interp, args[i], &mut n_arg) } != TCL_OK {
                            return TCL_ERROR;
                        }
                    }
                    "-deterministic" => enc |= SQLITE_DETERMINISTIC,
                    "-directonly" => enc |= SQLITE_DIRECTONLY,
                    "-innocuous" => enc |= SQLITE_INNOCUOUS,
                    other => return unsafe { set_err(interp, &format!("unknown option: {other}")) },
                }
                i += 1;
            }
            if i != args.len() - 1 {
                return unsafe { set_err(interp, "wrong # args: missing script for db function") };
            }
            let script = unsafe { obj_str(args[i]) };
            let si = SendInterp(interp);
            let cb_db_id = *db_id;
            let rc = with_lib(&rc_entry, |l, db| {
                l.sqlite3_create_function_v2(
                    db,
                    &fn_c,
                    n_arg,
                    FunctionFlags(enc),
                    Some(Box::new(move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, vals: &[Handle<sqlite3_value>]| {
                        let interp = si.get();
                        let list = unsafe { Tcl_NewListObj(0, ptr::null()) };
                        let Ok(_cmd_c) = CString::new(script.as_str()) else { return };
                        let cmd_obj = unsafe { Tcl_NewStringObj(script.as_ptr().cast::<c_char>(), script.len() as c_int) };
                        unsafe { Tcl_ListObjAppendElement(interp, list, cmd_obj) };
                        for &v in vals {
                            let vo = unsafe { value_to_tcl_obj(l, v) };
                            unsafe { Tcl_ListObjAppendElement(interp, list, vo) };
                        }
                        unsafe { Tcl_IncrRefCount(list) };
                        let eval_rc = with_active_lib(cb_db_id, l, || unsafe { Tcl_EvalObjEx(interp, list, TCL_EVAL_GLOBAL) });
                        unsafe { Tcl_DecrRefCount(list) };
                        unsafe { set_result_from_tcl(l, ctx, interp, eval_rc) };
                    })),
                    None,
                    None,
                )
            });
            if rc == Ok(()) { TCL_OK } else { unsafe { set_err(interp, "sqlite3_create_function failed") } }
        }
        "collate" => {
            if args.len() != 4 {
                return unsafe { set_err(interp, "wrong # args: db collate NAME SCRIPT") };
            }
            let name = unsafe { obj_str(args[2]) };
            let Ok(name_c) = CString::new(name) else {
                return unsafe { set_err(interp, "invalid collation name") };
            };
            let script = unsafe { obj_str(args[3]) };
            let si = SendInterp(interp);
            let cb_db_id = *db_id;
            let rc = with_lib(&rc_entry, |l, db| {
                l.sqlite3_create_collation_v2(
                    db,
                    &name_c,
                    TextEncoding::SQLITE_UTF8,
                    Some(Box::new(move |l: &mut Library, a: &[u8], b: &[u8]| {
                        let interp = si.get();
                        let list = unsafe { Tcl_NewListObj(0, ptr::null()) };
                        let cmd_obj = unsafe { Tcl_NewStringObj(script.as_ptr().cast::<c_char>(), script.len() as c_int) };
                        let a_obj = unsafe { Tcl_NewStringObj(a.as_ptr().cast::<c_char>(), a.len() as c_int) };
                        let b_obj = unsafe { Tcl_NewStringObj(b.as_ptr().cast::<c_char>(), b.len() as c_int) };
                        unsafe {
                            Tcl_ListObjAppendElement(interp, list, cmd_obj);
                            Tcl_ListObjAppendElement(interp, list, a_obj);
                            Tcl_ListObjAppendElement(interp, list, b_obj);
                            Tcl_IncrRefCount(list);
                        }
                        let rc = with_active_lib(cb_db_id, l, || unsafe { Tcl_EvalObjEx(interp, list, TCL_EVAL_GLOBAL) });
                        unsafe { Tcl_DecrRefCount(list) };
                        if rc != TCL_OK {
                            return 0;
                        }
                        let mut out = 0;
                        let res = unsafe { Tcl_GetObjResult(interp) };
                        unsafe { Tcl_GetIntFromObj(interp, res, &mut out) };
                        out
                    })),
                )
            });
            if rc == Ok(()) { TCL_OK } else { unsafe { set_err(interp, "create_collation failed") } }
        }
        "progress" => {
            if args.len() != 4 {
                return unsafe { set_err(interp, "wrong # args: db progress N SCRIPT") };
            }
            let mut n: c_int = 0;
            if unsafe { Tcl_GetIntFromObj(interp, args[2], &mut n) } != TCL_OK {
                return TCL_ERROR;
            }
            let script = unsafe { obj_str(args[3]) };
            let si = SendInterp(interp);
            let cb_db_id = *db_id;
            with_lib(&rc_entry, |l, db| {
                if script.is_empty() || n <= 0 {
                    l.sqlite3_progress_handler(db, 0, None);
                } else {
                    let cscript = CString::new(script).unwrap();
                    l.sqlite3_progress_handler(
                        db,
                        n,
                        Some(Box::new(move |l: &mut Library| {
                            let rc = with_active_lib(cb_db_id, l, || unsafe {
                                Tcl_EvalEx(si.get(), cscript.as_ptr(), -1, TCL_EVAL_GLOBAL)
                            });
                            if rc != TCL_OK {
                                return 1;
                            }
                            let mut res_b = 0;
                            let res = unsafe { Tcl_GetObjResult(si.get()) };
                            unsafe { Tcl_GetIntFromObj(si.get(), res, &mut res_b) };
                            res_b
                        })),
                    );
                }
            });
            TCL_OK
        }
        "authorizer" => {
            if args.len() == 2 {
                let cur = rc_entry.authorizer.borrow().clone().unwrap_or_default();
                unsafe { set_str_result(interp, &cur) };
                return TCL_OK;
            }
            let script = unsafe { obj_str(args[2]) };
            let si = SendInterp(interp);
            let cb_db_id = *db_id;
            if script.is_empty() {
                *rc_entry.authorizer.borrow_mut() = None;
                with_lib(&rc_entry, |l, db| {
                    l.sqlite3_set_authorizer(db, None);
                });
                return TCL_OK;
            }
            *rc_entry.authorizer.borrow_mut() = Some(script.clone());
            with_lib(&rc_entry, |l, db| {
                l.sqlite3_set_authorizer(
                    db,
                    Some(Box::new(move |l: &mut Library, op: i32, a1: Option<&CStr>, a2: Option<&CStr>, a3: Option<&CStr>, a4: Option<&CStr>| {
                        let interp = si.get();
                        let code_name = match op {
                            SQLITE_CREATE_INDEX => "SQLITE_CREATE_INDEX",
                            2 => "SQLITE_CREATE_TABLE",
                            SQLITE_CREATE_TEMP_INDEX => "SQLITE_CREATE_TEMP_INDEX",
                            4 => "SQLITE_CREATE_TEMP_TABLE",
                            SQLITE_CREATE_TEMP_TRIGGER => "SQLITE_CREATE_TEMP_TRIGGER",
                            6 => "SQLITE_CREATE_TEMP_VIEW",
                            SQLITE_CREATE_TRIGGER => "SQLITE_CREATE_TRIGGER",
                            8 => "SQLITE_CREATE_VIEW",
                            SQLITE_DELETE => "SQLITE_DELETE",
                            SQLITE_DROP_INDEX => "SQLITE_DROP_INDEX",
                            SQLITE_DROP_TABLE => "SQLITE_DROP_TABLE",
                            SQLITE_DROP_TEMP_INDEX => "SQLITE_DROP_TEMP_INDEX",
                            SQLITE_DROP_TEMP_TABLE => "SQLITE_DROP_TEMP_TABLE",
                            SQLITE_DROP_TEMP_TRIGGER => "SQLITE_DROP_TEMP_TRIGGER",
                            SQLITE_DROP_TEMP_VIEW => "SQLITE_DROP_TEMP_VIEW",
                            SQLITE_DROP_TRIGGER => "SQLITE_DROP_TRIGGER",
                            SQLITE_DROP_VIEW => "SQLITE_DROP_VIEW",
                            SQLITE_INSERT => "SQLITE_INSERT",
                            SQLITE_PRAGMA => "SQLITE_PRAGMA",
                            SQLITE_READ => "SQLITE_READ",
                            SQLITE_SELECT => "SQLITE_SELECT",
                            SQLITE_TRANSACTION => "SQLITE_TRANSACTION",
                            SQLITE_UPDATE => "SQLITE_UPDATE",
                            SQLITE_ATTACH => "SQLITE_ATTACH",
                            SQLITE_DETACH => "SQLITE_DETACH",
                            SQLITE_ALTER_TABLE => "SQLITE_ALTER_TABLE",
                            SQLITE_REINDEX => "SQLITE_REINDEX",
                            SQLITE_ANALYZE => "SQLITE_ANALYZE",
                            SQLITE_CREATE_VTABLE => "SQLITE_CREATE_VTABLE",
                            SQLITE_DROP_VTABLE => "SQLITE_DROP_VTABLE",
                            SQLITE_FUNCTION => "SQLITE_FUNCTION",
                            SQLITE_SAVEPOINT => "SQLITE_SAVEPOINT",
                            SQLITE_RECURSIVE => "SQLITE_RECURSIVE",
                            _ => "SQLITE_UNKNOWN",
                        };
                        let list = unsafe { Tcl_NewListObj(0, ptr::null()) };
                        let push = |s: &str| unsafe {
                            let o = Tcl_NewStringObj(s.as_ptr().cast::<c_char>(), s.len() as c_int);
                            Tcl_ListObjAppendElement(interp, list, o);
                        };
                        push(&script);
                        push(code_name);
                        push(&a1.map(|c| c.to_string_lossy()).unwrap_or_default());
                        push(&a2.map(|c| c.to_string_lossy()).unwrap_or_default());
                        push(&a3.map(|c| c.to_string_lossy()).unwrap_or_default());
                        push(&a4.map(|c| c.to_string_lossy()).unwrap_or_default());
                        unsafe { Tcl_IncrRefCount(list) };
                        let rc = with_active_lib(cb_db_id, l, || unsafe { Tcl_EvalObjEx(interp, list, TCL_EVAL_GLOBAL) });
                        unsafe { Tcl_DecrRefCount(list) };
                        if rc != TCL_OK {
                            return SQLITE_ABORT;
                        }
                        let txt = unsafe { obj_str(Tcl_GetObjResult(interp)) };
                        match txt.as_str() {
                            "SQLITE_OK" | "" => SQLITE_OK,
                            "SQLITE_DENY" => SQLITE_DENY,
                            "SQLITE_IGNORE" => SQLITE_IGNORE,
                            _ => SQLITE_ABORT,
                        }
                    })),
                );
            });
            TCL_OK
        }
        "status" => {
            if args.len() != 3 {
                return unsafe { set_err(interp, "wrong # args: db status step|sort|autoindex|vmstep") };
            }
            let what = unsafe { obj_str(args[2]) };
            let val = match what.as_str() {
                "step" => rc_entry.n_step.get(),
                "sort" => rc_entry.n_sort.get(),
                "autoindex" => rc_entry.n_autoindex.get(),
                "vmstep" => rc_entry.n_vmstep.get(),
                _ => return unsafe { set_err(interp, &format!("bad status option: {what}")) },
            };
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(val)) };
            TCL_OK
        }
        "transaction" => {
            if args.len() != 3 && args.len() != 4 {
                return unsafe { set_err(interp, "wrong # args: db transaction [TYPE] SCRIPT") };
            }
            let cur_tx = rc_entry.n_transaction.get();
            let mut begin_sql: &CStr = c"SAVEPOINT _tcl_transaction";
            if cur_tx == 0 && args.len() == 4 {
                let ttype = unsafe { obj_str(args[2]) };
                begin_sql = match ttype.as_str() {
                    "deferred" | "-deferred" => c"SAVEPOINT _tcl_transaction",
                    "exclusive" | "-exclusive" => c"BEGIN EXCLUSIVE",
                    "immediate" | "-immediate" => c"BEGIN IMMEDIATE",
                    other => return unsafe { set_err(interp, &format!("bad transaction type: {other}")) },
                };
            } else if args.len() == 4 {
                let ttype = unsafe { obj_str(args[2]) };
                if !matches!(ttype.as_str(), "deferred" | "-deferred" | "exclusive" | "-exclusive" | "immediate" | "-immediate") {
                    return unsafe { set_err(interp, &format!("bad transaction type: {ttype}")) };
                }
            }
            let script = *args.last().unwrap();
            let begin_res = with_lib(&rc_entry, |l, db| {
                let rc = l.sqlite3_exec(db, begin_sql, None);
                if rc != Ok(()) {
                    Err(l.sqlite3_errmsg(db).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default())
                } else {
                    Ok(())
                }
            });
            if let Err(msg) = begin_res {
                return unsafe { set_err(interp, &msg) };
            }
            rc_entry.n_transaction.set(rc_entry.n_transaction.get() + 1);
            let eval_rc = unsafe { Tcl_EvalObjEx(interp, script, 0) };
            let remaining = (rc_entry.n_transaction.get() - 1).max(0);
            rc_entry.n_transaction.set(remaining);
            let end_sql: &CStr = match (eval_rc == TCL_ERROR, remaining == 0) {
                (false, false) => c"RELEASE _tcl_transaction",
                (false, true) => c"COMMIT",
                (true, false) => c"ROLLBACK TO _tcl_transaction ; RELEASE _tcl_transaction",
                (true, true) => c"ROLLBACK",
            };
            let end_res = with_lib(&rc_entry, |l, db| {
                let end_rc = l.sqlite3_exec(db, end_sql, None);
                if end_rc != Ok(()) && eval_rc != TCL_ERROR {
                    let msg = l.sqlite3_errmsg(db).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
                    let rb: &CStr = if remaining == 0 { c"ROLLBACK" } else { c"ROLLBACK TO _tcl_transaction ; RELEASE _tcl_transaction" };
                    let _ = l.sqlite3_exec(db, rb, None);
                    Err(msg)
                } else {
                    Ok(())
                }
            });
            if let Err(msg) = end_res {
                return unsafe { set_err(interp, &msg) };
            }
            if matches!(eval_rc, TCL_OK | TCL_RETURN | TCL_ERROR | TCL_BREAK | TCL_CONTINUE) {
                eval_rc
            } else {
                TCL_OK
            }
        }
        other => unsafe { set_err(interp, &format!("unsupported db subcommand: {other}")) },
    }
}

unsafe extern "C" fn db_delete_proc(client_data: *mut c_void) {
    if !client_data.is_null() {
        let (id, orig_name) = *unsafe { Box::from_raw(client_data.cast::<(u64, String)>()) };
        DBS.with(|m| {
            m.borrow_mut().remove(&id);
        });
        DB_NAMES.with(|m| {
            let mut map = m.borrow_mut();
            if map.get(&orig_name) == Some(&id) {
                map.remove(&orig_name);
            }
        });
    }
}

unsafe extern "C" fn sqlite3_cmd(
    _client_data: *mut c_void,
    interp: *mut Tcl_Interp,
    objc: c_int,
    objv: *const *mut Tcl_Obj,
) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() < 2 {
        return unsafe { set_err(interp, "wrong # args: should be \"sqlite3 HANDLE FILENAME ?OPTIONS?\"") };
    }
    let first = unsafe { obj_str(args[1]) };
    match first.as_str() {
        "-has-codec" => {
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(0)) };
            return TCL_OK;
        }
        "-version" => {
            unsafe { set_str_result(interp, ox_rusqlite::version()) };
            return TCL_OK;
        }
        "-sourceid" => {
            let sid = GLOBAL_LIB.with(|lib| lib.borrow_mut().sqlite3_sourceid().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default());
            unsafe { set_str_result(interp, &sid) };
            return TCL_OK;
        }
        _ => {}
    }
    if args.len() < 3 {
        return unsafe { set_err(interp, "wrong # args: should be \"sqlite3 HANDLE FILENAME ?OPTIONS?\"") };
    }
    let handle = first;
    let filename = unsafe { obj_str(args[2]) };
    let mut readonly = false;
    let mut create = true;
    let mut uri = false;
    let mut vfs: Option<String> = None;
    let mut i = 3;
    while i < args.len() {
        let opt = unsafe { obj_str(args[i]) };
        match opt.as_str() {
            "-readonly" => {
                i += 1;
                if i >= args.len() {
                    return unsafe { set_err(interp, "missing arg for -readonly") };
                }
                let mut v = 0;
                if unsafe { Tcl_GetBooleanFromObj(interp, args[i], &mut v) } != TCL_OK {
                    return TCL_ERROR;
                }
                readonly = v != 0;
            }
            "-create" => {
                i += 1;
                if i >= args.len() {
                    return unsafe { set_err(interp, "missing arg for -create") };
                }
                let mut v = 0;
                if unsafe { Tcl_GetBooleanFromObj(interp, args[i], &mut v) } != TCL_OK {
                    return TCL_ERROR;
                }
                create = v != 0;
            }
            "-uri" => {
                i += 1;
                if i >= args.len() {
                    return unsafe { set_err(interp, "missing arg for -uri") };
                }
                let mut v = 0;
                if unsafe { Tcl_GetBooleanFromObj(interp, args[i], &mut v) } != TCL_OK {
                    return TCL_ERROR;
                }
                uri = v != 0;
            }
            "-vfs" => {
                i += 1;
                if i >= args.len() {
                    return unsafe { set_err(interp, "missing arg for -vfs") };
                }
                vfs = Some(unsafe { obj_str(args[i]) });
            }
            "-nomutex" | "-fullmutex" => {
                i += 1;
            }
            other => {
                return unsafe { set_err(interp, &format!("unsupported sqlite3 option: {other}")) };
            }
        }
        i += 1;
    }

    let mut flags = if readonly {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else if create {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    if uri {
        flags |= OpenFlags::SQLITE_OPEN_URI;
    }

    let res = if filename == ":memory:" && !uri && vfs.is_none() && !readonly && create {
        Connection::open_in_memory()
    } else if let Some(ref v) = vfs {
        Connection::open_with_flags_and_vfs(&filename, flags, v)
    } else {
        Connection::open_with_flags(&filename, flags)
    };
    let conn = match res {
        Ok(c) => c,
        Err(e) => return unsafe { set_err(interp, &e.to_string()) },
    };

    let Ok(cmd_c) = CString::new(handle.as_str()) else {
        return unsafe { set_err(interp, "invalid handle name") };
    };
    let id = NEXT_DB_ID.with(|n| {
        let mut r = n.borrow_mut();
        let cur = *r;
        *r += 1;
        cur
    });
    let db = conn.capi().1;
    let entry = Rc::new(DbEntry {
        id,
        conn,
        db,
        nullvalue: RefCell::new(String::new()),
        interp,
        authorizer: RefCell::new(None),
        n_step: Cell::new(0),
        n_sort: Cell::new(0),
        n_autoindex: Cell::new(0),
        n_vmstep: Cell::new(0),
        n_transaction: Cell::new(0),
    });
    DBS.with(|m| m.borrow_mut().insert(id, entry));
    DB_NAMES.with(|m| m.borrow_mut().insert(handle.clone(), id));
    let boxed = Box::into_raw(Box::new((id, handle))).cast::<c_void>();
    unsafe {
        Tcl_CreateObjCommand(interp, cmd_c.as_ptr(), Some(db_obj_cmd), boxed, Some(db_delete_proc));
    }
    TCL_OK
}

unsafe extern "C" fn helper_ext_errcode(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 2 {
        return unsafe { set_err(interp, "wrong # args") };
    }
    let name = unsafe { obj_str(args[1]) };
    let code = find_db_by_name(&name).map(|e| with_lib(&e, |l, db| l.sqlite3_extended_errcode(db)));
    match code {
        Some(c) => {
            unsafe { set_str_result(interp, &sqlite_err_name((c).0)) };
            TCL_OK
        }
        None => unsafe { set_err(interp, &format!("unknown db handle: {name}")) },
    }
}

unsafe extern "C" fn helper_errcode(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 2 {
        return unsafe { set_err(interp, "wrong # args") };
    }
    let name = unsafe { obj_str(args[1]) };
    let code = find_db_by_name(&name).map(|e| with_lib(&e, |l, db| l.sqlite3_errcode(db)));
    match code {
        Some(c) => {
            unsafe { set_str_result(interp, &sqlite_err_name((c).0)) };
            TCL_OK
        }
        None => unsafe { set_err(interp, &format!("unknown db handle: {name}")) },
    }
}

unsafe extern "C" fn helper_get_autocommit(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 2 {
        return unsafe { set_err(interp, "wrong # args") };
    }
    let name = unsafe { obj_str(args[1]) };
    let ac = find_db_by_name(&name).map(|e| with_lib(&e, |l, db| l.sqlite3_get_autocommit(db)));
    match ac {
        Some(v) => {
            unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(v)) };
            TCL_OK
        }
        None => unsafe { set_err(interp, &format!("unknown db handle: {name}")) },
    }
}

unsafe extern "C" fn helper_prepare(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() < 4 || args.len() > 5 {
        return unsafe { set_err(interp, "wrong # args: sqlite3_prepare db sql nbyte ?tailvar?") };
    }
    let db_name = unsafe { obj_str(args[1]) };
    let sql = unsafe { obj_bytes(args[2]) };
    let Some(rc_entry) = find_db_by_name(&db_name) else {
        return unsafe { set_err(interp, &format!("unknown db handle: {db_name}")) };
    };
    let res = with_lib(&rc_entry, |l, db| {
        let mut s = sql.to_vec();
        s.push(0);
        let r = l.sqlite3_prepare(db, Some(&s));
        let (stmt, tail) = match &r {
            Ok((stmt, tail)) => (*stmt, *tail),
            Err(_) => (None, &s[s.len()..]),
        };
        if let Some(tail_var) = args.get(4) {
            let t_bytes = tail.strip_suffix(&[0]).unwrap_or(tail);
            let tv_obj = unsafe { Tcl_NewStringObj(t_bytes.as_ptr().cast::<c_char>(), t_bytes.len() as c_int) };
            unsafe { Tcl_ObjSetVar2(interp, *tail_var, ptr::null_mut(), tv_obj, 0) };
        }
        if let Err(e) = r {
            return Err(e.message.unwrap_or_default());
        }
        Ok(stmt)
    });
    let stmt = match res {
        Ok(s) => s,
        Err(msg) => return unsafe { set_err(interp, &msg) },
    };
    let Some(stmt) = stmt else {
        unsafe { set_str_result(interp, "") };
        return TCL_OK;
    };
    let id = NEXT_STMT_ID.with(|n| {
        let mut r = n.borrow_mut();
        let cur = *r;
        *r += 1;
        format!("oxstmt_{cur}")
    });
    STMTS.with(|m| m.borrow_mut().insert(id.clone(), StmtEntry { db_id: rc_entry.id, stmt }));
    unsafe { set_str_result(interp, &id) };
    TCL_OK
}

unsafe extern "C" fn helper_step(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 2 {
        return unsafe { set_err(interp, "wrong # args") };
    }
    let id = unsafe { obj_str(args[1]) };
    if id.is_empty() {
        unsafe { set_str_result(interp, "SQLITE_DONE") };
        return TCL_OK;
    }
    let info = STMTS.with(|m| m.borrow().get(&id).map(|s| (s.db_id, s.stmt)));
    let Some((db_id, stmt)) = info else {
        return unsafe { set_err(interp, &format!("unknown stmt: {id}")) };
    };
    let Some(rc_entry) = DBS.with(|m| m.borrow().get(&db_id).cloned()) else {
        return unsafe { set_err(interp, "db closed") };
    };
    let rc = with_lib(&rc_entry, |l, _| match l.sqlite3_step(stmt) {
        Ok(Step::Row) => SQLITE_ROW,
        Ok(Step::Done) => SQLITE_DONE,
        Err(e) => e.code,
    });
    unsafe { set_str_result(interp, &sqlite_err_name(rc)) };
    TCL_OK
}

unsafe extern "C" fn helper_data_count(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 2 {
        return unsafe { set_err(interp, "wrong # args") };
    }
    let id = unsafe { obj_str(args[1]) };
    let info = STMTS.with(|m| m.borrow().get(&id).map(|s| (s.db_id, s.stmt)));
    let Some((db_id, stmt)) = info else {
        unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(0)) };
        return TCL_OK;
    };
    let Some(rc_entry) = DBS.with(|m| m.borrow().get(&db_id).cloned()) else {
        return TCL_ERROR;
    };
    let n = with_lib(&rc_entry, |l, _| l.sqlite3_data_count(stmt));
    unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(n)) };
    TCL_OK
}

unsafe extern "C" fn helper_column_text(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 3 {
        return unsafe { set_err(interp, "wrong # args") };
    }
    let id = unsafe { obj_str(args[1]) };
    let mut col = 0;
    if unsafe { Tcl_GetIntFromObj(interp, args[2], &mut col) } != TCL_OK {
        return TCL_ERROR;
    }
    let info = STMTS.with(|m| m.borrow().get(&id).map(|s| (s.db_id, s.stmt)));
    let Some((db_id, stmt)) = info else {
        return unsafe { set_err(interp, "unknown stmt") };
    };
    let Some(rc_entry) = DBS.with(|m| m.borrow().get(&db_id).cloned()) else {
        return unsafe { set_err(interp, "db closed") };
    };
    let bytes = with_lib(&rc_entry, |l, _| {
        l.sqlite3_column_text(stmt, col).map(|c| c.to_bytes().to_vec()).unwrap_or_default()
    });
    unsafe { set_bytes_result(interp, &bytes) };
    TCL_OK
}

unsafe extern "C" fn helper_finalize(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 2 {
        return unsafe { set_err(interp, "wrong # args") };
    }
    let id = unsafe { obj_str(args[1]) };
    if id.is_empty() {
        unsafe { set_str_result(interp, "SQLITE_OK") };
        return TCL_OK;
    }
    let Some(entry) = STMTS.with(|m| m.borrow_mut().remove(&id)) else {
        unsafe { set_str_result(interp, "SQLITE_OK") };
        return TCL_OK;
    };
    let Some(rc_entry) = DBS.with(|m| m.borrow().get(&entry.db_id).cloned()) else {
        unsafe { set_str_result(interp, "SQLITE_OK") };
        return TCL_OK;
    };
    let rc = with_lib(&rc_entry, |l, _| l.sqlite3_finalize(stmt_of(&entry)).map_or_else(|e| e.code, |()| SQLITE_OK));
    unsafe { set_str_result(interp, &sqlite_err_name(rc)) };
    TCL_OK
}

fn stmt_of(e: &StmtEntry) -> Handle<sqlite3_stmt> {
    e.stmt
}

unsafe extern "C" fn helper_status(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 3 {
        return unsafe { set_err(interp, "wrong # args: sqlite3_status op reset") };
    }
    let op = match unsafe { obj_str(args[1]) }.as_str() {
        "SQLITE_STATUS_MEMORY_USED" => SQLITE_STATUS_MEMORY_USED,
        "SQLITE_STATUS_PAGECACHE_USED" => SQLITE_STATUS_PAGECACHE_USED,
        "SQLITE_STATUS_PAGECACHE_OVERFLOW" => SQLITE_STATUS_PAGECACHE_OVERFLOW,
        "SQLITE_STATUS_SCRATCH_USED" => SQLITE_STATUS_MEMORY_USED,
        "SQLITE_STATUS_MALLOC_SIZE" => SQLITE_STATUS_MALLOC_SIZE,
        "SQLITE_STATUS_PARSER_STACK" => 6,
        "SQLITE_STATUS_PAGECACHE_SIZE" => SQLITE_STATUS_PAGECACHE_SIZE,
        "SQLITE_STATUS_MALLOC_COUNT" => SQLITE_STATUS_MALLOC_COUNT,
        _ => 0,
    };
    let mut reset = 0;
    let _ = unsafe { Tcl_GetIntFromObj(interp, args[2], &mut reset) };
    let (rc, cur, hi) = match GLOBAL_LIB.with(|lib| lib.borrow_mut().sqlite3_status(Status(op), reset)) {
        Ok((cur, hi)) => (SQLITE_OK, cur, hi),
        Err(e) => (e.code, 0, 0),
    };
    let objs = unsafe { [Tcl_NewIntObj(rc), Tcl_NewIntObj(cur), Tcl_NewIntObj(hi)] };
    let list = unsafe { Tcl_NewListObj(3, objs.as_ptr()) };
    unsafe { Tcl_SetObjResult(interp, list) };
    TCL_OK
}

unsafe extern "C" fn helper_soft_limit(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    let mut v: c_long = -1;
    if args.len() >= 2 {
        let _ = unsafe { Tcl_GetWideIntFromObj(interp, args[1], &mut v) };
    }
    let old = GLOBAL_LIB.with(|lib| lib.borrow_mut().sqlite3_soft_heap_limit64(v));
    unsafe { Tcl_SetObjResult(interp, Tcl_NewWideIntObj(old)) };
    TCL_OK
}

unsafe extern "C" fn helper_hard_limit(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    let mut v: c_long = -1;
    if args.len() >= 2 {
        let _ = unsafe { Tcl_GetWideIntFromObj(interp, args[1], &mut v) };
    }
    let old = GLOBAL_LIB.with(|lib| lib.borrow_mut().sqlite3_hard_heap_limit64(v));
    unsafe { Tcl_SetObjResult(interp, Tcl_NewWideIntObj(old)) };
    TCL_OK
}

unsafe extern "C" fn helper_memory_used(_cd: *mut c_void, interp: *mut Tcl_Interp, _objc: c_int, _objv: *const *mut Tcl_Obj) -> c_int {
    let used = GLOBAL_LIB.with(|lib| lib.borrow_mut().sqlite3_memory_used());
    unsafe { Tcl_SetObjResult(interp, Tcl_NewWideIntObj(used)) };
    TCL_OK
}

unsafe extern "C" fn helper_memory_highwater(_cd: *mut c_void, interp: *mut Tcl_Interp, objc: c_int, objv: *const *mut Tcl_Obj) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    let mut r = 0;
    if args.len() >= 2 {
        let _ = unsafe { Tcl_GetIntFromObj(interp, args[1], &mut r) };
    }
    let hi = GLOBAL_LIB.with(|lib| lib.borrow_mut().sqlite3_memory_highwater(r));
    unsafe { Tcl_SetObjResult(interp, Tcl_NewWideIntObj(hi)) };
    TCL_OK
}

fn fpnum_compare_bytes(a: &[u8], b: &[u8]) -> bool {
    let at = |s: &[u8], k: usize| s.get(k).copied().unwrap_or(0);
    let is_sp = |c: u8| c != 0 && (c.is_ascii_whitespace() || c == 0x0b);
    let mut i = 0usize;
    let mut j = 0usize;
    loop {
        while is_sp(at(a, i)) { i += 1; }
        while is_sp(at(b, j)) { j += 1; }
        if at(a, i) != at(b, j) { break; }
        if at(a, i) == b'-' && at(a, i + 1).is_ascii_digit() { i += 1; j += 1; }
        if !at(a, i).is_ascii_digit() {
            while at(a, i) != 0 && !is_sp(at(a, i)) && at(a, i) == at(b, j) {
                i += 1;
                j += 1;
            }
            if at(a, i) != at(b, j) { break; }
            if is_sp(at(a, i)) { continue; }
            break;
        }
        let mut n_digit = 0usize;
        while at(a, i) == at(b, j) && at(a, i).is_ascii_digit() {
            i += 1; j += 1; n_digit += 1;
        }
        if at(a, i) != at(b, j) { break; }
        if at(a, i) == 0 { break; }
        if at(a, i) == b'.' && at(b, j) == b'.' {
            i += 1; j += 1;
            while at(a, i) == at(b, j) && at(a, i).is_ascii_digit() {
                i += 1; j += 1; n_digit += 1;
            }
            if at(a, i) == 0 {
                while at(b, j) == b'0' || (at(b, j).is_ascii_digit() && n_digit >= 15) {
                    j += 1; n_digit += 1;
                }
                break;
            }
            if at(b, j) == 0 {
                while at(a, i) == b'0' || (at(a, i).is_ascii_digit() && n_digit >= 15) {
                    i += 1; n_digit += 1;
                }
                break;
            }
            if is_sp(at(a, i)) && is_sp(at(b, j)) { continue; }
            if at(a, i).is_ascii_digit() && at(b, j).is_ascii_digit() {
                if at(a, i) == at(b, j) + 1 && !at(a, i + 1).is_ascii_digit() && at(b, j + 1).is_ascii_digit() {
                    j += 1;
                    while at(b, j) == b'9' { j += 1; n_digit += 1; }
                    if n_digit < 14 && (!at(b, j).is_ascii_digit() || at(b, j) < b'5') { break; }
                    while at(b, j).is_ascii_digit() { j += 1; }
                    i += 1;
                } else if at(b, j) == at(a, i) + 1 && !at(b, j + 1).is_ascii_digit() && at(a, i + 1).is_ascii_digit() {
                    i += 1;
                    while at(a, i) == b'9' { i += 1; n_digit += 1; }
                    if n_digit < 14 && (!at(a, i).is_ascii_digit() || at(a, i) < b'5') { break; }
                    while at(a, i).is_ascii_digit() { i += 1; }
                    j += 1;
                } else {
                    break;
                }
            } else if !at(a, i).is_ascii_digit() && at(b, j).is_ascii_digit() {
                while at(b, j) == b'0' { j += 1; n_digit += 1; }
                if n_digit < 15 { break; }
                while at(b, j).is_ascii_digit() { j += 1; }
            } else if !at(b, j).is_ascii_digit() && at(a, i).is_ascii_digit() {
                while at(a, i) == b'0' { i += 1; n_digit += 1; }
                if n_digit < 15 { break; }
                while at(a, i).is_ascii_digit() { i += 1; }
            } else {
                break;
            }
        }
        if at(a, i) == b'e' && at(b, j) == b'e' {
            i += 1; j += 1;
            if (at(a, i) == b'+' || at(a, i) == b'-') && at(b, j) == at(a, i) { i += 1; j += 1; }
            if at(a, i) != at(b, j) {
                if at(a, i) == b'0' && at(a, i + 1) == at(b, j) { i += 1; }
                if at(b, j) == b'0' && at(b, j + 1) == at(a, i) { j += 1; }
            }
            while at(a, i) == at(b, j) && at(a, i).is_ascii_digit() { i += 1; j += 1; }
            if at(a, i) != at(b, j) { break; }
            if at(a, i) == 0 { break; }
            continue;
        }
    }
    while is_sp(at(a, i)) { i += 1; }
    while is_sp(at(b, j)) { j += 1; }
    at(a, i) == 0 && at(b, j) == 0
}

unsafe extern "C" fn helper_fpnum_compare(
    _cd: *mut c_void,
    interp: *mut Tcl_Interp,
    objc: c_int,
    objv: *const *mut Tcl_Obj,
) -> c_int {
    let args = unsafe { args_slice(objc, objv) };
    if args.len() != 3 {
        return unsafe { set_err(interp, "wrong # args: fpnum_compare STRING1 STRING2") };
    }
    let a = unsafe { obj_bytes(args[1]) };
    let b = unsafe { obj_bytes(args[2]) };
    let eq = fpnum_compare_bytes(a, b);
    unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(i32::from(eq))) };
    TCL_OK
}

unsafe extern "C" fn helper_noop_ok(_cd: *mut c_void, interp: *mut Tcl_Interp, _objc: c_int, _objv: *const *mut Tcl_Obj) -> c_int {
    unsafe { Tcl_SetObjResult(interp, Tcl_NewIntObj(0)) };
    TCL_OK
}

unsafe fn set_opt(interp: *mut Tcl_Interp, k: &str, v: &str) {
    let kc = CString::new(k).unwrap();
    let vc = CString::new(v).unwrap();
    unsafe { Tcl_SetVar2(interp, c"sqlite_options".as_ptr(), kc.as_ptr(), vc.as_ptr(), TCL_GLOBAL_ONLY) };
}

unsafe fn set_global(interp: *mut Tcl_Interp, k: &str, v: &str) {
    let kc = CString::new(k).unwrap();
    let vc = CString::new(v).unwrap();
    unsafe { Tcl_SetVar2(interp, kc.as_ptr(), ptr::null(), vc.as_ptr(), TCL_GLOBAL_ONLY) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Ox_sqlite_tcl_Init(interp: *mut Tcl_Interp) -> c_int {
    unsafe {
        Tcl_CreateObjCommand(interp, c"sqlite3".as_ptr(), Some(sqlite3_cmd), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_extended_errcode".as_ptr(), Some(helper_ext_errcode), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_errcode".as_ptr(), Some(helper_errcode), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_get_autocommit".as_ptr(), Some(helper_get_autocommit), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_prepare".as_ptr(), Some(helper_prepare), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_step".as_ptr(), Some(helper_step), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_data_count".as_ptr(), Some(helper_data_count), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_column_text".as_ptr(), Some(helper_column_text), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_finalize".as_ptr(), Some(helper_finalize), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_status".as_ptr(), Some(helper_status), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_soft_heap_limit64".as_ptr(), Some(helper_soft_limit), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_hard_heap_limit64".as_ptr(), Some(helper_hard_limit), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_memory_used".as_ptr(), Some(helper_memory_used), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_memory_highwater".as_ptr(), Some(helper_memory_highwater), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_initialize".as_ptr(), Some(helper_noop_ok), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_shutdown".as_ptr(), Some(helper_noop_ok), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"sqlite3_reset_auto_extension".as_ptr(), Some(helper_noop_ok), ptr::null_mut(), None);
        Tcl_CreateObjCommand(interp, c"fpnum_compare".as_ptr(), Some(helper_fpnum_compare), ptr::null_mut(), None);

        // Populate ::sqlite_options matching ox-sqlite's compiled options (libs/sqlite/options).
        let opts = [
            ("malloc_usable_size", "0"), ("rowid32", "0"), ("allow_rowid_in_view", "0"),
            ("carray", "1"), ("casesensitivelike", "0"), ("configslower", "1.0"),
            ("curdir", "1"), ("win32malloc", "0"), ("debug", "0"),
            ("default_ckptfullfsync", "0"), ("direct_read", "0"), ("dirsync", "1"),
            ("lfs", "1"), ("pagecache_overflow_stats", "1"), ("mmap", "1"),
            ("worker_threads", "8"), ("memdebug", "0"), ("8_3_names", "0"),
            ("cursorhints", "0"), ("hiddencolumns", "0"), ("deserialize", "1"),
            ("mathlib", "1"), ("mem3", "0"), ("mem5", "0"),
            ("offset_sql_func", "0"), ("ordered_set_aggregates", "0"), ("preupdate", "1"),
            ("sandbox", "0"), ("snapshot", "1"), ("mutex", "1"),
            ("mutex_noop", "0"), ("altertable", "1"), ("analyze", "1"),
            ("api_armor", "1"), ("atomicwrite", "0"), ("batchatomicwrite", "0"),
            ("geopoly", "0"), ("json1", "1"), ("has_codec", "0"),
            ("like_match_blobs", "1"), ("attach", "1"), ("auth", "1"),
            ("autoinc", "1"), ("autoindex", "1"), ("autoreset", "1"),
            ("autovacuum", "1"), ("default_autovacuum", "0"), ("between_opt", "1"),
            ("builtin_test", "0"), ("bloblit", "1"), ("cast", "1"),
            ("check", "1"), ("cte", "1"), ("columnmetadata", "1"),
            ("ordered_set_funcs", "0"), ("oversize_cell_check", "0"),
            ("compileoption_diags", "1"), ("complete", "1"), ("compound", "1"),
            ("datetime", "1"), ("decltype", "1"), ("deprecated", "1"),
            ("diskio", "1"), ("explain", "1"), ("floatingpoint", "1"),
            ("foreignkey", "1"), ("fts3", "1"), ("fts5", "1"),
            ("fts3_unicode", "1"), ("fts4_deferred", "1"), ("gettable", "1"),
            ("icu", "0"), ("icu_collations", "0"), ("incrblob", "1"),
            ("integrityck", "1"), ("legacyformat", "0"), ("like_opt", "1"),
            ("load_ext", "0"), ("localtime", "1"), ("lookaside", "1"),
            ("memorydb", "1"), ("memorymanage", "0"), ("mergesort", "1"),
            ("null_trim", "0"), ("or_opt", "1"), ("rbu", "0"),
            ("pager_pragmas", "1"), ("pragma", "1"), ("progress", "1"),
            ("reindex", "1"), ("rtree", "1"), ("rtree_int_only", "0"),
            ("schema_pragmas", "1"), ("schema_version", "1"), ("session", "1"),
            ("stat4", "1"), ("stmtvtab", "0"), ("scanstatus", "0"),
            ("lock_proxy_pragmas", "0"), ("prefer_proxy_locking", "0"),
            ("shared_cache", "1"), ("subquery", "1"), ("tclvar", "0"),
            ("threadsafe", "1"), ("threadsafe1", "1"), ("threadsafe2", "0"),
            ("tempdb", "1"), ("trace", "1"), ("thread_misuse_warnings", "0"),
            ("trigger", "1"), ("truncate_opt", "1"), ("utf16", "1"),
            ("vacuum", "1"), ("view", "1"), ("vtab", "1"), ("wal", "1"),
            ("wsd", "1"), ("update_delete_limit", "0"), ("unlock_notify", "1"),
            ("fast_secure_delete", "0"), ("secure_delete", "0"),
            ("multiplex_ext_overwrite", "0"), ("yytrackmaxstackdepth", "0"),
            ("sqllog", "0"), ("uri_00_error", "0"), ("normalize", "1"),
            ("windowfunc", "1"), ("setlk_timeout", "0"), ("system_malloc", "1"),
            ("compound_select", "1"), ("conflict", "1"), ("crashtest", "0"),
        ];
        for (k, v) in opts {
            set_opt(interp, k, v);
        }

        set_global(interp, "bitmask_size", "64");

        // Standard SQLite constants expected by test scripts (from src/sqliteLimit.h).
        set_global(interp, "SQLITE_MAX_LENGTH", "1000000000");
        set_global(interp, "SQLITE_MAX_COLUMN", "2000");
        set_global(interp, "SQLITE_MAX_SQL_LENGTH", "1000000000");
        set_global(interp, "SQLITE_MAX_EXPR_DEPTH", "1000");
        set_global(interp, "SQLITE_MAX_COMPOUND_SELECT", "500");
        set_global(interp, "SQLITE_MAX_VDBE_OP", "250000000");
        set_global(interp, "SQLITE_MAX_FUNCTION_ARG", "1000");
        set_global(interp, "SQLITE_MAX_VARIABLE_NUMBER", "32766");
        set_global(interp, "SQLITE_MAX_PAGE_SIZE", "65536");
        set_global(interp, "SQLITE_MAX_PAGE_COUNT", "4294967294");
        set_global(interp, "SQLITE_MAX_LIKE_PATTERN_LENGTH", "50000");
        set_global(interp, "SQLITE_MAX_TRIGGER_DEPTH", "1000");
        set_global(interp, "SQLITE_DEFAULT_CACHE_SIZE", "-2000");
        set_global(interp, "SQLITE_DEFAULT_PAGE_SIZE", "4096");
        set_global(interp, "SQLITE_MAX_ATTACHED", "10");
        set_global(interp, "SQLITE_MAX_DEFAULT_PAGE_SIZE", "8192");
        set_global(interp, "SQLITE_MAX_WORKER_THREADS", "0");
        set_global(interp, "SQLITE_DEFAULT_FILE_FORMAT", "4");
        set_global(interp, "SQLITE_DEFAULT_SYNCHRONOUS", "2");
        set_global(interp, "SQLITE_DEFAULT_WAL_SYNCHRONOUS", "2");
        set_global(interp, "SQLITE_MAX_SCHEMA", "10000000");
        set_global(interp, "SQLITE_MAX_TRIGGER_STEPS", "65000");
        set_global(interp, "TEMP_STORE", "1");
        set_global(interp, "__GNUC__", "1");
    }
    TCL_OK
}
