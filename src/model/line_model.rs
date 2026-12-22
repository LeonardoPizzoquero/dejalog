//! Predicts a log unit by unit: tries earlier units as candidates, and spells what none of them gets right.

use super::candidates::{text_of, Candidate, Candidates, SPELLED};
use super::coder::Coder;
use super::counter::{confidence, update_context, CounterTable, Trust};
use super::dictionary::{identifier_key, Dictionary};
use super::differences::DifferenceModel;
use super::fields::{Field, FieldAdvice, Link, LINK_BITS, MAX_FIELDS, TOLD_BITS};
use super::history::{PlaceHistory, PlaceTable};
use super::math::{hash, slot_of, stretch};
use super::mixer::{Learning, MixerStack};
use super::numbers::{magnitude, NumberModel, NumberState, STATE_BITS};
use super::refine::Refinements;
use super::speller::Speller;
use super::unit::{is_word, parse_number, unit_end, unit_hash, ShortText, MAX_CANDIDATES, MAX_UNIT};

const UNIT_CONTEXTS: usize = 22;
const UNIT_INPUTS: usize = 3 * UNIT_CONTEXTS + 6;
pub const MAX_LINE_NUMBERS: usize = 16;
/// Shortest unit, with its delimiter, that the dictionary keeps.
const MIN_IDENTIFIER: usize = 5;
/// Contexts for whole units: the first ones adapt fast.
const FAST_CONTEXTS: usize = 2;
pub const FAMILY_BITS: u32 = 17;
pub const FAMILY_NUMBER_BITS: u32 = 14;

/// What the current line has shown so far. Starts over on every line.
pub struct LineState {
    pub start: usize,
    pub unit_index: u32,
    pub numbers: [i64; MAX_LINE_NUMBERS],
    pub number_count: usize,
    /// The last number of the line, -1 if there is none yet.
    pub number_before: i64,
    /// How the last number moved since the earlier line, and the first movement of the line.
    pub previous_move: i64,
    pub first_move: i64,
    /// The last movement including what was carried over from the places before it.
    pub carried_move: i64,
    /// Absolute time in seconds named in this line, 0 if none.
    pub epoch: i64,
    pub fields: [Field; MAX_FIELDS],
    pub field_count: usize,
}

impl LineState {
    fn starting_at(start: usize) -> Self {
        LineState {
            start,
            unit_index: 0,
            numbers: [0; MAX_LINE_NUMBERS],
            number_count: 0,
            number_before: -1,
            previous_move: 0,
            first_move: 0,
            carried_move: 0,
            epoch: 0,
            fields: [Field::default(); MAX_FIELDS],
            field_count: 0,
        }
    }

    /// Which way the last number moved: 0 down, 1 not at all, 2 up.
    pub fn direction(&self) -> u32 {
        (self.previous_move.signum() + 1) as u32
    }
}

/// The six histories consulted for every unit, by what they are keyed on.
#[derive(Clone, Copy)]
pub struct Histories<T> {
    pub place: T,
    pub last_unit: T,
    pub last_line: T,
    pub last_two: T,
    pub place_and_last_two: T,
    pub previous_value: T,
}

/// Everything known about the next unit before looking at it.
pub struct Outlook {
    pub pos: usize,
    pub place: u32,
    pub family: u32,
    /// Nothing was ever seen at this place.
    pub new: bool,
    rows: Histories<usize>,
    pub seen: Histories<PlaceHistory>,
    /// Units that followed the same last two units elsewhere, only for new places.
    pub relatives: [u32; 2],
    /// The last number at this place.
    pub previous_number: Option<i64>,
    /// The earlier unit that corresponds best to this one, where it ends, and its hash.
    pub counterpart: usize,
    pub after: usize,
    pub previous_value: u32,
    /// Width and top digits of the number after the counterpart: a carry may be due.
    number_ahead: u32,
}

