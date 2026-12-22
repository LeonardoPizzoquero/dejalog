//! Writes a unit that no candidate got right: a number as a difference, or a spelled text.

use super::coder::{Coder, DryRun};
use super::differences::{DigitGuess, Guide, Guides, GUIDES};
use super::line_model::LineModel;
use super::math::hash;
use super::numbers::{magnitude, way, Contexts, Format, NumberState, NUMBER_CONTEXTS};
use super::speller::Situation;
use super::spelling::Spelling;
use super::unit::{digit_count, parse_number, unit_end, ShortText};

/// The earlier numbers this one may be close to, by way.
type References = [Option<i64>; way::COUNT];

/// Kinds of histograms of differences.
mod kind {
    /// Plus 0, 1 or 2 for how the number before moved.
    pub const LAST: u32 = 4100;
    pub const CARRIED: u32 = 4110;
    pub const AFTER_WORD: u32 = 4111;
    pub const BY_FIELD: u32 = 4112;
    pub const SAME_WIDTH: u32 = 4120;
    pub const IN_LINE: u32 = 4121;
    pub const BY_LINE: u32 = 4130;
}

/// The histograms that apply to a number.
#[derive(Default)]
struct GuideSet {
    guides: Guides,
    kinds: [u32; GUIDES],
    /// The main one regardless of the last step: it only learns, and new ones start from it.
    parent: Option<(usize, Guide, u32)>,
}

/// What stays the same while a number is written.
struct NumberContext {
    key: u32,
    state: NumberState,
    references: References,
    last_unit: u32,
    outcomes: u32,
    line_template: u32,
    /// How long ago this place was seen, as a power of two.
    age: u32,
    /// See `room_for_carry`.
    room: u32,
    number_before: i64,
    previous_move: i64,
    first_move: i64,
    carried_move: i64,
    direction: u32,
}

impl NumberContext {
    /// Every reference has its own statistics.
    fn difference(&self, way: usize) -> Contexts {
        let s = &self.state;
        let key = hash(self.key, way as u32 + 4000);
        let reference = self.references[way].unwrap_or(0);
        let scale = 10i64.pow(s.width.max(1) as u32 - 1);
        let top = (reference.max(0) / scale).min(10) as u32;
        [
            hash(key, 0),
            hash(key, 256 + self.outcomes),
            way as u32 + 7,
            hash(key, 1024 + s.move_bits as u32),
            hash(hash(key, if way == way::CARRIED { self.room } else { self.last_unit }), 5),
            hash(hash(key, s.step as u32), 6),
            hash(hash(key, magnitude(s.step)), 900 + magnitude(s.step_before)),
            hash(hash(key, self.carried_move.clamp(-100, 100) as u32), 7),
            hash(hash(key, top << 2 | self.direction), 8),
            hash(hash(key, self.first_move as u32), 9),
            hash(hash(key, self.previous_move as u32), 10),
            hash(hash(key, magnitude(self.previous_move)), 3000 + s.move_bits as u32),
            hash(hash(key, self.line_template), 11),
            hash(hash(key, self.age), 12),
            // at any place: how numbers of this width go on after such a step
            hash(hash(way as u32 + 50, magnitude(s.step)), s.width as u32),
            // how far the reference is from the number before it
            hash(hash(key, magnitude(reference.wrapping_sub(self.number_before))), 13),
        ]
    }

    /// `detail`: what matters most for this question.
    fn format(&self, question: u32, detail: u32) -> Contexts {
        let key = hash(self.key, question);
        let detailed = hash(key, 1000 + detail);
        let contexts = [
            key,
            hash(key, 300 + self.outcomes),
            question,
            detailed,
            hash(hash(key, self.line_template), 3),
            hash(hash(question, detail), 4),
            hash(hash(key, self.last_unit), 5),
            hash(detailed, self.outcomes),
        ];
        std::array::from_fn::<_, NUMBER_CONTEXTS, _>(|i| contexts[i & 7])
    }
}

/// The least that must have passed if the number before moved on, else how close the wrap is.
fn room_for_carry(state: &NumberState, carried: i64) -> u32 {
    let least = carried.wrapping_sub(state.value);
    if carried == 0 {
        1000 + (state.value / (state.modulus() / 8).max(1)).clamp(0, 8) as u32
    } else if least > 0 {
        let bits = 64 - least.leading_zeros();
        bits * 4 + if bits > 2 { (least >> (bits - 3)) as u32 & 3 } else { 0 }
    } else {
        999
    }
}

