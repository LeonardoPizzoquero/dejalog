//! Binary arithmetic coding with 64 bit bounds.

/// Codes one yes/no decision, given how likely "yes" is.
///
/// A writer codes `value` and returns it; a reader ignores `value` and returns what was written.
/// The model is the same code for both, so they can never drift apart.
pub trait Coder {
    fn bit(&mut self, value: bool, likely: f32) -> bool;
}

/// Where the range is split: "yes" takes everything up to here.
#[inline]
fn split(low: u64, high: u64, likely: f32) -> u64 {
    const ONE: u64 = 1 << 32;
    let range = high - low;
    let share = ((likely as f64 * ONE as f64) as u64).clamp(256, ONE - 256);
    low + (range >> 32) * share + (((range & 0xFFFF_FFFF) * share) >> 32)
}

pub struct Encoder {
    low: u64,
    high: u64,
    output: Vec<u8>,
}

impl Encoder {
    pub fn new() -> Self {
        Encoder { low: 0, high: u64::MAX, output: Vec::new() }
    }

    /// The top bytes of the bounds differ, and the reader continues with zeros: one byte is enough.
    pub fn finish(mut self) -> Vec<u8> {
        self.output.push((self.high >> 56) as u8);
        self.output
    }
}

impl Coder for Encoder {
    #[inline]
    fn bit(&mut self, value: bool, likely: f32) -> bool {
        let middle = split(self.low, self.high, likely);
        if value {
            self.high = middle;
        } else {
            self.low = middle + 1;
        }
        while (self.low ^ self.high) >> 56 == 0 {
            self.output.push((self.high >> 56) as u8);
            self.low <<= 8;
            self.high = self.high << 8 | 255;
        }
        value
    }
}

pub struct Decoder<'a> {
    low: u64,
    high: u64,
    code: u64,
    position: usize,
    input: &'a [u8],
}

impl<'a> Decoder<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        let mut decoder = Decoder { low: 0, high: u64::MAX, code: 0, position: 0, input };
        for _ in 0..8 {
            decoder.shift();
        }
        decoder
    }

    /// More bytes than the input has were needed: it is damaged.
    pub fn exhausted(&self) -> bool {
        self.position > self.input.len() + 8
    }

    #[inline]
    fn shift(&mut self) {
        self.code = self.code << 8 | *self.input.get(self.position).unwrap_or(&0) as u64;
        self.position += 1;
    }
}

impl Coder for Decoder<'_> {
    #[inline]
    fn bit(&mut self, _: bool, likely: f32) -> bool {
        let middle = split(self.low, self.high, likely);
        let value = self.code <= middle;
        if value {
            self.high = middle;
        } else {
            self.low = middle + 1;
        }
        while (self.low ^ self.high) >> 56 == 0 {
            self.low <<= 8;
            self.high = self.high << 8 | 255;
            self.shift();
        }
        value
    }
}

/// Trains the models without writing anything.
pub struct DryRun;

impl Coder for DryRun {
    #[inline]
    fn bit(&mut self, value: bool, _: f32) -> bool {
        value
    }
}
