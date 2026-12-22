//! Round trips, damaged files and the stability of the file format.

use dejalog::{compress, decompress, search, Error, Match, Options, Query};

const SAMPLE: &[u8] = include_bytes!("data/sample.log");
/// `SAMPLE` compressed by the first release of this format. It must always be readable,
/// and every machine must produce the same bytes.
const GOLDEN: &[u8] = include_bytes!("data/sample.log.deja");

fn options(block_size: usize, threads: usize) -> Options {
    Options { block_size, threads, index: false }
}

fn round_trip(data: &[u8], options: &Options) -> Vec<u8> {
    let packed = compress(data, options);
    assert!(decompress(&packed).unwrap() == data, "{} bytes do not come back", data.len());
    packed
}

/// Reproducible bytes without a dependency.
fn noise(len: usize, mut seed: u64) -> Vec<u8> {
    let next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 32) as u8
    };
    std::iter::repeat_with(next).take(len).collect()
}

#[test]
fn golden_file_is_reproduced_and_read() {
    assert!(decompress(GOLDEN).unwrap() == SAMPLE);
    assert!(compress(SAMPLE, &Options::default()) == GOLDEN, "the file format or a prediction has changed");
}

#[test]
fn odd_texts_come_back() {
    let mut numbers = String::new();
    for i in 0..3000u64 {
        let wide = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        numbers += &format!("{wide} {:0w$} {}\n", i % 97, wide % 10_000, w = (i % 24) as usize);
    }
    let texts: [&[u8]; 14] = [
        b"",
        b"a",
        b"\n",
        &[b'\n'; 3000],
        b"abc 123\nabc 124",
        &b"a 1\r\nb 2\r\n".repeat(500),
        &[0; 50_000],
        &b"x1 ".repeat(20_000),
        &[b'9'; 20_000],
        &(0..=255).cycle().take(30_000).collect::<Vec<u8>>(),
        &"ação é 12,5 não: “ok”\n".repeat(300).into_bytes(),
        &b"18446744073709551615\n18446744073709551616\n0\n999999999999999999\n".repeat(50),
        numbers.as_bytes(),
        &noise(40_000, 1),
    ];
    for text in texts {
        round_trip(text, &options(1 << 20, 1));
    }
}

#[test]
fn noise_is_stored_with_little_overhead() {
    let data = noise(100_000, 2);
    assert!(round_trip(&data, &Options::default()).len() < data.len() + 32);
}

#[test]
fn threads_do_not_change_the_file() {
    let one = round_trip(SAMPLE, &options(30_000, 1));
    let three = round_trip(SAMPLE, &options(30_000, 3));
    assert!(one == three);
}

#[test]
fn blocks_smaller_than_a_line_work() {
    let data = &SAMPLE[..600];
    round_trip(data, &options(50, 2));
    round_trip(&data[..20], &options(1, 2));
}

#[test]
fn every_kind_of_damage_is_reported() {
    let packed = compress(&SAMPLE[..5000], &Options { index: true, ..Default::default() });
    for i in 0..packed.len() {
        let mut damaged = packed.clone();
        damaged[i] ^= 0x10;
        assert!(decompress(&damaged).is_err(), "byte {i}");
        assert!(decompress(&packed[..i]).is_err(), "cut at {i}");
    }
    let longer = [packed.as_slice(), b"x"].concat();
    assert!(matches!(decompress(&longer), Err(Error::Corrupt(_))));
    assert!(matches!(decompress(b"plain text"), Err(Error::NotDejalog)));
    assert!(matches!(decompress(b""), Err(Error::NotDejalog)));
    assert!(matches!(decompress(b"DEJA\x09"), Err(Error::UnsupportedVersion(9))));
}

fn lines_with(packed: &[u8], text: &str, ignore_case: bool) -> Vec<(u64, Vec<u8>)> {
    let mut lines = Vec::new();
    let mut keep = |m: Match| {
        lines.push((m.line_number, m.line.to_vec()));
        Ok(())
    };
    search(packed, &Query::new(text, ignore_case), 2, &mut keep).unwrap();
    lines
}

#[test]
fn search_finds_the_same_lines_as_a_plain_scan() {
    for block_size in [100, 60_000] {
        let data = if block_size == 100 { &SAMPLE[..700] } else { SAMPLE };
        let plain = compress(data, &options(block_size, 2));
        let indexed = compress(data, &Options { index: true, ..options(block_size, 2) });
        assert!(decompress(&indexed).unwrap() == data);
        for text in ["GET /api/items/1", "conexão", "nothing like this", "", "port 4", "zz", ": "] {
            let data = String::from_utf8_lossy(data);
            let expected: Vec<_> = (1..).zip(data.lines()).filter(|(_, l)| l.contains(text)).collect();
            for packed in [&plain, &indexed] {
                let found = lines_with(packed, text, false);
                let found: Vec<_> = found.iter().map(|(n, l)| (*n, std::str::from_utf8(l).unwrap())).collect();
                assert_eq!(found, expected, "{text:?} in blocks of {block_size}");
            }
        }
    }
}

#[test]
fn search_can_ignore_case_and_reads_a_last_line_without_a_break() {
    let packed = compress(b"Error one\nfine\nlast ERROR", &Options::default());
    assert_eq!(lines_with(&packed, "error", false), []);
    assert_eq!(lines_with(&packed, "eRRor", true), [(1, b"Error one".to_vec()), (3, b"last ERROR".to_vec())]);
}
