//! Which earlier or computed units may come next, each text once, the likeliest sources first.

use super::fields::FieldAdvice;
use super::line_model::{LineModel, Outlook};
use super::math::slot_of;
use super::numbers::STATE_BITS;
use super::unit::{unit_end, unit_hash, ShortText, MAX_CANDIDATES};

/// Rank that stands for "none of the candidates": the unit was spelled.
pub const SPELLED: u32 = 15;
/// Computed candidates have ranks from here on.
const FIRST_COMPUTED: u32 = 8;
const RECALLED: u32 = 12;
const TOLD_BY_FIELD: u32 = 13;
/// At most this many candidates come from the histories.
const MAX_LISTED: u32 = 8;
/// From this score on, the best field's answer is tried before the histories.
const GOOD_FIELD: u8 = 96;

#[derive(Clone, Copy, Default)]
pub struct Candidate {
    /// Where the text was written before, 0 if it is computed.
    pub position: usize,
    pub hash: u32,
    /// One bit for every source that proposes it.
    pub sources: u32,
    pub rank: u32,
}

/// The text of a candidate: an earlier unit, or a computed one.
pub fn text_of<'a>(history: &'a [u8], computed: &'a [ShortText; 4], position: usize, rank: u32) -> &'a [u8] {
    if position == 0 {
        computed[(rank - FIRST_COMPUTED) as usize].as_bytes()
    } else {
        &history[position..unit_end(history, position)]
    }
}

/// Candidates found so far.
pub struct Candidates {
    items: [Candidate; MAX_CANDIDATES],
    count: usize,
    /// Hash of the first text the histories propose, 0 if none.
    pub favourite: u32,
}

impl std::ops::Deref for Candidates {
    type Target = [Candidate];
    fn deref(&self) -> &[Candidate] {
        &self.items[..self.count]
    }
}

impl Candidates {
    /// Adds a text, or only its source if the text is there already.
    fn add(&mut self, candidate: Candidate) {
        if !self.join(candidate) {
            self.items[self.count] = candidate;
            self.count += 1;
        }
    }

    fn join(&mut self, candidate: Candidate) -> bool {
        let same = self.items[..self.count].iter_mut().find(|c| c.hash == candidate.hash);
        same.map(|c| c.sources |= candidate.sources).is_some()
    }
}

impl LineModel {
    pub fn candidates(&self, now: &Outlook, advice: &FieldAdvice) -> ([ShortText; 4], Candidates) {
        let mut found = Candidates { items: [Candidate::default(); MAX_CANDIDATES], count: 0, favourite: 0 };
        // what followed the identifier just spelled
        if self.recalled > 0 && self.recalled < now.pos {
            let hash = self.hash_at(self.recalled);
            found.add(Candidate { position: self.recalled, hash, sources: 1 << 22, rank: RECALLED });
        }
        let computed = self.computed(now, advice);
        for (k, text) in computed.iter().enumerate().filter(|(_, t)| t.len > 0) {
            let hash = unit_hash(text.as_bytes());
            found.add(Candidate { position: 0, hash, sources: 1 << (15 + k), rank: FIRST_COMPUTED + k as u32 });
        }
        let (told, told_hash, score) = advice.told;
        let good = score >= GOOD_FIELD;
        if good {
            let position = told as usize;
            found.add(Candidate { position, hash: told_hash, sources: 1 << 23, rank: TOLD_BY_FIELD });
        }

        let seen = &now.seen;
        let aligned = (self.aligned as u32, 0);
        let none = (0, 0);
        // position and hash (0: not known yet)
        let sources = [
            (if self.aligned_run > 0 { aligned } else { none }, 0),
            (seen.place_and_last_two.recent[0], 13),
            (seen.last_unit.recent[0], 1),
            (seen.previous_value.recent[0], 14),
            (if good { none } else { (told, told_hash) }, 23),
            (seen.last_line.recent[0], 2),
            (seen.place.recent[0], 3),
            (seen.last_two.recent[0], 4),
            (seen.last_unit.recent[1], 5),
            (seen.place.recent[1], 6),
            (seen.last_line.recent[1], 7),
            (seen.place.recent[2], 8),
            (seen.last_unit.recent[2], 9),
            (seen.place.recent[3], 10),
            (seen.place.recent[4], 11),
            (seen.place.recent[5], 12),
            (if now.new && self.aligned_run == 0 { aligned } else { none }, 19),
            ((now.relatives[0], 0), 20),
            ((now.relatives[1], 0), 21),
        ];
        let mut rank = 0;
        for ((position, hash), source) in sources {
            let position = position as usize;
            if position == 0 || position >= now.pos {
                continue;
            }
            let hash = if hash != 0 { hash } else { self.hash_at(position) };
            if found.favourite == 0 {
                found.favourite = hash;
            }
            let candidate = Candidate { position, hash, sources: 1 << source, rank };
            if rank < MAX_LISTED {
                let before = found.count;
                found.add(candidate);
                rank += (found.count > before) as u32;
            } else {
                found.join(candidate);
            }
        }
        (computed, found)
    }

    fn hash_at(&self, position: usize) -> u32 {
        unit_hash(&self.history[position..unit_end(&self.history, position)])
    }

    /// Values that were perhaps never seen but follow from how this place behaved:
    /// the time of the line, another number plus an offset, the same step again, an equal field.
    fn computed(&self, now: &Outlook, advice: &FieldAdvice) -> [ShortText; 4] {
        let mut texts = [ShortText::default(); 4];
        let link = &advice.link;
        if link.equal_hits >= 2 && (link.equal_to as usize) < self.line.field_count && now.after > 0 {
            let field = self.line.fields[link.equal_to as usize];
            let body = &self.history[field.start..field.start + field.len];
            texts[3] = ShortText::new(body, self.history[now.after - 1]).unwrap_or_default();
        }
        let state = &self.numbers.states[slot_of(now.place, STATE_BITS)];
        if state.key != now.place || state.seen < 2 {
            return texts;
        }
        let width = if state.zero_padded { state.max_width } else { 1 };
        let render = |value: i64| ShortText::number(value, width, state.delimiter);
        if self.line.epoch > 0 && state.epoch > 0 {
            let mut best = 0;
            for k in 1..3 {
                if state.clock_hits[k] > state.clock_hits[best] {
                    best = k;
                }
            }
            if state.clock_hits[best] >= 2 {
                texts[0] = render(state.clock_value(self.line.epoch, best));
            }
        }
        if state.leader_hits >= 2 && (state.leader as usize) < self.line.number_count {
            let value = self.line.numbers[state.leader as usize].wrapping_add(state.leader_offset);
            if value >= 0 {
                texts[1] = render(value);
            }
        }
        if state.step_repeats >= 1 {
            let value = state.value.wrapping_add(state.step);
            if value >= 0 {
                texts[2] = render(value);
            }
        }
        texts
    }
}
