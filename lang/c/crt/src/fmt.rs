#![forbid(unsafe_code)]

//! printf's formats and strtod's numbers, as glibc writes and reads them.

use super::{Core, Memory, Ptr, M};

/// Formats like printf: `fmt` a C string, the arguments read in order from
/// the variadic area at `*args` (8 bytes each), which advances.
pub fn format(mem: &mut [u8], m: &mut Core, fmt: Ptr, args: &mut Ptr) -> Vec<u8> {
    let m = &mut M { mem, core: m };
    let f = m.cstr(fmt).to_vec();
    let mut out = Vec::new();
    let mut i = 0;
    let mut next = |m: &mut M| -> u64 {
        let v = m.ld::<u64>(*args);
        *args = args.add(8);
        v
    };
    while i < f.len() {
        let c = f[i];
        if c != b'%' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let (mut left, mut plus, mut space, mut alt, mut zero) = (false, false, false, false, false);
        while i < f.len() {
            match f[i] {
                b'-' => left = true,
                b'+' => plus = true,
                b' ' => space = true,
                b'#' => alt = true,
                b'0' => zero = true,
                b'\'' => {}
                _ => break,
            }
            i += 1;
        }
        let mut width: Option<usize> = None;
        if i < f.len() && f[i] == b'*' {
            let w = next(m) as i32;
            if w < 0 {
                left = true;
            }
            width = Some(w.unsigned_abs() as usize);
            i += 1;
        } else {
            while i < f.len() && f[i].is_ascii_digit() {
                width = Some(width.unwrap_or(0) * 10 + (f[i] - b'0') as usize);
                i += 1;
            }
        }
        let mut prec: Option<usize> = None;
        if i < f.len() && f[i] == b'.' {
            i += 1;
            if i < f.len() && f[i] == b'*' {
                let p = next(m) as i32;
                prec = if p < 0 { None } else { Some(p as usize) };
                i += 1;
            } else {
                let mut p = 0;
                while i < f.len() && f[i].is_ascii_digit() {
                    p = p * 10 + (f[i] - b'0') as usize;
                    i += 1;
                }
                prec = Some(p);
            }
        }
        let mut len = 0; // 0 int, 1 char(hh), 2 short(h), 8 long/longlong/size/ptrdiff
        while i < f.len() {
            match f[i] {
                b'h' => len = if len == 2 { 1 } else { 2 },
                b'l' | b'z' | b'j' | b't' | b'q' => len = 8,
                b'L' => len = 16,
                _ => break,
            }
            i += 1;
        }
        if i >= f.len() {
            break;
        }
        let conv = f[i];
        i += 1;
        let mut body: Vec<u8>;
        let mut sign: &[u8] = b"";
        let mut numeric = true;
        match conv {
            b'd' | b'i' => {
                let raw = next(m);
                let v: i64 = match len {
                    1 => raw as i8 as i64,
                    2 => raw as i16 as i64,
                    8 | 16 => raw as i64,
                    _ => raw as i32 as i64,
                };
                sign = if v < 0 { b"-" } else if plus { b"+" } else if space { b" " } else { b"" };
                body = digits(v.unsigned_abs(), 10, false, prec);
            }
            b'u' | b'x' | b'X' | b'o' => {
                let raw = next(m);
                let v: u64 = match len {
                    1 => raw as u8 as u64,
                    2 => raw as u16 as u64,
                    8 | 16 => raw,
                    _ => raw as u32 as u64,
                };
                let base = match conv {
                    b'u' => 10,
                    b'o' => 8,
                    _ => 16,
                };
                body = digits(v, base, conv == b'X', prec);
                if alt && conv == b'o' && body.first() != Some(&b'0') {
                    body.insert(0, b'0');
                }
                if alt && v != 0 && conv != b'o' && conv != b'u' {
                    sign = if conv == b'x' { b"0x" } else { b"0X" };
                }
            }
            b'c' => {
                body = vec![next(m) as u8];
                numeric = false;
            }
            b's' => {
                let p = Ptr(next(m));
                body = if p.is_null() {
                    if prec.map_or(true, |n| n >= 6) { b"(null)".to_vec() } else { Vec::new() }
                } else {
                    let r = m.rest(p);
                    let lim = prec.unwrap_or(usize::MAX);
                    let mut v = Vec::new();
                    for &c in r {
                        if c == 0 || v.len() == lim {
                            break;
                        }
                        v.push(c);
                    }
                    v
                };
                numeric = false;
            }
            b'p' => {
                let v = next(m);
                if v == 0 {
                    body = b"(nil)".to_vec();
                    numeric = false;
                } else {
                    body = digits(v, 16, false, prec);
                    sign = b"0x";
                }
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
                let v = f64::from_bits(next(m));
                let (s, b) = float(v, conv, prec.unwrap_or(6), alt, plus, space);
                sign = s;
                body = b;
                if !v.is_finite() {
                    zero = false;
                }
            }
            b'n' => {
                let p = Ptr(next(m));
                let n = out.len() as i64;
                match len {
                    1 => m.st(p, n as i8),
                    2 => m.st(p, n as i16),
                    8 => m.st(p, n),
                    _ => m.st(p, n as i32),
                }
                continue;
            }
            b'%' => {
                out.push(b'%');
                continue;
            }
            _ => {
                out.push(b'%');
                out.push(conv);
                continue;
            }
        }
        let w = width.unwrap_or(0);
        let n = sign.len() + body.len();
        let int_prec = matches!(conv, b'd' | b'i' | b'u' | b'x' | b'X' | b'o') && prec.is_some();
        if n >= w {
            out.extend_from_slice(sign);
            out.extend_from_slice(&body);
        } else if left {
            out.extend_from_slice(sign);
            out.extend_from_slice(&body);
            out.resize(out.len() + w - n, b' ');
        } else if zero && numeric && !int_prec {
            out.extend_from_slice(sign);
            out.resize(out.len() + w - n, b'0');
            out.extend_from_slice(&body);
        } else {
            out.resize(out.len() + w - n, b' ');
            out.extend_from_slice(sign);
            out.extend_from_slice(&body);
        }
    }
    out
}

