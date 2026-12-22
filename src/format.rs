//! The file format: independent blocks, so that several threads can work on one file.
//!
//! ```text
//! file   = "DEJA" version block* 0
//! block  = length packed-length method crc32(packed) crc32(original) packed        in version 1
//! block  = the same, then index-length crc32(index) index                          in version 2
//! ```
//!
//! Version 2 is only written when an index is wanted, so that older programs can read all other files.
//!
//! Lengths are LEB128 numbers, checksums are little-endian. A block's length is never 0.

use crate::checksum::crc32;
use crate::index::{push_number, Index};
use crate::{default_threads, model, Error};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::thread;

const MAGIC: [u8; 4] = *b"DEJA";
const VERSION: u8 = 1;
const VERSION_WITH_INDEX: u8 = 2;

/// The largest block, 1 GiB.
pub const MAX_BLOCK_SIZE: usize = 1 << 30;

/// How to compress.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Bytes compressed together. Larger blocks make smaller files; smaller ones let more threads work.
    /// Kept between 1 and [`MAX_BLOCK_SIZE`].
    pub block_size: usize,
    /// Blocks compressed at the same time. Each takes up to 700 MB of memory.
    pub threads: usize,
    /// Adds a list of its words to every block. The file grows by a tenth to a half, and
    /// [`search`](crate::search) skips the blocks that cannot match.
    pub index: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { block_size: 16 << 20, threads: default_threads(), index: false }
    }
}

/// What went in and out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// Bytes of the original.
    pub original: u64,
    /// Bytes of the compressed file.
    pub packed: u64,
    /// Number of blocks.
    pub blocks: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    /// The block as it was, for data that does not get smaller.
    Stored = 0,
    Modelled = 1,
}

pub struct Block {
    len: usize,
    method: Method,
    packed_checksum: u32,
    checksum: u32,
    packed: Vec<u8>,
    /// Packed as well; `None` in version 1.
    index: Option<Vec<u8>>,
}

impl Block {
    fn compress(Cut { data, whole_lines }: Cut, with_index: bool) -> Self {
        let index = with_index.then(|| Index::new(&data, whole_lines).pack());
        let (len, checksum) = (data.len(), crc32(&data));
        let modelled = model::compress(&data);
        let (method, packed) = if modelled.len() < len { (Method::Modelled, modelled) } else { (Method::Stored, data) };
        Block { len, method, packed_checksum: crc32(&packed), checksum, packed, index }
    }

    /// The words of this block, if it has an index.
    pub fn index(&self) -> Result<Option<Index>, Error> {
        let index = self.index.as_deref().map(|i| Index::unpack(i).ok_or(Error::Corrupt("an index makes no sense")));
        index.transpose()
    }

    pub fn restore(self) -> Result<Vec<u8>, Error> {
        if crc32(&self.packed) != self.packed_checksum {
            return Err(Error::Corrupt("a block has changed"));
        }
        let data = match self.method {
            Method::Stored => self.packed,
            Method::Modelled => {
                model::decompress(&self.packed, self.len).ok_or(Error::Corrupt("a block is cut off"))?
            }
        };
        if data.len() != self.len || crc32(&data) != self.checksum {
            return Err(Error::Corrupt("a block does not match its checksum"));
        }
        Ok(data)
    }

    /// Returns the number of bytes written.
    fn write(&self, output: &mut impl Write) -> Result<u64, Error> {
        let mut header = Vec::with_capacity(20);
        push_number(&mut header, self.len as u64);
        push_number(&mut header, self.packed.len() as u64);
        header.push(self.method as u8);
        header.extend(self.packed_checksum.to_le_bytes());
        header.extend(self.checksum.to_le_bytes());
        output.write_all(&header)?;
        output.write_all(&self.packed)?;
        let mut written = header.len() + self.packed.len();
        if let Some(index) = &self.index {
            header.clear();
            push_number(&mut header, index.len() as u64);
            header.extend(crc32(index).to_le_bytes());
            output.write_all(&header)?;
            output.write_all(index)?;
            written += header.len() + index.len();
        }
        Ok(written as u64)
    }

