//! Spells a unit that no candidate got right, next to the earlier texts it may resemble.

use super::coder::Coder;
use super::dictionary::identifier_key;
use super::differences::{Curve, DigitGuess, Excluded, Guides, GUIDES};
use super::line_model::LineModel;
use super::math::hash;
use super::numbers::NumberState;
use super::speller::{RejectedByte, Situation, DIFFERENT, SAME_SO_FAR};
use super::unit::{byte_class, digit_count, is_word, parse_number, unit_end, MAX_CANDIDATES, MAX_UNIT};

/// The unit to spell, and what is known about it.
pub struct Spelling<'a> {
    pub pos: usize,
    /// Two earlier units that may resemble it, 0 if there is none.
    pub counterparts: [usize; 2],
    pub guides: &'a Guides,
    pub state: &'a NumberState,
}

/// The digits so far minus the same digits of the earlier number, while both have digits.
#[derive(Clone, Copy)]
struct Lead(Option<i32>);

impl Lead {
    fn step(self, byte: u8, earlier: u8) -> Self {
        let digits = byte.is_ascii_digit() && earlier.is_ascii_digit();
        let lead = self.0.filter(|_| digits);
        Lead(lead.map(|d| (d * 10 + byte as i32 - earlier as i32).clamp(-20, 20)))
    }

    fn code(self) -> u32 {
        self.0.map_or(7, |d| (d.clamp(-3, 3) + 3) as u32)
    }
}

