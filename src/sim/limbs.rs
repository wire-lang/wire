//! Arithmetic on little-endian limb slices. A `width`-bit value takes
//! `words(width)` limbs, and its bits above `width` are zero.

use std::cmp::Ordering;

use smallvec::SmallVec;

use crate::ir::ShiftKind;

/// The number of limbs a `width`-bit value takes.
pub fn words(width: u32) -> usize {
    width.div_ceil(64) as usize
}

/// The bits of the top limb that a `width`-bit value uses.
pub fn top_mask(width: u32) -> u64 {
    u64::MAX >> ((64 - width % 64) % 64)
}

/// Clears the bits above `width`.
pub fn normalize(value: &mut [u64], width: u32) {
    if let Some(top) = value.last_mut() {
        *top &= top_mask(width);
    }
}

/// Sets every bit of a `width`-bit value.
pub fn fill(value: &mut [u64], width: u32) {
    value.fill(u64::MAX);
    normalize(value, width);
}

pub fn is_zero(value: &[u64]) -> bool {
    value.iter().all(|&word| word == 0)
}

pub fn bit(value: &[u64], index: u32) -> bool {
    (value[(index / 64) as usize] >> (index % 64)) & 1 == 1
}

/// The value as an integer, or `None` if it doesn't fit in a `u64`.
pub fn to_u64(value: &[u64]) -> Option<u64> {
    is_zero(&value[1..]).then_some(value[0])
}

/// Whether every bit of a `width`-bit value is set.
pub fn is_ones(value: &[u64], width: u32) -> bool {
    let (top, rest) = value.split_last().expect("width is at least 1");
    rest.iter().all(|&word| word == u64::MAX) && *top == top_mask(width)
}

/// `a + b` modulo 2^width.
pub fn add(dst: &mut [u64], a: &[u64], b: &[u64], width: u32) {
    let mut carry = false;
    for ((word, &x), &y) in dst.iter_mut().zip(a).zip(b) {
        let (sum, first) = x.overflowing_add(y);
        let (sum, second) = sum.overflowing_add(u64::from(carry));
        *word = sum;
        carry = first || second;
    }
    normalize(dst, width);
}

/// `a - b` modulo 2^width.
pub fn sub(dst: &mut [u64], a: &[u64], b: &[u64], width: u32) {
    let mut borrow = false;
    for ((word, &x), &y) in dst.iter_mut().zip(a).zip(b) {
        let (difference, first) = x.overflowing_sub(y);
        let (difference, second) = difference.overflowing_sub(u64::from(borrow));
        *word = difference;
        borrow = first || second;
    }
    normalize(dst, width);
}

/// `a * b` modulo 2^width: schoolbook multiplication, keeping only the low limbs.
pub fn mul(dst: &mut [u64], a: &[u64], b: &[u64], width: u32) {
    let count = dst.len();
    dst.fill(0);
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u128;
        for (j, &y) in b.iter().enumerate().take(count - i) {
            let product = u128::from(x) * u128::from(y) + u128::from(dst[i + j]) + carry;
            dst[i + j] = product as u64;
            carry = product >> 64;
        }
    }
    normalize(dst, width);
}

pub fn lt_unsigned(a: &[u64], b: &[u64]) -> bool {
    a.iter().rev().cmp(b.iter().rev()) == Ordering::Less
}

/// Two's complement values with the same sign order like unsigned ones.
pub fn lt_signed(a: &[u64], b: &[u64], width: u32) -> bool {
    match (bit(a, width - 1), bit(b, width - 1)) {
        (true, false) => true,
        (false, true) => false,
        _ => lt_unsigned(a, b),
    }
}

/// Bits `lo .. lo + width` of `src` into `dst`. Bits past the end of `src` read as zero.
pub fn slice(dst: &mut [u64], src: &[u64], lo: u32, width: u32) {
    let shift = (lo / 64) as usize;
    let offset = lo % 64;
    for (index, word) in dst.iter_mut().enumerate() {
        let low = src.get(index + shift).copied().unwrap_or(0);
        let high = src.get(index + shift + 1).copied().unwrap_or(0);
        *word = if offset == 0 {
            low
        } else {
            (low >> offset) | (high << (64 - offset))
        };
    }
    normalize(dst, width);
}