    /// `None` at the end of the file.
    fn read(input: &mut impl Read, with_index: bool) -> Result<Option<Self>, Error> {
        let len = read_number(input)?;
        if len == 0 {
            return Ok(None);
        }
        let packed_len = read_number(input)?;
        if len > MAX_BLOCK_SIZE as u64 || packed_len > len {
            return Err(Error::Corrupt("a block has an impossible length"));
        }
        let [method] = read_bytes(input)?;
        let method = match method {
            0 => Method::Stored,
            1 => Method::Modelled,
            _ => return Err(Error::Corrupt("a block has an unknown method")),
        };
        let packed_checksum = u32::from_le_bytes(read_bytes(input)?);
        let checksum = u32::from_le_bytes(read_bytes(input)?);
        let packed = read_data(input, packed_len)?;
        let mut index = None;
        if with_index {
            let index_len = read_number(input)?;
            let index_checksum = u32::from_le_bytes(read_bytes(input)?);
            let data = read_data(input, index_len)?;
            if crc32(&data) != index_checksum {
                return Err(Error::Corrupt("an index has changed"));
            }
            index = Some(data);
        }
        Ok(Some(Block { len: len as usize, method, packed_checksum, checksum, packed, index }))
    }
}

fn read_number(input: &mut impl Read) -> Result<u64, Error> {
    let mut value = 0;
    // 35 bits are plenty for a block
    for shift in (0..35).step_by(7) {
        let [byte] = read_bytes(input)?;
        value |= ((byte & 127) as u64) << shift;
        if byte < 128 {
            return Ok(value);
        }
    }
    Err(Error::Corrupt("a length is too long"))
}

/// Grows as the data arrives: a damaged length must not reserve memory.
fn read_data(input: &mut impl Read, len: u64) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    if input.take(len).read_to_end(&mut data)? as u64 != len {
        return Err(Error::Corrupt("it ends too early"));
    }
    Ok(data)
}

fn read_bytes<const N: usize>(input: &mut impl Read) -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Applies `work` to all items at the same time, one thread each. A panic becomes an error.
fn in_parallel<T: Send, R: Send>(items: Vec<T>, work: impl Fn(T) -> Result<R, Error> + Sync) -> Result<Vec<R>, Error> {
    let work = &work;
    thread::scope(|scope| {
        let running: Vec<_> = items.into_iter().map(|item| scope.spawn(move || work(item))).collect();
        let done = running.into_iter().map(|r| r.join().unwrap_or(Err(Error::Corrupt("a block makes no sense"))));
        // every thread is joined, even after an error
        done.collect::<Vec<_>>().into_iter().collect()
    })
}

struct Cut {
    data: Vec<u8>,
    /// No line reaches into another block.
    whole_lines: bool,
}

/// Cuts the input into blocks that end with a line, if a line ends in them.
struct Cutter<R> {
    input: R,
    size: usize,
    /// The beginning of a line whose end did not fit into the last block.
    rest: Vec<u8>,
    /// The next block starts a line.
    at_line_start: bool,
}

impl<R: Read> Cutter<R> {
    fn next(&mut self) -> Result<Option<Cut>, Error> {
        let mut block = std::mem::take(&mut self.rest);
        let missing = self.size - block.len();
        let read = self.input.by_ref().take(missing as u64).read_to_end(&mut block)?;
        let more = read == missing;
        if more {
            if let Some(end) = block.iter().rposition(|&c| c == b'\n') {
                self.rest = block.split_off(end + 1);
            }
        }
        let ends_a_line = block.ends_with(b"\n");
        let whole_lines = self.at_line_start && (ends_a_line || !more);
        self.at_line_start = ends_a_line;
        Ok((!block.is_empty()).then_some(Cut { data: block, whole_lines }))
    }

    fn batch(&mut self, count: usize) -> Result<Vec<Cut>, Error> {
        let mut blocks = Vec::new();
        while blocks.len() < count {
            match self.next()? {
                Some(block) => blocks.push(block),
                None => break,
            }
        }
        Ok(blocks)
    }
}

