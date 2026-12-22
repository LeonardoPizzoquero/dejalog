//! Numbers written as the difference to an earlier number, bit by bit.

use super::coder::Coder;
use super::counter::{confidence, update_context, CounterTable, Trust, UNKNOWN};
use super::math::{hash, log2, slot_of};
use super::mixer::{Learning, MixerStack};
use super::refine::Refinements;
use super::tilt::{States, Tilt};
use super::unit::MAX_CANDIDATES;

use std::f32::consts::LN_2;

/// The ways to write a number. Way 0 spells it; the others refer to an earlier number.
pub mod way {
    pub const SPELL: usize = 0;
    /// The last number at this place.
    pub const SAME_PLACE: usize = 1;
    /// The same, after the same word.
    pub const AFTER_WORD: usize = 2;
    /// The last number of this width anywhere.
    pub const SAME_WIDTH: usize = 3;
    /// The number before it in the line.
    pub const IN_LINE: usize = 4;
    /// Same place, with the change of the number before it carried over (59.990 -> 60.005).
    pub const CARRIED: usize = 5;
    /// Same place, moved like the first number that moved in this line.
    pub const FIRST_MOVE: usize = 6;
    /// Same place, moved like last time.
    pub const SAME_STEP: usize = 7;
    /// Same place, when the field that leads to the nearest numbers had the same value.
    pub const BY_FIELD: usize = 8;
    pub const COUNT: usize = 9;
}

pub const STATE_BITS: u32 = 17;
pub const NUMBER_CONTEXTS: usize = 16;
const NUMBER_INPUTS: usize = 2 * NUMBER_CONTEXTS;
const MAX_WIDTH: usize = 20;
pub type Contexts = [u32; NUMBER_CONTEXTS];

/// What a place knows about its numbers.
#[derive(Clone, Copy, Default)]
pub struct NumberState {
    pub key: u32,
    pub seen: u32,
    pub value: i64,
    pub width: u8,
    pub delimiter: u8,
    /// Size of the last difference in bits.
    pub move_bits: u8,
    pub step: i64,
    pub step_before: i64,
    /// How often in a row the same step was made.
    pub step_repeats: u8,
    /// Size class of the last step, with what was carried over.
    pub step_class: u8,
    /// What each way to write a number has cost lately, in bits.
    pub cost: [f32; way::COUNT],
    pub max_width: u8,
    pub max_value: i64,
    /// Written with leading zeros.
    pub zero_padded: bool,
    /// Absolute time of the line this place was last seen in.
    pub epoch: i64,
    /// How well seconds, minutes and hours follow that time.
    pub clock_hits: [u8; 3],
    /// The number of the same line this one follows, how reliably, and at which distance.
    pub leader: u8,
    pub leader_hits: u8,
    pub leader_offset: i64,
}

impl NumberState {
    pub fn paid(&mut self, way: usize, bits: f32) {
        self.cost[way] += (bits - self.cost[way]) * 0.1;
    }

    /// Seconds (0), minutes (1) or hours (2) that fit the time `epoch`.
    pub fn clock_value(&self, epoch: i64, unit: usize) -> i64 {
        let (seconds, modulus) = [(1, 60), (60, 60), (3600, 24)][unit];
        (self.value + epoch / seconds - self.epoch / seconds).rem_euclid(modulus)
    }

    /// The value at which this place wraps around, judged by what it has shown so far.
    pub fn modulus(&self) -> i64 {
        match (self.max_width, self.max_value) {
            (0..=2, ..24) => 24,
            (0..=2, ..60) => 60,
            (0..=2, _) => 100,
            (width, _) => 10i64.pow(width.min(18) as u32),
        }
    }

    /// What a movement of the number before this one adds here.
    pub fn carry(&self, movement: i64) -> i64 {
        if self.max_width > 9 || movement.unsigned_abs() > 1_000_000 {
            0
        } else {
            movement * self.modulus()
        }
    }
}

/// Size in bits and sign.
pub fn magnitude(difference: i64) -> u32 {
    (64 - difference.unsigned_abs().leading_zeros()) << 1 | (difference < 0) as u32
}

