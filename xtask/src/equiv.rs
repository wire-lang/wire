//! `cargo xtask equiv [--renames FILE] [REV]`: proves with Yosys that the
//! Verilog the working tree emits for each golden case has the same
//! next-state and output functions as the golden Verilog of `REV`, by
//! default `HEAD`.
//!
//! The working tree's Verilog comes from the golden test with
//! `WIRE_GOLDEN_OUT`. `REV`'s comes from `git archive`. Each side is read,
//! flattened and its memories mapped to registers. Every wire but the ports,
//! the registers and the memory words is then hidden, so `equiv_make` pairs
//! only those by name and a renamed or renumbered temporary changes nothing.
//! `equiv_simple` and `equiv_induct` must prove every pair.
//!
//! Induction ignores initial values, so they are compared apart: every
//! register and memory word that both sides name must have the same `init`
//! attribute, or none on both.
//!
//! A change that renames registers or instances leaves their registers
//! unpaired. `--renames FILE` renames them on `REV`'s side first: each line
//! of the file is `<case> <module> <old> <new>`, a register or instance of
//! the module, by its Verilog name without the escape. A wrong line can
//! only leave a pair unproven, since every pair must still be proven.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};

use crate::{parallel, top_module};

const GOLDEN: &str = "tests/golden";

/// What the proof of one case found.
enum Verdict {
    Equivalent,
    /// The number of `$equiv` cells left unproven.
    Unproven(String),
    /// The registers and memory words whose initial values differ, and the
    /// first of them.
    Initial(usize, String),
    /// Yosys stopped before the proof: its first error line.
    Failed(String),
}

const USAGE: &str = "usage: cargo xtask equiv [--renames FILE] [REV]";

/// A rename of `REV`'s side: in `module`, `old` becomes `new`.
struct Rename {
    case: String,
    module: String,
    old: String,
    new: String,
}

pub fn equiv(root: &Path, mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut rev = None;
    let mut renames = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--renames" {
            let file = args
                .next()
                .with_context(|| format!("`--renames` needs a file\n{USAGE}"))?;
            renames = read_renames(Path::new(&file))?;
        } else if rev.is_none() {
            rev = Some(arg);
        } else {
            bail!("unexpected argument `{arg}`\n{USAGE}");
        }
    }
    let rev = rev.unwrap_or_else(|| "HEAD".to_string());
    let commit = git_output(
        root,
        &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
    )
    .with_context(|| format!("`{rev}` is not a commit"))?;

    let work = root.join("target/equiv");
    let _ = fs::remove_dir_all(&work);
    let tree = work.join("tree");
    let old = work.join("rev");
    let logs = work.join("logs");
    for directory in [&tree, &old, &logs] {
        fs::create_dir_all(directory)?;
    }

    emit_working_tree(root, &tree)?;
    extract_rev(root, commit.trim(), &old)?;

    let tree_cases = verilog_cases(&tree)?;
    let rev_cases = verilog_cases(&old.join(GOLDEN))?;
    let mut lonely = Vec::new();
    for case in &tree_cases {
        if !rev_cases.contains(case) {
            lonely.push(format!("{case}: only in the working tree"));
        }
    }
    for case in &rev_cases {
        if !tree_cases.contains(case) {
            lonely.push(format!("{case}: only in {rev}"));
        }
    }
    let cases: Vec<&String> = tree_cases
        .iter()
        .filter(|case| rev_cases.contains(case))
        .collect();

    let verdicts = parallel(&cases, |case| {
        let gold = old.join(GOLDEN).join(format!("{case}.out"));
        let gate = tree.join(format!("{case}.out"));
        let stubs = root.join(GOLDEN).join(format!("{case}.stubs.v"));
        let stubs = stubs.is_file().then_some(stubs);
        let log = logs.join(format!("{case}.log"));
        let renames: Vec<&Rename> = renames
            .iter()
            .filter(|rename| rename.case == **case)
            .collect();
        let verdict = prove(&gold, &gate, stubs.as_deref(), &renames, &log);
        (verdict, log)
    });

    let mut failed = 0;
    for (case, (verdict, log)) in cases.iter().zip(&verdicts) {
        let log = log.strip_prefix(root).unwrap_or(log).display();
        match verdict {
            Verdict::Equivalent => println!("{case}: equivalent"),
            Verdict::Unproven(count) => {
                failed += 1;
                println!("{case}: NOT EQUIVALENT, {count} unproven $equiv cells, see {log}");
            }
            Verdict::Initial(count, first) => {
                failed += 1;
                println!("{case}: NOT EQUIVALENT, {count} initial values differ, first {first}");
            }
            Verdict::Failed(error) => {
                failed += 1;
                println!("{case}: NOT PROVEN, {error}, see {log}");
            }
        }
    }
    for line in &lonely {
        println!("{line}");
    }
    println!(
        "\n{} of {} cases equivalent to {rev}, {} on one side only",
        verdicts.len() - failed,
        verdicts.len(),
        lonely.len()
    );
    if failed > 0 {
        bail!("{failed} cases not proven equivalent to {rev}");
    }
    Ok(())
}

