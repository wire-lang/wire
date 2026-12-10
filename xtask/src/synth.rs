//! `cargo xtask synth`: synthesizes the golden Verilog of the open-source
//! rewrites with Yosys for iCE40 and for Xilinx 7-series, and writes the
//! counts of cells, LUTs, flops, RAM and DSP blocks to `tests/synth.md`.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, Result, bail};

use crate::{parallel, top_module};

const FLOWS: [&str; 2] = ["synth_ice40 -dsp", "synth_xilinx -flatten"];

const TABLE: &str = "tests/synth.md";

/// The counts of one design from one flow.
#[derive(Default)]
struct Counts {
    cells: u64,
    luts: u64,
    flops: u64,
    ram: u64,
    dsp: u64,
}

impl Counts {
    fn add(&mut self, cell: &str, count: u64) {
        if cell == "$scopeinfo" {
            return;
        }
        self.cells += count;
        if cell == "SB_LUT4" || (cell.starts_with("LUT") && cell.len() == 4) {
            self.luts += count;
        } else if cell.starts_with("SB_DFF") || cell.starts_with("FD") {
            self.flops += count;
        } else if cell.starts_with("SB_RAM") || cell.starts_with("RAM") {
            self.ram += count;
        } else if cell == "SB_MAC16" || cell.starts_with("DSP48") {
            self.dsp += count;
        }
    }
}

pub fn synth(root: &Path) -> Result<()> {
    let version = Command::new("yosys")
        .arg("-V")
        .output()
        .context("running yosys")?;
    let version = String::from_utf8_lossy(&version.stdout).trim().to_string();
    // `Yosys 0.71+164 (git sha1 9e75a4385, Release, Clang ...)` without the
    // build details.
    let version = match version.split_once(", ") {
        Some((head, _)) if head.contains('(') => format!("{head})"),
        _ => version,
    };

    let work = root.join("target/synth");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;

    let designs = rewrites(root)?;
    let jobs: Vec<(&str, &str)> = FLOWS
        .iter()
        .flat_map(|flow| designs.iter().map(move |design| (*flow, design.as_str())))
        .collect();
    let results = parallel(&jobs, |&(flow, design)| run(root, &work, flow, design));

    let mut table = format!(
        "# Synthesis results\n\n\
         The golden corpus in `tests/golden/` includes Wire rewrites of \
         open-source Verilog designs, each a spool with its original's \
         `LICENSE`. This file records what Yosys builds from the Verilog the \
         compiler emits for them, so a change to the Verilog backend shows its \
         cost in area in this file's diff.\n\n\
         Regenerate it with `cargo xtask synth` after accepting new golden \
         output. It was written with {version}, and other versions give other \
         counts. Yosys's results also depend on names that do not change the \
         logic: reading the same FemtoRV32 Verilog from different file paths gave \
         between 904 and 1042 cells on Xilinx. Its Xilinx LUT counts also \
         depend on the order of a choice's arms: the six orders of one \
         three-arm choice in FemtoRV32 gave between 537 and 617 LUTs. So a \
         small change in a count can be noise.\n\n\
         - Cells: every cell Yosys reports, except `$scopeinfo`, which only \
         records where an instance was flattened.\n\
         - RAM: block RAM and LUT RAM primitives.\n\
         - DSP: multiplier blocks.\n"
    );
    for flow in FLOWS {
        write!(
            table,
            "\n## `{flow}`\n\n\
             | Design | Cells | LUTs | Flops | RAM | DSP |\n\
             | --- | ---: | ---: | ---: | ---: | ---: |\n"
        )?;
        for (job, result) in jobs.iter().zip(&results) {
            if job.0 != flow {
                continue;
            }
            let counts = match result {
                Ok(counts) => counts,
                Err(error) => bail!("{} with `{flow}`: {error:#}", job.1),
            };
            writeln!(
                table,
                "| {} | {} | {} | {} | {} | {} |",
                job.1, counts.cells, counts.luts, counts.flops, counts.ram, counts.dsp
            )?;
        }
    }
    fs::write(root.join(TABLE), &table)?;
    print!("{table}");
    Ok(())
}

/// The golden cases that rewrite open-source Verilog designs: the spools
/// that hold their original's `LICENSE`, sorted.
fn rewrites(root: &Path) -> Result<Vec<String>> {
    let mut designs = Vec::new();
    for entry in fs::read_dir(root.join("tests/golden"))? {
        let path = entry?.path();
        if path.join("wire.toml").is_file() && path.join("LICENSE").is_file() {
            designs.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    designs.sort();
    if designs.is_empty() {
        bail!("no golden case holds a LICENSE");
    }
    Ok(designs)
}

/// Synthesizes `design` with `flow` and reads the counts from `stat`.
fn run(root: &Path, work: &Path, flow: &str, design: &str) -> Result<Counts> {
    // Yosys names cells after the path it read them from, and those names
    // steer ABC. So the files are read by their names in the golden
    // directory, which gives the same counts in any checkout.
    let golden = root.join("tests/golden");
    let directory = golden.join(format!("{design}.out"));
    let mut files: Vec<String> = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.ends_with(".v") {
            files.push(name);
        }
    }
    files.sort();
    if golden.join(format!("{design}.stubs.v")).is_file() {
        files.push(format!("../{design}.stubs.v"));
    }

    let name = format!("{design}.{}", flow.split_whitespace().next().unwrap());
    let stat = work.join(format!("{name}.stat"));
    let mut script = String::new();
    for file in &files {
        writeln!(script, "read_verilog \"{file}\"")?;
    }
    let paths: Vec<_> = files.iter().map(|file| directory.join(file)).collect();
    match top_module(paths.iter().map(|path| path.as_path())) {
        Some(top) => writeln!(script, "hierarchy -top {top}")?,
        None => writeln!(script, "hierarchy -auto-top")?,
    }
    writeln!(script, "{flow}")?;
    writeln!(script, "tee -o \"{}\" stat", stat.display())?;
    let script_path = work.join(format!("{name}.ys"));
    fs::write(&script_path, script)?;

    let log = work.join(format!("{name}.log"));
    let output = Command::new("yosys")
        .arg("-s")
        .arg(&script_path)
        .current_dir(&directory)
        .output()
        .context("running yosys")?;
    fs::write(&log, &output.stdout)?;
    if !output.status.success() {
        bail!("yosys failed, see {log:?}");
    }

    // After the line `N cells`, each line `N TYPE` counts one cell type.
    let text = fs::read_to_string(&stat)?;
    let mut counts = Counts::default();
    let mut in_cells = false;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(count), Some(what), None) = (words.next(), words.next(), words.next()) else {
            in_cells = false;
            continue;
        };
        let Ok(count) = count.parse::<u64>() else {
            in_cells = false;
            continue;
        };
        if what == "cells" {
            in_cells = true;
        } else if in_cells {
            counts.add(what, count);
        }
    }
    if counts.cells == 0 {
        bail!("no cells in {stat:?}");
    }
    Ok(counts)
}
