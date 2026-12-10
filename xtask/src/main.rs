//! Build tasks for Wire. Run them with `cargo xtask <task>`.
//!
//! - `precommit` checks formatting, runs clippy and the tests, like CI.
//! - `release [--dry-run] [major | minor | patch | X.Y.Z]` bumps the version
//!   from the Conventional Commits since the last tag, updates the changelog,
//!   commits and tags. See `release.rs`.
//! - `install-hooks` points git at `.githooks`, which run `precommit` and
//!   `commit-msg` on every commit.
//! - `commit-msg FILE` checks a commit message is a Conventional Commit.
//! - `equiv [--renames FILE] [REV]` proves the working tree's Verilog of each golden case
//!   equivalent to the golden Verilog of `REV` with Yosys. See `equiv.rs`.
//! - `synth` writes `tests/synth.md`, what Yosys synthesizes from the golden
//!   Verilog of the open-source rewrites. See `synth.rs`.

mod equiv;
mod release;
mod synth;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use anyhow::{Context as _, Result, bail};

const USAGE: &str = "usage: cargo xtask <task>

  precommit                                       check formatting, run clippy and the tests
  release [--dry-run] [major|minor|patch|X.Y.Z]   bump, update the changelog, commit and tag
  install-hooks                                   use the git hooks in .githooks
  commit-msg FILE                                 check a commit message
  equiv [--renames FILE] [REV]                    prove the emitted Verilog equivalent to REV's goldens
  synth                                           write tests/synth.md with Yosys";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("precommit") => precommit(&workspace_root()),
        Some("release") => release::release(&workspace_root(), args),
        Some("install-hooks") => {
            run(Command::new("git")
                .args(["config", "core.hooksPath", ".githooks"])
                .current_dir(workspace_root()))?;
            println!("git now runs the hooks in .githooks");
            Ok(())
        }
        Some("commit-msg") => {
            let path = args.next().context(USAGE)?;
            let text = fs::read_to_string(&path).with_context(|| format!("reading {path}"))?;
            release::check_message(&text)
        }
        Some("equiv") => equiv::equiv(&workspace_root(), args),
        Some("synth") => synth::synth(&workspace_root()),
        _ => bail!(USAGE),
    }
}

/// What CI checks, but the Verilator tests, so a commit that passes here
/// passes there.
fn precommit(root: &Path) -> Result<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    for args in [
        &["fmt", "--all", "--check"][..],
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
        &["test", "--workspace"],
    ] {
        run(Command::new(&cargo).args(args).current_dir(root))?;
    }
    Ok(())
}

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("running {command:?}"))?;
    if !status.success() {
        bail!("{command:?} failed");
    }
    Ok(())
}

/// `f` of each item, on as many threads as the machine has, in item order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(items.len()));
    let threads = thread::available_parallelism().map_or(4, usize::from);
    thread::scope(|scope| {
        for _ in 0..threads.min(items.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    let result = f(item);
                    results.lock().unwrap().push((index, result));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

/// The one module of `files` that no other module instantiates, if there
/// is exactly one. Under `SYNTHESIS` the modules that only assertions use
/// are not instantiated, so `hierarchy -auto-top` may pick one of them.
pub(crate) fn top_module<'a>(files: impl Iterator<Item = &'a Path>) -> Option<String> {
    let texts: Vec<String> = files
        .filter_map(|file| fs::read_to_string(file).ok())
        .collect();
    let mut modules = Vec::new();
    for line in texts.iter().flat_map(|text| text.lines()) {
        if let Some(rest) = line.strip_prefix("module ") {
            let name = rest.split([' ', '(', ';', '#']).next().unwrap_or_default();
            modules.push(name.to_string());
        }
    }
    let instantiated = |module: &String| {
        texts.iter().flat_map(|text| text.lines()).any(|line| {
            !line.starts_with("module ") && line.split_whitespace().next() == Some(module.as_str())
        })
    };
    let roots: Vec<&String> = modules
        .iter()
        .filter(|module| !instantiated(module))
        .collect();
    match roots.as_slice() {
        [top] => Some((*top).clone()),
        _ => None,
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask sits in the workspace")
        .to_path_buf()
}
