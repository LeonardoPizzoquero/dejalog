//! The `dejalog` command.

use dejalog::{compress_stream, decompress_stream, default_threads, search, Error, Options, Query, MAX_BLOCK_SIZE};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const HELP: &str = "\
Lossless compression for logs and line-delimited JSON.

Usage:
  dejalog compress FILE... [-o OUTPUT] [-b MB] [-t N] [-x] [-f] [-q]
  dejalog decompress FILE... [-o OUTPUT] [-t N] [-f] [-q]
  dejalog grep TEXT FILE... [-i] [-n] [-c] [-t N]
  dejalog test FILE... [-t N] [-q]

Compressed files are called FILE.deja. The original stays where it is.
Use - as FILE to read standard input; the result then goes to standard output.

Options:
  -o, --output PATH     where to write, - for standard output (one FILE only)
  -b, --block-size MB   compress this much together, 1 to 1024 (default 16):
                        smaller blocks use more threads, larger ones make smaller files
  -t, --threads N       blocks at the same time (default: processors, at most 4);
                        each takes up to 700 MB of memory
  -x, --index           compress: add a list of the words, so that grep can skip most of
                        the file; it grows by a tenth to a half
  -f, --force           overwrite existing files
  -q, --quiet           print errors only
  -i, --ignore-case     grep: A to Z match a to z
  -n, --line-number     grep: print line numbers
  -c, --count           grep: print only how many lines match
  -h, --help            print this help
  -V, --version         print the version

Exit status: 0 done, 1 grep found nothing, 2 something went wrong.
";
const SUFFIX: &str = "deja";

/// A message for the user.
type Failure = String;

#[derive(Default)]
struct Arguments {
    positional: Vec<String>,
    output: Option<String>,
    block_size: Option<usize>,
    threads: Option<usize>,
    index: bool,
    force: bool,
    quiet: bool,
    ignore_case: bool,
    line_number: bool,
    count: bool,
}

impl Arguments {
    /// `allowed`: the short options of this command.
    fn parse(arguments: impl Iterator<Item = String>, allowed: &str) -> Result<Self, Failure> {
        let mut parsed = Arguments::default();
        let mut arguments = arguments;
        let mut options = true;
        while let Some(argument) = arguments.next() {
            if !options || argument == "-" || !argument.starts_with('-') {
                parsed.positional.push(argument);
                continue;
            }
            if argument == "--" {
                options = false;
                continue;
            }
            let short = match argument.as_str() {
                "--output" => 'o',
                "--block-size" => 'b',
                "--threads" => 't',
                "--index" => 'x',
                "--force" => 'f',
                "--quiet" => 'q',
                "--ignore-case" => 'i',
                "--line-number" => 'n',
                "--count" => 'c',
                other => match other.as_bytes() {
                    [b'-', c] => *c as char,
                    _ => '?',
                },
            };
            if !allowed.contains(short) {
                return Err(format!("unknown option {argument}; see dejalog --help"));
            }
            let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
            match short {
                'o' => parsed.output = Some(value()?),
                'b' => parsed.block_size = Some(number(&argument, &value()?, MAX_BLOCK_SIZE >> 20)? << 20),
                't' => parsed.threads = Some(number(&argument, &value()?, 1024)?),
                'x' => parsed.index = true,
                'f' => parsed.force = true,
                'q' => parsed.quiet = true,
                'i' => parsed.ignore_case = true,
                'n' => parsed.line_number = true,
                _ => parsed.count = true,
            }
        }
        Ok(parsed)
    }

    fn threads(&self) -> usize {
        self.threads.unwrap_or_else(default_threads)
    }

    /// The files, at least one, and only one if `--output` names a single target.
    fn files(&self) -> Result<&[String], Failure> {
        match self.positional.as_slice() {
            [] => Err("no file given; see dejalog --help".into()),
            [_, _, ..] if self.output.is_some() => Err("--output works with one file only".into()),
            files => Ok(files),
        }
    }
}

fn number(option: &str, text: &str, max: usize) -> Result<usize, Failure> {
    let value = text.parse().ok().filter(|n| (1..=max).contains(n));
    value.ok_or(format!("{option} needs a number from 1 to {max}, not {text}"))
}

fn open(file: &str) -> Result<Box<dyn Read>, Failure> {
    if file == "-" {
        return Ok(Box::new(io::stdin().lock()));
    }
    let opened = File::open(file).map_err(|e| format!("{file}: {e}"))?;
    Ok(Box::new(BufReader::new(opened)))
}

/// Where a result goes. `None` is standard output.
fn target(
    file: &str,
    output: Option<&str>,
    derived: impl Fn(&Path) -> Option<PathBuf>,
) -> Result<Option<PathBuf>, Failure> {
    match (output, file) {
        (Some("-"), _) | (None, "-") => Ok(None),
        (Some(path), _) => Ok(Some(path.into())),
        (None, file) => derived(Path::new(file))
            .map(Some)
            .ok_or(format!("{file}: does not end with .{SUFFIX}; name the result with --output")),
    }
}

