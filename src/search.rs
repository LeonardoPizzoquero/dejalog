//! Finds lines in a compressed file without writing the restored file anywhere.

use crate::format::restore_blocks;
use crate::Error;
use std::io::Read;

/// What to look for: a fixed text, not a pattern.
#[derive(Clone, Debug)]
pub struct Query {
    text: Vec<u8>,
    ignore_case: bool,
}

impl Query {
    /// `ignore_case` treats A to Z like a to z; other letters must match exactly.
    pub fn new(text: impl Into<Vec<u8>>, ignore_case: bool) -> Self {
        let mut text = text.into();
        if ignore_case {
            text.make_ascii_lowercase();
        }
        Query { text, ignore_case }
    }

    /// Whether a line contains the text. An empty text is in every line.
    pub fn is_in(&self, line: &[u8]) -> bool {
        let Some((&first, rest)) = self.text.split_first() else { return true };
        let same = |a: u8, b: u8| if self.ignore_case { a.to_ascii_lowercase() == b } else { a == b };
        line.windows(self.text.len()).any(|w| same(w[0], first) && w[1..].iter().zip(rest).all(|(&a, &b)| same(a, b)))
    }
}

/// A line that contains the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match<'a> {
    /// Counted from 1.
    pub line_number: u64,
    /// Without the line break.
    pub line: &'a [u8],
}

/// Calls `found` for every matching line, in order. Stops at the first error it returns.
pub fn search(
    input: impl Read,
    query: &Query,
    threads: usize,
    mut found: impl FnMut(Match) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut line_number = 0;
    let mut check = |line: &[u8]| {
        line_number += 1;
        if query.is_in(line) {
            found(Match { line_number, line })?;
        }
        Ok::<(), Error>(())
    };
    // a line longer than a block goes on in the next one
    let mut open: Vec<u8> = Vec::new();
    restore_blocks(input, threads, |blocks| {
        for block in blocks {
            for line in block.split_inclusive(|&c| c == b'\n') {
                match (line.strip_suffix(b"\n"), open.is_empty()) {
                    (Some(line), true) => check(line)?,
                    (Some(line), false) => {
                        open.extend_from_slice(line);
                        check(&open)?;
                        open.clear();
                    }
                    (None, _) => open.extend_from_slice(line),
                }
            }
        }
        Ok(())
    })?;
    if open.is_empty() {
        Ok(())
    } else {
        check(&open)
    }
}