/// The renames in `file`, one `<case> <module> <old> <new>` per line.
fn read_renames(file: &Path) -> Result<Vec<Rename>> {
    let text = fs::read_to_string(file).with_context(|| format!("reading {file:?}"))?;
    let mut renames = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            [] => {}
            [case, module, old, new] => renames.push(Rename {
                case: case.to_string(),
                module: module.to_string(),
                old: old.to_string(),
                new: new.to_string(),
            }),
            _ => bail!(
                "{}:{}: expected `<case> <module> <old> <new>`",
                file.display(),
                number + 1
            ),
        }
    }
    Ok(renames)
}

/// Runs the golden test with `WIRE_GOLDEN_OUT`, which writes each case's
/// output to `out/<case>.out/`.
fn emit_working_tree(root: &Path, out: &Path) -> Result<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .args([
            "test",
            "--quiet",
            "--package",
            "wire",
            "--bin",
            "wire",
            "--",
            "--exact",
            "golden::golden_corpus",
        ])
        .env("WIRE_GOLDEN_OUT", out)
        .current_dir(root)
        .stdout(Stdio::null())
        .status()
        .context("running the golden test")?;
    if !status.success() {
        bail!("the golden test failed to emit the working tree's Verilog");
    }
    Ok(())
}

/// Extracts `tests/golden` of `commit` into `out`.
fn extract_rev(root: &Path, commit: &str, out: &Path) -> Result<()> {
    let mut archive = Command::new("git")
        .args(["archive", "--format=tar", commit, GOLDEN])
        .current_dir(root)
        .stdout(Stdio::piped())
        .spawn()
        .context("running git archive")?;
    let tar = Command::new("tar")
        .args(["-x", "-f", "-", "-C"])
        .arg(out)
        .stdin(archive.stdout.take().context("git archive has no output")?)
        .status()
        .context("running tar")?;
    if !archive.wait()?.success() || !tar.success() {
        bail!("cannot extract {GOLDEN} of {commit}");
    }
    Ok(())
}

/// The cases under `directory` whose `<case>.out` holds Verilog, sorted.
fn verilog_cases(directory: &Path) -> Result<Vec<String>> {
    let mut cases = Vec::new();
    for entry in fs::read_dir(directory).with_context(|| format!("reading {directory:?}"))? {
        let path = entry?.path();
        let Some(case) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".out"))
        else {
            continue;
        };
        if !verilog_files(&path)?.is_empty() {
            cases.push(case.to_string());
        }
    }
    cases.sort();
    Ok(cases)
}

fn verilog_files(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "v") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// The Yosys commands that read one side of a case, apply `renames`, write
/// it to `rtlil`, and leave it stashed as a module named `name`.
fn side(
    script: &mut String,
    name: &str,
    files: &[PathBuf],
    stubs: Option<&Path>,
    renames: &[&Rename],
    rtlil: &Path,
) {
    for file in files.iter().map(PathBuf::as_path).chain(stubs) {
        writeln!(script, "read_verilog -DSYNTHESIS \"{}\"", file.display()).unwrap();
    }
    // Through names of their own first, so that a new name may be another
    // object's old one.
    for (step, rename) in renames.iter().enumerate() {
        let temporary = format!("equiv_rename_{step}");
        writeln!(script, "cd {}", rename.module).unwrap();
        writeln!(script, "rename {} {temporary}", rename.old).unwrap();
        writeln!(script, "cd ..").unwrap();
    }
    for (step, rename) in renames.iter().enumerate() {
        let temporary = format!("equiv_rename_{step}");
        writeln!(script, "cd {}", rename.module).unwrap();
        writeln!(script, "rename {temporary} {}", rename.new).unwrap();
        writeln!(script, "cd ..").unwrap();
    }
    let top = match top_module(files.iter().map(PathBuf::as_path).chain(stubs)) {
        Some(top) => format!("-top {top}"),
        None => "-auto-top".to_string(),
    };
    // Hiding comes before async2sync, which moves the name of a register
    // with an async reset off its flop.
    script.push_str(&format!(
        "hierarchy {top}
rename -top {name}
proc
flatten
memory_map
select -set state t:*dff* %x:+[Q] w:* %i
select -set keep @state i:* o:* %u %u
rename -hide w:* @keep %d
async2sync
opt_clean
write_rtlil \"{}\"
design -stash {name}
",
        rtlil.display()
    ));
}

