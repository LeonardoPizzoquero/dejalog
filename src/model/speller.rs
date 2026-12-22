//! Spells a unit byte by byte, for texts and numbers that were not foreseen.

use super::coder::Coder;
use super::counter::{confidence, probability, update_context, update_counter, Trust, UNKNOWN};
use super::differences::{DigitGuess, GUIDES};
use super::math::{hash, log2, stretch};
use super::mixer::{Learning, MixerStack};
use super::refine::{Refinement, Refinements};
use super::tilt::Tilt;

use std::f32::consts::LN_2;

pub const SPELL_CONTEXTS: usize = 16;
/// Three inputs for each context, four for earlier texts, two for each guide, and four general ones.
const EARLIER: usize = 3 * SPELL_CONTEXTS;
const GUIDED: usize = EARLIER + 4;
const GENERAL: usize = GUIDED + 2 * GUIDES;
const SPELL_INPUTS: usize = GENERAL + 4;

/// Counters of one context for four bits: a check, then a tree of 15 counters.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Bucket([u32; 16]);

/// Marks a byte of an earlier text: the texts were the same so far, or not.
pub const SAME_SO_FAR: u32 = 256;
pub const DIFFERENT: u32 = 512;

/// The next byte of a candidate that was turned down and is the same so far.
#[derive(Clone, Copy, Default)]
pub struct RejectedByte {
    pub byte: u8,
    /// Bytes left after this one (up to 3), and whether this one is no digit.
    pub kind: u8,
}

/// What is known before a byte is spelled.
pub struct Situation<'a> {
    pub contexts: [u32; SPELL_CONTEXTS],
    /// What two aligned earlier texts and the dictionary have here (0: nothing), with a mark.
    pub earlier: [u32; 3],
    pub place: usize,
    /// Position in the unit (up to 15), steadiness of the dictionary, whether there was a digit.
    pub progress: usize,
    /// Class of the byte before, and position in the unit.
    pub shape: usize,
    pub rejected: &'a [RejectedByte],
    pub guess: DigitGuess,
}

pub struct Speller {
    buckets: Vec<Bucket>,
    mask: usize,
    mixer: MixerStack<SPELL_INPUTS, 6>,
    refine: Refinements<3>,
    /// How the guides are to be read at each place.
    guide_refine: [Refinement; GUIDES],
    /// How often earlier texts were right.
    earlier_right: Vec<u32>,
    trust: Trust,
    tilt: Tilt,
    decisions: u64,
    /// Bits spent since the start.
    pub cost: f64,
}

impl Speller {
    pub fn new(bits: u32) -> Self {
        let mut tilt = Tilt::new(1 + 4 * 2 * 8 * 8);
        // the last byte of a rejected text cannot be right: both kinds start tilted
        for bit in 4..8 {
            for n in 1..9 {
                let share = (n as f32 / (1 << (7 - bit)) as f32).min(1.0);
                for (kind, strength) in [(2, 0.7), (3, 0.4)] {
                    tilt.shifts[(kind * 8 + bit) * 8 + n] = log2(1.0 - strength * share) * LN_2;
                }
            }
        }
        Speller {
            buckets: vec![Bucket([0; 16]); 1 << bits],
            mask: (1 << bits) - 1,
            mixer: MixerStack::new([256 * 3, 1024, 2048, 2048, 3072, 2048], [128, 2048, 2048], 0.0303),
            refine: Refinements::new([768, 65536, 16384], 0.19),
            guide_refine: std::array::from_fn(|_| Refinement::new(512)),
            earlier_right: vec![(3 << 30) | 4; 10240],
            trust: Trust::new(SPELL_CONTEXTS),
            tilt,
            decisions: 0,
            cost: 0.0,
        }
    }

    #[inline]
    fn home(&self, key: u32) -> usize {
        (key as usize).wrapping_mul(0x2545_F491) & self.mask
    }

    /// The bucket of a key or its neighbour; the less used one gives way to a new key.
    #[inline]
    fn find(&mut self, key: u32) -> usize {
        let check = (key >> 8) | 1;
        let home = self.home(key);
        for i in [home, home ^ 1] {
            if self.buckets[i].0[0] == check {
                return i;
            }
        }
        let used = |i: usize| self.buckets[i].0[1] & 127;
        let i = if used(home) <= used(home ^ 1) { home } else { home ^ 1 };
        self.buckets[i] = Bucket([UNKNOWN; 16]);
        self.buckets[i].0[0] = check;
        i
    }

