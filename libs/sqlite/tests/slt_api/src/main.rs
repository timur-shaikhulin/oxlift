//! Pure-Rust `sqllogictest` runner driving `ox-sqlite` via its public Level 2 API.
//! Implements the protocol of SQLite's `sqllogictest.c` + `slt_sqlite.c` with zero `unsafe`
//! and zero external crate dependencies beyond `ox-sqlite`.
#![forbid(unsafe_code)]

use ox_sqlite::{Arg, TestControl};
use ox_rusqlite::types::ValueRef;
use ox_rusqlite::Connection;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::Path;
use std::process;

const DEFAULT_HASH_THRESHOLD: usize = 8;

/// RFC 1321 MD5 implementation in pure safe Rust.
struct Md5 {
    state: [u32; 4],
    count: u64,
    buf: [u8; 64],
}

impl Md5 {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            count: 0,
            buf: [0; 64],
        }
    }

    fn update(&mut self, input: &[u8]) {
        let mut idx = (self.count & 63) as usize;
        self.count += input.len() as u64;
        let mut i = 0;
        let part_len = 64 - idx;
        if input.len() >= part_len {
            self.buf[idx..64].copy_from_slice(&input[..part_len]);
            let block = self.buf;
            Self::transform(&mut self.state, &block);
            i = part_len;
            while i + 63 < input.len() {
                Self::transform(&mut self.state, &input[i..i + 64]);
                i += 64;
            }
            idx = 0;
        }
        let rem = input.len() - i;
        if rem > 0 {
            self.buf[idx..idx + rem].copy_from_slice(&input[i..]);
        }
    }

    fn finish_hex(mut self) -> String {
        let bit_len = self.count.wrapping_mul(8).to_le_bytes();
        let idx = (self.count & 63) as usize;
        let pad_len = if idx < 56 { 56 - idx } else { 120 - idx };
        let mut pad = [0u8; 64];
        pad[0] = 0x80;
        self.update(&pad[..pad_len]);
        self.update(&bit_len);
        let mut out = String::with_capacity(32);
        for w in self.state {
            for b in w.to_le_bytes() {
                out.push_str(&format!("{b:02x}"));
            }
        }
        out
    }

    fn transform(state: &mut [u32; 4], block: &[u8]) {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
            5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
            4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee,
            0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
            0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be,
            0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
            0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa,
            0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
            0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
            0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
            0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
            0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
            0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05,
            0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
            0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039,
            0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1,
            0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
        ];
        let mut x = [0u32; 16];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            x[i] = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => (d ^ (b & (c ^ d)), i),
                16..=31 => (c ^ (d & (b ^ c)), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(x[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(tmp.rotate_left(S[i]));
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }
}

fn md5_lines(lines: &[String]) -> String {
    let mut md5 = Md5::new();
    for line in lines {
        md5.update(line.as_bytes());
        md5.update(b"\n");
    }
    md5.finish_hex()
}

/// Strip `\r` and reduce whitespace-only lines to empty strings, skipping `#` comment lines,
/// matching `sqllogictest.c:nextLine`. Stores `(1-based line number, text)`.
fn preprocess_lines(raw: &[u8]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut line_no = 0;
    while pos < raw.len() {
        line_no += 1;
        let start = pos;
        while pos < raw.len() && raw[pos] != b'\n' {
            pos += 1;
        }
        let mut end = pos;
        if pos < raw.len() && raw[pos] == b'\n' {
            pos += 1;
        }
        if end > start && raw[end - 1] == b'\r' {
            end -= 1;
        }
        let slice = &raw[start..end];
        if slice.first() == Some(&b'#') {
            continue;
        }
        let is_all_ws = slice.iter().all(|b| matches!(b, b' ' | b'\t' | b'\r' | 0x0b | 0x0c));
        let text = if is_all_ws {
            String::new()
        } else {
            String::from_utf8_lossy(slice).into_owned()
        };
        out.push((line_no, text));
    }
    out
}

/// Format text column bytes matching `slt_sqlite.c` case `'T'` (`sqlite3_column_text`).
fn format_text_bytes(bytes: &[u8]) -> String {
    let nul_pos = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s = &bytes[..nul_pos];
    if s.is_empty() {
        return "(empty)".to_owned();
    }
    let mut out = String::with_capacity(s.len());
    for &b in s {
        if b < 0x20 || b > 0x7e {
            out.push('@');
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Format an `f64` matching SQLite's `%!.15g` integer-to-text / real-to-text conversion when
/// a real column is formatted under `'T'`.
fn format_real_as_text(f: f64) -> String {
    if f.is_nan() {
        return "NULL".to_owned();
    }
    if f.is_infinite() {
        return if f.is_sign_negative() { "-Inf".to_owned() } else { "Inf".to_owned() };
    }
    // Use SQLite itself via ValueRef -> C sprintf approximation (`%.15g` / `sqlite3VXPrintf`).
    // Format cleanly with up to 15 significant digits without unnecessary trailing zeros.
    let s = format!("{f:.14e}");
    let Some((mant, exp_str)) = s.split_once('e') else {
        return f.to_string();
    };
    let exp: i32 = exp_str.parse().unwrap_or(0);
    if (-4..15).contains(&exp) {
        // Decimal notation with ~15 significant digits
        let abs = f.abs();
        let prec = if abs == 0.0 {
            1
        } else {
            let p = 14 - exp;
            p.clamp(0, 15) as usize
        };
        let dec = format!("{f:.prec$}");
        if dec.contains('.') {
            let trimmed = dec.trim_end_matches('0');
            if let Some(base) = trimmed.strip_suffix('.') {
                format!("{base}.0")
            } else {
                trimmed.to_owned()
            }
        } else {
            format!("{dec}.0")
        }
    } else {
        let trimmed_mant = mant.trim_end_matches('0').trim_end_matches('.');
        let sign = if exp >= 0 { "+" } else { "-" };
        let abs_exp = exp.abs();
        if abs_exp < 10 {
            format!("{trimmed_mant}e{sign}0{abs_exp}")
        } else {
            format!("{trimmed_mant}e{sign}{abs_exp}")
        }
    }
}

/// Parse leading integer prefix matching `sqlite3_column_int` (`i32`) on text/blob values.
fn parse_sqlite_i32(bytes: &[u8]) -> i32 {
    let mut s = bytes;
    while let Some((&b, rest)) = s.split_first() {
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
            s = rest;
        } else {
            break;
        }
    }
    let mut neg = false;
    if let Some(&b) = s.first() {
        if b == b'-' {
            neg = true;
            s = &s[1..];
        } else if b == b'+' {
            s = &s[1..];
        }
    }
    let mut acc: u64 = 0;
    let mut any = false;
    for &b in s {
        if !b.is_ascii_digit() {
            break;
        }
        any = true;
        acc = acc.saturating_mul(10).saturating_add((b - b'0') as u64);
    }
    if !any {
        return 0;
    }
    let val = if neg {
        0i64.wrapping_sub(acc as i64)
    } else {
        acc as i64
    };
    val as i32
}

/// Parse leading float prefix matching `sqlite3_column_double` on text/blob values.
fn parse_sqlite_f64(bytes: &[u8]) -> f64 {
    let s = String::from_utf8_lossy(bytes);
    let s = s.trim_start();
    let mut end = 0;
    let b = s.as_bytes();
    if end < b.len() && matches!(b[end], b'+' | b'-') {
        end += 1;
    }
    let mut has_digit = false;
    while end < b.len() && b[end].is_ascii_digit() {
        has_digit = true;
        end += 1;
    }
    if end < b.len() && b[end] == b'.' {
        end += 1;
        while end < b.len() && b[end].is_ascii_digit() {
            has_digit = true;
            end += 1;
        }
    }
    if !has_digit {
        return 0.0;
    }
    if end < b.len() && matches!(b[end], b'e' | b'E') {
        let save = end;
        end += 1;
        if end < b.len() && matches!(b[end], b'+' | b'-') {
            end += 1;
        }
        let exp_start = end;
        while end < b.len() && b[end].is_ascii_digit() {
            end += 1;
        }
        if end == exp_start {
            end = save;
        }
    }
    s[..end].parse::<f64>().unwrap_or(0.0)
}

fn format_value(conn: &Connection, val: ValueRef<'_>, ty: u8) -> std::result::Result<String, String> {
    if matches!(val, ValueRef::Null) {
        return Ok("NULL".to_owned());
    }
    match ty {
        b'T' => Ok(match val {
            ValueRef::Null => "NULL".to_owned(),
            ValueRef::Integer(i) => i.to_string(),
            ValueRef::Real(f) => format_real_as_text(f),
            ValueRef::Text(b) | ValueRef::Blob(b) => format_text_bytes(b),
        }),
        b'I' => {
            let ii: i32 = match val {
                ValueRef::Null => 0,
                ValueRef::Integer(i) => i as i32,
                ValueRef::Real(f) => (f as i64) as i32,
                ValueRef::Text(b) | ValueRef::Blob(b) => parse_sqlite_i32(b),
            };
            Ok(ii.to_string())
        }
        b'R' => {
            let r: f64 = match val {
                ValueRef::Null => 0.0,
                ValueRef::Real(f) => f,
                ValueRef::Integer(i) => i as f64,
                ValueRef::Text(b) | ValueRef::Blob(b) => parse_sqlite_f64(b),
            };
            if r.is_nan() {
                Ok("NULL".to_owned())
            } else if !r.is_finite() || r.abs() >= 1e12 {
                // Match slt_sqlite.c's sqlite3_snprintf("%.3f", r) 16-significant-digit formatting.
                let (mut l, _db) = conn.capi();
                let s = l
                    .sqlite3_mprintf(c"%.3f", &mut [Arg::Double(r)])
                    .map(|c| c.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{r:.3}"));
                Ok(s)
            } else {
                Ok(format!("{r:.3}"))
            }
        }
        other => Err(format!("unknown type character '{}'", other as char)),
    }
}

fn check_label(hashes: &mut HashMap<String, String>, raw_label: &str, hash: &str) -> bool {
    let key: String = raw_label.chars().take(20).collect();
    if let Some(prev) = hashes.get(&key) {
        prev != hash
    } else {
        hashes.insert(key, hash.to_owned());
        false
    }
}

fn cmp_bytes(a: &str, b: &str) -> Ordering {
    a.as_bytes().cmp(b.as_bytes())
}

fn run_file(path: &Path, opt: i32, integrity: bool, verbose: bool) -> (usize, usize) {
    let raw = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{}: cannot read: {e}", path.display());
            return (1, 0);
        }
    };
    let lines = preprocess_lines(&raw);
    let db_path = env::current_dir().unwrap().join("test.db");
    let _ = fs::remove_file(&db_path);
    let conn = match Connection::open(&db_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}: open failed: {e}", path.display());
            return (1, 0);
        }
    };
    let _ = conn.execute_batch("PRAGMA synchronous = OFF;");
    {
        let (mut l, db) = conn.capi();
        l.sqlite3_test_control(TestControl::SQLITE_TESTCTRL_OPTIMIZATIONS, &mut [Arg::from(db), Arg::Int(i64::from(opt))]);
    }

    let mut hash_threshold = DEFAULT_HASH_THRESHOLD;
    let mut hashes: HashMap<String, String> = HashMap::new();
    let mut n_err = 0usize;
    let mut n_cmd = 0usize;
    let mut idx = 0usize;

    let report_err = |n_err: &mut usize, line: usize, msg: &str| {
        if verbose || *n_err < 10 {
            eprintln!("{}:{line}: {msg}", path.display());
        }
        *n_err += 1;
    };

    while idx < lines.len() {
        while idx < lines.len() && lines[idx].1.is_empty() {
            idx += 1;
        }
        if idx >= lines.len() {
            break;
        }
        let mut start_line = lines[idx].0;
        let mut skip = false;
        while idx < lines.len() {
            let toks: Vec<&str> = lines[idx].1.split_whitespace().collect();
            if toks.first().is_some_and(|t| *t == "skipif" || *t == "onlyif") {
                let engine = toks.get(1).copied().unwrap_or("");
                let matched = engine.eq_ignore_ascii_case("sqlite");
                if toks[0] == "skipif" && matched {
                    skip = true;
                } else if toks[0] == "onlyif" && !matched {
                    skip = true;
                }
                idx += 1;
                if idx < lines.len() {
                    start_line = lines[idx].0;
                }
            } else {
                break;
            }
        }
        if idx >= lines.len() {
            break;
        }

        let header_toks: Vec<String> = lines[idx].1.split_whitespace().map(|s| s.to_owned()).collect();
        if header_toks.is_empty() {
            idx += 1;
            continue;
        }
        let kind = header_toks[0].as_str();

        if skip {
            idx += 1;
            if kind == "query" {
                let label = header_toks.get(3).map(String::as_str).unwrap_or("");
                while idx < lines.len() && !lines[idx].1.is_empty() && lines[idx].1 != "----" {
                    idx += 1;
                }
                if idx < lines.len() && lines[idx].1 == "----" {
                    idx += 1;
                }
                if idx < lines.len() && !lines[idx].1.is_empty() && !label.is_empty() {
                    let first = &lines[idx].1;
                    let hash = if let Some(rest) = first.split(" values hashing to ").nth(1) {
                        idx += 1;
                        while idx < lines.len() && !lines[idx].1.is_empty() {
                            idx += 1;
                        }
                        rest.trim().to_owned()
                    } else {
                        let mut expected = Vec::new();
                        while idx < lines.len() && !lines[idx].1.is_empty() {
                            expected.push(lines[idx].1.clone());
                            idx += 1;
                        }
                        md5_lines(&expected)
                    };
                    if check_label(&mut hashes, label, &hash) {
                        report_err(&mut n_err, start_line, &format!("labeled result [{label}] mismatch"));
                    }
                } else {
                    while idx < lines.len() && !lines[idx].1.is_empty() {
                        idx += 1;
                    }
                }
            } else {
                while idx < lines.len() && !lines[idx].1.is_empty() {
                    idx += 1;
                }
            }
            continue;
        }

        match kind {
            "statement" => {
                idx += 1;
                let mut sql = String::new();
                while idx < lines.len() && !lines[idx].1.is_empty() {
                    if !sql.is_empty() {
                        sql.push('\n');
                    }
                    sql.push_str(&lines[idx].1);
                    idx += 1;
                }
                let mode = header_toks.get(1).map(String::as_str).unwrap_or("");
                let res = conn.execute_batch(&sql);
                n_cmd += 1;
                match mode {
                    "ok" => {
                        if let Err(e) = res {
                            report_err(&mut n_err, start_line, &format!("statement error (expected ok): {e} | SQL: {sql}"));
                        }
                    }
                    "error" => {
                        if res.is_ok() {
                            report_err(&mut n_err, start_line, &format!("statement ok (expected error) | SQL: {sql}"));
                        }
                    }
                    _ => report_err(&mut n_err, start_line, &format!("invalid statement mode '{mode}'")),
                }
            }
            "query" => {
                let type_str = header_toks.get(1).map(String::as_str).unwrap_or("");
                let sort_mode = header_toks.get(2).map(String::as_str).unwrap_or("nosort");
                let label = header_toks.get(3).map(String::as_str).unwrap_or("");
                if type_str.is_empty() || !type_str.bytes().all(|b| matches!(b, b'T' | b'I' | b'R')) {
                    report_err(&mut n_err, start_line, &format!("invalid query type string '{type_str}'"));
                    idx += 1;
                    while idx < lines.len() && !lines[idx].1.is_empty() {
                        idx += 1;
                    }
                    continue;
                }
                idx += 1;
                let mut sql = String::new();
                while idx < lines.len() && !lines[idx].1.is_empty() && lines[idx].1 != "----" {
                    if !sql.is_empty() {
                        sql.push('\n');
                    }
                    sql.push_str(&lines[idx].1);
                    idx += 1;
                }
                if idx < lines.len() && lines[idx].1 == "----" {
                    idx += 1;
                }
                let mut expected_lines: Vec<(usize, String)> = Vec::new();
                while idx < lines.len() && !lines[idx].1.is_empty() {
                    expected_lines.push(lines[idx].clone());
                    idx += 1;
                }

                n_cmd += 1;
                let n_col = type_str.len();
                let mut results: Vec<String> = Vec::new();
                let query_res: std::result::Result<(), String> = (|| {
                    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
                    if stmt.column_count() != n_col {
                        return Err(format!(
                            "wrong number of result columns: expected {n_col} got {}",
                            stmt.column_count()
                        ));
                    }
                    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
                    loop {
                        match rows.next() {
                            Ok(Some(row)) => {
                                for (c_idx, &ty) in type_str.as_bytes().iter().enumerate() {
                                    let v = row.get_ref(c_idx).map_err(|e| e.to_string())?;
                                    results.push(format_value(&conn, v, ty)?);
                                }
                            }
                            Ok(None) => break,
                            // Match slt_sqlite.c: after prepare+column_count succeed, step errors
                            // (e.g. integer overflow in slt_lang_aggfunc.test:480) stop stepping
                            // cleanly when an empty result block is expected.
                            Err(_e) if expected_lines.is_empty() && results.is_empty() => break,
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    Ok(())
                })();
                if let Err(e) = query_res {
                    report_err(&mut n_err, start_line, &format!("query failed: {e} | SQL: {sql}"));
                    continue;
                }

                match sort_mode {
                    "" | "nosort" => {}
                    "rowsort" => {
                        let mut chunks: Vec<Vec<String>> = results.chunks_exact(n_col).map(|c| c.to_vec()).collect();
                        chunks.sort_by(|a, b| {
                            for (x, y) in a.iter().zip(b.iter()) {
                                let ord = cmp_bytes(x, y);
                                if ord != Ordering::Equal {
                                    return ord;
                                }
                            }
                            Ordering::Equal
                        });
                        results = chunks.into_iter().flatten().collect();
                    }
                    "valuesort" => {
                        results.sort_by(|a, b| cmp_bytes(a, b));
                    }
                    other => report_err(&mut n_err, start_line, &format!("unknown sort method '{other}'")),
                }

                let use_hash = hash_threshold > 0 && results.len() > hash_threshold;
                let hash_hex = if !label.is_empty() || use_hash {
                    md5_lines(&results)
                } else {
                    String::new()
                };
                if !label.is_empty() && check_label(&mut hashes, label, &hash_hex) {
                    report_err(&mut n_err, start_line, &format!("labeled result [{label}] does not agree with previous values"));
                }

                if use_hash {
                    let computed = format!("{} values hashing to {}", results.len(), hash_hex);
                    let got = expected_lines.first().map(|(_, s)| s.as_str()).unwrap_or("");
                    if expected_lines.len() != 1 || got != computed {
                        report_err(&mut n_err, start_line, &format!("wrong result hash: expected [{got}] got [{computed}]"));
                    }
                } else {
                    let min_len = results.len().min(expected_lines.len());
                    for k in 0..min_len {
                        if results[k] != expected_lines[k].1 {
                            report_err(
                                &mut n_err,
                                expected_lines[k].0,
                                &format!("wrong result - expected [{}] got [{}] | SQL: {sql}", expected_lines[k].1, results[k]),
                            );
                        }
                    }
                    if expected_lines.len() != results.len() {
                        report_err(
                            &mut n_err,
                            start_line,
                            &format!("row count mismatch - expected {} got {} | SQL: {sql}", expected_lines.len(), results.len()),
                        );
                    }
                }
            }
            "hash-threshold" => {
                hash_threshold = header_toks.get(1).and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
                idx += 1;
            }
            "halt" => break,
            other => {
                report_err(&mut n_err, start_line, &format!("unknown record type '{other}'"));
                break;
            }
        }
    }

    if integrity {
        match conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)) {
            Ok(s) if s == "ok" => {}
            Ok(s) => report_err(&mut n_err, 0, &format!("integrity_check failed: {s}")),
            Err(e) => report_err(&mut n_err, 0, &format!("integrity_check error: {e}")),
        }
    }
    drop(conn);
    let _ = fs::remove_file(&db_path);
    (n_err, n_cmd)
}