/// How a unit was settled: the rank of the right candidate (or `SPELLED`), its hash and its length.
#[derive(Clone, Copy)]
pub struct Outcome {
    pub rank: u32,
    pub hash: u32,
    pub len: usize,
}

/// Candidates turned down for the unit being spelled.
pub struct Rejected {
    pub text: [[u8; MAX_UNIT]; MAX_CANDIDATES],
    pub len: [usize; MAX_CANDIDATES],
    pub count: usize,
}

impl Rejected {
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        self.text.iter().zip(&self.len).take(self.count).map(|(t, &n)| &t[..n])
    }
}

/// The complete state shared by compressor and decompressor.
pub struct LineModel {
    /// Everything coded so far, after a line break that stands for the start of the file.
    pub history: Vec<u8>,
    by: Histories<PlaceTable>,
    /// By the last two units: the last two values that followed, and the state of the last number.
    family_values: Vec<[u32; 3]>,
    pub family_numbers: Vec<NumberState>,
    /// By place: which fields decide it. By place, field and its value: what stood there.
    pub links: Vec<Link>,
    pub told_by_field: Vec<[u32; 3]>,
    /// The number that stood here when the most helpful field had the same value.
    pub field_reference: Option<i64>,
    counters: CounterTable,
    trust: Trust,
    mixer: MixerStack<UNIT_INPUTS, 6>,
    refine: Refinements<3>,
    decisions: u64,
    pub speller: Speller,
    pub numbers: NumberModel,
    pub differences: DifferenceModel,
    pub dictionary: Dictionary,
    /// What followed the identifier just spelled when it was written before, 0 if nothing.
    pub recalled: usize,
    pub line: LineState,
    /// The place in the line: what came before it, with numbers masked.
    pub place: u32,
    /// Key for statistics: the place, or its family if the place is new.
    pub stats_place: u32,
    /// The last unit with numbers and surprises masked, and the last two of them together.
    last_token: u32,
    family: u32,
    /// Templates of the line before, and of the two lines before.
    pub line_template: u32,
    previous_template: u32,
    pub last_units: [u32; 2],
    /// Outcomes of the last units, four bits each.
    pub hit_history: u32,
    /// Position in an earlier line that corresponds to this one, and for how many units it was right.
    pub aligned: usize,
    pub aligned_run: u32,
    misses: u32,
    pub rejected: Rejected,
}

impl LineModel {
    pub fn new() -> Self {
        LineModel {
            history: vec![b'\n'],
            by: Histories {
                place: PlaceTable::new(18),
                last_unit: PlaceTable::new(20),
                last_line: PlaceTable::new(18),
                last_two: PlaceTable::new(20),
                place_and_last_two: PlaceTable::new(20),
                previous_value: PlaceTable::new(20),
            },
            family_values: vec![[0; 3]; 1 << FAMILY_BITS],
            family_numbers: vec![NumberState::default(); 1 << FAMILY_NUMBER_BITS],
            links: vec![Link::default(); 1 << LINK_BITS],
            told_by_field: vec![[0; 3]; 1 << TOLD_BITS],
            field_reference: None,
            counters: CounterTable::new(23, 0),
            trust: Trust::new(UNIT_CONTEXTS),
            mixer: MixerStack::new([1792, 2048, 5120, 2048, 1024, 3584], [56, 1024, 1024], 0.0158),
            refine: Refinements::new([224, 4096, 8192], 0.19),
            decisions: 0,
            speller: Speller::new(21),
            numbers: NumberModel::new(),
            differences: DifferenceModel::new(),
            dictionary: Dictionary::new(),
            recalled: 0,
            line: LineState::starting_at(1),
            place: 0,
            stats_place: 0,
            last_token: 0,
            family: 0,
            line_template: 0,
            previous_template: 0,
            last_units: [0; 2],
            hit_history: 0,
            aligned: 0,
            aligned_run: 0,
            misses: 0,
            rejected: Rejected { text: [[0; MAX_UNIT]; MAX_CANDIDATES], len: [0; MAX_CANDIDATES], count: 0 },
        }
    }