impl LineModel {
    /// Returns the length; the text is appended to the history.
    pub fn fresh<C: Coder>(&mut self, coder: &mut C, src: &[u8], pos: usize, counterparts: [usize; 2]) -> usize {
        let last_unit = self.last_units[0];
        let index = self.numbers.at(self.place);
        let after_word = self.numbers.at(hash(self.place, last_unit ^ 0x3333));
        let state = self.numbers.states[index];
        let after_word = self.numbers.states[after_word];
        let carried = state.carry(self.line.carried_move);
        let references = self.references(&state, &after_word, carried);
        let guide_set = self.guide_set(&state, &references, carried);
        let usual = |text: &&[u8]| state.seen > 0 && text.last() == Some(&state.delimiter);
        self.numbers.set_rejected(self.rejected.iter().filter(usual).filter_map(|t| Some(parse_number(t)?.0)));

        let context = NumberContext {
            key: self.stats_place,
            state,
            references,
            last_unit,
            outcomes: self.hit_history & 0xFF,
            line_template: self.line_template,
            age: if counterparts[0] > 0 { 32 - ((pos - counterparts[0]) as u32).leading_zeros() } else { 0 },
            room: room_for_carry(&state, carried),
            number_before: self.line.number_before,
            previous_move: self.line.previous_move,
            first_move: self.line.first_move,
            carried_move: self.line.carried_move,
            direction: self.line.direction(),
        };
        let spelling = Spelling { pos, counterparts, guides: &guide_set.guides, state: &state };

        let mut way = way::SPELL;
        if state.seen > 0 {
            for (w, _) in references.iter().enumerate().filter(|(_, r)| r.is_some()) {
                if state.cost[w] < state.cost[way] {
                    way = w;
                }
            }
        }
        let mut written = None;
        if way != way::SPELL {
            self.numbers.cost = 0.0;
            written = self.write_difference(coder, src, &context, way);
            if written.is_some() {
                self.numbers.states[index].paid(way, self.numbers.cost);
            }
        }
        let len = written.unwrap_or_else(|| {
            way = way::SPELL;
            let before = self.speller.cost;
            let len = self.spell(coder, src, &spelling);
            if state.seen > 0 {
                self.numbers.states[index].paid(way::SPELL, (self.speller.cost - before) as f32);
            }
            len
        });

        if let Some((value, _)) = parse_number(&self.history[pos..pos + len]) {
            let mut move_bits = 0;
            if state.seen > 0 {
                self.try_other_ways(value, len, way, index, &context, &spelling);
                self.learn_differences(&guide_set, value, state.width as usize);
                move_bits = 64 - value.wrapping_sub(state.value).unsigned_abs().leading_zeros();
            }
            self.numbers.states[index].move_bits = move_bits as u8;
        }
        len
    }

    fn references(&self, state: &NumberState, after_word: &NumberState, carried: i64) -> References {
        let mut references = [None; way::COUNT];
        references[way::AFTER_WORD] = (after_word.seen > 0).then_some(after_word.value);
        if state.seen == 0 {
            return references;
        }
        let (before, first_move) = (self.line.number_before, self.line.first_move);
        references[way::SAME_PLACE] = Some(state.value);
        references[way::SAME_WIDTH] = (state.width > 4).then(|| self.numbers.last_of_width[state.width as usize]);
        references[way::IN_LINE] = (before >= 0).then_some(before);
        references[way::CARRIED] = Some(state.value.wrapping_sub(carried));
        references[way::FIRST_MOVE] = (first_move != 0).then_some(state.value.wrapping_add(first_move));
        references[way::SAME_STEP] =
            (state.seen > 1 && state.step != 0).then_some(state.value.wrapping_add(state.step));
        references[way::BY_FIELD] = self.field_reference;
        references
    }

    /// Up to four guides: the last number here, by how the number before moved; the carried one, the one
    /// the best field leads to or the last after the same word; the last of this width or in the line;
    /// and the main one of these by the kind of the line before.
    fn guide_set(&mut self, state: &NumberState, references: &References, carried: i64) -> GuideSet {
        let mut set = GuideSet::default();
        if state.seen == 0 || state.max_width > 17 {
            return set;
        }
        let first_known =
            |choices: &[(usize, u32)]| choices.iter().find_map(|&(way, kind)| Some((references[way]?, kind)));
        let carries = carried != 0;
        let chosen = [
            Some((state.value, kind::LAST + self.line.direction())),
            if carries {
                first_known(&[(way::CARRIED, kind::CARRIED)])
            } else {
                first_known(&[(way::BY_FIELD, kind::BY_FIELD), (way::AFTER_WORD, kind::AFTER_WORD)])
            },
            first_known(&[(way::SAME_WIDTH, kind::SAME_WIDTH), (way::IN_LINE, kind::IN_LINE)]),
        ];
        let key = self.stats_place;
        for (i, (reference, kind)) in chosen.into_iter().enumerate().filter_map(|(i, c)| Some((i, c?))) {
            set.kinds[i] = kind;
            set.guides[i] = Some(Guide { reference, histogram: self.differences.at(hash(key, kind)) });
        }
        let main = carries as usize;
        if let Some(guide) = set.guides[main] {
            const INHERITED: f32 = 0.15;
            let mut adopt = |kind: u32| {
                let histogram = self.differences.adopt(guide.histogram, hash(key, kind), INHERITED);
                Some(Guide { histogram, ..guide })
            };
            set.kinds[3] = hash(self.line_template, kind::BY_LINE);
            set.guides[3] = adopt(set.kinds[3]);
            // the main one by the size of the last step here
            set.parent = Some((main, guide, set.kinds[main]));
            set.kinds[main] = hash(state.step_class as u32, set.kinds[main] + 40);
            set.guides[main] = adopt(set.kinds[main]);
        }
        set
    }

