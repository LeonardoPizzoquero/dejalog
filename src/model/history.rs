//! For every context, the latest different units seen in it and which candidates were right there.

use super::math::slot_of;

const RECENT: usize = 6;

#[derive(Clone, Copy, Default)]
pub struct PlaceHistory {
    key: u32,
    /// Ranks of the candidates that were right, four bits each.
    pub outcomes: u32,
    /// The latest different units: position (0: none) and hash of the text.
    pub recent: [(u32, u32); RECENT],
}

impl PlaceHistory {
    /// Moves a unit to the front, dropping the oldest one if it is new.
    pub fn push(&mut self, position: usize, hash: u32, rank: u32) {
        let k = self.recent.iter().position(|r| r.0 == 0 || r.1 == hash).unwrap_or(RECENT - 1);
        self.recent.copy_within(0..k, 1);
        self.recent[0] = (position as u32, hash);
        self.outcomes = self.outcomes << 4 | rank;
    }
}

pub struct PlaceTable {
    pub rows: Vec<PlaceHistory>,
    bits: u32,
}

impl PlaceTable {
    pub fn new(bits: u32) -> Self {
        PlaceTable { rows: vec![PlaceHistory::default(); 1 << bits], bits }
    }

    /// Row of a key; whatever else was there is forgotten.
    pub fn at(&mut self, key: u32) -> usize {
        let i = slot_of(key, self.bits);
        if self.rows[i].key != key {
            self.rows[i] = PlaceHistory { key, ..Default::default() };
        }
        i
    }
}