    #[inline]
    fn find_all(&mut self, contexts: &[u32; SPELL_CONTEXTS], salt: u32) -> [usize; SPELL_CONTEXTS] {
        let keys: [u32; SPELL_CONTEXTS] = std::array::from_fn(|i| hash(contexts[i], i as u32 + 1 + salt));
        let mut found = keys.map(|k| self.home(k));
        // fetch all first, so that memory works in parallel
        let checks = found.map(|i| self.buckets[i].0[0]);
        for i in 0..SPELL_CONTEXTS {
            if checks[i] != (keys[i] >> 8) | 1 {
                found[i] = self.find(keys[i]);
            }
        }
        found
    }

    /// Codes one byte; a decoder ignores `byte` and returns what was written.
    pub fn byte<C: Coder>(&mut self, coder: &mut C, byte: u8, now: &Situation) -> u8 {
        let contexts = &now.contexts;
        let before = (contexts[1] & 255) as usize;
        let agreement = |e: u32| if e == 0 { 0 } else { 1 + (e >> 8 & 1) as usize };
        let (first, second) = (agreement(now.earlier[0]), agreement(now.earlier[1]));
        let position = now.progress >> 3;
        let stage = match position {
            0 => 0,
            1..=2 => 1,
            3..=5 => 2,
            _ => 3,
        };
        let place = now.place & 127;
        let same = |e: u32| (e >> 8 & 1) as usize;
        // the dictionary's byte counts twice, by how steady it is and by place
        let earlier = [now.earlier[0], now.earlier[1], now.earlier[2], now.earlier[2]];
        let earlier_context = [
            place << 1 | same(now.earlier[0]),
            place << 1 | same(now.earlier[1]),
            (now.progress & 127) << 1 | same(now.earlier[2]),
            place << 2 | stage,
        ];
        let guided = now.guess.symbols.iter().any(Option::is_some);
        let place_context = contexts[5] as usize & 255;

        // the bits so far after a leading one
        let mut prefix = 1u32;
        let mut buckets = [0usize; SPELL_CONTEXTS];
        let mut node = 1usize;
        for bit in 0..8usize {
            if bit == 0 || bit == 4 {
                buckets = self.find_all(contexts, if bit == 4 { prefix * 32 } else { 0 });
                node = 1;
            }
            let follows = |symbol: u32| symbol >> (8 - bit) == prefix;
            let bit_of = |symbol: u32| (symbol >> (7 - bit) & 1) as usize;
            let counters = buckets.map(|b| self.buckets[b].0[node]);
            let reading = self.trust.look(&counters, (bit > 0) as usize, 0.0001);
            let mut inputs = [0f32; SPELL_INPUTS];
            for i in 0..SPELL_CONTEXTS {
                let experience = if counters[i] & 127 > 3 { 4.0 } else { 1.5 };
                inputs[i] = reading.stretched[i].clamp(-7.6, 7.6);
                inputs[SPELL_CONTEXTS + i] = (reading.probability[i] - 0.5) * experience;
                inputs[2 * SPELL_CONTEXTS + i] = reading.trusted[i];
            }
            inputs[GENERAL] = stretch(reading.average);
            inputs[GENERAL + 1] = reading.average * 2.0 - 1.0;
            inputs[GENERAL + 2] = 0.3;

            // counter and expected bit of every earlier text that still fits
            let mut expected: [Option<(usize, bool)>; 4] = [None; 4];
            for z in 0..4 {
                let symbol = (earlier[z] & 255) | 256;
                if earlier[z] != 0 && follows(symbol) {
                    let i = z * 2048 + (earlier_context[z] << 3 | bit);
                    let one = bit_of(symbol) == 1;
                    expected[z] = Some((i, one));
                    let odds = stretch(probability(self.earlier_right[i]).clamp(0.001, 0.999));
                    inputs[EARLIER + z] = if one { odds } else { -odds };
                }
            }
            let mut asked = [false; GUIDES];
            if guided {
                asked = self.ask_guides(&now.guess, prefix, bit, place & 63, &mut inputs);
            }
            // rejected values on either side of this bit
            let mut states = [0usize; 2];
            if !now.rejected.is_empty() {
                let mut count = [0usize; 2];
                let mut kind = [7usize; 2];
                for r in now.rejected {
                    let symbol = r.byte as u32 | 256;
                    if follows(symbol) {
                        let side = bit_of(symbol);
                        count[side] += 1;
                        kind[side] = kind[side].min(r.kind as usize);
                    }
                }
                for side in 0..2 {
                    if count[side] > 0 {
                        states[side] = (kind[side] * 8 + bit) * 8 + count[side].min(8);
                    }
                }
            }
            // is the dictionary still right, and how much of the unit does that rest on
            let dictionary = match expected[2] {
                None => 0,
                Some(_) if position < 3 => 1,
                Some(_) => 2,
            } + if guided { 3 } else { 0 };
            // the beginning alone, at this place, after the last unit, with the earlier value
            let known = confidence(counters[4]) << 6
                | confidence(counters[6]) << 4
                | confidence(counters[7]) << 2
                | confidence(counters[13]);
            let by_place = place_context << 3 | bit;
            let base = [
                first * 256 + prefix as usize,
                now.shape << 3 | bit,
                by_place,
                (now.earlier[0] as usize & 255) << 3 | bit,
                (dictionary * 64 + ((now.shape & 15) << 2 | second)) << 3 | bit,
                known << 3 | bit,
            ];
            let top = [(now.shape >> 4) * 24 + first * 8 + bit, before << 3 | bit, by_place];
            let mixed = self.mixer.mix(&inputs, base, top);
            let refined = [base[0], before << 8 | prefix as usize, hash(contexts[5], prefix) as usize & 16383];
            let p = self.refine.get(mixed, refined);
            let p = self.tilt.apply(p.clamp(0.0002, 0.9998), states).clamp(0.0002, 0.9998);

            let value = coder.bit(byte >> (7 - bit) & 1 == 1, p);
            self.cost -= log2(if value { p } else { 1.0 - p }) as f64;
            self.decisions += 1;
            let rate = 0.005 + 0.05 / (1.0 + self.decisions as f32 / 16000.0);
            self.mixer.learn(&inputs, value, Learning { rate, young: 0.004, cut: 0.0006 });
            self.refine.learn(value);
            self.tilt.learn(p, states, value);
            for (i, one) in expected.into_iter().flatten() {
                update_counter(&mut self.earlier_right[i], one == value, 250);
            }
            for (refine, _) in self.guide_refine.iter_mut().zip(asked).filter(|(_, asked)| *asked) {
                refine.learn(value);
            }
            self.trust.learn(&reading, &counters, value);
            for b in buckets {
                update_context(&mut self.buckets[b].0[node], value, 100);
            }
            prefix = prefix << 1 | value as u32;
            node = node << 1 | value as usize;
        }
        prefix as u8
    }

