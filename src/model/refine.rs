//! Final refinement: what really happened when the mixer said this, in a small context.

use super::counter::{probability, update_counter, MAX_PROBABILITY};
use super::math::squash;

const BINS: usize = 36;
/// Log odds beyond this are treated alike.
const RANGE: f32 = 12.0;
const BINS_PER_UNIT: f32 = (BINS - 1) as f32 / (2.0 * RANGE);

pub struct Refinement {
    counters: Vec<u32>,
    used: usize,
}

impl Refinement {
    pub fn new(contexts: usize) -> Self {
        let start = |bin: usize| {
            let p = squash(bin as f32 / BINS_PER_UNIT - RANGE);
            ((p * MAX_PROBABILITY as f32) as u32) << 10 | 12
        };
        Refinement { counters: (0..contexts * BINS).map(|i| start(i % BINS)).collect(), used: 0 }
    }

    #[inline]
    pub fn get(&mut self, log_odds: f32, context: usize) -> f32 {
        let at = (log_odds.clamp(-RANGE, RANGE) + RANGE) * BINS_PER_UNIT;
        let bin = (at as usize).min(BINS - 2);
        let part = at - bin as f32;
        let i = context * BINS + bin;
        self.used = if part > 0.5 { i + 1 } else { i };
        probability(self.counters[i]) * (1.0 - part) + probability(self.counters[i + 1]) * part
    }

    #[inline]
    pub fn learn(&mut self, value: bool) {
        update_counter(&mut self.counters[self.used], value, 400);
    }
}

/// Several refinements, each counting `weight`, averaged with the mixer's own answer.
pub struct Refinements<const K: usize> {
    items: [Refinement; K],
    weight: f32,
}

impl<const K: usize> Refinements<K> {
    pub fn new(contexts: [usize; K], weight: f32) -> Self {
        Refinements { items: contexts.map(Refinement::new), weight }
    }

    #[inline]
    pub fn get(&mut self, log_odds: f32, contexts: [usize; K]) -> f32 {
        let mut sum = 0.0;
        for (item, context) in self.items.iter_mut().zip(contexts) {
            sum += item.get(log_odds, context);
        }
        squash(log_odds) * (1.0 - K as f32 * self.weight) + sum * self.weight
    }

    #[inline]
    pub fn learn(&mut self, value: bool) {
        for item in &mut self.items {
            item.learn(value);
        }
    }
}
