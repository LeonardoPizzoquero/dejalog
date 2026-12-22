//! The words of a block, so that a search can skip blocks that cannot match.
//!
//! The list is exact: every different word (a run of letters, digits and bytes above 127) is in it. Most
//! words of a log are numbers, so these are stored by width as gaps between sorted values; the other words
//! are a sorted text that goes through the model like any block.

use crate::model::{self, Coder, Decoder, Encoder};
use crate::model::{is_word, probability, update_counter, UNKNOWN};
use std::collections::HashSet;

const MAX_WIDTH: usize = 18;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Index {
    /// Line breaks in the block.
    pub lines: u64,
    /// No line of the block reaches into another one.
    pub complete: bool,
    /// Sorted values of the numbers with 1 to 18 digits, by the number of digits.
    numbers: [Vec<u64>; MAX_WIDTH],
    /// All other words, sorted, each followed by a line break.
    others: Vec<u8>,
}

fn words(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&c| !is_word(c)).filter(|w| !w.is_empty())
}

fn is_number(word: &[u8]) -> bool {
    word.len() <= MAX_WIDTH && word.iter().all(u8::is_ascii_digit)
}

/// Where a word of the query may be inside a longer word of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edges {
    left: bool,
    right: bool,
}

impl Edges {
    fn fit(self, word: &[u8], part: &[u8]) -> bool {
        match (self.left, self.right) {
            (false, false) => word == part,
            (true, false) => word.ends_with(part),
            (false, true) => word.starts_with(part),
            (true, true) => part.is_empty() || word.windows(part.len()).any(|w| w == part),
        }
    }
}

impl Index {
    pub fn new(block: &[u8], complete: bool) -> Self {
        let mut index =
            Index { lines: block.iter().filter(|&&c| c == b'\n').count() as u64, complete, ..Default::default() };
        let different: HashSet<&[u8]> = words(block).collect();
        let (numbers, mut others): (Vec<&[u8]>, Vec<&[u8]>) = different.into_iter().partition(|w| is_number(w));
        for word in numbers {
            let value = word.iter().fold(0, |v, &c| v * 10 + (c - b'0') as u64);
            index.numbers[word.len() - 1].push(value);
        }
        index.numbers.iter_mut().for_each(|values| values.sort_unstable());
        others.sort_unstable();
        for word in others {
            index.others.extend_from_slice(word);
            index.others.push(b'\n');
        }
        index
    }

    /// False only if no line of the block can contain `text`. `ignore_case` needs `text` in lower case.
    pub fn may_contain(&self, text: &[u8], ignore_case: bool) -> bool {
        let end = text.len();
        let start_of = |word: &[u8]| word.as_ptr() as usize - text.as_ptr() as usize;
        words(text).all(|part| {
            let start = start_of(part);
            let edges = Edges { left: start == 0, right: start + part.len() == end };
            self.has(part, edges, ignore_case)
        })
    }

    fn has(&self, part: &[u8], edges: Edges, ignore_case: bool) -> bool {
        if part.iter().all(u8::is_ascii_digit) && self.has_number(part, edges) {
            return true;
        }
        self.others.split(|&c| c == b'\n').any(|word| {
            if word.len() < part.len() {
                false
            } else if ignore_case {
                edges.fit(&word.to_ascii_lowercase(), part)
            } else {
                edges.fit(word, part)
            }
        })
    }

    fn has_number(&self, part: &[u8], edges: Edges) -> bool {
        self.numbers.iter().enumerate().skip(part.len() - 1).any(|(i, values)| {
            let width = i + 1;
            if edges == (Edges { left: false, right: false }) && width != part.len() {
                return false;
            }
            values.iter().any(|&value| {
                let mut digits = [0; MAX_WIDTH];
                let mut rest = value;
                for d in digits[..width].iter_mut().rev() {
                    *d = b'0' + (rest % 10) as u8;
                    rest /= 10;
                }
                edges.fit(&digits[..width], part)
            })
        })
    }

    pub fn pack(&self) -> Vec<u8> {
        let mut packed = Vec::new();
        push_number(&mut packed, self.lines << 1 | self.complete as u64);
        for values in &self.numbers {
            push_number(&mut packed, values.len() as u64);
        }
        push_number(&mut packed, self.others.len() as u64);
        let mut encoder = Encoder::new();
        let mut gaps = GapModel::new();
        for values in &self.numbers {
            // the first gap starts below zero, so that no gap is 0
            let mut next = 0;
            for &value in values {
                gaps.code(&mut encoder, value + 1 - next);
                next = value + 1;
            }
        }
        let numbers = encoder.finish();
        push_number(&mut packed, numbers.len() as u64);
        packed.extend(numbers);
        if !self.others.is_empty() {
            packed.extend(model::compress(&self.others));
        }
        packed
    }