fn self_test_md5() {
    assert_eq!(md5_lines(&[]), "d41d8cd98f00b204e9800998ecf8427e");
    let mut m = Md5::new();
    m.update(b"abc");
    assert_eq!(m.finish_hex(), "900150983cd24fb0d6963f7d28e17f72");
    let mut m = Md5::new();
    m.update(b"message digest");
    assert_eq!(m.finish_hex(), "f96b697d7cb7938d525a2f31aaf161d0");
}

fn main() {
    self_test_md5();
    let args: Vec<String> = env::args().skip(1).collect();
    let mut opt = 0i32;
    let mut integrity = false;
    let mut verbose = false;
    let mut file: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--optimizer" => {
                i += 1;
                opt = args.get(i).and_then(|s| s.parse().ok()).unwrap_or_else(|| {
                    eprintln!("missing/invalid --optimizer value");
                    process::exit(2);
                });
            }
            "--integrity-check" => integrity = true,
            "--verbose" => verbose = true,
            arg if !arg.starts_with('-') => file = Some(arg.to_owned()),
            other => {
                eprintln!("unknown option: {other}");
                process::exit(2);
            }
        }
        i += 1;
    }
    let Some(script) = file else {
        eprintln!("usage: safe_slt_api --optimizer <0|-1> [--integrity-check] [--verbose] <file.test>");
        process::exit(2);
    };
    let (n_err, n_cmd) = run_file(Path::new(&script), opt, integrity, verbose);
    println!("{n_err} errors out of {n_cmd} tests in {script} [optimizer={opt}]");
    if n_err != 0 {
        process::exit(1);
    }
}
