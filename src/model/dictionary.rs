//! Beginnings of longer units: where one starting like this was written last.

use super::math::{hash, slot_of};

const BITS: u32 = 21;

/// How steadily the same byte followed: 0 just changed, 1 new, 2 and 3 confirmed.
type Steadiness = usize;

pub struct Dictionary {
    /// Position, and the key with the steadiness in its last two bits.
    entries: Vec<(u32, u32)>,
}

impl Dictionary {
    pub fn new() -> Self {
        Dictionary { entries: vec![(0, 0); 1 << BITS] }
    }

    /// Position (0: none) and steadiness.
    #[inline]
    pub fn get(&self, key: u32) -> (usize, Steadiness) {
        let (position, check) = self.entries[slot_of(key, BITS)];
        if position > 0 && (check ^ key) >> 2 == 0 {
            (position as usize, (check & 3) as usize)
        } else {
            (0, 0)
        }
    }

    #[inline]
    pub fn put(&mut self, key: u32, position: usize, steadiness: Steadiness) {
        self.entries[slot_of(key, BITS)] = (position as u32, key & !3 | steadiness as u32);
    }

    /// Learns every beginning of the unit at `position`.
    pub fn learn(&mut self, text: &[u8], position: usize, len: usize) {
        let mut key = 0;
        for n in 1..=len {
            key = hash(key, text[position + n - 1] as u32);
            let (earlier, steadiness) = self.get(key);
            let steadiness = if earlier == 0 {
                1
            } else if n == len || text[earlier + n] == text[position + n] {
                (steadiness + 1).min(3)
            } else {
                0
            };
            self.put(key, position, steadiness);
        }
    }
}

/// Key for the latest identifier of a given length and delimiter.
pub fn identifier_key(len: usize, delimiter: u8) -> u32 {
    hash(hash((len as u32) << 8 | delimiter as u32, 0x5A5A5), 77)
}
