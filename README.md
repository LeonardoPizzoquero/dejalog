# dejalog

[![ci](https://github.com/LeonardoPizzoquero/dejalog/actions/workflows/ci.yml/badge.svg)](https://github.com/LeonardoPizzoquero/dejalog/actions/workflows/ci.yml)

**Your logs have seen it all before. dejalog compresses logs and JSON lines into files several times
smaller than `xz` or `zstd` make, without losing a byte. Written in Rust, no dependencies.**

[Português](README.pt-BR.md)

```
$ dejalog compress app.log
app.log: 73417506 -> 440763 bytes, 166.6x smaller, 2.3 MB/s
$ dejalog grep "Failed password" app.log.deja -c
```

The price is time: **about 1 MB/s per thread, to compress and to restore.** It is made for logs that
you must keep but rarely open: archives, audits, backups, slow or expensive transfers.

## Results

Measured **once**, with the code frozen, on eight collections that were not opened before.
The first 128 MB of each; the numbers say how many times smaller the file became:

| Log | `zstd --ultra -22 --long` | `xz -9e` | DeLog | **dejalog** | Speed |
|---|---|---|---|---|---|
| Spark | 25.6 | 29.2 | 60.2 | **103.6** | 2.4 MB/s |
| Thunderbird | 25.3 | 30.3 | 67.7 | **154.6** | 3.5 MB/s |
| Windows | 307.8 | 355.5 | 797.4 | **917.5** | 6.5 MB/s |
| HDFS v2 | 29.6 | 36.0 | 92.6 | **145.6** | 2.9 MB/s |
| Android v2 | 24.6 | 27.1 | 45.6 | **71.6** | 2.7 MB/s |
| CockroachDB (JSON) | 26.4 | 28.3 | 10.6 | **51.4** | 1.6 MB/s |
| MongoDB (JSON) | 123.3 | 135.4 | 1,531 | **2,332** | 5.3 MB/s |
| Spark events (JSON) | 59.6 | 59.9 | 96.5 | **131.2** | 2.7 MB/s |

Every file came back identical. The speed is for compressing with 4 threads on a Ryzen 5 3500X; restoring takes
the same time. dejalog ran with its defaults, [DeLog](https://arxiv.org/abs/2601.15084) on the whole file as one block.
The files are 1.8 to 17 times smaller than those of `xz`, and 1.1 to 4.8 times smaller than those of DeLog.

<details>
<summary>The logs used to choose the method</summary>

Whole files. dejalog was developed on these, so they flatter it. "Best published" is the largest number
for each file in three papers from 2026 ([LogFold](https://arxiv.org/abs/2603.20618),
[LogPrism](https://arxiv.org/abs/2601.17482), [DeLog](https://arxiv.org/abs/2601.15084)); they compress
blocks of 100,000 lines, which costs them some size.

| Log | Best published | DeLog, whole file | dejalog, one block |
|---|---|---|---|
| Zookeeper | 154.9 | 156.8 | **261.8** |
| OpenSSH | 113.3 | 110.8 | **173.1** |
| Hadoop | 91.0 | 93.4 | **161.7** |
| Mac | 49.4 | 54.1 | **110.3** |
| Android | 32.8 | not run | **98.2** |
| HealthApp | 56.6 | 56.3 | **96.3** |
| Apache | 64.3 | 59.7 | **82.3** |
| HPC | 47.0 | 45.6 | **61.1** |
| Linux | 38.3 | 30.4 | **52.5** |
| Proxifier | 30.8 | 31.1 | **47.3** |
| OpenStack | 23.8 | 23.8 | **31.8** |

`python benchmarks/run.py` repeats the smaller ones against `xz` and `zstd`.
</details>

**Where it loses**
- **Size:** [paq8px](https://github.com/hxim/paq8px) makes smaller files still (57.1 against 52.5 on Linux, 54.5
  against 47.3 on Proxifier), at about 5 kB/s here.
- **Speed:** `zstd` restores hundreds of times faster, and DeLog compresses at 5 to 10 MB/s.
- **Memory:** up to 700 MB for each thread.
- Not compared: CLP and OpenZL.

## Install

Programs for Linux, Windows and macOS are attached to each
[release](https://github.com/LeonardoPizzoquero/dejalog/releases). With Rust 1.85 or newer:

```bash
cargo install --git https://github.com/LeonardoPizzoquero/dejalog
```

## Use

```bash
dejalog compress app.log                # writes app.log.deja, keeps app.log
dejalog test app.log.deja               # restores in memory and checks every block
dejalog decompress app.log.deja         # writes app.log
dejalog grep "error 17" app.log.deja -n # prints matching lines with their numbers
kubectl logs my-pod | dejalog compress - > pod.log.deja
```

`-b MB` sets how much is compressed together (default 16): more makes smaller files, less lets more
threads work. `-t N` sets the threads (default: the processors, at most 4). `dejalog --help` lists the rest.

`grep` finds fixed text, not patterns, and restores the file in memory to do so.

**To search often, compress with `--index`.** Every block then carries the list of its words, and `grep` only
restores blocks that can match. On 128 MB of HDFS logs, 4 threads:

| | Size | A rare id | A text that is not there | A common word |
|---|---|---|---|---|
| without index | 0.88 MB | 50 s | 50 s | 50 s |
| with `--index` | 1.15 MB | 20 s | 0.6 s | 50 s |

Restoring one 16 MB block takes most of the 20 seconds, however large the file is. Smaller blocks (`-b 4`) answer
faster and compress a little less. The index added 8% to an SSH log and 31% here. Files with an index need dejalog 0.2.

From Rust:

```rust
let packed = dejalog::compress(&log, &dejalog::Options::default());
let log = dejalog::decompress(&packed)?;
```

`compress_stream`, `decompress_stream` and `search` work on files of any size.

## How it works

1. **A log is a sequence of units**: a word and the character that ends it.
2. **Candidates first.** What stood at the same place in earlier lines? After the same word? What
   followed the line that looks most like this one? Up to 14 candidates are asked in turn: "is it this one?"
   In a log, the first answer is almost always yes, and a sure "yes" costs a small part of a bit.
3. **Numbers move.** Times, counters and ids are written as the difference to an earlier number, chosen
   by what has been cheapest at that place, including carries (59.990 → 60.005).
4. **Fields decide fields.** Every place learns which earlier field of the line gives its value away:
   the same user, the same port.
5. **The rest is spelled** bit by bit, next to the earlier texts it resembles.
6. Every answer has a probability, mixed from many statistics that learn as they go. An arithmetic coder
   stores only the surprise. To restore, the same model runs again and asks the same questions.

Files are made of independent blocks, each with a CRC-32 of its compressed and of its original bytes.

## How it was made

The idea of units, candidates and number differences was written by hand. Then
[evolab](https://github.com/LeonardoPizzoquero/evolab) let Claude Opus 5.6 change the program 60 times, kept what made the
development logs smaller, and rejected anything that did not restore them exactly. On parts of logs that the
loop never saw, the mean ratio went from 74.6 to 96.6. The result was rewritten as this library, checked to
give the same bytes, and frozen before the test above.

It stands on known techniques: context mixing, hashed counters, adaptive probability maps and logistic
mixing come from Matt Mahoney's [PAQ](https://mattmahoney.net/dc/) family and the people who extended it.
The logs come from [Loghub](https://github.com/logpai/loghub) and from the
[CLP](https://github.com/y-scope/clp) datasets, both CC BY 4.0.

## For AI agents

[`llms.txt`](llms.txt) says how to use it, and there is a [skill](skills/dejalog/SKILL.md). To work on the
code, read [`AGENTS.md`](AGENTS.md).

## License

MIT
