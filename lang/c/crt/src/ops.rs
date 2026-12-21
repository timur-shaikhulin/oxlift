#![forbid(unsafe_code)]

//! C arithmetic whose result native x86-64 code defines but Rust's `as`
//! does not match: float to integer conversions (cvttsd2si gives the
//! "integer indefinite", the minimum, for NaN and out of range; narrower
//! types go through i32, as clang -O0 does).

macro_rules! to_int {
    ($($f:ident, $src:ident => $dst:ident via $mid:ident, $lo:expr, $hi:expr);* $(;)?) => {$(
        pub fn $f(x: $src) -> $dst {
            let v: $mid = if x.is_nan() || !(x >= $lo && x < $hi) { <$mid>::MIN } else { x as $mid };
            v as $dst
        }
    )*};
}

to_int! {
    f64_to_i32, f64 => i32 via i32, -2147483648.0, 2147483648.0;
    f64_to_i16, f64 => i16 via i32, -2147483648.0, 2147483648.0;
    f64_to_i8, f64 => i8 via i32, -2147483648.0, 2147483648.0;
    f64_to_u16, f64 => u16 via i32, -2147483648.0, 2147483648.0;
    f64_to_u8, f64 => u8 via i32, -2147483648.0, 2147483648.0;
    f64_to_i64, f64 => i64 via i64, -9223372036854775808.0, 9223372036854775808.0;
    f64_to_u32, f64 => u32 via i64, -9223372036854775808.0, 9223372036854775808.0;
    f32_to_i32, f32 => i32 via i32, -2147483648.0, 2147483648.0;
    f32_to_i16, f32 => i16 via i32, -2147483648.0, 2147483648.0;
    f32_to_i8, f32 => i8 via i32, -2147483648.0, 2147483648.0;
    f32_to_u16, f32 => u16 via i32, -2147483648.0, 2147483648.0;
    f32_to_u8, f32 => u8 via i32, -2147483648.0, 2147483648.0;
    f32_to_i64, f32 => i64 via i64, -9223372036854775808.0, 9223372036854775808.0;
    f32_to_u32, f32 => u32 via i64, -9223372036854775808.0, 9223372036854775808.0;
}

/// clang's u64 conversion (x86-64, -O0): a = cvtt(x), b = cvtt(x - 2^63),
/// a | (b & (a >> 63)): below 2^63 the conversion itself, at and above it
/// x - 2^63 with the top bit set, NaN and infinity 2^63.
pub fn f64_to_u64(x: f64) -> u64 {
    let a = f64_to_i64(x);
    let b = f64_to_i64(x - 9223372036854775808.0);
    (a | (b & (a >> 63))) as u64
}

pub fn f32_to_u64(x: f32) -> u64 {
    let a = f32_to_i64(x);
    let b = f32_to_i64(x - 9223372036854775808.0);    // (subss: in float)
    (a | (b & (a >> 63))) as u64
}

/// The class of a value as a bit number of LLVM's FPClassTest (what C's
/// isnormal, fpclassify, signbit-like tests compile to): 0 sNaN, 1 qNaN,
/// 2 -inf, 3 -normal, 4 -subnormal, 5 -0, 6 +0, 7 +subnormal, 8 +normal,
/// 9 +inf.
pub trait FpClass: Copy {
    fn fp_class(self) -> u32;
}

fn ieee_class(neg: bool, exp_all_ones: bool, exp_zero: bool, frac_zero: bool, quiet: bool) -> u32 {
    if exp_all_ones {
        if frac_zero { if neg { 2 } else { 9 } } else if quiet { 1 } else { 0 }
    } else if exp_zero {
        if frac_zero { if neg { 5 } else { 6 } } else if neg { 4 } else { 7 }
    } else if neg {
        3
    } else {
        8
    }
}

impl FpClass for f64 {
    fn fp_class(self) -> u32 {
        let b = self.to_bits();
        let exp = (b >> 52) & 0x7ff;
        let frac = b & ((1 << 52) - 1);
        ieee_class(b >> 63 != 0, exp == 0x7ff, exp == 0, frac == 0, frac >> 51 != 0)
    }
}

impl FpClass for f32 {
    fn fp_class(self) -> u32 {
        let b = self.to_bits();
        let exp = (b >> 23) & 0xff;
        let frac = b & ((1 << 23) - 1);
        ieee_class(b >> 31 != 0, exp == 0xff, exp == 0, frac == 0, frac >> 22 != 0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fp_classes() {
        use super::FpClass;
        let all = [(f64::from_bits(0x7ff0_0000_0000_0001), 0), (f64::NAN, 1), (f64::NEG_INFINITY, 2), (-1.5, 3),
                   (-5e-324, 4), (-0.0, 5), (0.0, 6), (5e-324, 7), (1.5, 8), (f64::INFINITY, 9)];
        for (x, c) in all {
            assert_eq!(x.fp_class(), c, "{x:?}");
        }
        assert_eq!(f32::NAN.fp_class(), 1);
        assert_eq!((-0.0f32).fp_class(), 5);
        assert_eq!(f32::MIN_POSITIVE.fp_class(), 8);
        assert_eq!((f32::MIN_POSITIVE / 2.0).fp_class(), 7);
    }

    #[test]
    fn x86_conversions() {
        assert_eq!(super::f64_to_i32(1e10), i32::MIN);
        assert_eq!(super::f64_to_i32(f64::NAN), i32::MIN);
        assert_eq!(super::f64_to_i64(-3.9), -3);
        assert_eq!(super::f64_to_u64(1.5e19), 15000000000000000000);
        // as the C build (clang -O0 on x86-64) gives them
        assert_eq!(super::f64_to_u64(f64::NAN), 1 << 63);
        assert_eq!(super::f64_to_u64(f64::INFINITY), 1 << 63);
        assert_eq!(super::f64_to_u64(-1.0), u64::MAX);
        assert_eq!(super::f64_to_u64(1e19), 10000000000000000000);
        assert_eq!(super::f32_to_u64(f32::NAN), 1 << 63);
        assert_eq!(super::f32_to_u64(1e19), 9999999980506447872);
        assert_eq!(super::f64_to_u8(300.0), 44);
    }
}
