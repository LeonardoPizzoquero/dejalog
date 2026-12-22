//! The statistical model: what comes next in a log, and how likely.

mod candidates;
mod coder;
mod counter;
mod dictionary;
mod differences;
mod fields;
mod fresh;
mod history;
mod line_model;
mod math;
mod mixer;
mod moves;
mod numbers;
mod refine;
mod speller;
mod spelling;
mod tilt;
mod unit;

pub use coder::{Coder, Decoder, Encoder};
pub use counter::{probability, update_counter, UNKNOWN};
use line_model::LineModel;
pub use unit::is_word;

/// Compresses one block. The result does not hold the length of the block.
pub fn compress(block: &[u8]) -> Vec<u8> {
    let mut model = LineModel::new();
    let mut encoder = Encoder::new();
    // a last unit without a delimiter gets one; the reader cuts it off
    let mut text = block.to_vec();
    text.push(b'\n');
    let mut done = 0;
    while done < block.len() {
        done += model.unit(&mut encoder, &text[done..]);
    }
    encoder.finish()
}

/// Restores a block of `len` bytes. `None` if the data is damaged and ends too early.
pub fn decompress(data: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut model = LineModel::new();
    let mut decoder = Decoder::new(data);
    // the history starts with a line break of its own
    while model.history.len() <= len {
        model.unit(&mut decoder, &[]);
        if decoder.exhausted() {
            return None;
        }
    }
    model.history.truncate(len + 1);
    model.history.remove(0);
    Some(model.history)
}

#[cfg(test)]
mod tests {
    /// Damaged data never gets here thanks to the checksums, but made-up data can.
    #[test]
    fn made_up_data_neither_panics_nor_hangs() {
        for seed in 1..=30u32 {
            let mut x = seed.wrapping_mul(0x9E37_79B9);
            let data: Vec<u8> = std::iter::repeat_with(|| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .take(3000)
            .collect();
            if let Some(text) = super::decompress(&data, 5000) {
                assert_eq!(text.len(), 5000);
            }
        }
    }
}