    /// Codes the unit at the start of `src` and learns from it. A decoder passes an empty `src`.
    /// Returns its length; the text itself is appended to the history.
    pub fn unit<C: Coder>(&mut self, coder: &mut C, src: &[u8]) -> usize {
        let now = self.survey();
        let mut advice = self.ask_fields(&now);
        let (computed, candidates) = self.candidates(&now, &advice);
        self.stats_place = if now.new { hash(now.family, 0x51ED) } else { now.place };
        let hit = self.try_candidates(coder, src, &now, &advice, &computed, &candidates);
        let outcome = hit.unwrap_or_else(|| {
            self.aligned_run = 0;
            self.misses += 1;
            // stay aligned with the earlier line, unless everything is new
            self.aligned = if now.new && self.misses > 3 { 0 } else { now.after };
            self.reject(&computed, &candidates);
            let second = self.second_counterpart(&now, &advice);
            let len = self.fresh(coder, src, now.pos, [now.counterpart, second]);
            Outcome { rank: SPELLED, hash: unit_hash(&self.history[now.pos..now.pos + len]), len }
        });
        self.remember(&now, &mut advice, outcome);
        outcome.len
    }

    fn survey(&mut self) -> Outlook {
        let (place, family) = (self.place, self.family);
        let [last, before] = self.last_units;
        let after_last = hash(place, last);
        let mut rows = Histories {
            place: self.by.place.at(place),
            last_unit: self.by.last_unit.at(after_last),
            last_line: self.by.last_line.at(hash(place, self.previous_template ^ 0x55)),
            last_two: self.by.last_two.at(hash(last, hash(before, 3))),
            place_and_last_two: self.by.place_and_last_two.at(hash(after_last, hash(before, 9))),
            previous_value: 0,
        };
        let here = self.by.place.rows[rows.place];
        let new = here.recent[0].0 == 0;
        let mut relatives = [0u32; 2];
        if new {
            let [key, first, second] = self.family_values[slot_of(family, FAMILY_BITS)];
            if key == family {
                relatives = [first, second];
            }
            self.inherit_number(place, family);
        }
        let state = &self.numbers.states[slot_of(place, STATE_BITS)];
        let previous_number = (state.key == place && state.seen > 0).then_some(state.value);
        let counterpart = if !new {
            here.recent[0].0 as usize
        } else if self.aligned > 0 {
            self.aligned
        } else {
            relatives[0] as usize
        };
        let (mut previous_value, mut number_ahead, mut after) = (0, 0, 0);
        if counterpart > 0 {
            after = unit_end(&self.history, counterpart);
            previous_value = unit_hash(&self.history[counterpart..after]);
            let next = &self.history[after..unit_end(&self.history, after)];
            if let Some((value, width)) = parse_number(next) {
                let top = (value / 10i64.pow(width.max(2) as u32 - 2)) as u32 + 1;
                number_ahead = (width as u32) << 8 | top;
            }
        }
        rows.previous_value = self.by.previous_value.at(hash(place, hash(previous_value, 5)));
        Outlook {
            pos: self.history.len(),
            place,
            family,
            new,
            rows,
            seen: Histories {
                place: here,
                last_unit: self.by.last_unit.rows[rows.last_unit],
                last_line: self.by.last_line.rows[rows.last_line],
                last_two: self.by.last_two.rows[rows.last_two],
                place_and_last_two: self.by.place_and_last_two.rows[rows.place_and_last_two],
                previous_value: self.by.previous_value.rows[rows.previous_value],
            },
            relatives,
            previous_number,
            counterpart,
            after,
            previous_value,
            number_ahead,
        }
    }