/// One yes/no question about a number.
struct Question {
    /// Tells the questions of one number apart.
    node: u32,
    /// Way (upper bits) and step (lower 8 bits).
    select: usize,
    states: States,
}

/// Questions about how a number is written.
#[derive(Clone, Copy)]
pub enum Format {
    /// Is it a number written as usual?
    Usual = 3,
    /// Does it have leading zeros?
    Padded = 5,
    /// Does the usual delimiter follow?
    SameDelimiter = 6,
}

/// Differences to values already turned down.
struct RejectedDifferences {
    items: [i64; MAX_CANDIDATES],
    count: usize,
}

impl RejectedDifferences {
    /// State for the 2^`size` differences that start with the bits `prefix`: how many were turned down.
    #[inline]
    fn state(&self, negative: bool, prefix: u64, size: u32, base: usize) -> usize {
        if size > 4 || self.count == 0 {
            return 0;
        }
        let inside = |&&d: &&i64| (d < 0) == negative && d.unsigned_abs() >> size == prefix;
        match self.items[..self.count].iter().filter(inside).count().min(4) {
            0 => 0,
            n => base + size as usize * 5 + n,
        }
    }
}

/// Tilt states: 1.. for "no difference" by way, then two groups of blocks of differences.
const SIZE_STATES: usize = 10;
const BIT_STATES: usize = 40;

pub struct NumberModel {
    pub states: Vec<NumberState>,
    counters: CounterTable,
    mixer: MixerStack<NUMBER_INPUTS, 5>,
    trust: Trust,
    refine: Refinements<2>,
    tilt: Tilt,
    rejected: [i64; MAX_CANDIDATES],
    rejected_count: usize,
    /// Bits spent so far, reset by the caller.
    pub cost: f32,
    decisions: u64,
    /// The last number of each width.
    pub last_of_width: [i64; MAX_WIDTH],
}

impl NumberModel {
    pub fn new() -> Self {
        let mut tilt = Tilt::new(80);
        for way in way::AFTER_WORD..way::COUNT {
            tilt.shifts[1 + way] = -1.0;
        }
        for size in 0..5 {
            for n in 1..5 {
                let share = (n as f32 / (1 << size) as f32).min(1.0);
                let shift = log2(1.0 - 0.8 * share) * LN_2;
                tilt.shifts[SIZE_STATES + size * 5 + n] = shift;
                tilt.shifts[BIT_STATES + size * 5 + n] = shift;
            }
        }
        NumberModel {
            states: vec![NumberState::default(); 1 << STATE_BITS],
            counters: CounterTable::new(22, UNKNOWN),
            mixer: MixerStack::new([way::COUNT * 256, 8192, 2048, 2048, 2048], [32, 1024, 1024], 0.0131),
            trust: Trust::new(NUMBER_CONTEXTS),
            refine: Refinements::new([way::COUNT * 256, 8192], 0.22),
            tilt,
            rejected: [0; MAX_CANDIDATES],
            rejected_count: 0,
            cost: 0.0,
            decisions: 0,
            last_of_width: [0; MAX_WIDTH],
        }
    }

    pub fn at(&mut self, key: u32) -> usize {
        let i = slot_of(key, STATE_BITS);
        if self.states[i].key != key {
            self.states[i] = NumberState { key, ..Default::default() };
        }
        i
    }

    /// Numbers already turned down for this unit; at most `MAX_CANDIDATES`.
    pub fn set_rejected(&mut self, values: impl Iterator<Item = i64>) {
        self.rejected_count = 0;
        for value in values {
            self.rejected[self.rejected_count] = value;
            self.rejected_count += 1;
        }
    }