    /// `None` if the data makes no sense.
    pub fn unpack(mut packed: &[u8]) -> Option<Self> {
        let input = &mut packed;
        let head = take_number(input)?;
        let mut index = Index { lines: head >> 1, complete: head & 1 == 1, ..Default::default() };
        let mut counts = [0; MAX_WIDTH];
        for count in &mut counts {
            *count = take_number(input)?;
        }
        let others = usize::try_from(take_number(input)?).ok().filter(|&n| n <= crate::MAX_BLOCK_SIZE)?;
        let size = usize::try_from(take_number(input)?).ok()?;
        let (numbers, rest) = input.split_at_checked(size)?;
        let mut decoder = Decoder::new(numbers);
        let mut gaps = GapModel::new();
        for (i, (values, count)) in index.numbers.iter_mut().zip(counts).enumerate() {
            let limit = 10u64.pow(i as u32 + 1);
            let mut next = 0u64;
            for _ in 0..count {
                next += gaps.code(&mut decoder, 0);
                if next > limit || decoder.exhausted() {
                    return None;
                }
                values.push(next - 1);
            }
        }
        if others > 0 {
            index.others = model::decompress(rest, others)?;
        }
        Some(index)
    }
}

/// Learns how large the gaps between neighbouring numbers are.
struct GapModel {
    /// By the size of the gap before: a tree over the 6 bits of the size.
    sizes: Vec<[u32; 64]>,
    /// By size: a tree over the first bits after the leading one.
    tops: Vec<[u32; 8]>,
    before: usize,
}

impl GapModel {
    const TOP_BITS: u32 = 3;

    fn new() -> Self {
        GapModel { sizes: vec![[UNKNOWN; 64]; 64], tops: vec![[UNKNOWN; 8]; 64], before: 0 }
    }

    fn tree<C: Coder>(coder: &mut C, counters: &mut [u32], bits: u32, value: u64) -> u64 {
        let mut node = 1;
        for i in (0..bits).rev() {
            let counter = &mut counters[node];
            let bit = coder.bit(value >> i & 1 == 1, probability(*counter));
            update_counter(counter, bit, 60);
            node = node << 1 | bit as usize;
        }
        node as u64 - (1 << bits)
    }

    /// Codes a gap of at least 1. A decoder ignores `gap` and returns what was written.
    fn code<C: Coder>(&mut self, coder: &mut C, gap: u64) -> u64 {
        // bits after the leading one, at most 60: every number is below 10^18
        let size = Self::tree(coder, &mut self.sizes[self.before], 6, gap.max(1).ilog2() as u64) as u32;
        self.before = size as usize;
        let top = size.min(Self::TOP_BITS);
        let mut value =
            1 << top | Self::tree(coder, &mut self.tops[size as usize], top, gap >> (size - top) & ((1 << top) - 1));
        for i in (0..size - top).rev() {
            value = value << 1 | coder.bit(gap >> i & 1 == 1, 0.5) as u64;
        }
        value
    }
}

/// LEB128.
pub fn push_number(output: &mut Vec<u8>, mut value: u64) {
    while value > 127 {
        output.push(value as u8 | 128);
        value >>= 7;
    }
    output.push(value as u8);
}

fn take_number(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..42).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value |= ((byte & 127) as u64) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &[u8] = "10:00:01 Start job-17 id=007\n10:00:02 conexão 123456789012345678901 x9\n".as_bytes();

    #[test]
    fn comes_back_from_its_packed_form() {
        for text in [TEXT, b"", b"no numbers", b"1 2 3 4 999999999999999999 0 00 000000000000000000"] {
            let index = Index::new(text, true);
            assert_eq!(Index::unpack(&index.pack()), Some(index));
        }
    }

    #[test]
    fn never_misses_a_part_of_the_text() {
        let index = Index::new(TEXT, true);
        for line in TEXT.split(|&c| c == b'\n') {
            for start in 0..line.len() {
                for end in start..=line.len() {
                    let part = &line[start..end];
                    assert!(index.may_contain(part, false), "{part:?}");
                    assert!(index.may_contain(&part.to_ascii_lowercase(), true), "{part:?}");
                }
            }
        }
    }

    #[test]
    fn rules_out_what_is_not_there() {
        let index = Index::new(TEXT, true);
        for part in ["error", "job-18", "id=07", "10:00:03", " 7", "star", "Start  oob"] {
            assert!(!index.may_contain(part.as_bytes(), false), "{part}");
        }
        assert!(!index.may_contain(b"stop", true));
    }

    #[test]
    fn made_up_data_is_refused_or_read_without_a_panic() {
        let packed = Index::new(TEXT, true).pack();
        for i in 0..packed.len() {
            let mut damaged = packed.clone();
            damaged[i] ^= 1 << (i % 8);
            let _ = Index::unpack(&damaged);
            let _ = Index::unpack(&packed[..i]);
        }
    }
}