    /// Asks "is it this one?" for each candidate, until one is right.
    fn try_candidates<C: Coder>(
        &mut self,
        coder: &mut C,
        src: &[u8],
        now: &Outlook,
        advice: &FieldAdvice,
        computed: &[ShortText; 4],
        candidates: &Candidates,
    ) -> Option<Outcome> {
        let [last, before] = self.last_units;
        let (line, two_lines) = (self.line_template, self.previous_template);
        let outcomes = self.hit_history;
        let moves = ((self.line.previous_move.clamp(-2, 2) + 2) * 5 + self.line.first_move.clamp(-2, 2) + 2) as u32;
        let direction = self.line.direction();
        let aligned_run = self.aligned_run.min(15);
        let run = match aligned_run {
            0 => 0,
            1..=3 => 1,
            4..=14 => 2,
            _ => 3,
        };
        // the place alone, after the last unit, after the last two lines, with its previous value,
        // together with how the units just before it went, and after a line of that kind
        let keys = |k: u32| -> [u32; 6] {
            [
                k,
                hash(k, last),
                hash(k, two_lines),
                hash(k, now.previous_value),
                hash(k, (outcomes & 0xFFF) + 7000),
                hash(hash(k, line), 4321),
            ]
        };
        let stats = self.stats_place;
        let stats_keys = keys(stats);
        for (j, &Candidate { position, hash: value, sources, rank }) in candidates.iter().enumerate() {
            let text = text_of(&self.history, computed, position, rank);
            let len = text.len();
            // the step a number would make here
            let step = match (now.previous_number, parse_number(text)) {
                (Some(a), Some((b, _))) => {
                    let d = b.wrapping_sub(a);
                    Some(if d.unsigned_abs() < 100 { d as u32 ^ 0x1000 } else { magnitude(d) + 500 })
                }
                _ => None,
            };
            // how long ago the value was written, as a power of two
            let age = if position == 0 { 31 } else { (32 - ((now.pos - position) as u32).leading_zeros()).min(30) };
            let contexts = |keys: &[u32; 6]| -> [u32; UNIT_CONTEXTS] {
                let [place, after_last, after_lines, with_previous, with_outcomes, after_line] = *keys;
                let c = [
                    hash(place, rank),
                    hash(place, (now.seen.place.outcomes & 0xFFF) << 4 | rank),
                    hash(place, value),
                    hash(value, last),
                    hash(value, hash(last, before)),
                    hash(outcomes & 0xFFFFFF, rank),
                    hash(after_lines, value),
                    hash(sources, rank << 8 | aligned_run),
                    hash(after_last, value),
                    hash(hash(place, candidates.favourite), value),
                    hash(hash(place, sources), rank),
                    hash(hash(now.seen.last_unit.outcomes & 0xFFF, sources), rank),
                    hash(hash(after_last, before), value),
                    hash(with_previous, hash(value, 1)),
                    hash(hash(place, moves + 64), rank),
                    hash(hash(place, now.number_ahead + 900), (sources & 8) << 4 | rank),
                    hash(with_outcomes, rank),
                    hash(hash(place, age + 300), rank),
                    hash(after_line, rank),
                    hash(hash(now.seen.last_line.outcomes & 0xFFF, sources), rank),
                    match step {
                        Some(d) => hash(hash(place, direction + 1200), d),
                        None => hash(after_line, value),
                    },
                    // with the value of the field that decides this place
                    hash(hash(place, advice.deciding_value), hash(value, 2)),
                ];
                std::array::from_fn(|i| hash(c[i], i as u32 + 99))
            };
            let used = contexts(&stats_keys);
            let (index, counts) = self.counters.all(used);
            let reading = self.trust.look(&counts, (rank > 0) as usize, 0.00002);
            let mut x = [0f32; UNIT_INPUTS];
            for i in 0..UNIT_CONTEXTS {
                x[i] = reading.stretched[i] * if counts[i] & 127 < 3 { 0.6 } else { 1.0 };
                x[UNIT_CONTEXTS + i] = (reading.probability[i] - 0.5) * 2.0;
                x[2 * UNIT_CONTEXTS + i] = reading.trusted[i];
            }
            x[UNIT_INPUTS - 6] = stretch(reading.average);
            x[UNIT_INPUTS - 5] = reading.average * 2.0 - 1.0;
            x[UNIT_INPUTS - 4] = (candidates.len() - j) as f32 * 0.05;
            x[UNIT_INPUTS - 3] = aligned_run as f32 * 0.03;
            x[UNIT_INPUTS - 2] = sources.count_ones().min(8) as f32 * 0.1;
            x[UNIT_INPUTS - 1] = 0.4;
            // the value at this place, after one unit, after two, after the previous value
            let known = confidence(counts[2]) << 6
                | confidence(counts[8]) << 4
                | confidence(counts[12]) << 2
                | confidence(counts[13]);
            // computed or recalled candidates have ranks from 8 on
            let special = rank > 7;
            let r = rank as usize;
            let select = [
                r << 7 | (stats & 127) as usize,
                (if special { 3 } else { r.min(2) }) * 512
                    + ((sources & 31) << 4 | (now.seen.place.outcomes & 15)) as usize,
                (hash(stats, 3) as usize & 1023) * 5 + if special { 4 } else { r.min(3) },
                hash(sources, rank << 2 | run as u32) as usize & 2047,
                (age << 5 | (outcomes & 15) << 1 | (rank == 0) as u32) as usize,
                r << 8 | known,
            ];
            let select_top =
                [r << 2 | run, hash(stats, rank.min(3) + 70) as usize & 1023, hash(sources, rank + 90) as usize & 1023];
            let mixed = self.mixer.mix(&x, select, select_top);
            let refined = [
                r << 4 | aligned_run as usize,
                hash(stats, rank + 50) as usize & 4095,
                hash(stats_keys[5], rank + 60) as usize & 8191,
            ];
            let p = self.refine.get(mixed, refined);
            let right = src.starts_with(text) && (len == MAX_UNIT || !is_word(text[len - 1]));
            let right = coder.bit(right, p.clamp(0.000002, 0.999998));

            self.decisions += 1;
            let rate = 0.0037 + 0.02 / (1.0 + self.decisions as f32 / 3000.0);
            self.mixer.learn(&x, right, Learning { rate, young: 0.003, cut: 0.0001 });
            self.refine.learn(right);
            self.trust.learn(&reading, &counts, right);
            let limit = |i: usize| if i < FAST_CONTEXTS { 20 } else { 120 };
            for (i, &slot) in index.iter().enumerate() {
                update_context(&mut self.counters.slots[slot].1, right, limit(i));
            }
            if now.new {
                // the place itself learns too, for the next visit
                let own = contexts(&keys(now.place));
                let (own_index, _) = self.counters.all(own);
                for i in 0..UNIT_CONTEXTS {
                    if own[i] != used[i] {
                        update_context(&mut self.counters.slots[own_index[i]].1, right, limit(i));
                    }
                }
            }
            if right {
                if position == 0 {
                    self.history.extend_from_slice(computed[r - 8].as_bytes());
                    // go on after the previous unit at this place
                    self.aligned = now.after;
                } else {
                    self.history.extend_from_within(position..position + len);
                    self.aligned = position + len;
                }
                self.aligned_run += 1;
                self.misses = 0;
                return Some(Outcome { rank, hash: value, len });
            }
        }
        None
    }