/// Compresses everything `input` has. Holds `threads` blocks in memory at a time.
pub fn compress_stream(input: impl Read, mut output: impl Write, options: &Options) -> Result<Totals, Error> {
    let threads = options.threads.max(1);
    let mut cutter =
        Cutter { input, size: options.block_size.clamp(1, MAX_BLOCK_SIZE), rest: Vec::new(), at_line_start: true };
    output.write_all(&MAGIC)?;
    output.write_all(&[if options.index { VERSION_WITH_INDEX } else { VERSION }])?;
    let mut totals = Totals { packed: MAGIC.len() as u64 + 2, ..Default::default() };
    loop {
        let batch = cutter.batch(threads)?;
        if batch.is_empty() {
            break;
        }
        for block in in_parallel(batch, |data| Ok(Block::compress(data, options.index)))? {
            totals.original += block.len as u64;
            totals.packed += block.write(&mut output)?;
            totals.blocks += 1;
        }
    }
    output.write_all(&[0])?;
    output.flush()?;
    Ok(totals)
}

/// What to do with a block after a look at it.
pub enum Decision {
    Restore(Block),
    /// The number of lines is all that is needed.
    Skip {
        lines: u64,
    },
}

/// A block as it is handed out.
pub enum Part {
    Restored(Vec<u8>),
    Skipped { lines: u64 },
}

/// Hands every block to `each` in order. `look` decides which ones are restored, `threads` at a time.
pub fn for_blocks(
    mut input: impl Read,
    threads: usize,
    look: impl Fn(Block) -> Result<Decision, Error> + Sync,
    mut each: impl FnMut(Part) -> Result<(), Error>,
) -> Result<(), Error> {
    let threads = threads.max(1);
    if read_bytes(&mut input).map_err(|e| if let Error::Corrupt(_) = e { Error::NotDejalog } else { e })? != MAGIC {
        return Err(Error::NotDejalog);
    }
    let [version] = read_bytes(&mut input)?;
    let with_index = match version {
        VERSION => false,
        VERSION_WITH_INDEX => true,
        other => return Err(Error::UnsupportedVersion(other)),
    };
    let mut more = true;
    let mut waiting = VecDeque::new();
    while more || !waiting.is_empty() {
        // look at blocks until there is work for all threads
        while more && waiting.iter().filter(|d| matches!(d, Decision::Restore(_))).count() < threads {
            let mut blocks = Vec::new();
            while more && blocks.len() < threads {
                match Block::read(&mut input, with_index)? {
                    Some(block) => blocks.push(block),
                    None => more = false,
                }
            }
            waiting.extend(in_parallel(blocks, &look)?);
        }
        let mut free = threads;
        let mut batch = Vec::new();
        while let Some(decision) = waiting.pop_front() {
            if matches!(decision, Decision::Restore(_)) {
                if free == 0 {
                    waiting.push_front(decision);
                    break;
                }
                free -= 1;
            }
            batch.push(decision);
        }
        let parts = in_parallel(batch, |decision| match decision {
            Decision::Restore(block) => block.restore().map(Part::Restored),
            Decision::Skip { lines } => Ok(Part::Skipped { lines }),
        })?;
        parts.into_iter().try_for_each(&mut each)?;
    }
    if input.read(&mut [0])? > 0 {
        return Err(Error::Corrupt("there is something after its end"));
    }
    Ok(())
}

/// Restores a whole file, `threads` blocks at a time. Every block is checked before it is written.
pub fn decompress_stream(input: impl Read, mut output: impl Write, threads: usize) -> Result<u64, Error> {
    let mut written = 0;
    let look = |block| Ok(Decision::Restore(block));
    for_blocks(input, threads, look, |part| {
        if let Part::Restored(block) = part {
            output.write_all(&block)?;
            written += block.len() as u64;
        }
        Ok(())
    })?;
    output.flush()?;
    Ok(written)
}
