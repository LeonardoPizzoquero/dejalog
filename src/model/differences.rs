//! How far the numbers at a place are from earlier ones, as distributions that guide the digits.

use super::math::slot_of;
use super::numbers::NumberState;

const BITS: u32 = 17;
/// Half-octave buckets; a histogram has the rising differences first, then the falling ones.
const BUCKETS: usize = 80;
const WIDTHS: usize = 20;
pub const GUIDES: usize = 4;
/// Ten digits, then the usual delimiter.
const SYMBOLS: usize = 11;
const DELIMITER: usize = 10;

/// An earlier number referred to, and the histogram of differences to it.
#[derive(Clone, Copy)]
pub struct Guide {
    pub reference: i64,
    pub histogram: usize,
}

/// One for each kind of reference.
pub type Guides = [Option<Guide>; GUIDES];

#[derive(Clone, Copy)]
struct Histogram {
    key: u32,
    /// Weight of the latest observation; it grows, so older ones fade.
    weight: f32,
    counts: [f32; 2 * BUCKETS],
}

impl Histogram {
    fn new(key: u32) -> Self {
        Histogram { key, weight: 1.0, counts: [0.0; 2 * BUCKETS] }
    }
}

fn bucket(distance: u64) -> usize {
    if distance < 2 {
        return distance as usize;
    }
    let shift = 62 - distance.leading_zeros().min(62);
    2 * (shift as usize + 1) + (distance >> shift & 1) as usize
}

pub struct DifferenceModel {
    histograms: Vec<Histogram>,
    /// The same over all places, by kind of reference and width of the number.
    general: Vec<[f32; 2 * BUCKETS]>,
    general_total: Vec<f32>,
}

impl DifferenceModel {
    pub fn new() -> Self {
        DifferenceModel {
            histograms: vec![Histogram::new(0); 1 << BITS],
            general: vec![[0.02; 2 * BUCKETS]; GUIDES * WIDTHS],
            general_total: vec![0.02 * 2.0 * BUCKETS as f32; GUIDES * WIDTHS],
        }
    }

    pub fn at(&mut self, key: u32) -> usize {
        let i = slot_of(key, BITS);
        if self.histograms[i].key != key {
            self.histograms[i] = Histogram::new(key);
        }
        i
    }

    /// A new place starts with a weakened copy of what stood in for it.
    pub fn adopt(&mut self, model: usize, key: u32, weight: f32) -> usize {
        let i = slot_of(key, BITS);
        if self.histograms[i].key != key {
            let mut copy = self.histograms[model];
            copy.key = key;
            for c in &mut copy.counts {
                *c *= weight;
            }
            self.histograms[i] = copy;
        }
        i
    }

    pub fn curve(&self, guide: Guide, kind: usize, width: usize) -> Curve {
        let own = &self.histograms[guide.histogram];
        let group = kind * WIDTHS + width;
        let general = &self.general[group];
        let (own_share, general_share) = (1.0 / own.weight, 2.0 / self.general_total[group]);
        let mass = |k: usize| (own.counts[k] * own_share + general[k] * general_share) as f64;
        let mut curve = Curve { reference: guide.reference, rising: [0.0; BUCKETS + 1], falling: [0.0; BUCKETS + 1] };
        for k in 0..BUCKETS {
            curve.rising[k + 1] = curve.rising[k] + mass(k);
            if k > 0 {
                curve.falling[k + 1] = curve.falling[k] + mass(BUCKETS + k);
            }
        }
        curve
    }

    pub fn learn(&mut self, histogram: usize, kind: usize, width: usize, difference: i64) {
        const GROWTH: f32 = 1.02;
        const SPILL: f32 = 0.15;
        let k = bucket(difference.unsigned_abs());
        if k >= BUCKETS {
            return;
        }
        let i = if difference < 0 { BUCKETS + k } else { k };
        let own = &mut self.histograms[histogram];
        own.weight *= GROWTH;
        own.counts[i] += own.weight;
        if k >= 4 {
            own.counts[i - 1] += SPILL * own.weight;
            if k + 1 < BUCKETS {
                own.counts[i + 1] += SPILL * own.weight;
            }
        }
        if own.weight > 1e5 {
            let scale = 1.0 / own.weight;
            for c in &mut own.counts {
                *c *= scale;
            }
            own.weight = 1.0;
        }
        let group = kind * WIDTHS + width;
        self.general[group][i] += 1.0;
        self.general_total[group] += 1.0;
        if self.general_total[group] > 500.0 {
            for c in &mut self.general[group] {
                *c *= 0.5;
            }
            self.general_total[group] *= 0.5;
        }
    }
}

