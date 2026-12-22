//! Lossless compression for logs and line-delimited JSON.
//!
//! dejalog predicts a log unit by unit: which earlier word, number or timestamp comes next, or how far
//! a number moved. An arithmetic coder then stores only the surprises. This makes much smaller files than
//! general compressors, at the price of speed: about 1 MB/s per thread, both ways.
//!
//! ```
//! let log = b"12:00:01 connection from 10.0.0.7 accepted\n".repeat(100);
//! let packed = dejalog::compress(&log, &dejalog::Options::default());
//! assert!(packed.len() < 100);
//! assert_eq!(dejalog::decompress(&packed)?, log);
//! # Ok::<(), dejalog::Error>(())
//! ```
//!
//! [`compress_stream`], [`decompress_stream`] and [`search`] work on files of any size. With
//! [`Options::index`], a search skips the parts of a file that cannot match.

#![warn(missing_docs)]

mod checksum;
mod error;
mod format;
mod index;
mod model;
mod search;

pub use error::Error;
pub use format::{compress_stream, decompress_stream, Options, Totals, MAX_BLOCK_SIZE};
pub use search::{search, Match, Query};

/// Compresses a whole buffer. See [`Options`] for the trade between size and speed.
pub fn compress(data: &[u8], options: &Options) -> Vec<u8> {
    let mut packed = Vec::new();
    compress_stream(data, &mut packed, options).expect("reading and writing memory cannot fail");
    packed
}

/// Restores what [`compress`] or [`compress_stream`] made.
pub fn decompress(packed: &[u8]) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    decompress_stream(packed, &mut data, default_threads())?;
    Ok(data)
}

/// One thread per processor, but at most 4: each takes up to 700 MB of memory.
pub fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(4)
}