fn digits(mut v: u64, base: u64, upper: bool, prec: Option<usize>) -> Vec<u8> {
    let set: &[u8] = if upper { b"0123456789ABCDEF" } else { b"0123456789abcdef" };
    let mut d = Vec::new();
    while v > 0 {
        d.push(set[(v % base) as usize]);
        v /= base;
    }
    let min = prec.unwrap_or(1);
    while d.len() < min {
        d.push(b'0');
    }
    d.reverse();
    d
}

/// A float as printf writes it: (sign, digits).
fn float(v: f64, conv: u8, prec: usize, alt: bool, plus: bool, space: bool) -> (&'static [u8], Vec<u8>) {
    let upper = conv.is_ascii_uppercase();
    let neg = v.is_sign_negative();
    let sign: &'static [u8] = if neg { b"-" } else if plus { b"+" } else if space { b" " } else { b"" };
    let a = v.abs();
    if a.is_nan() || a.is_infinite() {
        let s = if a.is_nan() { "nan" } else { "inf" };
        let s = if upper { s.to_uppercase() } else { s.to_string() };
        return (sign, s.into_bytes());
    }
    let body = match conv | 0x20 {
        b'f' => fixed(a, prec, alt),
        b'e' => expo(a, prec, alt, upper),
        b'g' => {
            let p = if prec == 0 { 1 } else { prec };
            let x = exponent(a, p - 1);
            let mut s = if (x as i64) < p as i64 && x >= -4 {
                fixed(a, (p as i64 - 1 - x as i64) as usize, alt)
            } else {
                expo(a, p - 1, alt, upper)
            };
            if !alt {
                s = strip_zeros(s);
            }
            s
        }
        _ => hexfloat(a, upper),
    };
    (sign, body)
}