/// Zero- or sign-extends `src`, `from` bits wide, into `dst`, `to` bits wide.
pub fn extend(dst: &mut [u64], src: &[u64], from: u32, to: u32, signed: bool) {
    let count = src.len();
    dst[..count].copy_from_slice(src);
    dst[count..].fill(0);
    if signed && bit(src, from - 1) {
        if !from.is_multiple_of(64) {
            dst[(from / 64) as usize] |= u64::MAX << (from % 64);
        }
        dst[count..].fill(u64::MAX);
    }
    normalize(dst, to);
}

/// `src` shifted by `amount`, or by at least the width for `None`. Bits
/// shifted in are 0, except that an arithmetic right shift copies the sign bit.
pub fn shift(kind: ShiftKind, dst: &mut [u64], src: &[u64], amount: Option<u64>, width: u32) {
    let amount = amount
        .filter(|&amount| amount < u64::from(width))
        .map(|amount| amount as u32);
    match (kind, amount) {
        (ShiftKind::Left, Some(amount)) => shl(dst, src, amount, width),
        (ShiftKind::RightLogical, Some(amount)) => slice(dst, src, amount, width),
        (ShiftKind::RightArithmetic, Some(amount)) => ashr(dst, src, amount, width),
        (ShiftKind::RightArithmetic, None) => ashr(dst, src, width - 1, width),
        (_, None) => dst.fill(0),
    }
}

/// `src << amount` for `amount < width`.
fn shl(dst: &mut [u64], src: &[u64], amount: u32, width: u32) {
    let shift = (amount / 64) as usize;
    let offset = amount % 64;
    for (index, word) in dst.iter_mut().enumerate() {
        *word = if index < shift {
            0
        } else {
            let low = src[index - shift];
            let lower = if index > shift {
                src[index - shift - 1]
            } else {
                0
            };
            if offset == 0 {
                low
            } else {
                (low << offset) | (lower >> (64 - offset))
            }
        };
    }
    normalize(dst, width);
}

/// The arithmetic right shift of `src` for `amount < width`: the logical
/// shift, with the top `amount` bits set if the sign bit is.
fn ashr(dst: &mut [u64], src: &[u64], amount: u32, width: u32) {
    slice(dst, src, amount, width);
    if !bit(src, width - 1) {
        return;
    }
    let from = width - amount;
    let first = (from / 64) as usize;
    let rest = if from.is_multiple_of(64) {
        first
    } else {
        dst[first] |= u64::MAX << (from % 64);
        first + 1
    };
    dst[rest..].fill(u64::MAX);
    normalize(dst, width);
}

/// `high` above `low`, which is `low_width` bits wide.
pub fn concat(dst: &mut [u64], high: &[u64], low: &[u64], low_width: u32) {
    dst.fill(0);
    dst[..low.len()].copy_from_slice(low);
    let shift = (low_width / 64) as usize;
    let offset = low_width % 64;
    for (index, &word) in high.iter().enumerate() {
        dst[index + shift] |= word << offset;
        if offset != 0 && index + shift + 1 < dst.len() {
            dst[index + shift + 1] |= word >> (64 - offset);
        }
    }
}

/// `src`, `from` bits wide, as many times as fill `dst`, `to` bits wide.
pub fn repeat(dst: &mut [u64], src: &[u64], from: u32, to: u32) {
    dst.fill(0);
    for lo in (0..to).step_by(from as usize) {
        let shift = (lo / 64) as usize;
        let offset = lo % 64;
        for (index, &word) in src.iter().enumerate() {
            dst[index + shift] |= word << offset;
            if offset != 0 && index + shift + 1 < dst.len() {
                dst[index + shift + 1] |= word >> (64 - offset);
            }
        }
    }
}

/// The bits of `src` in the opposite order: the limbs mirrored, then the
/// padding above `width`, now at the bottom, dropped.
pub fn reverse(dst: &mut [u64], src: &[u64], width: u32) {
    let padded = src.len() as u32 * 64;
    let mirrored: SmallVec<[u64; 4]> = src.iter().rev().map(|word| word.reverse_bits()).collect();
    slice(dst, &mirrored, padded - width, width);
}
