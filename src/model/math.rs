//! Hashing and fast approximations. Only basic IEEE operations, so every machine gets the same bits.

use std::f32::consts::{LN_2, LOG2_E};

#[inline]
pub fn hash(a: u32, b: u32) -> u32 {
    let x = (a ^ b.wrapping_mul(0x9E37_79B1)).wrapping_mul(0x85EB_CA77);
    x ^ (x >> 15)
}

/// Place of a key in a table of 2^`bits` entries.
#[inline(always)]
pub fn slot_of(key: u32, bits: u32) -> usize {
    (key.wrapping_mul(0x9E37_79B1) >> (32 - bits)) as usize
}

/// Base 2 logarithm, good to about 4 digits.
#[inline(always)]
pub fn log2(x: f32) -> f32 {
    let bits = x.to_bits();
    let m = f32::from_bits(bits & 0x7F_FFFF | 0x3F00_0000);
    bits as i32 as f32 * 1.192_092_9e-7 - 124.225_52 - 1.498_030_3 * m - 1.725_88 / (0.352_088_72 + m)
}

/// Probability to log odds.
#[inline(always)]
pub fn stretch(p: f32) -> f32 {
    log2(p / (1.0 - p)) * LN_2
}

/// Log odds to probability.
#[inline(always)]
pub fn squash(x: f32) -> f32 {
    let t = -x.clamp(-15.0, 15.0) * LOG2_E;
    let z = t - ((t + 32.0) as i32 as f32 - 32.0);
    let e = (t + 121.274055 + 27.728_024 / (4.842_525_5 - z) - 1.490_129_1 * z) * 8_388_608.0;
    1.0 / (1.0 + f32::from_bits(e as u32))
}