fn fixed(a: f64, prec: usize, alt: bool) -> Vec<u8> {
    let mut s = format!("{a:.prec$}").into_bytes();
    if alt && prec == 0 {
        s.push(b'.');
    }
    s
}

/// The decimal exponent of a in %e with `prec` digits after the point.
fn exponent(a: f64, prec: usize) -> i32 {
    let s = format!("{a:.prec$e}");
    s[s.find('e').unwrap() + 1..].parse().unwrap()
}

fn expo(a: f64, prec: usize, alt: bool, upper: bool) -> Vec<u8> {
    let s = format!("{a:.prec$e}");
    let (mant, exp) = s.split_at(s.find('e').unwrap());
    let x: i32 = exp[1..].parse().unwrap();
    let mut out = mant.as_bytes().to_vec();
    if alt && prec == 0 {
        out.push(b'.');
    }
    out.push(if upper { b'E' } else { b'e' });
    out.push(if x < 0 { b'-' } else { b'+' });
    let xs = x.unsigned_abs().to_string();
    if xs.len() < 2 {
        out.push(b'0');
    }
    out.extend_from_slice(xs.as_bytes());
    out
}

fn strip_zeros(s: Vec<u8>) -> Vec<u8> {
    let e = s.iter().position(|&c| c == b'e' || c == b'E').unwrap_or(s.len());
    let (mant, exp) = s.split_at(e);
    if !mant.contains(&b'.') {
        return s;
    }
    let mut m = mant.to_vec();
    while m.last() == Some(&b'0') {
        m.pop();
    }
    if m.last() == Some(&b'.') {
        m.pop();
    }
    m.extend_from_slice(exp);
    m
}

fn hexfloat(a: f64, upper: bool) -> Vec<u8> {
    let bits = a.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i64;
    let mant = bits & ((1u64 << 52) - 1);
    let (lead, e) = if exp == 0 { (0, if mant == 0 { 0 } else { -1022 }) } else { (1, exp - 1023) };
    let mut h = format!("{mant:013x}");
    while h.ends_with('0') {
        h.pop();
    }
    let s = if h.is_empty() { format!("0x{lead}p{e:+}") } else { format!("0x{lead}.{h}p{e:+}") };
    if upper { s.to_uppercase().into_bytes() } else { s.into_bytes() }
}