    /// Turns what the guides say about digits into inputs for one bit.
    fn ask_guides(
        &mut self,
        guess: &DigitGuess,
        prefix: u32,
        bit: usize,
        place: usize,
        inputs: &mut [f32; SPELL_INPUTS],
    ) -> [bool; GUIDES] {
        // which symbols are still possible, and which of them have a one here
        let possible: [(f32, f32); 11] = std::array::from_fn(|i| {
            let symbol = (if i < 10 { b'0' + i as u8 } else { guess.delimiter }) as u32 | 256;
            if symbol >> (8 - bit) == prefix {
                (1.0, (symbol >> (7 - bit) & 1) as f32)
            } else {
                (0.0, 0.0)
            }
        });
        let mut asked = [false; GUIDES];
        let (mut sum, mut count) = (0f32, 0f32);
        for (z, symbols) in guess.symbols.iter().enumerate() {
            let Some(symbols) = symbols else { continue };
            let (mut ones, mut all) = (0f32, 0f32);
            for (&mass, &(fits, one)) in symbols.iter().zip(&possible) {
                all += mass * fits;
                ones += mass * one;
            }
            if all > 1e-4 {
                let odds = stretch((ones / all).clamp(0.002, 0.998));
                let refined = self.guide_refine[z].get(odds, bit << 6 | place).clamp(0.0005, 0.9995);
                inputs[GUIDED + z] = odds;
                inputs[GUIDED + GUIDES + z] = stretch(refined);
                sum += refined;
                count += 1.0;
                asked[z] = true;
            }
        }
        if count > 0.0 {
            inputs[GENERAL + 3] = stretch(sum / count);
        }
        asked
    }
}