/// The named wires of the RTLIL `text`, each with its `init` attribute if
/// it has one. A wire's name is its last word, or the text after `#` where
/// Yosys writes the name as a comment.
fn initial_values(text: &str) -> HashMap<String, Option<String>> {
    let mut values = HashMap::new();
    let mut init = None;
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("attribute \\init ") {
            init = Some(value.to_string());
        } else if let Some(wire) = line.strip_prefix("wire ") {
            let name = match wire.split_once('#') {
                Some((_, comment)) => comment.trim(),
                None => wire.split_whitespace().last().unwrap_or_default(),
            };
            let init = init.take();
            if let Some(name) = name.strip_prefix('\\') {
                values.insert(name.to_string(), init);
            }
        } else if !line.starts_with("attribute ") {
            init = None;
        }
    }
    values
}

/// The wires both sides name whose initial values differ, sorted.
fn differing_initial_values(gold: &Path, gate: &Path) -> Result<Vec<String>> {
    let read = |path: &Path| -> Result<HashMap<String, Option<String>>> {
        let text = fs::read_to_string(path).with_context(|| format!("reading {path:?}"))?;
        Ok(initial_values(&text))
    };
    let gold = read(gold)?;
    let gate = read(gate)?;
    let show = |value: &Option<String>| value.as_deref().unwrap_or("none").to_string();
    let mut differing: Vec<String> = gold
        .iter()
        .filter_map(|(name, old)| {
            let new = gate.get(name)?;
            (old != new).then(|| format!("{name}: {} in gold, {} in gate", show(old), show(new)))
        })
        .collect();
    differing.sort();
    Ok(differing)
}

fn prove(
    gold: &Path,
    gate: &Path,
    stubs: Option<&Path>,
    renames: &[&Rename],
    log: &Path,
) -> Verdict {
    let files = |directory: &Path| verilog_files(directory).unwrap_or_default();
    let mut script = String::new();
    let gold_rtlil = log.with_extension("gold.il");
    let gate_rtlil = log.with_extension("gate.il");
    side(
        &mut script,
        "gold",
        &files(gold),
        stubs,
        renames,
        &gold_rtlil,
    );
    side(&mut script, "gate", &files(gate), stubs, &[], &gate_rtlil);
    script.push_str(
        "design -copy-from gold -as gold gold
design -copy-from gate -as gate gate
equiv_make gold gate equiv
hierarchy -top equiv
equiv_simple
equiv_induct
equiv_status -assert
",
    );
    let script_path = log.with_extension("ys");
    if let Err(error) = fs::write(&script_path, &script) {
        return Verdict::Failed(format!("cannot write {script_path:?}: {error}"));
    }

    let output = match Command::new("yosys").arg("-s").arg(&script_path).output() {
        Ok(output) => output,
        Err(error) => return Verdict::Failed(format!("cannot run yosys: {error}")),
    };
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let _ = fs::write(log, &text);
    if output.status.success() {
        return match differing_initial_values(&gold_rtlil, &gate_rtlil) {
            Ok(differing) => match differing.first() {
                None => Verdict::Equivalent,
                Some(first) => Verdict::Initial(differing.len(), first.clone()),
            },
            Err(error) => Verdict::Failed(format!("{error:#}")),
        };
    }

    let error = text
        .lines()
        .find(|line| line.starts_with("ERROR"))
        .unwrap_or("yosys failed")
        .to_string();
    let unproven = error
        .strip_prefix("ERROR: Found ")
        .and_then(|rest| rest.split_once(" unproven"))
        .map(|(count, _)| count.to_string());
    match unproven {
        Some(count) => Verdict::Unproven(count),
        None => Verdict::Failed(error),
    }
}

fn git_output(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .stderr(Stdio::null())
        .output()
        .context("running git")?;
    if !output.status.success() {
        bail!("git {} failed", args.join(" "));
    }
    Ok(String::from_utf8(output.stdout)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_values_are_read_by_wire_name() {
        let text = "module \\gold
  attribute \\init 4'0000
  wire width 4 $pub@1074  # \\n
  attribute \\src \"Top.v:3\"
  attribute \\init 8'01011010
  wire width 8 \\ram[0]
  attribute \\init 1'1
  wire $auto$hidden
  wire width 8 \\q
  attribute \\init 1'0
  cell $dff $flop
  end
  wire width 2 \\after_cell
end
";
        let values = initial_values(text);
        let value = |name: &str| values.get(name).cloned();
        assert_eq!(value("n"), Some(Some("4'0000".to_string())));
        assert_eq!(value("ram[0]"), Some(Some("8'01011010".to_string())));
        assert_eq!(value("q"), Some(None));
        assert_eq!(
            value("after_cell"),
            Some(None),
            "a cell's attribute is its own"
        );
        assert_eq!(values.len(), 4, "hidden wires are left out: {values:?}");
    }
}