/// What comes next while spelling a number, according to every guide that has an opinion.
pub struct DigitGuess {
    pub symbols: [Option<[f32; SYMBOLS]>; GUIDES],
    pub delimiter: u8,
}

impl DigitGuess {
    pub fn none(delimiter: u8) -> Self {
        DigitGuess { symbols: [None; GUIDES], delimiter }
    }
}

/// A number turned down that starts with the digits so far, and the symbol it has next.
#[derive(Clone, Copy, Default)]
pub struct Excluded {
    pub value: i64,
    pub next: usize,
}

/// A distribution summed up, around its reference.
pub struct Curve {
    reference: i64,
    rising: [f64; BUCKETS + 1],
    falling: [f64; BUCKETS + 1],
}

impl Curve {
    /// How much lies closer than `distance` on one side.
    #[inline]
    fn closer(side: &[f64; BUCKETS + 1], distance: i64) -> f64 {
        if distance < 2 {
            return side[distance.max(0) as usize];
        }
        let k = bucket(distance as u64);
        if k >= BUCKETS {
            return side[BUCKETS];
        }
        let size = 1i64 << (62 - distance.leading_zeros());
        let part = (distance & (size - 1)) as f64 / size as f64;
        side[k] + (side[k + 1] - side[k]) * part
    }

    /// How much lies on numbers below `limit`.
    #[inline]
    fn below(&self, limit: i64) -> f64 {
        let distance = limit.wrapping_sub(self.reference);
        if distance > 0 {
            self.falling[BUCKETS] + Self::closer(&self.rising, distance)
        } else {
            self.falling[BUCKETS] - Self::closer(&self.falling, 1i64.wrapping_sub(distance))
        }
    }

    fn at(&self, value: i64) -> f64 {
        (self.below(value + 1) - self.below(value)).max(0.0)
    }

    /// Numbers that start with `prefix`, a digit from `first` on, and `more` further digits.
    fn add_digits(&self, mass: &mut [f64; SYMBOLS], total: &mut f64, prefix: i64, more: usize, first: usize) {
        let scale = 10i64.pow(more as u32);
        let base = prefix * 10;
        let start = self.below((base + first as i64) * scale);
        let whole = (self.below((base + 10) * scale) - start).max(0.0);
        if whole <= 0.001 * *total {
            for m in &mut mass[first..DELIMITER] {
                *m += whole * 0.1;
            }
        } else {
            let mut previous = start;
            for (digit, m) in mass.iter_mut().enumerate().take(DELIMITER).skip(first) {
                let here = self.below((base + digit as i64 + 1) * scale);
                *m += (here - previous).max(0.0);
                previous = here;
            }
        }
        *total += whole;
    }

    /// How likely each symbol is after `count` digits that make `prefix`.
    pub fn next(
        &self,
        state: &NumberState,
        count: usize,
        prefix: i64,
        excluded: &[Excluded],
    ) -> Option<[f32; SYMBOLS]> {
        let mut mass = [0f64; SYMBOLS];
        let mut total = 0f64;
        if state.zero_padded {
            let width = state.max_width as usize;
            if count > width {
                return None;
            }
            if count < width {
                self.add_digits(&mut mass, &mut total, prefix, width - count - 1, 0);
            }
        } else {
            let width = (state.max_width as usize + 1).min(17);
            if count > 0 {
                mass[DELIMITER] = self.at(prefix);
                total = mass[DELIMITER];
            }
            if count == 0 || prefix > 0 {
                for more in 0..width.saturating_sub(count) {
                    let first = (count == 0 && more > 0) as usize;
                    self.add_digits(&mut mass, &mut total, prefix, more, first);
                }
            }
        }
        if state.zero_padded && count == state.max_width as usize {
            mass[DELIMITER] = 1.0;
        } else {
            for e in excluded {
                mass[e.next] = (mass[e.next] - 0.95 * self.at(e.value)).max(0.0);
            }
        }
        let sum: f64 = mass.iter().sum();
        // also false if the sum is not a number
        let known = sum > 1e-12;
        known.then(|| mass.map(|m| (m * (0.98 / sum)) as f32 + 0.02 / SYMBOLS as f32))
    }
}
