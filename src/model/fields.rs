//! Fields are the units of a line whose places have shown different values. Every place learns
//! which earlier field of the line decides its value, leads to the nearest number, or equals it.

use super::candidates::SPELLED;
use super::line_model::{LineModel, Outcome, Outlook};
use super::math::{hash, log2, slot_of};
use super::unit::{parse_number, unit_end};

pub const MAX_FIELDS: usize = 16;
/// A field scoring this much is asked.
pub const MIN_FIELD_SCORE: u8 = 24;
pub const LINK_BITS: u32 = 17;
pub const TOLD_BITS: u32 = 20;
/// A field leads to nearer numbers if that saves half a bit (in 1/256 bits).
const MIN_GAIN: i16 = 128;

/// A unit of the current line: where it is, its length and hash without the delimiter.
#[derive(Clone, Copy, Default)]
pub struct Field {
    pub start: usize,
    pub len: usize,
    pub hash: u32,
}

/// What a place knows about the earlier fields of its line.
#[derive(Clone, Copy, Default)]
pub struct Link {
    key: u32,
    visits: u32,
    /// How well each field told the value here.
    scores: [u8; MAX_FIELDS],
    /// For numbers that had to be written out: by how many bits (times 256) the number that stood
    /// here with the same value of the field was nearer than the last one.
    gains: [i16; MAX_FIELDS],
    /// The field this place is equal to, and how reliably.
    pub equal_to: u8,
    pub equal_hits: u8,
}

#[derive(Clone, Copy, Default)]
struct Answer {
    slot: usize,
    key: u32,
    /// Position and hash of what stood here, 0 if there was nothing.
    position: u32,
    value: u32,
    asked: bool,
}

/// What the fields say about the next unit.
pub struct FieldAdvice {
    pub link: Link,
    answers: [Answer; MAX_FIELDS],
    /// This place has shown different values, so the fields were asked.
    varies: bool,
    /// Value of the best field.
    pub deciding_value: u32,
    /// Position, hash and score of the best answer.
    pub told: (u32, u32, u8),
    /// The field that leads to the nearest numbers.
    nearest: Option<usize>,
}

impl FieldAdvice {
    pub fn nearest_position(&self) -> usize {
        self.nearest.map_or(0, |j| self.answers[j].position as usize)
    }
}

impl LineModel {
    pub fn ask_fields(&mut self, now: &Outlook) -> FieldAdvice {
        let count = self.line.field_count;
        let row = &mut self.links[slot_of(now.place, LINK_BITS)];
        if row.key != now.place {
            *row = Link { key: now.place, ..Default::default() };
        }
        let link = *row;
        let mut advice = FieldAdvice {
            link,
            answers: [Answer::default(); MAX_FIELDS],
            varies: now.seen.place.recent[1].0 > 0,
            deciding_value: 0,
            told: (0, 0, MIN_FIELD_SCORE - 1),
            nearest: None,
        };
        let mut best = MIN_FIELD_SCORE - 1;
        if advice.varies {
            let mut gain = MIN_GAIN;
            for (j, &g) in link.gains[..count].iter().enumerate() {
                if g > gain {
                    gain = g;
                    advice.nearest = Some(j);
                }
            }
            // all of them are asked now and then, else only the good ones
            let probe = link.visits < 64 || link.visits >> 6 & 7 == 0;
            for j in 0..count {
                let score = link.scores[j];
                if !(probe || score >= MIN_FIELD_SCORE || advice.nearest == Some(j)) {
                    continue;
                }
                let field = self.line.fields[j].hash;
                let key = hash(hash(now.place, j as u32 + 600), field);
                let slot = slot_of(key, TOLD_BITS);
                advice.answers[j] = Answer { slot, key, asked: true, ..Default::default() };
                if score > best {
                    best = score;
                    advice.deciding_value = field;
                }
                let [found, position, value] = self.told_by_field[slot];
                if found == key {
                    advice.answers[j].position = position;
                    advice.answers[j].value = value;
                    if score > advice.told.2 {
                        advice.told = (position, value, score);
                    }
                }
            }
        }
        if best < MIN_FIELD_SCORE {
            // no field decides: the last one before the last unit
            let fields = &self.line.fields[..count];
            let earlier = fields.iter().rev().find(|f| f.start + f.len + 1 < now.pos);
            advice.deciding_value = earlier.map_or(0, |f| f.hash ^ 1);
        }
        advice
    }

    /// `body`: hash of the unit without its delimiter.
    pub fn learn_fields(
        &mut self,
        now: &Outlook,
        advice: &mut FieldAdvice,
        outcome: Outcome,
        number: Option<i64>,
        body: u32,
    ) {
        let count = self.line.field_count;
        // only what the latest value here would not have told counts
        let changed = outcome.hash != now.seen.place.recent[0].1;
        let link = &mut advice.link;
        if advice.varies {
            link.visits += 1;
            for (j, answer) in advice.answers[..count].iter().enumerate().filter(|(_, a)| a.asked) {
                if outcome.rank == SPELLED {
                    if let (Some(previous), Some(value)) = (now.previous_number, number) {
                        let gain = gain_of(&self.history, answer.position as usize, previous, value);
                        let old = link.gains[j] as i32;
                        link.gains[j] = (old + (gain - old) / 16) as i16;
                    }
                }
                let right = answer.value == outcome.hash;
                if answer.position > 0 && (changed || !right) {
                    let c = link.scores[j];
                    link.scores[j] = if right { c + (255 - c) / 8 + (c < 255) as u8 } else { c - c / 6 };
                }
                self.told_by_field[answer.slot] = [answer.key, now.pos as u32, outcome.hash];
            }
        }
        if outcome.len > 1 {
            let equal = link.equal_to as usize;
            if link.equal_hits > 0 && equal < count {
                if self.line.fields[equal].hash != body {
                    link.equal_hits /= 2;
                } else if changed {
                    link.equal_hits = (link.equal_hits + 1).min(16);
                }
            }
            if link.equal_hits == 0 {
                if let Some(j) = self.line.fields[..count].iter().rposition(|f| f.hash == body) {
                    link.equal_to = j as u8;
                    link.equal_hits = 1;
                }
            }
            if (advice.varies || changed) && count < MAX_FIELDS {
                self.line.fields[count] = Field { start: now.pos, len: outcome.len - 1, hash: body };
                self.line.field_count += 1;
            }
        }
        self.links[slot_of(now.place, LINK_BITS)] = advice.link;
    }
}

/// How much nearer to `value` the number at `position` is than `previous`, in 1/256 bits.
fn gain_of(history: &[u8], position: usize, previous: i64, value: i64) -> i32 {
    let distance = |a: i64, b: i64| (log2(a.wrapping_sub(b).unsigned_abs() as f32 + 1.0) * 256.0) as i32;
    if position == 0 {
        return 0;
    }
    match parse_number(&history[position..unit_end(history, position)]) {
        Some((told, _)) => distance(value, previous) - distance(value, told),
        None => 0,
    }
}