    fn reject(&mut self, computed: &[ShortText; 4], candidates: &[Candidate]) {
        self.rejected.count = candidates.len();
        for (j, c) in candidates.iter().enumerate() {
            let text = text_of(&self.history, computed, c.position, c.rank);
            self.rejected.text[j][..text.len()].copy_from_slice(text);
            self.rejected.len[j] = text.len();
        }
    }

    /// The second earlier unit to align with while spelling. Prefers the number a helpful field leads to.
    fn second_counterpart(&mut self, now: &Outlook, advice: &FieldAdvice) -> usize {
        let told = advice.nearest_position();
        self.field_reference =
            if told > 0 { parse_number(&self.history[told..unit_end(&self.history, told)]).map(|n| n.0) } else { None };
        let (after_unit, after_line) = (now.seen.last_unit.recent[0].0, now.seen.last_line.recent[0].0);
        if self.field_reference.is_some() {
            told
        } else if after_unit > 0 {
            after_unit as usize
        } else {
            after_line as usize
        }
    }

    /// Learns from the unit just coded and moves on to the next place.
    fn remember(&mut self, now: &Outlook, advice: &mut FieldAdvice, outcome: Outcome) {
        let Outcome { rank, hash: value, len } = outcome;
        let (pos, place) = (now.pos, now.place);
        let end = pos + len;
        let last = self.history[end - 1];
        let [last_unit, _] = self.last_units;
        let number = parse_number(&self.history[pos..end]);
        if let Some((v, width)) = number {
            self.learn_number(place, now.family, last_unit, v, width, last);
        }
        self.by.place.rows[now.rows.place].push(pos, value, rank);
        self.by.last_unit.rows[now.rows.last_unit].push(pos, value, rank);
        self.by.last_line.rows[now.rows.last_line].push(pos, value, rank);
        self.by.last_two.rows[now.rows.last_two].push(pos, value, rank);
        self.by.place_and_last_two.rows[now.rows.place_and_last_two].push(pos, value, rank);
        self.by.previous_value.rows[now.rows.previous_value].push(pos, value, rank);
        self.remember_family(now.family, pos, len);
        self.hit_history = self.hit_history << 4 | rank;

        let body = &self.history[pos..end - 1];
        let has_digit = body.iter().any(u8::is_ascii_digit);
        let body_hash = body.iter().fold(0, |k, &c| hash(k, c as u32));
        self.learn_fields(now, advice, outcome, number.map(|n| n.0), body_hash);
        self.learn_identifier(pos, len, has_digit, rank == SPELLED, hash(body_hash, last as u32));

        const NUMERIC: u32 = 35;
        const SURPRISE: u32 = 36;
        let delimiter = last as u32 + 1;
        self.place = hash(hash(place, if has_digit { NUMERIC } else { body_hash }), delimiter);
        let kind = if has_digit {
            NUMERIC
        } else if rank == SPELLED {
            SURPRISE
        } else {
            body_hash
        };
        let token = hash(kind, delimiter);
        self.family = hash(self.last_token, hash(token, 5));
        self.last_token = token;
        self.line.unit_index += 1;
        self.last_units = [value, last_unit];
        if last == b'\n' {
            self.previous_template = hash(self.line_template, 0) ^ self.place;
            self.line_template = self.place;
            self.place = 0;
            self.last_token = 0;
            self.family = 0;
            self.line = LineState::starting_at(end);
        }
    }

    fn remember_family(&mut self, family: u32, pos: usize, len: usize) {
        let entry = &mut self.family_values[slot_of(family, FAMILY_BITS)];
        if entry[0] != family {
            *entry = [family, 0, 0];
        }
        let p = entry[1] as usize;
        if p == 0 || self.history[p..p + len] != self.history[pos..pos + len] {
            entry[2] = entry[1];
        }
        entry[1] = pos as u32;
    }

    /// Longer identifiers, and everything longer that had to be spelled, go into the dictionary.
    fn learn_identifier(&mut self, pos: usize, len: usize, has_digit: bool, spelled: bool, key: u32) {
        self.recalled = 0;
        if len < MIN_IDENTIFIER || !(has_digit || spelled) {
            return;
        }
        let last = self.history[pos + len - 1];
        if spelled && last != b'\n' {
            let (p, _) = self.dictionary.get(key);
            if p > 0 && p + len <= pos && self.history[p..p + len] == self.history[pos..pos + len] {
                self.recalled = p + len;
            }
        }
        self.dictionary.learn(&self.history, pos, len);
        if spelled && has_digit {
            self.dictionary.put(identifier_key(len, last), pos, 1);
        }
    }
}