/// Runs `work` with the target open. A file that could not be finished is removed.
fn write_to<T>(
    target: Option<&Path>,
    force: bool,
    work: impl FnOnce(&mut dyn Write) -> Result<T, Error>,
) -> Result<T, Failure> {
    let Some(path) = target else {
        return work(&mut io::stdout().lock()).map_err(|e| e.to_string());
    };
    let shown = path.display();
    // written next to the target first, so that the target is never half finished
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    if !force && path.exists() {
        return Err(format!("{shown} exists already; use --force to overwrite it"));
    }
    let created = OpenOptions::new().write(true).create(true).truncate(true).open(&partial);
    let mut output = BufWriter::new(created.map_err(|e| format!("{}: {e}", partial.display()))?);
    let result = work(&mut output).map_err(|e| e.to_string());
    let result = result.and_then(|value| {
        output.into_inner().map_err(|e| format!("{shown}: {e}"))?.sync_all().map_err(|e| format!("{shown}: {e}"))?;
        fs::rename(&partial, path).map_err(|e| format!("{shown}: {e}"))?;
        Ok(value)
    });
    if result.is_err() {
        // the first error matters more than a leftover file
        let _ = fs::remove_file(&partial);
    }
    result
}

fn speed(bytes: u64, start: Instant) -> f64 {
    bytes as f64 / 1e6 / start.elapsed().as_secs_f64().max(1e-9)
}

fn compress(arguments: &Arguments) -> Result<(), Failure> {
    let mut options = Options { threads: arguments.threads(), index: arguments.index, ..Default::default() };
    if let Some(size) = arguments.block_size {
        options.block_size = size;
    }
    for file in arguments.files()? {
        let start = Instant::now();
        let input = open(file)?;
        let target = target(file, arguments.output.as_deref(), |p| {
            let mut name = p.as_os_str().to_owned();
            name.push(".");
            name.push(SUFFIX);
            Some(name.into())
        })?;
        let totals = write_to(target.as_deref(), arguments.force, |out| compress_stream(input, out, &options))
            .map_err(|e| format!("{file}: {e}"))?;
        if !arguments.quiet {
            let ratio = totals.original as f64 / totals.packed as f64;
            let (original, packed) = (totals.original, totals.packed);
            eprintln!("{file}: {original} -> {packed} bytes, {ratio:.1}x smaller, {:.1} MB/s", speed(original, start));
        }
    }
    Ok(())
}

fn decompress(arguments: &Arguments) -> Result<(), Failure> {
    for file in arguments.files()? {
        let start = Instant::now();
        let input = open(file)?;
        let target =
            target(file, arguments.output.as_deref(), |p| (p.extension()? == SUFFIX).then(|| p.with_extension("")))?;
        let written =
            write_to(target.as_deref(), arguments.force, |out| decompress_stream(input, out, arguments.threads()))
                .map_err(|e| format!("{file}: {e}"))?;
        if !arguments.quiet {
            eprintln!("{file}: {written} bytes, {:.1} MB/s", speed(written, start));
        }
    }
    Ok(())
}

fn test(arguments: &Arguments) -> Result<(), Failure> {
    for file in arguments.files()? {
        let written =
            decompress_stream(open(file)?, io::sink(), arguments.threads()).map_err(|e| format!("{file}: {e}"))?;
        if !arguments.quiet {
            eprintln!("{file}: ok, {written} bytes");
        }
    }
    Ok(())
}

/// Returns whether anything was found.
fn grep(mut arguments: Arguments) -> Result<bool, Failure> {
    if arguments.positional.len() < 2 {
        return Err("grep needs a text and a file; see dejalog --help".into());
    }
    let query = Query::new(arguments.positional.remove(0), arguments.ignore_case);
    let mut output = BufWriter::new(io::stdout().lock());
    let several = arguments.positional.len() > 1;
    let mut any = false;
    for file in &arguments.positional {
        let prefix = if several { format!("{file}:") } else { String::new() };
        let mut matches = 0u64;
        let result = search(open(file)?, &query, arguments.threads(), |found| {
            matches += 1;
            if !arguments.count {
                output.write_all(prefix.as_bytes())?;
                if arguments.line_number {
                    write!(output, "{}:", found.line_number)?;
                }
                output.write_all(found.line)?;
                output.write_all(b"\n")?;
            }
            Ok(())
        });
        let result = result.and_then(|()| {
            if arguments.count {
                writeln!(output, "{prefix}{matches}")?;
            }
            Ok(output.flush()?)
        });
        match result {
            // whoever reads the output has seen enough
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(true),
            other => other.map_err(|e| format!("{file}: {e}"))?,
        }
        any |= matches > 0;
    }
    Ok(any)
}

fn run() -> Result<bool, Failure> {
    let arguments: Result<Vec<String>, _> = std::env::args_os().skip(1).map(|a| a.into_string()).collect();
    let mut arguments = arguments.map_err(|a| format!("not valid Unicode: {a:?}"))?.into_iter();
    let command = arguments.next().unwrap_or_default();
    match command.as_str() {
        "compress" => compress(&Arguments::parse(arguments, "obtxfq")?).map(|()| true),
        "decompress" => decompress(&Arguments::parse(arguments, "otfq")?).map(|()| true),
        "test" => test(&Arguments::parse(arguments, "tq")?).map(|()| true),
        "grep" => grep(Arguments::parse(arguments, "inct")?),
        "-V" | "--version" => {
            println!("dejalog {}", env!("CARGO_PKG_VERSION"));
            Ok(true)
        }
        "" | "help" | "-h" | "--help" => {
            print!("{HELP}");
            Ok(true)
        }
        other => Err(format!("unknown command {other}; see dejalog --help")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(message) => {
            eprintln!("dejalog: {message}");
            ExitCode::from(2)
        }
    }
}
