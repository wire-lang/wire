//! The golden corpus in `tests/golden`. Each case is a file `<case>.wire`
//! or a spool directory `<case>/`. Its expected output is in `<case>.out/`:
//! the Verilog of each module and `sim.txt`, what `wire sim` prints, or
//! `error.txt` if it does not compile. A first line `// sim: ARGUMENTS` in
//! the file, or in a spool's `src/root.wire`, gives the arguments of
//! `wire sim`. Expected output without a case is a failure. Running the
//! tests with `WIRE_BLESS=1` rewrites the expected output and removes the
//! output without a case. With `WIRE_GOLDEN_OUT=DIR` they write the output
//! of each case to `DIR/<case>.out/` and compare nothing, which is how
//! `cargo xtask equiv` gets the working tree's Verilog. A file
//! `<case>.stubs.v` holds Verilog for the case's extern modules, which the
//! lint check and `cargo xtask equiv` read.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use crate::spool;
use crate::verilog::emit_verilog;
use crate::{Command, Rendered, Run, Sources, Stream, command, load, run_sim};

const CORPUS: &str = "tests/golden";

/// A case of the corpus.
struct Case {
    name: String,
    sources: Sources,
    /// The arguments of `wire sim`.
    arguments: Vec<String>,
}

/// The cases of the corpus, by name.
fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for entry in fs::read_dir(CORPUS).expect("the corpus exists") {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let (sources, first) = if path.join(spool::MANIFEST).is_file() {
            let sources = Sources {
                spool: Some(path.clone()),
                file: None,
            };
            (sources, path.join("src/root.wire"))
        } else if path
            .extension()
            .is_some_and(|extension| extension == "wire")
        {
            let sources = Sources {
                spool: None,
                file: Some(path.clone()),
            };
            (sources, path)
        } else {
            continue;
        };
        let text = fs::read_to_string(&first).unwrap_or_default();
        let arguments = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("// sim:"))
            .map(|line| line.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        cases.push(Case {
            name,
            sources,
            arguments,
        });
    }
    cases.sort_by(|a, b| a.name.cmp(&b.name));
    cases
}

/// What `main` prints for `error`.
fn error_text(error: &(dyn Error + 'static)) -> String {
    match error.downcast_ref::<Rendered>() {
        Some(Rendered(text)) => text.clone(),
        None => format!("error: {error}\n"),
    }
}

/// The `wire sim` command of `case`.
fn sim_command(case: &Case) -> Command {
    let mut words = vec!["sim".to_string()];
    words.extend(case.arguments.iter().cloned());
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    command()
        .run_inner(words.as_slice())
        .unwrap_or_else(|failure| panic!("bad `// sim:` line in `{}`: {failure:?}", case.name))
}

/// The output of `case`, by file name.
fn outputs(case: &Case) -> BTreeMap<String, String> {
    let Command::Sim {
        cycles,
        reset_cycles,
        set,
        target,
        ..
    } = sim_command(case)
    else {
        unreachable!("the command is `sim`");
    };

    let mut files = BTreeMap::new();
    let loaded = match load(&case.sources, target.as_deref()) {
        Ok(loaded) => loaded,
        Err(error) => {
            files.insert("error.txt".to_string(), error_text(error.as_ref()));
            return files;
        }
    };

    for (name, text) in emit_verilog(&loaded.design) {
        files.insert(format!("{name}.v"), text);
    }

    let mut transcript = String::new();
    let mut print = |_: Stream, line: String| {
        transcript.push_str(&line);
        transcript.push('\n');
    };
    let run = Run {
        cycles,
        reset_cycles,
        set: &set,
    };
    if let Err(error) = run_sim(&loaded, run, None, &mut print) {
        transcript.push_str(&error_text(error.as_ref()));
    }
    files.insert("sim.txt".to_string(), transcript);
    files
}

fn expected_directory(case: &Case) -> PathBuf {
    Path::new(CORPUS).join(format!("{}.out", case.name))
}

/// The files in `directory`, by name.
fn read_expected(directory: &Path) -> BTreeMap<String, String> {
    let Ok(entries) = fs::read_dir(directory) else {
        return BTreeMap::new();
    };
    entries
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(&path).unwrap())
        })
        .collect()
}

/// The first line where `expected` and `actual` differ, shown both ways.
fn first_difference(expected: &str, actual: &str) -> String {
    let mut expected_lines = expected.lines();
    let mut actual_lines = actual.lines();
    for number in 1.. {
        match (expected_lines.next(), actual_lines.next()) {
            (Some(a), Some(b)) if a == b => continue,
            (None, None) => return "they differ only in line endings".to_string(),
            (a, b) => {
                return format!(
                    "line {number}:\n  expected: {}\n  actual:   {}",
                    a.unwrap_or("(end)"),
                    b.unwrap_or("(end)")
                );
            }
        }
    }
    unreachable!()
}

