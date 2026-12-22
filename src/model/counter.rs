//! Counters that estimate how likely "yes" is, and how far they can be trusted.

use super::math::{squash, stretch};

/// Probabilities take the upper 22 bits of a counter.
pub const MAX_PROBABILITY: i32 = (1 << 22) - 1;
/// A counter that says one half and was never used.
pub const UNKNOWN: u32 = 1 << 31;

/// The probability moves towards the outcome, less so the more is known.
#[inline(always)]
fn moved(counter: u32, count: u32, value: bool) -> u32 {
    let p = (counter >> 10) as i32;
    let (target, rounding) = if value { (MAX_PROBABILITY, 0.5f32) } else { (0, -0.5f32) };
    let step = (target - p) as f32 / (count as i32 as f32 + 1.5) + rounding;
    (p + step as i32).clamp(0, MAX_PROBABILITY) as u32
}

/// Plain counters: 22 bits of probability, 10 of count.
#[inline]
pub fn update_counter(counter: &mut u32, value: bool, limit: u32) {
    let count = *counter & 1023;
    *counter = moved(*counter, count, value) << 10 | (count + 1).min(limit);
}

/// Context counters: 22 bits of probability, the last 3 outcomes, 7 bits of count.
#[inline]
pub fn update_context(counter: &mut u32, value: bool, limit: u32) {
    let mut count = *counter & 127;
    let outcomes = (*counter >> 7 & 3) << 1 | value as u32;
    let leaning = *counter >> 29;
    // three surprises in a row: what was learned before counts little
    if (outcomes == 7 && leaning == 0) || (outcomes == 0 && leaning == 7) {
        count = count.min(3);
    }
    *counter = moved(*counter, count, value) << 10 | outcomes << 7 | (count + 1).min(limit);
}

#[inline(always)]
pub fn probability(counter: u32) -> f32 {
    ((counter >> 10) as i32 as f32 + 0.5) / 4_194_304.0
}

/// How well a context is known. 0: never seen, 1: hardly seen, 2: steady, 3: changing.
#[inline(always)]
pub fn confidence(counter: u32) -> usize {
    match (counter & 127, counter >> 7 & 7) {
        (0, _) => 0,
        (1..=2, _) => 1,
        (_, 0 | 7) => 2,
        _ => 3,
    }
}

/// Hashed context counters with their full hash; of two neighbours the less used one gives way.
pub struct CounterTable {
    pub slots: Vec<(u32, u32)>,
    shift: u32,
    initial: u32,
}

impl CounterTable {
    pub fn new(bits: u32, initial: u32) -> Self {
        CounterTable { slots: vec![(0, initial); 1 << bits], shift: 32 - bits, initial }
    }

    /// Slots and counters of several contexts. All are fetched first, so that memory works in parallel.
    #[inline]
    pub fn all<const K: usize>(&mut self, contexts: [u32; K]) -> ([usize; K], [u32; K]) {
        let keys = contexts.map(|c| c.wrapping_mul(0x9E37_79B1));
        let mut index = keys.map(|k| (k >> self.shift) as usize);
        let found = index.map(|i| self.slots[i]);
        let mut counters = [self.initial; K];
        for i in 0..K {
            if found[i].0 == keys[i] {
                counters[i] = found[i].1;
                continue;
            }
            let neighbour = index[i] ^ 1;
            let (key, counter) = self.slots[neighbour];
            if key == keys[i] {
                index[i] = neighbour;
                counters[i] = counter;
                continue;
            }
            if found[i].1 & 127 > counter & 127 {
                index[i] = neighbour;
            }
            self.slots[index[i]] = (keys[i], self.initial);
        }
        (index, counters)
    }
}

/// Counters read for one decision.
pub struct Reading<const K: usize> {
    pub probability: [f32; K],
    /// The same as log odds.
    pub stretched: [f32; K],
    /// Log odds of what really happened when a counter was in this state.
    pub trusted: [f32; K],
    index: [usize; K],
    /// Average of what really happened, the surest counters counting most.
    pub average: f32,
}

/// How much a counter in a given state (seen how often, saying what, last outcomes) turned out right.
pub struct Trust {
    counters: Vec<u32>,
}

impl Trust {
    pub fn new(contexts: usize) -> Self {
        // the state: 3 bits of outcomes, 4 bits of experience, 4 bits of log odds
        let start = |i: usize| {
            let experienced = i >> 4 & 15 > 6;
            let mut odds = ((i & 15) as f32 - 7.5) * if experienced { 0.9 } else { 0.6 };
            if experienced {
                odds += 0.3 * ((i >> 8 & 7).count_ones() as f32 - 1.5);
            }
            ((squash(odds) * MAX_PROBABILITY as f32) as u32) << 10 | 5
        };
        Trust { counters: (0..contexts * 4096).map(start).collect() }
    }

    /// `group` 0 or 1: decisions of two kinds are kept apart. Counters never seen say (almost) nothing.
    #[inline]
    pub fn look<const K: usize>(&self, counters: &[u32; K], group: usize, margin: f32) -> Reading<K> {
        let bounded = |p: f32| p.clamp(margin, 1.0 - margin);
        let probabilities = counters.map(|c| if c & 127 == 0 { 0.5 } else { probability(c) });
        let stretched = probabilities.map(|p| stretch(bounded(p)));
        let mut index = [0; K];
        let mut happened = [UNKNOWN; K];
        for i in 0..K {
            let count = counters[i] & 127;
            if count > 0 {
                let octave = 31 - count.leading_zeros();
                let experience = if count < 6 { count } else { (2 * octave + (count >> (octave - 1) & 1) + 1).min(15) };
                let outcomes = (counters[i] >> 7 & 7) as usize;
                let odds = (stretched[i] * 0.9 + 8.0).clamp(0.0, 15.0) as usize;
                index[i] = (i * 2 + group) << 11 | outcomes << 8 | (experience as usize) << 4 | odds;
                happened[i] = self.counters[index[i]];
            }
        }
        let happened = happened.map(probability);
        let trusted = happened.map(|p| stretch(bounded(p)));
        let (mut total, mut sum) = (0.01f32, 0.005f32);
        for (p, t) in happened.iter().zip(&trusted) {
            total += t * t;
            sum += t * t * p;
        }
        Reading { probability: probabilities, stretched, trusted, index, average: bounded(sum / total) }
    }

    #[inline]
    pub fn learn<const K: usize>(&mut self, reading: &Reading<K>, counters: &[u32; K], value: bool) {
        for (&counter, &i) in counters.iter().zip(&reading.index) {
            if counter & 127 > 0 {
                update_counter(&mut self.counters[i], value, 1000);
            }
        }
    }
}