    #[inline]
    fn ask<C: Coder>(&mut self, coder: &mut C, value: bool, question: Question, contexts: &Contexts) -> bool {
        let Question { node, select, states } = question;
        let keys: Contexts = std::array::from_fn(|i| hash(contexts[i], node * 16 + i as u32 + 1));
        let (index, counters) = self.counters.all(keys);
        let step = match select & 255 {
            size @ 0..70 => size.min(15),
            bit => 16 + (bit - 70) / 24,
        };
        let reading = self.trust.look(&counters, (step > 15) as usize, 0.0001);
        let mut inputs = [0f32; NUMBER_INPUTS];
        for i in 0..NUMBER_CONTEXTS {
            let experience = [0.0, 0.5, 0.8, 1.0][(counters[i] & 127).min(3) as usize];
            inputs[i] = reading.stretched[i].clamp(-7.6, 7.6) * experience;
            inputs[NUMBER_CONTEXTS + i] = reading.trusted[i];
        }
        let known = confidence(counters[4]) << 4 | confidence(counters[5]) << 2 | confidence(counters[9]);
        let by_context = |i: usize, mask: u32| ((contexts[i] & mask) as usize) << 5 | step;
        let base = [select, by_context(0, 255), by_context(3, 63), by_context(6, 63), known << 5 | step];
        let top = [step, contexts[0] as usize & 1023, contexts[6] as usize & 1023];
        let mixed = self.mixer.mix(&inputs, base, top);
        let p = self.refine.get(mixed, [select, hash(contexts[0], step as u32 + 1) as usize & 8191]);
        let p = self.tilt.apply(p.clamp(0.0004, 0.9996), states).clamp(0.0004, 0.9996);

        let value = coder.bit(value, p);
        self.cost -= log2(if value { p } else { 1.0 - p });
        self.decisions += 1;
        let rate = 0.002 + 0.006 / (1.0 + self.decisions as f32 / 4000.0);
        self.mixer.learn(&inputs, value, Learning { rate, young: 0.002, cut: 0.0005 });
        self.refine.learn(value);
        self.tilt.learn(p, states, value);
        self.trust.learn(&reading, &counters, value);
        for i in index {
            update_context(&mut self.counters.slots[i].1, value, 80);
        }
        value
    }

    pub fn format<C: Coder>(&mut self, coder: &mut C, value: bool, format: Format, contexts: &Contexts) -> bool {
        let select = match format {
            Format::Usual => 255,
            Format::Padded => 254,
            Format::SameDelimiter => 253,
        };
        self.ask(coder, value, Question { node: format as u32, select, states: [0, 0] }, contexts)
    }

    /// Codes the difference of a number to `reference`: zero, sign, size, then the bits from the top.
    pub fn difference<C: Coder>(
        &mut self,
        coder: &mut C,
        difference: i64,
        reference: i64,
        way: usize,
        contexts: &Contexts,
    ) -> i64 {
        let first = way * 256;
        let count = self.rejected_count;
        let rejected = RejectedDifferences { items: self.rejected.map(|v| v.wrapping_sub(reference)), count };
        let no_move = if rejected.items[..count].contains(&0) { 1 + way } else { 0 };
        let question = Question { node: 1, select: first, states: [0, no_move] };
        if self.ask(coder, difference == 0, question, contexts) {
            return 0;
        }
        let question = Question { node: 2, select: first + 1, states: [0, 0] };
        let negative = self.ask(coder, difference < 0, question, contexts);
        let distance = difference.unsigned_abs();
        let bits = 64 - distance.leading_zeros();
        let mut size = 1;
        while size < 62 {
            let states = [rejected.state(negative, 1, size - 1, SIZE_STATES), 0];
            let question = Question { node: 4 + size, select: first + 2 + size as usize, states };
            if !self.ask(coder, bits > size, question, contexts) {
                break;
            }
            size += 1;
        }
        let base = 80 * size + negative as u32 * 6000 + 100;
        let mut value = 1u64;
        for i in (0..size - 1).rev() {
            // the first four bits know the ones before them
            let done = size - 2 - i;
            let node = if done < 4 { base + value as u32 } else { base + 32 + done };
            let state = |bit: u64| rejected.state(negative, value << 1 | bit, i, BIT_STATES);
            let select = first + 70 + (done.min(5) * 24 + size.min(23)) as usize;
            let question = Question { node, select, states: [state(0), state(1)] };
            let bit = self.ask(coder, distance >> i & 1 == 1, question, contexts);
            value = value << 1 | bit as u64;
        }
        if negative {
            -(value as i64)
        } else {
            value as i64
        }
    }
}