#[test]
fn golden_corpus() {
    let cases = cases();
    if let Some(out) = std::env::var_os("WIRE_GOLDEN_OUT") {
        for case in &cases {
            let directory = Path::new(&out).join(format!("{}.out", case.name));
            fs::create_dir_all(&directory).unwrap();
            for (name, text) in outputs(case) {
                fs::write(directory.join(name), text).unwrap();
            }
        }
        return;
    }

    let bless = std::env::var_os("WIRE_BLESS").is_some();
    let mut failures = Vec::new();

    // Expected output whose case is gone.
    for entry in fs::read_dir(CORPUS).expect("the corpus exists") {
        let path = entry.unwrap().path();
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".out"))
        else {
            continue;
        };
        if cases.iter().any(|case| case.name == name) {
            continue;
        }
        if bless {
            fs::remove_dir_all(&path).unwrap();
        } else {
            failures.push(format!("{name}: `{name}.out` has no case"));
        }
    }

    for case in cases {
        let actual = outputs(&case);
        let directory = expected_directory(&case);
        if bless {
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(&directory).unwrap();
            for (name, text) in &actual {
                fs::write(directory.join(name), text).unwrap();
            }
            continue;
        }

        let expected = read_expected(&directory);
        for (name, text) in &actual {
            match expected.get(name) {
                None => failures.push(format!("{}: `{name}` is not expected", case.name)),
                Some(wanted) if wanted != text => failures.push(format!(
                    "{}: `{name}` differs at {}",
                    case.name,
                    first_difference(wanted, text)
                )),
                Some(_) => {}
            }
        }
        for name in expected.keys().filter(|name| !actual.contains_key(*name)) {
            failures.push(format!("{}: `{name}` is missing", case.name));
        }
    }
    assert!(
        failures.is_empty(),
        "{}\nrun `WIRE_BLESS=1 cargo test golden` to accept the new output",
        failures.join("\n")
    );
}

#[test]
#[ignore = "needs Verilator 5"]
fn golden_verilog_passes_lint() {
    let mut failures = Vec::new();
    for case in cases() {
        let Command::Sim { target, .. } = sim_command(&case) else {
            unreachable!("the command is `sim`");
        };
        let Ok(loaded) = load(&case.sources, target.as_deref()) else {
            continue;
        };
        let directory = expected_directory(&case);
        let mut files: Vec<PathBuf> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "v"))
            .collect();
        files.sort();
        let stubs = Path::new(CORPUS).join(format!("{}.stubs.v", case.name));
        if stubs.is_file() {
            files.push(stubs);
        }

        // With `SYNTHESIS` defined, the assertions and the hardware only
        // they read are gone.
        for defines in [&[][..], &["-DSYNTHESIS"]] {
            let output = lint(loaded.design.top().name.as_str(), &files, defines);
            if !output.status.success() {
                let text = String::from_utf8_lossy(&output.stderr);
                failures.push(format!("{} {defines:?}:\n{text}", case.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Runs `verilator --lint-only -Wall` with `defines` on `files`.
fn lint(top: &str, files: &[PathBuf], defines: &[&str]) -> process::Output {
    process::Command::new("verilator")
        .args(["--lint-only", "-Wall"])
        .args(defines)
        .arg("--top-module")
        .arg(top)
        .args(files)
        .output()
        .expect("verilator runs")
}

#[test]
#[ignore = "needs Verilator 5"]
fn golden_syncasyncnet_waivers_are_needed() {
    // Verilator takes the waiver at a signal's declaration or at a use that
    // reads it at a clock edge, so one module's waiver can stand in for
    // another's. Without all of them, a design that has them is reported.
    let mut failures = Vec::new();
    for case in cases() {
        let Command::Sim { target, .. } = sim_command(&case) else {
            unreachable!("the command is `sim`");
        };
        let Ok(loaded) = load(&case.sources, target.as_deref()) else {
            continue;
        };
        let directory = expected_directory(&case);
        let mut texts: Vec<(PathBuf, String)> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "v"))
            .map(|path| {
                let text = fs::read_to_string(&path).unwrap();
                (path, text)
            })
            .collect();
        if !texts
            .iter()
            .any(|(_, text)| text.contains("lint_off SYNCASYNCNET"))
        {
            continue;
        }
        let stubs = Path::new(CORPUS).join(format!("{}.stubs.v", case.name));
        if stubs.is_file() {
            let text = fs::read_to_string(&stubs).unwrap();
            texts.push((stubs, text));
        }
        let scratch = crate::testbench::scratch_directory();
        let files: Vec<PathBuf> = texts
            .iter()
            .map(|(path, text)| {
                let kept = text.lines().filter(|line| !line.contains(" SYNCASYNCNET "));
                let text: String = kept.map(|line| format!("{line}\n")).collect();
                let file = scratch.join(path.file_name().unwrap());
                fs::write(&file, text).unwrap();
                file
            })
            .collect();
        let reported = [&[][..], &["-DSYNTHESIS"]].iter().any(|defines| {
            let output = lint(loaded.design.top().name.as_str(), &files, defines);
            String::from_utf8_lossy(&output.stderr).contains("Warning-SYNCASYNCNET")
        });
        if !reported {
            failures.push(case.name.clone());
        }
        let _ = fs::remove_dir_all(&scratch);
    }
    assert!(
        failures.is_empty(),
        "waived without need: {}",
        failures.join(", ")
    );
}
