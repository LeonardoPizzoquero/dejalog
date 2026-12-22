//! How the numbers at a place move, and what they follow.

use super::line_model::{LineModel, FAMILY_NUMBER_BITS, MAX_LINE_NUMBERS};
use super::math::{hash, slot_of};
use super::numbers::NumberState;
use super::unit::digit_count;

impl LineModel {
    /// A place never seen starts with the numbers of places with the same last two units.
    pub fn inherit_number(&mut self, place: u32, family: u32) {
        let relative = self.family_numbers[slot_of(family, FAMILY_NUMBER_BITS)];
        if relative.key == family && relative.seen > 0 {
            let i = self.numbers.at(place);
            if self.numbers.states[i].seen == 0 {
                self.numbers.states[i] = NumberState { key: place, ..relative };
            }
        }
    }

    pub fn learn_number(&mut self, place: u32, family: u32, last_unit: u32, value: i64, width: u8, delimiter: u8) {
        let i = self.numbers.at(place);
        let mut s = self.numbers.states[i];
        let moved = if s.seen > 0 { value.wrapping_sub(s.value) } else { 0 };
        self.line.carried_move = if s.seen > 0 && s.cost[5] < s.cost[1] {
            s.carry(self.line.carried_move).wrapping_add(moved)
        } else {
            moved
        };
        s.step_class = ((65 - self.line.carried_move.unsigned_abs().leading_zeros()) / 2).min(9) as u8;
        // does it follow the absolute time of the line?
        if s.seen > 0 && width <= 2 && s.epoch > 0 && self.line.epoch > 0 {
            for k in 0..3 {
                if s.clock_value(self.line.epoch, k) != value {
                    s.clock_hits[k] /= 2;
                } else if value != s.value {
                    s.clock_hits[k] = (s.clock_hits[k] + 1).min(16);
                }
            }
        }
        // or another number of the line?
        if s.seen > 0 {
            let li = s.leader as usize;
            if s.leader_hits > 0 && li < self.line.number_count {
                if self.line.numbers[li].wrapping_add(s.leader_offset) != value {
                    s.leader_hits /= 2;
                } else if value != s.value {
                    s.leader_hits = (s.leader_hits + 1).min(8);
                }
            }
            if s.leader_hits == 0 && self.line.number_count > 0 {
                let li = self.line.numbers[..self.line.number_count]
                    .iter()
                    .rposition(|&z| z == value)
                    .unwrap_or(self.line.number_count - 1);
                s.leader = li as u8;
                s.leader_offset = value.wrapping_sub(self.line.numbers[li]);
                s.leader_hits = 1;
            }
        }
        s.epoch = self.line.epoch;
        self.numbers.states[i] = s;
        for k in [place, hash(place, last_unit ^ 0x3333)] {
            let i = self.numbers.at(k);
            let t = &mut self.numbers.states[i];
            let step = if t.seen > 0 { value.wrapping_sub(t.value) } else { 0 };
            t.step_repeats = if step != 0 && step == t.step { t.step_repeats.saturating_add(1) } else { 0 };
            t.step_before = t.step;
            t.step = step;
            t.value = value;
            t.width = width;
            t.delimiter = delimiter;
            if width > digit_count(value) {
                t.zero_padded = true;
            } else if width < t.max_width {
                t.zero_padded = false;
            }
            t.max_width = t.max_width.max(width);
            t.max_value = t.max_value.max(value);
            if t.seen == 0 {
                t.cost = [12.0, 11.0, 11.5, 12.5, 14.0, 11.3, 13.0, 13.0, 11.4];
            }
            t.seen += 1;
        }
        // similar places never seen so far will start from here
        let t = self.numbers.states[i];
        if t.key == place {
            self.family_numbers[slot_of(family, FAMILY_NUMBER_BITS)] = NumberState { key: family, ..t };
        }
        self.line.previous_move = moved;
        if self.line.first_move == 0 {
            self.line.first_move = moved;
        }
        self.numbers.last_of_width[width as usize] = value;
        self.line.number_before = value;
        if self.line.number_count < MAX_LINE_NUMBERS {
            self.line.numbers[self.line.number_count] = value;
            self.line.number_count += 1;
        }
        if self.line.epoch == 0 {
            let e = match width {
                10 => value,
                13 => value / 1000,
                _ => 0,
            };
            if (1_000_000_000..2_200_000_000).contains(&e) {
                self.line.epoch = e;
            }
        }
    }
}
