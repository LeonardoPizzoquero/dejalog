# AGENTS.md

Guidance for AI coding agents (and humans) working **on** this repository.
To **use** dejalog as a tool, read [`llms.txt`](llms.txt) and the [skill](skills/dejalog/SKILL.md).

## Project in one paragraph

dejalog is a lossless compressor for logs and line-delimited JSON, written in Rust without
dependencies and without `unsafe`. It predicts a text unit by unit (a word and its delimiter): first
it asks whether the next unit is one of a few candidates taken from similar places, and only spells
it if none is right. Numbers are written as the difference to an earlier number. All predictions go
through logistic mixing into an arithmetic coder. It ships a library and a command.

## Checks (all must pass before a commit)

| Command | What it checks |
|---|---|
| `cargo fmt --check` | formatting |
| `cargo clippy --all-targets -- -D warnings` | lint |
| `cargo test --release` | tests; without `--release` they take minutes |
| `python benchmarks/run.py` | sizes on public logs, against xz and zstd; run after any change to the model |

CI also runs the tests with overflow checks on Linux, Windows and macOS (ARM), checks the
documentation, and builds with the oldest supported Rust (1.85).

## Layout

| Path | Contents |
|---|---|
| `src/lib.rs` | the public API |
| `src/format.rs` | the file format, blocks and threads |
| `src/index.rs` | the optional word list of a block, and what it rules out |
| `src/search.rs` | finds lines in a compressed file |
| `src/main.rs` | the command |
| `src/model/mod.rs` | compresses and restores one block |
| `src/model/line_model.rs` | the heart: what is known about the next unit, tries candidates, learns |
| `src/model/candidates.rs` | which units may come next |
| `src/model/fields.rs` | which earlier field of a line decides a later one |
| `src/model/fresh.rs`, `spelling.rs`, `speller.rs` | units no candidate got right |
| `src/model/numbers.rs`, `moves.rs`, `differences.rs` | numbers as differences, and how they move |
| `src/model/counter.rs`, `mixer.rs`, `refine.rs`, `tilt.rs` | the statistics below all of it |
| `src/model/coder.rs` | arithmetic coding |

## Conventions

- **The file format is a promise.** Any change to a prediction changes the compressed bytes: old files
  would become unreadable. `tests/data/sample.log.deja` guards this. A change to the model needs a new
  `VERSION` in `format.rs` and must keep reading the old one, so collect improvements and
  release them together.
- **Reader and writer share all code.** Never let the model look at the text being coded, only at
  `history` and at what `Coder::bit` returned.
- **Same bits on every machine**: only `+ - * /` and conversions on floats, never `exp`, `ln` or
  `mul_add`. Arithmetic that may overflow uses `wrapping_` functions.
- **No dependencies, no `unsafe`.**
- **Benchmark honesty**: the logs named as development data in the README were used to choose the
  method. A file used for a final test is spent once it was opened. Name every rival's version and settings,
  check round trips, and report where dejalog loses.
- Real logs never enter the repository. `tests/data/sample.log` is made up.
- English in code and documentation; `README.pt-BR.md` mirrors `README.md`. Conventional Commits.

## Definition of done

1. All checks above pass. 2. New behaviour has tests; fixes have a regression test.
3. README (both languages), `llms.txt` and the skill updated if the command or the API changed.