impl LineModel {
    /// Returns the length; the text is appended to the history.
    pub fn spell<C: Coder>(&mut self, coder: &mut C, src: &[u8], unit: &Spelling) -> usize {
        let &Spelling { pos, counterparts: [first, second], guides, state } = unit;
        let key = self.stats_place;
        let last_unit = self.last_units[0];
        let direction = self.line.direction();
        let outcomes = self.hit_history & 0xFF;
        let curves: [Option<Curve>; GUIDES] = std::array::from_fn(|kind| {
            guides[kind].map(|guide| self.differences.curve(guide, kind, state.width as usize))
        });
        let guided = curves.iter().any(Option::is_some);
        let rejected_numbers = if guided { self.usual_rejected(state) } else { [None; MAX_CANDIDATES] };
        // rejected candidates that are the same so far, one bit each
        let mut fitting = (1u32 << self.rejected.count) - 1;
        let mut recalled = self.usual_identifier(first);
        let mut same = [true; 2];
        let mut lead = Lead(Some(0));
        let mut has_digit = false;
        // the number so far, while there are only digits
        let mut number = guided.then_some(0i64);
        // hash of the text so far
        let mut text = 0u32;
        let mut n = 0;
        loop {
            let back = |i: usize| if pos + n >= i { self.history[pos + n - i] as u32 } else { 0 };
            let (c1, c2, c3) = (back(1), back(2), back(3));
            let earlier_byte = |start: usize, same: bool| {
                if start > 0 && start + n < pos {
                    self.history[start + n] as u32 | if same { SAME_SO_FAR } else { DIFFERENT }
                } else {
                    0
                }
            };
            if n > 0 {
                recalled = self.dictionary.get(text);
            }
            let (known, steadiness) = recalled;
            let earlier =
                [earlier_byte(first, same[0]), earlier_byte(second, same[1]), earlier_byte(known, steadiness > 1)];
            let next = (first > 0 && first + n + 1 < pos).then(|| self.history[first + n + 1]);
            let next_kind = next.map_or(2, |c| is_word(c) as u32);
            let next = next.map_or(256, |c| c as u32);
            let here = hash(key, text);
            let expected = earlier[0] & 255;
            let movement = lead.code() << 2 | direction;
            let at = n as u32;
            let contexts = [
                hash((earlier[2] & 255) << 4 | (steadiness as u32) << 2 | at.min(3), 5),
                c1,
                c1 | c2 << 8,
                c1 | c2 << 8 | c3 << 16,
                hash(text, 1),
                key,
                here,
                hash(here, last_unit),
                hash(hash(key, earlier[0] << 2 | next_kind), at),
                hash(earlier[0] << 10 | earlier[1], c1),
                hash(hash(earlier[0], at), outcomes),
                hash(text, last_unit),
                hash(self.line.unit_index, text),
                hash(hash(here, earlier[0]), 7),
                hash(hash(hash(key, movement), expected), 17 + at),
                hash(hash(movement, expected << 9 | next), 18),
            ];
            let mut rejected = [RejectedByte::default(); MAX_CANDIDATES];
            let mut rejected_count = 0;
            let mut excluded = [Excluded::default(); MAX_CANDIDATES];
            let mut excluded_count = 0;
            for (j, candidate) in self.rejected.iter().enumerate() {
                if fitting >> j & 1 == 0 || candidate.len() <= n {
                    continue;
                }
                let byte = candidate[n];
                let left = (candidate.len() - 1 - n).min(3) as u8;
                rejected[rejected_count] = RejectedByte { byte, kind: left << 1 | !byte.is_ascii_digit() as u8 };
                rejected_count += 1;
                if let Some(value) = rejected_numbers[j] {
                    let next = if byte.is_ascii_digit() { (byte - b'0') as usize } else { 10 };
                    excluded[excluded_count] = Excluded { value, next };
                    excluded_count += 1;
                }
            }
            let mut guess = DigitGuess::none(state.delimiter);
            if let Some(prefix) = number {
                for (symbols, curve) in guess.symbols.iter_mut().zip(&curves) {
                    let curve = curve.as_ref();
                    *symbols = curve.and_then(|c| c.next(state, n, prefix, &excluded[..excluded_count]));
                }
            }
            let situation = Situation {
                contexts,
                earlier,
                place: (key & 127) as usize,
                progress: n.min(15) << 3 | steadiness << 1 | has_digit as usize,
                shape: byte_class(c1 as u8) << 4 | n.min(15),
                rejected: &rejected[..rejected_count],
                guess,
            };
            let byte = self.speller.byte(coder, src.get(n).copied().unwrap_or(0), &situation);

            for (j, candidate) in self.rejected.iter().enumerate() {
                if candidate.len() <= n + 1 || candidate[n] != byte {
                    fitting &= !(1 << j);
                }
            }
            same[0] &= expected == byte as u32;
            same[1] &= earlier[1] & 255 == byte as u32;
            lead = lead.step(byte, expected as u8);
            has_digit |= byte.is_ascii_digit();
            number = number.filter(|_| byte.is_ascii_digit() && n < 16).map(|v| v * 10 + (byte - b'0') as i64);
            self.history.push(byte);
            text = hash(text, byte as u32);
            n += 1;
            if !is_word(byte) || n == MAX_UNIT {
                return n;
            }
        }
    }

    /// The latest identifier of the usual shape, from an earlier line: position and steadiness.
    fn usual_identifier(&self, counterpart: usize) -> (usize, usize) {
        let end = unit_end(&self.history, counterpart);
        if counterpart == 0 || end == counterpart {
            return (0, 0);
        }
        let found = self.dictionary.get(identifier_key(end - counterpart, self.history[end - 1]));
        if found.0 < self.line.start {
            found
        } else {
            (0, 0)
        }
    }

    /// Rejected candidates that are numbers written the usual way.
    fn usual_rejected(&self, state: &NumberState) -> [Option<i64>; MAX_CANDIDATES] {
        let mut numbers = [None; MAX_CANDIDATES];
        for (number, text) in numbers.iter_mut().zip(self.rejected.iter()) {
            *number = parse_number(text)
                .filter(|&(value, width)| {
                    let usual = if state.zero_padded { state.max_width } else { digit_count(value) };
                    text.last() == Some(&state.delimiter) && width == usual
                })
                .map(|(value, _)| value);
        }
        numbers
    }
}