/// strtod: the value and the number of bytes it used (0: no number).
pub fn parse_double(b: &[u8]) -> (f64, usize) {
    let mut i = 0;
    while i < b.len() && matches!(b[i], 9..=13 | 32) {
        i += 1;
    }
    let start = i;
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let rest = &b[i..];
    let low: Vec<u8> = rest.iter().take(8).map(|c| c.to_ascii_lowercase()).collect();
    let sgn = |v: f64| if neg { -v } else { v };
    if low.starts_with(b"infinity") {
        return (sgn(f64::INFINITY), i + 8);
    }
    if low.starts_with(b"inf") {
        return (sgn(f64::INFINITY), i + 3);
    }
    if low.starts_with(b"nan") {
        return (sgn(f64::NAN), i + 3);
    }
    if low.starts_with(b"0x") {
        if let Some((v, n)) = parse_hex(&rest[2..]) {
            return (sgn(v), i + 2 + n);
        }
        return (sgn(0.0), i + 1);
    }
    let mut j = 0;
    let mut digits = 0;
    while j < rest.len() && rest[j].is_ascii_digit() {
        j += 1;
        digits += 1;
    }
    if j < rest.len() && rest[j] == b'.' {
        j += 1;
        while j < rest.len() && rest[j].is_ascii_digit() {
            j += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return (0.0, 0);
    }
    if j < rest.len() && (rest[j] | 32) == b'e' {
        let mut k = j + 1;
        if k < rest.len() && (rest[k] == b'+' || rest[k] == b'-') {
            k += 1;
        }
        if k < rest.len() && rest[k].is_ascii_digit() {
            while k < rest.len() && rest[k].is_ascii_digit() {
                k += 1;
            }
            j = k;
        }
    }
    let text = std::str::from_utf8(&rest[..j]).unwrap();
    let text = if text.starts_with('.') { format!("0{text}") } else { text.to_string() };
    let text = if text.ends_with('.') { format!("{text}0") } else { text };
    let v: f64 = text.replace(".e", ".0e").replace(".E", ".0E").parse().unwrap_or(0.0);
    let _ = start;
    (sgn(v), i + j)
}

fn parse_hex(b: &[u8]) -> Option<(f64, usize)> {
    let mut j = 0;
    let mut mant: u128 = 0;
    let mut exp: i64 = 0;
    let mut any = false;
    let mut point = false;
    while j < b.len() {
        let c = b[j];
        if c == b'.' && !point {
            point = true;
        } else if let Some(d) = (c as char).to_digit(16) {
            any = true;
            if mant < (1u128 << 112) {
                mant = mant * 16 + d as u128;
                if point {
                    exp -= 4;
                }
            } else if !point {
                exp += 4;
            }
        } else {
            break;
        }
        j += 1;
    }
    if !any {
        return None;
    }
    if j < b.len() && (b[j] | 32) == b'p' {
        let mut k = j + 1;
        let mut en = false;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            en = b[k] == b'-';
            k += 1;
        }
        let ds = k;
        let mut e: i64 = 0;
        while k < b.len() && b[k].is_ascii_digit() {
            e = (e * 10 + (b[k] - b'0') as i64).min(100000);
            k += 1;
        }
        if k > ds {
            exp += if en { -e } else { e };
            j = k;
        }
    }
    // mant * 2^exp, rounded once
    let v = (mant as f64) * 2f64.powi(exp.clamp(-2000, 2000) as i32);
    Some((v, j))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Core, Va};

    fn pf(fmt: &str, args: &[Va]) -> String {
        let (mut mem_, mut core_) = Core::new(&[], 0);
        let m = &mut M { mem: &mut mem_, core: &mut core_ };
        let f = m.new_cstr(fmt.as_bytes());
        let mut a = m.va(args);
        String::from_utf8(format(m.mem, m.core, f, &mut a)).unwrap()
    }

    #[test]
    fn formats() {
        assert_eq!(pf("%d|%5d|%-5d|%05d|%+d", &[Va::I(-3), Va::I(42), Va::I(7), Va::I(-12), Va::I(5)]), "-3|   42|7    |-0012|+5");
        assert_eq!(pf("%x %X %#x %o %lu", &[Va::I(255), Va::I(255), Va::I(255), Va::I(8), Va::U(u64::MAX)]), "ff FF 0xff 10 18446744073709551615");
        assert_eq!(pf("%.3f %e %g %g %g", &[Va::F(3.14159), Va::F(12345.678), Va::F(0.0001), Va::F(1e20), Va::F(100.0)]), "3.142 1.234568e+04 0.0001 1e+20 100");
        assert_eq!(pf("%.15g %.17g %g", &[Va::F(0.1), Va::F(0.1), Va::F(-0.0)]), "0.1 0.10000000000000001 -0");
        assert_eq!(pf("%s|%.2s|%5s|%p", &[Va::P(Ptr::NULL), Va::P(Ptr::NULL), Va::P(Ptr::NULL), Va::P(Ptr::NULL)]), "(null)||(null)|(nil)");
        assert_eq!(pf("%5.1f|%-8.3e|%c%%", &[Va::F(2.25), Va::F(-0.5), Va::I(65)]), "  2.2|-5.000e-01|A%");
    }

    #[test]
    fn strtod() {
        assert_eq!(parse_double(b"  1.5e3x"), (1500.0, 7));
        assert_eq!(parse_double(b"-.5"), (-0.5, 3));
        assert_eq!(parse_double(b"0x1.8p1"), (3.0, 7));
        assert_eq!(parse_double(b"abc"), (0.0, 0));
        assert_eq!(parse_double(b"1e"), (1.0, 1));
    }
}
