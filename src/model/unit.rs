//! Units: a run of letters and digits with the delimiter that ends it.

use super::math::hash;

pub const MAX_UNIT: usize = 40;
/// Most candidates tried for one unit.
pub const MAX_CANDIDATES: usize = 14;
const MAX_DIGITS: usize = 18;

pub fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 128
}

/// 0: digit, 1: other hexadecimal digit, 2: rest of a word, 3: delimiter.
pub fn byte_class(c: u8) -> usize {
    match c {
        b'0'..=b'9' => 0,
        b'a'..=b'f' => 1,
        _ if is_word(c) => 2,
        _ => 3,
    }
}

/// Where the unit starting at `start` ends.
pub fn unit_end(text: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < text.len() && end - start < MAX_UNIT {
        end += 1;
        if !is_word(text[end - 1]) {
            break;
        }
    }
    end
}

pub fn unit_hash(unit: &[u8]) -> u32 {
    unit.iter().fold(0, |k, &c| hash(k, c as u32 + 1))
}

/// Value and width of a unit that consists of digits and a delimiter.
pub fn parse_number(unit: &[u8]) -> Option<(i64, u8)> {
    let (&delimiter, digits) = unit.split_last()?;
    let valid = (1..=MAX_DIGITS).contains(&digits.len()) && !is_word(delimiter);
    if !valid || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = digits.iter().fold(0, |v, &c| v * 10 + (c - b'0') as i64);
    Some((value, digits.len() as u8))
}

pub fn digit_count(value: i64) -> u8 {
    if value <= 0 {
        1
    } else {
        value.ilog10() as u8 + 1
    }
}

/// A short unit as written: digits or other text, and a delimiter.
#[derive(Clone, Copy, Default)]
pub struct ShortText {
    bytes: [u8; 24],
    pub len: usize,
}

impl ShortText {
    /// `None` if it does not fit.
    pub fn new(body: &[u8], delimiter: u8) -> Option<Self> {
        let mut text = ShortText { bytes: [0; 24], len: body.len() + 1 };
        text.bytes.get_mut(..body.len())?.copy_from_slice(body);
        *text.bytes.get_mut(body.len())? = delimiter;
        Some(text)
    }

    /// `value` >= 0 with at least `width` digits.
    pub fn number(value: i64, width: u8, delimiter: u8) -> Self {
        let width = digit_count(value).max(width) as usize;
        let mut text = ShortText { bytes: [0; 24], len: width + 1 };
        let mut rest = value;
        for c in text.bytes[..width].iter_mut().rev() {
            *c = b'0' + (rest % 10) as u8;
            rest /= 10;
        }
        text.bytes[width] = delimiter;
        text
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}
