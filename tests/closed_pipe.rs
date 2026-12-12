//! A command whose reader closes the pipe early ends quietly.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};

const COUNTER: &str = "#[top]
module Top() -> (count: u<8>) {
    reg c: u<8> = 0;
    c.next = c +% 1;
    count = c;
}
";

#[test]
fn a_closed_pipe_ends_the_run_quietly() {
    let directory = std::env::temp_dir().join(format!("wire-closed-pipe-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("counter.wire");
    std::fs::write(&file, COUNTER).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_wire"))
        .args(["sim", "--cycles", "100000", "--file"])
        .arg(&file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Reads one line, as `head -1` does, then closes the pipe.
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert!(line.contains("count=0"), "{line}");
    drop(stdout);

    let mut errors = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut errors)
        .unwrap();
    let status = child.wait().unwrap();
    let _ = std::fs::remove_dir_all(&directory);

    assert_eq!(errors, "");
    assert_eq!(status.code(), Some(0));
}