    /// `None` if the unit is not a number written as usual; nothing is appended then.
    fn write_difference<C: Coder>(
        &mut self,
        coder: &mut C,
        src: &[u8],
        context: &NumberContext,
        way: usize,
    ) -> Option<usize> {
        const USUAL: u32 = 11;
        const PADDED: u32 = 21;
        const SAME_DELIMITER: u32 = 31;
        let NumberState { width, delimiter, zero_padded, .. } = context.state;
        let unit = &src[..unit_end(src, 0)];
        let number = parse_number(unit);
        let padded = number.is_some_and(|(v, w)| w == digit_count(v).max(width));
        let usual = padded || number.is_some_and(|(v, w)| w == digit_count(v));
        let contexts = context.format(USUAL, (way as u32) << 8 | width as u32);
        if !self.numbers.format(coder, usual, Format::Usual, &contexts) {
            return None;
        }
        let reference = context.references[way].unwrap_or(0);
        let difference = number.map_or(0, |n| n.0).wrapping_sub(reference);
        let difference = self.numbers.difference(coder, difference, reference, way, &context.difference(way));
        let value = reference.wrapping_add(difference);
        let digits = digit_count(value);
        let contexts = context.format(PADDED, (digits as u32) << 1 | zero_padded as u32);
        let padded = digits < width && self.numbers.format(coder, padded, Format::Padded, &contexts);
        let text = ShortText::number(value.max(0), if padded { width } else { digits }, delimiter);
        let written = text.as_bytes();
        self.history.extend_from_slice(&written[..written.len() - 1]);

        let last = unit.last().copied().unwrap_or(0);
        let contexts = context.format(SAME_DELIMITER, (text.len as u32) << 8 | delimiter as u32);
        let last = if self.numbers.format(coder, last == delimiter, Format::SameDelimiter, &contexts) {
            delimiter
        } else {
            let situation = Situation {
                contexts: std::array::from_fn(|i| hash(context.key, 77 + i as u32 / 4)),
                earlier: [0; 3],
                place: 1,
                progress: 0,
                shape: 64,
                rejected: &[],
                guess: DigitGuess::none(0),
            };
            self.speller.byte(coder, last, &situation)
        };
        self.history.push(last);
        Some(text.len)
    }

    /// Learns what the other ways to write this number would have cost.
    fn try_other_ways(
        &mut self,
        value: i64,
        len: usize,
        used: usize,
        index: usize,
        context: &NumberContext,
        spelling: &Spelling,
    ) {
        let state = &context.state;
        for way in 0..way::COUNT {
            // the worse a way has been, the more rarely it is looked at
            let excess = state.cost[way] - state.cost[used];
            let interval = if excess > 5.0 {
                32
            } else if excess > 2.5 {
                8
            } else if excess > 1.2 {
                2
            } else {
                1
            };
            if way == used || (state.seen > 16 && state.seen % interval != 0) {
                continue;
            }
            let bits = if way == way::SPELL {
                let before = self.speller.cost;
                let unit = self.history.split_off(spelling.pos);
                debug_assert_eq!(unit.len(), len);
                self.spell(&mut DryRun, &unit, spelling);
                (self.speller.cost - before) as f32
            } else if let Some(reference) = context.references[way] {
                self.numbers.cost = 1.0;
                let difference = value.wrapping_sub(reference);
                self.numbers.difference(&mut DryRun, difference, reference, way, &context.difference(way));
                self.numbers.cost
            } else {
                continue;
            };
            self.numbers.states[index].paid(way, bits);
        }
    }

    fn learn_differences(&mut self, set: &GuideSet, value: i64, width: usize) {
        let used = (0..GUIDES).filter_map(|i| Some((i, set.guides[i]?, set.kinds[i])));
        for (i, guide, kind) in used.chain(set.parent) {
            self.differences.learn(guide.histogram, i, width, value.wrapping_sub(guide.reference));
            if self.place != self.stats_place {
                self.differences.adopt(guide.histogram, hash(self.place, kind), 0.4);
            }
        }
    }
}
