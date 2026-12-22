//! The command line, run as a user would.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const LOG: &str = "10:00:01 start\n10:00:02 error 17\n10:00:03 stop\n";

/// An empty folder of its own for every test.
fn folder(name: &str) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("app.log"), LOG).unwrap();
    folder
}

fn command(folder: &PathBuf, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dejalog"));
    command.current_dir(folder).args(arguments);
    command
}

fn run(folder: &PathBuf, arguments: &[&str]) -> Output {
    command(folder, arguments).output().unwrap()
}

#[track_caller]
fn check(output: &Output, code: i32, stdout: &str, stderr: &str) {
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    assert_eq!(output.status.code(), Some(code), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), stdout);
    assert!(text(&output.stderr).contains(stderr), "{}", text(&output.stderr));
}

#[test]
fn compresses_tests_and_restores_a_file() {
    let here = folder("files");
    check(&run(&here, &["compress", "app.log"]), 0, "", "x smaller");
    check(&run(&here, &["test", "app.log.deja"]), 0, "", "ok, 47 bytes");
    check(&run(&here, &["decompress", "app.log.deja"]), 2, "", "exists already");
    fs::write(here.join("app.log"), "changed").unwrap();
    check(&run(&here, &["decompress", "-f", "-q", "app.log.deja"]), 0, "", "");
    assert_eq!(fs::read_to_string(here.join("app.log")).unwrap(), LOG);
    check(&run(&here, &["decompress", "app.log.deja", "-o", "-"]), 0, LOG, "");
}

#[test]
fn works_in_a_pipe() {
    let here = folder("pipe");
    let pipe = |arguments: &[&str], input: &[u8]| {
        let mut child = command(&here, arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap().stdout
    };
    let packed = pipe(&["compress", "-", "-b", "1", "--threads", "2"], LOG.as_bytes());
    assert_eq!(pipe(&["decompress", "-"], &packed), LOG.as_bytes());
}

#[test]
fn greps_like_grep() {
    let here = folder("grep");
    check(&run(&here, &["compress", "app.log", "-q"]), 0, "", "");
    let file = "app.log.deja";
    check(&run(&here, &["grep", "error", file]), 0, "10:00:02 error 17\n", "");
    check(&run(&here, &["grep", "-n", "-i", "ST", file]), 0, "1:10:00:01 start\n3:10:00:03 stop\n", "");
    check(&run(&here, &["grep", "-c", "10", file, file]), 0, "app.log.deja:3\napp.log.deja:3\n", "");
    check(&run(&here, &["grep", "missing", file]), 1, "", "");
    check(&run(&here, &["compress", "app.log", "--index", "-q", "-f"]), 0, "", "");
    check(&run(&here, &["grep", "-n", "17", file]), 0, "2:10:00:02 error 17\n", "");
    check(&run(&here, &["grep", "18", file]), 1, "", "");
    check(&run(&here, &["grep", "--", "-x", file]), 1, "", "");
}

#[test]
fn explains_mistakes_and_leaves_no_half_files() {
    let here = folder("mistakes");
    check(&run(&here, &["compress"]), 2, "", "no file given");
    check(&run(&here, &["compress", "missing.log"]), 2, "", "missing.log");
    check(&run(&here, &["compress", "app.log", "-b", "0"]), 2, "", "from 1 to 1024");
    check(&run(&here, &["compress", "app.log", "--wrong"]), 2, "", "unknown option --wrong");
    check(&run(&here, &["compress", "a", "b", "-o", "c"]), 2, "", "one file only");
    check(&run(&here, &["shrink", "app.log"]), 2, "", "unknown command shrink");
    check(&run(&here, &["decompress", "app.log"]), 2, "", "does not end with .deja");
    check(&run(&here, &["decompress", "app.log", "-o", "x"]), 2, "", "not a dejalog file");
    check(&run(&here, &["grep", "text"]), 2, "", "needs a text and a file");
    assert_eq!(fs::read_dir(&here).unwrap().count(), 1);
}
