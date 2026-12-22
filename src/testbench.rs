//! Self-checking Verilog testbenches. Each one drives a module through a
//! fixed sequence of edges and compares every output with expected values.

use std::fmt::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, process};

use crate::bits::Bits;
use crate::ir::{Design, Domain, DomainId, Edge, Reset, ResetPolarity, Signal};
use crate::sim::Value;
use crate::verilog::{TIMESCALE, ident, range};

/// One edge time: the inputs and resets to apply, the outputs they must
/// produce before the edge, and the domains with an active edge.
pub struct Event {
    pub inputs: Vec<Bits>,
    /// Whether each domain's reset is asserted, by id.
    pub resets: Vec<bool>,
    pub outputs: Vec<Value>,
    pub edges: Vec<DomainId>,
}

/// A sized hex literal: `9'h1ff`.
fn literal(bits: &Bits) -> String {
    format!("{}'h{:x}", bits.width(), bits.to_biguint())
}

/// A testbench module `wire_testbench` that applies `events` to the top
/// module of `design` and prints `PASS` if every output matched, or each
/// mismatch and `FAIL`. It starts with the modules' `timescale` line, so
/// no module of a run is without a time scale.
pub fn testbench(design: &Design, events: &[Event]) -> String {
    let module = design.top();

    // The top module's clock and reset ports.
    let resets: Vec<(DomainId, &Reset)> = module
        .reset_domains()
        .into_iter()
        .map(|id| {
            let reset = design.domain(id).reset.as_ref();
            (id, reset.expect("a domain with a reset"))
        })
        .collect();

    let mut out = String::new();

    writeln!(out, "{TIMESCALE}").unwrap();

    // Names in wire source can't contain `$`, so `tb$errors` can't collide
    // with a port.
    writeln!(out, "module wire_testbench;").unwrap();

    for clocking in module.clock_ports() {
        let domain = design.domain(clocking.domain);
        match clocking.signal {
            Signal::Clock => {
                let (_, idle) = clock_levels(domain);
                writeln!(out, "    reg {} = {idle};", ident(&domain.clock).trim_end()).unwrap();
            }
            Signal::Reset => {
                let reset = domain.reset.as_ref().expect("a domain with a reset");
                let level = u8::from(level(reset, false));
                writeln!(out, "    reg {} = {level};", ident(&reset.name).trim_end()).unwrap();
            }
        }
    }
    writeln!(out, "    integer tb$errors = 0;").unwrap();

    for port in &module.inputs {
        writeln!(out, "    reg {}{};", range(port.width), ident(&port.name)).unwrap();
    }

    for output in &module.outputs {
        writeln!(
            out,
            "    wire {}{};",
            range(output.width),
            ident(&output.name)
        )
        .unwrap();
    }

    for inout in &module.inouts {
        writeln!(
            out,
            "    wire {}{};",
            range(inout.width),
            ident(&inout.name)
        )
        .unwrap();
    }

    let mut connections = Vec::new();

    for clocking in module.clock_ports() {
        let domain = design.domain(clocking.domain);
        let name = match clocking.signal {
            Signal::Clock => ident(&domain.clock),
            Signal::Reset => ident(&domain.reset.as_ref().expect("a domain with a reset").name),
        };
        connections.push(format!(".{name}({name})"));
    }

    let names = module
        .inputs
        .iter()
        .map(|port| &port.name)
        .chain(module.outputs.iter().map(|output| &output.name))
        .chain(module.inouts.iter().map(|inout| &inout.name));

    for name in names {
        let name = ident(name);
        connections.push(format!(".{name}({name})"));
    }

    writeln!(
        out,
        "    {} tb$dut ({});",
        ident(&module.name).trim_end(),
        connections.join(", ")
    )
    .unwrap();

    // The DUT's `initial` blocks give it the power-on state the simulator
    // starts in.
    writeln!(out, "    initial begin").unwrap();
    for (index, event) in events.iter().enumerate() {
        for &(id, reset) in &resets {
            let level = u8::from(level(reset, event.resets[id.0 as usize]));
            writeln!(out, "        {} = {level};", ident(&reset.name).trim_end()).unwrap();
        }

        for (port, value) in module.inputs.iter().zip(&event.inputs) {
            writeln!(out, "        {} = {};", ident(&port.name), literal(value)).unwrap();
        }

        // Let the logic settle, then check the outputs before the edge.
        writeln!(out, "        #1;").unwrap();

        for (output, value) in module.outputs.iter().zip(&event.outputs) {
            let name = ident(&output.name);
            // Poisoned bits may hold anything in Verilog.
            let actual = if value.is_defined() {
                name.to_string()
            } else {
                format!("({name} & {})", literal(&value.poison.not()))
            };
            let expected = literal(&value.bits);
            writeln!(out, "        if ({actual} !== {expected}) begin").unwrap();
            writeln!(
                out,
                "            $display(\"event {index}: {} = %h, expected %h\", {actual}, {expected});",
                output.name
            )
            .unwrap();
            writeln!(out, "            tb$errors = tb$errors + 1;").unwrap();
            writeln!(out, "        end").unwrap();
        }

        let ticking: Vec<&Domain> = event.edges.iter().map(|&id| design.domain(id)).collect();
        if !ticking.is_empty() {
            for domain in &ticking {
                let (active, _) = clock_levels(domain);
                writeln!(
                    out,
                    "        {} = {active};",
                    ident(&domain.clock).trim_end()
                )
                .unwrap();
            }

            writeln!(out, "        #1;").unwrap();

            for domain in &ticking {
                let (_, idle) = clock_levels(domain);
                writeln!(out, "        {} = {idle};", ident(&domain.clock).trim_end()).unwrap();
            }
        }
    }
    writeln!(out, "        if (tb$errors == 0) $display(\"PASS\");").unwrap();
    writeln!(
        out,
        "        else $display(\"FAIL: %0d mismatches\", tb$errors);"
    )
    .unwrap();
    writeln!(out, "        $finish;").unwrap();
    writeln!(out, "    end").unwrap();
    writeln!(out, "endmodule").unwrap();

    out
}

/// The clock's active and idle levels. The active edge goes from idle to
/// active.
fn clock_levels(domain: &Domain) -> (u8, u8) {
    match domain.edge {
        Edge::Rising => (1, 0),
        Edge::Falling => (0, 1),
    }
}

/// The level of `reset`'s port when it is `asserted`.
pub fn level(reset: &Reset, asserted: bool) -> bool {
    asserted == (reset.polarity == ResetPolarity::High)
}

/// An empty directory per run, so parallel tests don't share files. A
/// directory left by an earlier process with the same id is emptied first.
pub fn scratch_directory() -> PathBuf {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    let directory = env::temp_dir().join(format!("wire-verilator-{}-{run}", process::id()));
    empty_directory(&directory);
    directory
}

/// Creates `directory`, or deletes everything in it if it exists.
fn empty_directory(directory: &Path) {
    match fs::remove_dir_all(directory) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            panic!("cannot empty `{}`: {error}", directory.display())
        }
        _ => {}
    }
    fs::create_dir_all(directory).expect("create a scratch directory");
}

/// Whether an executable file `name` is in a directory of `PATH`.
fn on_path(name: &str) -> bool {
    env::var_os("PATH").is_some_and(|path| {
        env::split_paths(&path).any(|directory| {
            fs::metadata(directory.join(name))
                .is_ok_and(|metadata| metadata.is_file() && executable(&metadata))
        })
    })
}

/// Whether `metadata`'s permissions let anyone run the file.
#[cfg(unix)]
fn executable(metadata: &fs::Metadata) -> bool {
    metadata.permissions().mode() & 0o111 != 0
}

/// Outside Unix, every file counts as executable.
#[cfg(not(unix))]
fn executable(_: &fs::Metadata) -> bool {
    true
}

fn verilator(directory: &Path, arguments: &[&str]) -> Result<(), String> {
    let output = Command::new("verilator")
        .args(arguments)
        .current_dir(directory)
        .output()
        .map_err(|error| format!("cannot run verilator: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "verilator {} failed:\n{}{}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

/// What is wrong with the lint waivers of `files`, the Verilog of a design
/// whose top module is `top`, linted with `stubs`: a report with the
/// waivers as they are, or a region that waives nothing. A region waives
/// something if Verilator reports its kind once its two pragmas are
/// blanked, with or without `SYNTHESIS`. The report may be in a stub, for a
/// signal that an extern module declares.
#[cfg(test)]
pub fn waiver_failures(
    top: &str,
    files: &[(String, String)],
    stubs: &[(String, String)],
) -> Vec<String> {
    let lint = |texts: &[(String, String)], defines: &[&str]| {
        let directory = scratch_directory();
        let texts = texts.iter().chain(stubs);
        for (file, text) in texts.clone() {
            fs::write(directory.join(file), text).unwrap();
        }
        let mut arguments = vec!["--lint-only", "-Wall", "--top-module", top];
        arguments.extend(defines);
        arguments.extend(texts.map(|(file, _)| file.as_str()));
        let report = verilator(&directory, &arguments).err().unwrap_or_default();
        let _ = fs::remove_dir_all(&directory);
        report
    };
    let defines: [&[&str]; 2] = [&[], &["-DSYNTHESIS"]];

    let mut failures: Vec<String> = defines
        .iter()
        .map(|defines| lint(files, defines))
        .filter(|report| !report.is_empty())
        .collect();
    if !failures.is_empty() {
        return failures;
    }

    for (index, (file, text)) in files.iter().enumerate() {
        let lines: Vec<&str> = text.lines().collect();
        // The kind and line of each `lint_off` whose `lint_on` is below. A
        // pragma that a comment follows is for a report Verilator may make,
        // and is no pragma here.
        let mut open: Vec<(&str, usize)> = Vec::new();
        for (number, line) in lines.iter().enumerate() {
            let pragma = line.trim().strip_prefix("/* verilator lint_");
            let pragma = pragma.and_then(|rest| rest.strip_suffix(" */"));
            match pragma.and_then(|pragma| pragma.split_once(' ')) {
                Some(("off", kind)) => open.push((kind, number)),
                Some(("on", kind)) => {
                    let at = open.iter().rposition(|(other, _)| *other == kind);
                    let (_, start) = open.remove(at.expect("a `lint_on` follows its `lint_off`"));
                    let blanked: String = lines
                        .iter()
                        .enumerate()
                        .map(|(at, line)| match at == start || at == number {
                            true => "\n".to_string(),
                            false => format!("{line}\n"),
                        })
                        .collect();
                    let mut texts = files.to_vec();
                    texts[index].1 = blanked;
                    let prefix = format!("%Warning-{kind}: ");
                    let reported = defines.iter().any(|defines| {
                        let report = lint(&texts, defines);
                        report.lines().any(|line| line.starts_with(&prefix))
                    });
                    if !reported {
                        let line = start + 1;
                        failures.push(format!("{file}:{line}: the {kind} waiver waives nothing"));
                    }
                }
                _ => {}
            }
        }
    }
    failures
}

/// The names of the Verilog sources among `files`, which hold memory files too.
pub fn sources(files: &[(String, String)]) -> Vec<&str> {
    files
        .iter()
        .map(|(file, _)| file.as_str())
        .filter(|file| file.ends_with(".v"))
        .collect()
}

/// Lints the Verilog of `files` with `-Wall`, builds it with `testbench`,
/// and returns what the simulation prints. Each module's file is named
/// after it. The simulation runs in `directory`, where the memory files are.
pub fn run(
    directory: &Path,
    files: &[(String, String)],
    testbench: &str,
) -> Result<String, String> {
    for (file, text) in files {
        fs::write(directory.join(file), text).map_err(|error| error.to_string())?;
    }
    fs::write(directory.join("testbench.v"), testbench).map_err(|error| error.to_string())?;
    let names = sources(files);

    let mut lint = vec!["--lint-only", "-Wall"];
    lint.extend(&names);
    verilator(directory, &lint)?;

    // Registers without an initial value start at 0 in every run.
    //
    // The C++ is compiled at -O0, which the short runs here gain from. It is
    // compiled without precompiled headers, which hold the absolute path of
    // their directory, so ccache can reuse every object across directories.
    //
    // Only the C++ build runs in parallel. `-j` would also verilate with a
    // thread pool, and before Verilator 5.026 that pool can abort at exit
    // with "attempted to destroy locked Thread Pool" (verilator#5040).
    let mut build = vec![
        "--binary",
        "--x-initial",
        "0",
        "--timing",
        "-Wno-fatal",
        "--build-jobs",
        "0",
        "-MAKEFLAGS",
        "OPT_FAST=-O0",
        "-MAKEFLAGS",
        "OPT_SLOW=-O0",
        "-MAKEFLAGS",
        "OPT_GLOBAL=-O0",
        "-MAKEFLAGS",
        "VK_PCH_FAST=",
        "-MAKEFLAGS",
        "VK_PCH_SLOW=",
        "-MAKEFLAGS",
        "VK_PCH_I_FAST=",
        "-MAKEFLAGS",
        "VK_PCH_I_SLOW=",
        "--top-module",
        "wire_testbench",
        "-o",
        "testbench",
        "testbench.v",
    ];
    if on_path("ccache") {
        build.extend(["-MAKEFLAGS", "OBJCACHE=ccache"]);
    }
    build.extend(&names);
    verilator(directory, &build)?;

    let output = Command::new(directory.join("obj_dir/testbench"))
        .current_dir(directory)
        .output()
        .map_err(|error| format!("cannot run the testbench: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    // Verilator only warns of a memory file it cannot find.
    let missing = String::from_utf8_lossy(&output.stderr).contains("$readmem file not found")
        || stdout.contains("$readmem file not found");
    if output.status.success() && !missing {
        Ok(stdout)
    } else {
        Err(format!(
            "the testbench failed:\n{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

#[cfg(test)]
pub(crate) mod random;

#[cfg(test)]
pub(crate) mod tests {
    use std::num::NonZero;
    use std::sync::Mutex;
    use std::{fs, thread};

    use num_bigint::{BigInt, BigUint};

    use super::*;
    use crate::compile::{Source, compile, compile_sources};
    use crate::ir::Limit;
    use crate::lexer::Symbol;
    use crate::sim::Simulator;
    use crate::source::SourceId;
    use crate::verilog::{emit_files, emit_verilog};

    /// `f` of each of `items`, in order, computed on one thread per core.
    pub(crate) fn parallel_map<T: Send, R: Send>(
        items: Vec<T>,
        f: impl Fn(T) -> R + Sync,
    ) -> Vec<R> {
        let items: Vec<Mutex<Option<T>>> = items
            .into_iter()
            .map(|item| Mutex::new(Some(item)))
            .collect();
        let results: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
        let next = AtomicUsize::new(0);
        let threads = thread::available_parallelism().map_or(1, NonZero::get);

        thread::scope(|scope| {
            for _ in 0..threads.min(items.len()) {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            break;
                        };
                        let item = item.lock().unwrap().take().unwrap();
                        *results[index].lock().unwrap() = Some(f(item));
                    }
                });
            }
        });
        results
            .into_iter()
            .map(|result| result.into_inner().unwrap().unwrap())
            .collect()
    }

    pub(crate) struct Rng(pub(crate) u64);

    impl Rng {
        pub(crate) fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        /// Random `width`-bit values, half of them edge values: uniform
        /// random values almost never hit 0, all ones or the sign bit.
        /// `value` with each part that `limits` covers replaced by a random value of its type.
        pub(super) fn within(&mut self, limits: &[Limit], value: Bits) -> Bits {
            limits.iter().fold(value, |value, limit| match limit {
                Limit::Index { lo, width, bound } => {
                    let index = self.next() % u64::from(*bound);
                    splice(&value, *lo, &Bits::from_u64(index, *width))
                }
                Limit::Enum { lo, variants, .. } => {
                    let (tag, limits) = &variants[(self.next() % variants.len() as u64) as usize];
                    let value = splice(&value, *lo, tag);
                    self.within(limits, value)
                }
            })
        }

        pub(crate) fn bits(&mut self, width: u32) -> Bits {
            match self.next() % 8 {
                0 => Bits::zero(width),
                1 => Bits::from_u64(1, width),
                2 => Bits::zero(width).not(),
                3 => Bits::from_bigint(&(BigInt::from(1) << (width - 1)), width),
                _ => {
                    let digits = (0..width.div_ceil(32))
                        .map(|_| self.next() as u32)
                        .collect();
                    Bits::from_bigint(&BigInt::from(BigUint::new(digits)), width)
                }
            }
        }
    }

    /// `value` with the bits from `lo` replaced by `part`.
    fn splice(value: &Bits, lo: u32, part: &Bits) -> Bits {
        let width = value.width();
        let mask = Bits::zero(part.width()).not().extend(width, false).shl(lo);
        let part = part.extend(width, false).shl(lo);
        value.and(&mask.not()).or(&part)
    }

    /// Runs `source` for `events` random edge times in the simulator, then
    /// requires the emitted Verilog to produce the same outputs in Verilator.
    fn differential(source: &str, events: usize) {
        let design = compile(SourceId::new(0), source).expect("source compiles");
        differential_design(design, events);
    }

    /// `differential` for a compiled `design`.
    fn differential_design(design: Design, events: usize) {
        if let Err(failure) = differential_run(design, events, 0x9E37_79B9_7F4A_7C15) {
            panic!("{failure}");
        }
    }

    /// Runs `design` for `events` edge times with stimuli from `seed` in
    /// the simulator and in Verilator. Returns Verilator's output and where
    /// the files are kept if they differ.
    pub(super) fn differential_run(design: Design, events: usize, seed: u64) -> Result<(), String> {
        let design = design
            .simulation()
            .expect("every extern module has a model");
        let top = design.top();
        let mut rng = Rng(seed);
        let mut simulator = Simulator::new(&design);

        let events: Vec<Event> = (0..events)
            .map(|_| {
                let inputs: Vec<Bits> = top
                    .inputs
                    .iter()
                    .map(|port| {
                        let value = rng.bits(port.width);
                        rng.within(&port.limits, value)
                    })
                    .collect();
                for (port, value) in top.inputs.iter().zip(&inputs) {
                    simulator.set(port.name.as_str(), value.clone()).unwrap();
                }

                // One reset in about 16 events gives registers time to move between resets.
                let resets: Vec<bool> = design
                    .domains
                    .iter()
                    .map(|domain| domain.reset.is_some() && rng.next().is_multiple_of(16))
                    .collect();

                for id in top.reset_domains() {
                    let reset = design.domain(id).reset.as_ref().unwrap();
                    let level = level(reset, resets[id.0 as usize]);
                    simulator
                        .set(reset.name.as_str(), Bits::from_bool(level))
                        .unwrap();
                }

                let outputs = top
                    .outputs
                    .iter()
                    .map(|output| simulator.peek(output.name.as_str()).unwrap())
                    .collect();
                let edges = match simulator.next_edge() {
                    Some((_, edges)) => {
                        simulator.step(edges[0]).unwrap();
                        edges
                    }
                    None => Vec::new(),
                };
                Event {
                    inputs,
                    resets,
                    outputs,
                    edges,
                }
            })
            .collect();

        let directory = scratch_directory();
        let files: Vec<(String, String)> = emit_files(&design);
        let result = run(&directory, &files, &testbench(&design, &events));
        // The Verilog lints clean with `SYNTHESIS` defined too. A module
        // that only the region instantiates is then a second top.
        let result = result.and_then(|output| {
            let top = design.top().name.as_str();
            let mut lint = vec!["--lint-only", "-Wall", "-DSYNTHESIS", "--top-module", top];
            lint.extend(sources(&files));
            verilator(&directory, &lint).map(|()| output)
        });

        match result {
            Ok(output) if output.lines().any(|line| line == "PASS") => {
                let _ = fs::remove_dir_all(&directory);
                Ok(())
            }
            Ok(output) => Err(format!("{output}\nfiles kept in {}", directory.display())),
            Err(error) => Err(format!("{error}\nfiles kept in {}", directory.display())),
        }
    }

    #[test]
    fn a_scratch_directory_starts_empty() {
        let directory = env::temp_dir().join(format!("wire-empty-{}", process::id()));
        fs::create_dir_all(directory.join("old")).unwrap();
        fs::write(directory.join("formal.btor2"), "stale").unwrap();

        empty_directory(&directory);
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);

        fs::remove_dir(&directory).unwrap();
        empty_directory(&directory);
        assert!(directory.is_dir());
        fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn testbench_drives_inputs_and_checks_outputs() {
        let design = compile(
            SourceId::new(0),
            "module M(a: u<8>, b: u<8>) -> (y: u<9>) { y = a + b; }",
        )
        .unwrap();

        let events = [Event {
            inputs: vec![Bits::from_u64(0xff, 8), Bits::from_u64(0xff, 8)],
            resets: vec![false],
            outputs: vec![Value::defined(Bits::from_u64(0x1fe, 9))],
            edges: Vec::new(),
        }];

        let out = testbench(&design, &events);

        assert!(
            out.starts_with("`timescale 1ns / 1ns\nmodule wire_testbench;\n"),
            "{out}"
        );
        assert!(out.contains("    reg [7:0] a;"), "{out}");
        assert!(out.contains("    M tb$dut (.a(a), .b(b), .y(y));"), "{out}");
        assert!(out.contains("        a = 8'hff;"), "{out}");
        assert!(out.contains("        if (y !== 9'h1fe) begin"), "{out}");
        assert!(
            !out.contains("tb$clk"),
            "a module without registers needs no clock: {out}"
        );
    }

    #[test]
    fn testbench_connects_inout_ports() {
        let design = compile(
            SourceId::new(0),
            "module M(a: bool, pad: inout u<2>) -> (y: bool) { y = a; }",
        )
        .unwrap();

        let events = [Event {
            inputs: vec![Bits::from_bool(true)],
            resets: vec![false],
            outputs: vec![Value::defined(Bits::from_bool(true))],
            edges: Vec::new(),
        }];

        let out = testbench(&design, &events);

        assert!(out.contains("    wire [1:0] pad;"), "{out}");
        assert!(
            out.contains("    M tb$dut (.a(a), .y(y), .pad(pad));"),
            "{out}"
        );
    }

    #[test]
    fn poisoned_output_bits_are_not_compared() {
        let design = compile(
            SourceId::new(0),
            "module M(a: u<8>) -> (y: u<8>) { y = a; }",
        )
        .unwrap();

        let events = [Event {
            inputs: vec![Bits::from_u64(0x0a, 8)],
            resets: vec![false],
            outputs: vec![Value {
                bits: Bits::from_u64(0x0a, 8),
                poison: Bits::from_u64(0xf0, 8),
            }],
            edges: Vec::new(),
        }];

        let out = testbench(&design, &events);

        assert!(
            out.contains("        if ((y & 8'hf) !== 8'ha) begin"),
            "{out}"
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn modules_of_the_same_name_in_packages_match_verilator() {
        let a = "pub module Acc(x: u<4>) -> (y: u<4>) {
            reg r: u<4> = 0;
            r.next = r +% x;
            y = r;
        }";
        let b = "pub module Acc(x: u<4>) -> (y: u<4>) {
            reg r: u<4> = 1;
            r.next = r ^ x;
            y = r;
        }";
        let root = "#[top]
            module Top(x: u<4>) -> (p: u<4>, q: u<4>) {
                p = a::Acc(x: x);
                q = root::b::Acc(x: x);
            }";
        let source = |index: u32, package: &str, text| Source {
            package: package
                .split("::")
                .filter(|s| !s.is_empty())
                .map(Symbol::from)
                .collect(),
            id: SourceId::new(index),
            text,
            directory: std::path::PathBuf::new(),
            file: Symbol::from(""),
        };
        let sources = [source(0, "", root), source(1, "a", a), source(2, "b", b)];
        let design = compile_sources(&sources, None, None).expect("the program compiles");
        let names: Vec<&str> = design
            .modules
            .iter()
            .map(|module| module.name.as_str())
            .collect();
        assert_eq!(names, ["Acc", "Acc__2", "Top"]);
        differential_design(design, 200);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn generic_modules_named_as_declared_match_verilator() {
        // `b::Acc` takes `Acc`, so `Acc::<2>` keeps its mangled name though
        // it has one instance. `Ram` has one instance and takes `Ram`.
        let root = "module Acc<const K: uint>(x: u<4>) -> (y: u<4>) {
                reg r: u<4> = 0;
                r.next = r +% x +% K;
                y = r;
            }
            module Ram<const IMAGE: str>(x: u<4>) -> (y: u<4>) {
                reg r: u<4> = IMAGE.len();
                r.next = r ^ x;
                y = r;
            }
            #[top]
            module Top(x: u<4>) -> (p: u<4>, q: u<4>, s: u<4>) {
                p = Acc::<2>(x: x);
                q = b::Acc(x: x);
                s = Ram::<\"fib\">(x: x);
            }";
        let b = "pub module Acc(x: u<4>) -> (y: u<4>) {
            reg r: u<4> = 1;
            r.next = r ^ x;
            y = r;
        }";
        let source = |index: u32, package: &str, text| Source {
            package: package
                .split("::")
                .filter(|s| !s.is_empty())
                .map(Symbol::from)
                .collect(),
            id: SourceId::new(index),
            text,
            directory: std::path::PathBuf::new(),
            file: Symbol::from(""),
        };
        let sources = [source(0, "", root), source(1, "b", b)];
        let design = compile_sources(&sources, None, None).expect("the program compiles");
        let mut names: Vec<&str> = design
            .modules
            .iter()
            .map(|module| module.name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["Acc", "Acc__K_2", "Ram", "Top"]);
        differential_design(design, 200);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn hashed_module_names_match_verilator() {
        let a = "a".repeat(30);
        let b = "b".repeat(30);
        differential(
            &format!(
                "module Leaf<const A: str, const B: str, const C: str, const D: str, const N: uint>(x: u<8>) -> (y: u<8>) {{
                    reg r: u<8> = N;
                    r.next = r +% x;
                    y = r;
                }}
                #[top]
                module Top(x: u<8>) -> (y: u<8>, z: u<8>) {{
                    y = Leaf::<\"{a}\", \"{b}\", \"{a}\", \"{b}\", 1>(x);
                    z = Leaf::<\"{a}\", \"{b}\", \"{a}\", \"{b}\", 2>(x);
                }}"
            ),
            40,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn a_top_module_with_generic_arguments_matches_verilator() {
        let root = "const STEP: uint = 3;
            struct Pair<const N: uint> { a: u<N>, b: u<N> }
            module Acc<const W: uint, T, const S: uint = 1>(x: T) -> (y: u<W>, z: T) {
                reg r: u<W> = 0;
                r.next = r +% S;
                y = r;
                z = x;
            }";
        let sources = [Source {
            package: Vec::new(),
            id: SourceId::new(0),
            text: root,
            directory: std::path::PathBuf::new(),
            file: Symbol::from(""),
        }];
        let top = crate::spool::TopRequest::parse(
            "Acc::<12, Pair<5>, STEP * 2>",
            crate::source::Span::command_line(),
            None,
        )
        .unwrap();
        let design = compile_sources(&sources, Some(&top), None).expect("the program compiles");
        assert_eq!(design.top().name.as_str(), "Acc");
        assert_eq!(design.top().inputs[0].width, 10);
        differential_design(design, 200);

        // Under a given name, which the testbench instantiates.
        let name =
            crate::spool::TopName::new("acc_top", crate::source::Span::command_line()).unwrap();
        let design =
            compile_sources(&sources, Some(&top), Some(&name)).expect("the program compiles");
        assert_eq!(design.top().name.as_str(), "acc_top");
        differential_design(design, 200);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn submodules_without_a_reset_port_match_verilator() {
        differential(
            "module Ram(we: bool, a: u<2>, d: u<8>) -> (q: u<8>) {
                mem m: [u<8>; 4];
                comb { if we { m.write(a, d); } }
                q = m.read(a);
            }
            module Hold(x: u<8>) -> (y: u<8>) { reg r: u<8>; r.next = x; y = r; }
            module Count() -> (y: u<8>) { reg c: u<8> = 0; c.next = c +% 1; y = c; }
            #[top]
            module Top(we: bool, a: u<2>, d: u<8>) -> (q: u<8>, h: u<8>, c: u<8>) {
                q = Ram(we: we, a: a, d: d);
                h = Hold(d);
                c = Count();
            }",
            200,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn arithmetic_matches_verilator() {
        differential(
            "module Arith(a: u<8>, b: u<8>, c: s<8>, d: s<8>) -> (
                sum: u<9>, difference: s<9>, product: u<16>, wrapped: u<8>,
                signed_sum: s<9>, signed_product: s<16>,
                less: bool, signed_less: bool, at_most: bool
            ) {
                sum = a + b;
                difference = a - b;
                product = a * b;
                wrapped = a +% b;
                signed_sum = c + d;
                signed_product = c * d;
                less = a < b;
                signed_less = c < d;
                at_most = c >= d;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn products_match_verilator() {
        // Half of all stimuli are 0, 1, all ones or the most negative value.
        differential(
            "module Pass(x: s<36>) -> (y: s<36>) { y = x; }
            enum Op { Mul, Add, Zero }
            #[top]
            module Products(a: s<18>, b: s<18>, c: u<16>, d: u<16>, e: s<25>,
                w: u<40>, x: u<40>, g: u<64>, h: u<64>, acc: s<48>,
                s1: s<1>, s2: s<1>, en: bool, op: Op) -> (
                p: s<36>, q: u<32>, r: s<35>, k: s<23>, m: s<43>,
                t: s<20>, l: s<48>, wide: u<80>, w128: u<128>, tr: s<30>,
                sq: s<36>, lt: bool, sum: u<32>, inv: u<32>, one: s<2>,
                held: s<36>, big: s<40>, ubig: u<40>, passed: s<36>,
                alu: u<32>,
            ) {
                big = (a as s<40>) *% (b as s<40>);
                ubig = (c as u<40>) *% (d as u<40>);
                passed = Pass(x: a * b);
                alu = match op {
                    Op::Mul => c * d,
                    Op::Add => (c + d) as u<32>,
                    Op::Zero => 0,
                };
                p = a * b;
                q = c * d;
                r = a * (c as s<17>);
                k = a * (-5 as s<5>);
                m = e * a;
                t = (a * b)[35:16].reinterpret::<s<20>>();
                l = acc +% ((a * b) as s<48>);
                wide = w * x;
                w128 = g * h;
                tr = (a as s<30>) *% (b as s<30>);
                sq = a * a;
                lt = (a * b).bits() < (a * a).bits();
                sum = ((c +% d) * d) +% (c * d);
                inv = !c * d;
                one = s1 * s2;
                reg product: s<36> = 0;
                product.next = if en { a * b } else { product };
                held = product;
            }",
            1000,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn nested_expressions_match_verilator() {
        differential(
            "module Nested(a: u<8>, b: u<8>, c: u<8>, n: u<3>, i: u<3>,
                p: s<8>, q: s<8>, s: bool, t: bool) -> (
                y0: u<8>, y1: u<8>, y2: u<8>, y3: u<8>, y4: u<8>,
                y5: u<8>, y6: u<8>, y7: u<8>, y8: u<16>, y9: s<8>,
                z0: bool, z1: bool, z2: bool, z3: bool,
            ) {
                reg r: u<8> = 0;
                r.next = if s { (r +% a) >> n } else { r -% (b -% c) };
                y0 = r;
                y1 = (a +% b) *% (a -% c) +% (b << (n +% 1));
                y2 = a -% (b -% c) ^ (a | (b & c));
                y3 = (if s { a } else { b }) +% (if t { c } else { a } & b);
                y4 = !(a & b) ^ (!a +% c);
                y5 = if s { if t { a } else { b } } else if a < b { c } else { a ^ c };
                y6 = (a / (b | 1)) % ((c >> 1) | 1);
                y7 = (a ^ b) << ((n +% i) & 3);
                y8 = ((a +% b) ++ (a -% b)) >> n;
                y9 = (p +% q) >> n;
                z0 = ((a == b) & s) | ((a < c) ^ t);
                z1 = (a ^ b)[i] | c[i];
                z2 = (p -% q) < (q +% p);
                z3 = (!(a | c)).parity() ^ ((a & b).any() == s);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn fields_by_name_match_verilator() {
        differential(
            "struct In { a: u<4>, b: u<4> }
            struct S { rd: u<4>, k: bool, inner: In }
            module Sub(x: u<13>) -> (o: S) { o = S::from_bits(x); }
            #[top]
            module Fields(s: S, t: (u<4>, bool), taps: [u<4>; 4], pairs: [In; 2],
                i: u<1>, sel: bool, x: u<13>) -> (
                y0: u<4>, y1: u<4>, y2: u<4>, y3: u<4>, y4: u<4>, y5: u<4>,
                y6: u<4>, f: In, g: (bool, In),
            ) {
                let s_rd = taps[0] +% 1;
                reg instr: S = S { rd: 0, k: false, inner: In { a: 0, b: 0 } };
                instr.next = s;
                y0 = if instr.k { instr.rd } else { instr.inner.b };
                y1 = s.rd +% s_rd +% s.bits()[12:9];
                y2 = if t.1 { t.0 } else { taps[2] +% taps[2] };
                y3 = pairs[1].a +% pairs[i].b +% pairs[1].a;
                y4 = (if sel { s } else { instr }).rd;
                let sub = Sub(x);
                y5 = sub.o.rd +% sub.o.inner.a +% sub.o.rd;
                let named = s.inner;
                y6 = named.a ^ named.b ^ s.inner.b;
                f = instr.inner;
                g = (instr.k, pairs[0]);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn enum_variants_by_name_match_verilator() {
        differential(
            "enum State { Idle, Data(Index<8>), Stop }
            enum Mode { Off, Slow, Fast }
            enum Slot<T> { Empty, Full(T) }
            #[encoding(one_hot)]
            enum Hot { A, B, C }
            module Machines(go: bool, m: Mode, a: u<8>, code: u<2>) -> (
                busy: bool, bit: u<3>, y: u<8>, z: bool, h: Hot, w: u<8>,
            ) {
                reg state: State = State::Idle;
                comb {
                    match state {
                        State::Idle => { if go { state.next = State::Data(0); } }
                        State::Data(n) => {
                            state.next = if n == 7 { State::Stop } else { State::Data(n +% 1) };
                        }
                        State::Stop => { state.next = State::Idle; }
                    }
                }
                busy = match state { State::Idle => false, _ => true };
                bit = match state { State::Data(n) => n as u<3>, _ => 0 };
                y = match m { Mode::Off => 0, Mode::Slow => a, Mode::Fast => a << 1 };
                z = match Mode::from_bits(code & 1) { Mode::Slow => true, _ => false };
                reg hot: Hot = Hot::A;
                hot.next = match hot { Hot::A => if go { Hot::B } else { Hot::A }, Hot::B => Hot::C, Hot::C => Hot::A };
                h = hot;
                reg slot: Slot<u<8>> = Slot::Empty;
                slot.next = if go { Slot::Full(a) } else { Slot::Empty };
                w = match slot { Slot::Full(x) => x, Slot::Empty => 0 };
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn shifts_and_bit_access_match_verilator() {
        differential(
            "module Shifts(x: u<8>, s: s<8>, n: u<4>, m: u<3>) -> (
                left: u<8>, right: u<8>, arithmetic: s<8>,
                bit: bool, top: u<4>, joined: u<8>
            ) {
                left = x << n;
                right = x >> n;
                arithmetic = s >> n;
                bit = x[m];
                top = x[7:4];
                joined = x[3:0] ++ n;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn division_and_methods_match_verilator() {
        differential(
            "module Methods(a: u<8>, b: u<4>, c: s<8>, d: s<4>, i: u<4>) -> (
                quotient: u<8>, remainder: u<4>, signed_quotient: s<9>, signed_remainder: s<4>,
                some: bool, every: bool, odd: bool, reversed: u<8>,
                sum: u<8>, difference: u<8>, product: u<8>,
                signed_sum: s<8>, signed_difference: s<8>, signed_product: s<8>,
                index: Index<10>
            ) {
                quotient = a / b;
                remainder = a % b;
                signed_quotient = c / d;
                signed_remainder = c % d;
                some = a.any();
                every = a.all();
                odd = a.parity();
                reversed = a.reverse();
                sum = a.sat_add(c.bits());
                difference = a.sat_sub(c.bits());
                product = a.sat_mul(c.bits());
                signed_sum = c.sat_add(d as s<8>);
                signed_difference = c.sat_sub(d as s<8>);
                signed_product = c.sat_mul(d as s<8>);
                index = i.to_index::<10>();
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn sign_extension_and_reinterpretation_match_verilator() {
        differential(
            "struct Pair<T> { first: T, second: T }

            module Reinterpret(a: u<8>, b: bool, i: u<3>) -> (
                wide: u<32>, bit: u<4>, number: s<16>, first: u<4>,
                element: u<2>, index: Index<5>
            ) {
                wide = a.sign_extend();
                bit = (b as u<1>).sign_extend();
                number = a.signed() as s<16>;
                first = a.reinterpret::<Pair<u<4>>>().first;
                let words: [u<2>; 4] = a.reinterpret();
                element = words[2];
                index = i.reinterpret();
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn wide_values_match_verilator() {
        differential(
            "module Wide(a: u<64>, b: u<64>, c: s<70>, n: u<7>) -> (
                product: u<128>, sum: u<65>, shifted: s<70>, high: u<64>
            ) {
                let p = a * b;
                product = p;
                sum = a + b;
                shifted = c >> n;
                high = p[127:64];
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn wide_operations_match_verilator() {
        differential(
            "module WideOps(
                a: u<100>, b: u<100>, c: s<130>, d: s<130>, e: u<70>,
                n: u<8>, s: bool, i: Index<3>, j: Index<3>
            ) -> (
                sum: u<100>, difference: u<100>, product: u<100>,
                quotient: u<100>, remainder: u<100>,
                signed_quotient: s<131>, signed_remainder: s<130>,
                less: bool, signed_less: bool, at_most: bool, same: bool,
                left: u<100>, right: u<100>, arithmetic: s<130>,
                masked: u<100>, either: u<100>, toggled: u<100>, inverted: u<100>,
                some: bool, every: bool, odd: bool, reversed: u<100>,
                middle: u<40>, high: u<64>, joined: u<170>,
                extended: s<200>, widened: u<200>, chosen: u<100>,
                looked: u<100>, fresh: u<130>, acc: u<130>
            ) {
                sum = a +% b;
                difference = a -% b;
                product = a *% b;
                quotient = a / b;
                remainder = a % b;
                signed_quotient = c / d;
                signed_remainder = c % d;
                less = a < b;
                signed_less = c < d;
                at_most = c <= d;
                same = a == b;
                left = a << n;
                right = a >> n;
                arithmetic = c >> n;
                masked = a & b;
                either = a | b;
                toggled = a ^ b;
                inverted = !a;
                some = a.any();
                every = a.all();
                odd = a.parity();
                reversed = a.reverse();
                middle = a[69:30];
                high = a[99:36];
                joined = a ++ e;
                extended = c as s<200>;
                widened = a as u<200>;
                chosen = if s { a } else { b };

                #[read(async)]
                mem table: [u<100>; 4] = [1, 2, 3, 4];
                comb {
                    if s { table.write(n[1:0], a); }
                }
                looked = table.read(n[3:2]);

                #[read(sync), read_during_write(new)]
                mem ring: [u<130>; 3];
                ring.write(i, c.bits());
                fresh = ring.read(j);

                reg r: u<130> = 1;
                r.next = (r *% d.bits()) ^ (a as u<130>);
                acc = r;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn index_counters_and_comb_match_verilator() {
        differential(
            "module Ring(step: Index<10>, en: bool, clear: bool) -> (
                count: Index<10>, wrapped: bool
            ) {
                reg c: Index<10> = 0;
                count = c;
                comb {
                    wrapped = false;
                    if clear {
                        c.next = 0;
                    } else if en {
                        c.next = c +% step;
                        if c.next < c { wrapped = true; }
                    }
                }
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn arrays_match_verilator() {
        differential(
            "module Regs(
                we: bool, waddr: Index<4>, wdata: u<8>, raddr: Index<4>,
                pick: [u<3>; 5], at: Index<5>
            ) -> (rdata: u<8>, picked: u<3>, all: [u<8>; 4]) {
                reg file: [u<8>; 4] = [1, 2, 3, 4];
                rdata = file[raddr];
                all = file;
                picked = pick[at];
                comb {
                    if we { file.next[waddr] = wdata; }
                }
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn array_repeats_match_verilator() {
        differential(
            "module Repeats(a: u<8>, b: bool, c: u<40>, s: s<5>) -> (
                extended: u<32>, words: [u<8>; 5], masked: u<8>,
                fives: [u<4>; 6], wide: [u<40>; 3], bits: [bool; 70],
                signed: [s<5>; 4], sums: [u<8>; 2], one: [u<8>; 1]
            ) {
                extended = [a[7]; 24].bits() ++ a;
                words = [a; 5];
                masked = a & [b; 8].bits();
                fives = [3; 6];
                wide = [c; 3];
                bits = [b; 70];
                signed = [s; 4];
                sums = [a +% 1; 2];
                one = [a; 1];
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn instance_named_clk_matches_verilator() {
        differential(
            "module Counter(en: bool) -> (count: u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }
            #[top]
            module Top(en: bool) -> (y: u<4>) {
                let clk = Counter(en);
                y = clk;
            }",
            100,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn hierarchy_matches_verilator() {
        differential(
            "module Acc(d: s<8>, en: bool) -> (total: s<12>, big: bool) {
                reg t: s<12> = 0;
                comb {
                    t.next = t;
                    if en { t.next = t +% (d as s<12>); }
                }
                total = t;
                big = t > 100;
            }
            module Pick(a: u<8>, b: u<8>, s: bool) -> (y: u<8>) {
                y = if s { a } else { b };
            }
            #[top]
            module Top(a: u<8>, b: u<8>, d: s<8>, en: bool, s: bool)
                -> (picked: u<8>, total: s<12>, nested: u<8>) {
                let acc = Acc(d: d, en: en);
                total = acc.total;
                picked = Pick(a, b, s);
                nested = Pick(a: Pick(a, b, s), b: a, s: !s);
            }",
            500,
        );
    }

    #[test]
    fn testbench_drives_the_domain_clock_and_reset() {
        let design = compile(
            SourceId::new(0),
            "domain N { clock: ck, reset: rs async low, edge: falling }
            module M(a: bool) -> (y: bool) @N { reg r: bool = false; r.next = a; y = r; }",
        )
        .unwrap();
        let events = [Event {
            inputs: vec![Bits::from_bool(true)],
            resets: vec![false, true],
            outputs: vec![Value::defined(Bits::from_bool(false))],
            edges: vec![DomainId(1)],
        }];
        let out = testbench(&design, &events);

        assert!(out.contains("    reg ck = 1;\n    reg rs = 1;\n"), "{out}");
        assert!(
            out.contains("    M tb$dut (.ck(ck), .rs(rs), .a(a), .y(y));"),
            "{out}"
        );
        assert!(out.contains("        rs = 0;\n"), "{out}");
        assert!(
            out.contains("        ck = 0;\n        #1;\n        ck = 1;\n"),
            "{out}"
        );
    }

    #[test]
    fn coinciding_edges_share_a_time_step() {
        let design = compile(
            SourceId::new(0),
            "domain Fast { clock: fclk, reset: none, period_ps: 5_000 }
            module M() -> (a: bool, b: bool @Fast) {
                reg p: bool = false;
                reg q: bool @Fast = false;
                p.next = !p;
                q.next = !q;
                a = p;
                b = q;
            }",
        )
        .unwrap();

        let events = [Event {
            inputs: Vec::new(),
            resets: vec![false, false],
            outputs: vec![
                Value::defined(Bits::from_bool(false)),
                Value::defined(Bits::from_bool(false)),
            ],
            edges: vec![DomainId(0), DomainId(1)],
        }];
        let out = testbench(&design, &events);

        assert!(
            out.contains("        clk = 1;\n        fclk = 1;\n        #1;\n        clk = 0;\n        fclk = 0;\n"),
            "{out}"
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn async_low_reset_on_the_falling_edge_matches_verilator() {
        differential(
            "domain Neg { clock: clk_n, reset: rst_n async low, edge: falling }
            module Acc(d: u<8>, en: bool) -> (total: u<8>, odd: bool) @Neg {
                reg t: u<8> = 0x5a;
                comb {
                    if en { t.next = t +% d; }
                }
                total = t;
                odd = t[0];
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn hierarchy_in_one_domain_matches_verilator() {
        differential(
            "domain Main { clock: ck, reset: rs sync low }
            module Counter(en: bool) -> (count: u<4>) @Main {
                reg c: u<4> = 9;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }
            module Pass(a: u<4>) -> (y: u<4>) @Main { y = a; }
            #[top]
            module Top(en: bool) -> (count: u<4>, same: u<4>) @Main {
                let ctr = Counter(en);
                count = ctr;
                same = Pass(ctr.count);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn domain_without_reset_matches_verilator() {
        differential(
            "domain Free { clock: tick, reset: none }
            module Lfsr() -> (state: u<8>) @Free {
                reg s: u<8> = 1;
                s.next = (s << 1) | ((s[7] ^ s[5] ^ s[4] ^ s[3]) as u<8>);
                state = s;
            }",
            300,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn coinciding_domains_and_a_synchronizer_match_verilator() {
        differential(
            "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5_000 }

            #[crossing]
            module Sync2(a: bool) -> (y: bool @Fast) {
                reg s1: bool @Fast = false;
                reg s2: bool @Fast = false;
                s1.next = a;
                s2.next = s1;
                y = s2;
            }

            #[top]
            module Top(en: bool, d: u<8> @Fast)
                -> (slow: u<4>, fast: u<8> @Fast, seen: bool @Fast) {
                reg c: u<4> = 0;
                reg acc: u<8> @Fast = 0;
                c.next = if en { c +% 1 } else { c };
                acc.next = acc +% d;
                slow = c;
                fast = acc;
                seen = Sync2(c[0]);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn crossing_choices_match_verilator() {
        differential(
            "domain Fast { clock: fclk, reset: frst sync high, period_ps: 4_000 }

            #[crossing]
            module Take(d: [u<4>; 4] @Sys, take: bool, at: u<2>) -> (held: u<4>, picked: u<4>) @Fast {
                reg h: u<4> = 0;
                h.next = if take { d[1] } else { h };
                reg p: u<4> = 0;
                comb {
                    if at == 3 {
                        p.next = 0;
                    } else {
                        p.next = d[at];
                    }
                }
                held = h;
                picked = p;
            }

            #[top]
            module Top(en: bool, take: bool @Fast, at: u<2> @Fast)
                -> (held: u<4> @Fast, picked: u<4> @Fast) {
                reg c: [u<4>; 4] = [0, 1, 2, 3];
                c.next = if en { [c[1], c[2], c[3], c[0] +% 5] } else { c };
                let t = Take(c, take, at);
                held = t.held;
                picked = t.picked;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn interleaved_domains_match_verilator() {
        differential(
            "domain Odd { clock: oclk, reset: orst_n async low, edge: falling, period_ps: 7_000 }

            #[crossing]
            module Cross(a: u<4> @Sys) -> (y: u<4>) @Odd {
                reg r: u<4> = 3;
                r.next = a;
                y = r;
            }

            #[top]
            module Top(en: bool) -> (count: u<4>, copy: u<4> @Odd) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
                copy = Cross(c);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn generic_modules_match_verilator() {
        differential(
            "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5_000 }

            module Counter<const W: uint, const MAX: uint>(en: bool) -> (count: u<W>, wrap: bool) {
                reg c: u<W> = 0;
                let at_max = c == MAX;
                c.next = if en { if at_max { 0 } else { c +% 1 } } else { c };
                wrap = en && at_max;
                count = c;
            }

            module Delay<const W: uint, domain D>(d: u<W>) -> (q: u<W>) @D {
                reg r: u<W> = 0;
                r.next = d;
                q = r;
            }

            #[crossing]
            module Sync2<domain Src, domain Dst>(a: bool @Src) -> (y: bool @Dst) {
                reg s1: bool @Dst = false;
                reg s2: bool @Dst = false;
                s1.next = a;
                s2.next = s1;
                y = s2;
            }

            #[top]
            module Top(en: bool) -> (count: u<3>, wrap: bool, late: u<3>, seen: bool @Fast) {
                let ctr = Counter::<3, 5>(en);
                count = ctr.count;
                wrap = ctr.wrap;
                late = Delay::<3, Sys>(ctr.count);
                seen = Sync2::<Sys, Fast>(ctr.wrap);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn comptime_matches_verilator() {
        differential(
            "const STEP: uint = 3;

            module Counter<const W: uint>(en: bool) -> (count: u<W>, wrap: bool) {
                reg c: u<W> = 0;
                let at_max = c == (1 << W) - 1;
                c.next = if en { c +% 1 } else { c };
                wrap = en && at_max;
                count = c;
            }

            #[top]
            module Top(en: bool, a: u<8>)
                -> (small: u<3>, small_wrap: bool, big: u<4>, big_wrap: bool, masked: u<8>, y: u<8>) {
                const MASK: u<8> = 0xf0;
                let three = Counter::<3>(en);
                let four = Counter::<4>(en);
                small = three.count;
                small_wrap = three.wrap;
                big = four.count;
                big_wrap = four.wrap;
                masked = a & MASK;
                y = a +% STEP;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn inferred_domains_match_verilator() {
        differential(
            "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5_000 }

            module Counter<const W: uint, const MAX: uint>(en: bool) -> (count: u<W>, wrap: bool) {
                reg c: u<W> = 0;
                let at_max = c == MAX;
                c.next = if en { if at_max { 0 } else { c +% 1 } } else { c };
                wrap = en && at_max;
                count = c;
            }

            module Delay<const W: uint, domain D>(d: u<W>) -> (q: u<W>) @D {
                reg r: u<W> = 0;
                r.next = d;
                q = r;
            }

            #[crossing]
            module Sync2<domain Src, domain Dst>(a: bool @Src) -> (y: bool @Dst) {
                reg s1: bool @Dst = false;
                reg s2: bool @Dst = false;
                s1.next = a;
                s2.next = s1;
                y = s2;
            }

            #[top]
            module Top(en: bool) -> (count: u<3>, wrap: bool, late: u<3>, seen: bool @Fast) {
                let ctr = Counter::<3, 5>(en);
                count = ctr.count;
                wrap = ctr.wrap;
                late = Delay::<3>(ctr.count);
                seen = Sync2(ctr.wrap);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn modules_without_a_domain_match_verilator() {
        differential(
            "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5_000 }

            module Counter(en: bool) -> (count: u<3>) {
                reg c: u<3> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }

            module Pair(en: bool) -> (sum: u<4>) {
                let first = Counter(en);
                let second = Counter(!en);
                sum = first.count + second.count;
            }

            pipeline double(x: u<4>) -> u<5> latency 1 {
                let y = x + x;
                stage;
                y
            }

            #[top]
            module Top(en: bool, fast_en: bool @Fast) -> (slow: u<5>, fast: u<5> @Fast) {
                slow = double(Pair(en).sum);
                fast = double(Pair(fast_en).sum);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn generate_matches_verilator() {
        differential(
            "module Shift<const N: uint>(d: u<8>) -> (q: u<8>) {
                let taps: [u<8>; N + 1];
                taps[0] = d;
                for i in 0..N {
                    reg r: u<8> = 0;
                    r.next = taps[i];
                    taps[i + 1] = r;
                }
                q = taps[N];
            }

            module Chain<const N: uint>(d: u<8>) -> (q: u<8>) {
                if N == 0 { q = d; } else { reg r: u<8> = 0; r.next = d; q = Chain::<N - 1>(r); }
            }

            module Pop<const N: uint>(a: u<N>) -> (count: u<8>) {
                comb { count = 0; for i in 0..N { count = count +% (a[i] as u<8>); } }
            }

            module Spread<const N: uint>(a: u<8>) -> (y: [u<8>; N]) {
                for i in 0..N { y[i] = a +% i; }
            }

            #[top]
            module Top(d: u<8>, a: u<8>)
                -> (shifted: u<8>, chained: u<8>, count: u<8>, spread: [u<8>; 3]) {
                shifted = Shift::<3>(d);
                chained = Chain::<2>(d);
                count = Pop::<8>(a);
                spread = Spread::<3>(a);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn unread_signals_match_verilator() {
        differential(
            "module Unread(a: u<8>, b: u<8>, x: u<8>) -> (y: u<8>, low: u<4>) {
                reg r: u<8> = 0;
                r.next = a;
                let spare = a +% 1;
                y = a;
                low = x[3:0];
            }",
            100,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn poison_matches_verilator() {
        differential(
            "domain Cold { clock: cclk, reset: crst sync high, init: unknown, period_ps: 7_000 }
            module Poison(d: u<8>, s: bool) -> (
                held: u<8>, joined: u<16>, picked: u<8>, warm: u<4> @Cold
            ) {
                reg free: u<8>;
                free.next = d;
                held = free;
                joined = free ++ d;
                picked = if s { d } else { dontcare };
                reg w: u<4> @Cold = 9;
                w.next = w +% 1;
                warm = w;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn poisoned_if_and_match_expressions_match_verilator() {
        // `word` and `loose` are poison until the first edge. The
        // expressions that decide on them are poison where their arms differ.
        differential(
            "domain Free { clock: clk }
            module Decode(go: bool, d: u<4>) -> (kind: u<8>, picked: u<8>) @Free {
                #[read(sync)]
                mem rom: [u<4>; 4] = [1, 2, 4, 7];
                reg n: u<2> = 0;
                n.next = n +% 1;
                let word = rom.read(n);
                let decoded: u<8> = match word[1:0] {
                    0b00 => 10,
                    0b01 => 11,
                    0b10 => 12,
                    0b11 => 13,
                };
                kind = if go { decoded } else { 0 };
                reg loose: u<4>;
                loose.next = d;
                picked = match d { 0 if loose[0] => 1, _ => if loose[1] { 2 } else { 3 } };
            }",
            200,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn poisoned_read_addresses_match_verilator() {
        // `ir` is poison until the first load. Both reads run every cycle
        // and are poison until then.
        differential(
            "domain Free { clock: clk }
            module Core(load: u<3>, d: u<2>) -> (y: u<8>, late: u<8>) @Free {
                #[read(async)]
                mem regs: [u<8>; 4] = [1, 2, 3, 4];
                mem rom: [u<8>; 4] = [5, 6, 7, 8];
                let go = load == 0;
                reg ir: u<2>;
                let i = if go { d } else { ir };
                ir.next = i;
                let x = regs.read(i);
                y = if go { x } else { 0 };
                late = rom.read(ir);
            }",
            200,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn poisoned_statement_conditions_match_verilator() {
        // `loose` is poison until the first `go`. Until then the statements
        // that decide on it poison the bits their branches differ in.
        differential(
            "domain Free { clock: clk }
            module Decode(go: u<3>, d: u<4>) -> (kind: u<8>, picked: u<8>) @Free {
                let load = go == 0;
                reg loose: u<4>;
                loose.next = if load { d } else { loose };
                comb {
                    kind = 0;
                    match loose[1:0] {
                        0b00 => { kind = 10; }
                        0b01 if loose[2] => { kind = 11; }
                        _ => {
                            if loose[3] { kind = 12; }
                        }
                    }
                    picked = 1;
                    if load { picked = kind; }
                }
            }",
            200,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn arms_that_agree_under_a_poisoned_select_match_verilator() {
        // `sel` and `op` are poison until the first load. The outputs are
        // compared in the bits that don't depend on them, and no write
        // happens before it.
        let source = "domain Free { clock: clk }
            module Agree(go: u<3>, d: u<2>, a: u<70>, we: bool) -> (
                same: u<4>, part: u<4>, wide: u<70>, chain: u<4>, word: u<8>
            ) @Free {
                let load = go == 0;
                reg sel: bool;
                sel.next = if load { d[0] } else { sel };
                reg op: u<2>;
                op.next = if load { d } else { op };
                reg loaded: bool = false;
                loaded.next = loaded || load;
                same = if sel { d ++ d } else { d ++ d };
                part = if sel { 0b1010 } else { 0b1000 };
                wide = if sel { a } else { a ^ 1 };
                chain = match op { 0 => 0b1010, 1 => 0b1000, 2 => 0b1011, _ => 0b1001 };
                #[read(async)]
                mem m: [u<8>; 4] = [1, 2, 3, 4];
                comb {
                    if if sel { false } else { we && loaded } {
                        m.write(d, 9);
                    }
                }
                word = m.read(d);
            }";
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let simulation = design.simulation().unwrap();
        let mut simulator = Simulator::new(&simulation);
        let mut poison = |port: &str| simulator.peek(port).unwrap().poison;
        assert_eq!(poison("same"), Bits::from_u64(0, 4));
        assert_eq!(poison("part"), Bits::from_u64(0b0010, 4));
        assert_eq!(poison("wide"), Bits::from_u64(1, 70));
        assert_eq!(poison("chain"), Bits::from_u64(0b0011, 4));
        differential_design(design, 200);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn registers_without_reset_values_match_verilator() {
        differential(
            "domain Hot { clock: hclk, reset: hrst_n async low, period_ps: 5_000 }
            module Loose(d: u<8>) -> (loose: u<8>, tight: u<8>) @Hot {
                reg l: u<8>;
                l.next = d;
                reg t: u<8> = 1;
                t.next = d;
                loose = l;
                tight = t;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn aggregates_match_verilator() {
        differential(
            "struct Pixel { r: u<4>, g: u<4>, b: u<4> }
            struct Cmd { slot: Index<10>, data: u<4> }
            module Aggregates(p: Pixel, code: u<8>, valid: bool) -> (
                gray: u<6>, swapped: Pixel, cmd: Cmd, same: bool,
                tagged: (Pixel, bool), count: u<4>
            ) {
                let Pixel { r, g, b } = p;
                gray = r + g + b;
                swapped = Pixel { r: b, g: g, b: r };
                cmd = Cmd::from_bits(code);
                same = swapped == p;
                tagged.0 = swapped;
                tagged.1 = valid;
                reg acc: Pixel = Pixel { r: 0, g: 0, b: 0 };
                comb { if valid { acc.next.r = acc.r +% 1; acc.next.b = b; } }
                count = acc.r;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn enums_and_match_match_verilator() {
        differential(
            "enum State { Idle, Run(u<4>), Done }

            enum Op: u<2> { Add = 0, Sub = 1, Shl = 2 }

            module Match(start: bool, code: u<2>, a: u<8>, b: u<8>) -> (
                busy: bool, left: u<4>, result: u<8>, kind: u<2>, op: Op
            ) {
                reg state: State = State::Idle;
                comb {
                    match state {
                        State::Idle => { if start { state.next = State::Run(3); } }
                        State::Run(0) => { state.next = State::Done; }
                        State::Run(n) => { state.next = State::Run(n -% 1); }
                        State::Done => { state.next = State::Idle; }
                    }
                }
                busy = match state { State::Run(_) => true, _ => false };
                left = match state { State::Run(n) => n, _ => 0 };

                op = Op::from_bits(code);
                let valid: Op = if code == 3 { Op::Add } else { Op::from_bits(code) };
                result = match valid {
                    Op::Add => a +% b,
                    Op::Sub => a -% b,
                    Op::Shl => a << 1,
                };
                kind = match a {
                    0 => 0,
                    1..=15 => 1,
                    0b1???_???? => 3,
                    _ => 2,
                };
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn case_statements_match_verilator() {
        // `late` selects on a register without a reset value, which starts
        // as poison. Verilator's `case` takes an arm for whatever value it
        // starts with, which the poison in the simulator's output allows.
        let source = "enum Op: u<2> { Add = 0, Sub = 1, Shl = 2 }
            enum Alu: u<3> { Add, Sll, Slt, Sltu, Xor, Shr, Or, And }
            enum State { Idle, Run(u<4>), Done, Halt }

            module Cases(code: u<2>, f: Alu, a: u<8>, b: u<8>, go: bool) -> (
                op: Op, late: Op, y: u<8>, left: u<4>
            ) {
                op = Op::from_bits(code);
                reg r: u<2>;
                r.next = code;
                late = Op::from_bits(r);
                y = match f {
                    Alu::Add => a +% b,
                    Alu::Slt => (a < b) as u<8>,
                    Alu::Xor => a ^ b,
                    Alu::Or | Alu::And => a | b,
                    _ => a,
                };
                reg state: State = State::Idle;
                comb {
                    match state {
                        State::Idle => { if go { state.next = State::Run(5); } }
                        State::Run(0) => { state.next = State::Done; }
                        State::Run(n) => { state.next = State::Run(n -% 1); }
                        State::Done => { state.next = State::Halt; }
                        State::Halt => { state.next = State::Idle; }
                    }
                }
                left = match state {
                    State::Idle => 15,
                    State::Done => 14,
                    State::Halt => 13,
                    State::Run(n) => n,
                };
            }";
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let verilog: String = emit_verilog(&design)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert_eq!(verilog.matches("case (").count(), 4, "{verilog}");
        assert!(verilog.contains("case (r)"), "{verilog}");

        let simulation = design.simulation().unwrap();
        let mut simulator = Simulator::new(&simulation);
        let late = simulator.peek("late").unwrap();
        assert!(!late.poison.is_zero(), "`late` starts as poison");
        differential_design(design, 500);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn outputs_read_inside_their_module_match_verilator() {
        // Outputs that take temporaries other logic reads: as a select's
        // base, an instance input, an own reset and a variant test's tag.
        let source = "enum State { Idle, Run(u<4>), Done }
            module Inc(x: u<8>) -> (y: u<8>) { y = x +% 1; }
            #[top]
            module Top(a: u<8>, b: u<8>, d: bool, e: bool, start: bool) -> (
                sum: u<9>, low: u<8>, carry: bool, x: u<8>, y: u<8>,
                t: u<8>, r: bool, q: u<8>, tag: u<2>, busy: bool
            ) {
                sum = a + b;
                low = sum.trunc::<8>();
                carry = sum != (low as u<9>);
                x = a ^ b;
                y = a ^ b;
                let inc = Inc(x: low);
                t = inc.y;
                reg p: bool = false;
                reg h: bool = false;
                p.next = d;
                h.next = e;
                r = p || h;
                #[reset(r)]
                reg c: u<8> = 0;
                c.next = c +% x;
                q = c;
                reg state: State = State::Idle;
                comb {
                    match state {
                        State::Idle => { if start { state.next = State::Run(3); } }
                        State::Run(0) => { state.next = State::Done; }
                        State::Run(n) => { state.next = State::Run(n -% 1); }
                        State::Done => { state.next = State::Idle; }
                    }
                }
                tag = state.bits()[5:4];
                busy = match state { State::Run(_) => true, _ => false };
            }";
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let verilog: String = emit_verilog(&design)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert!(verilog.contains("assign low = sum[7:0];"), "{verilog}");
        assert!(verilog.contains("assign y = x;"), "{verilog}");
        assert!(verilog.contains("posedge r"), "{verilog}");
        assert!(verilog.contains("tag_is_Run"), "{verilog}");
        differential_design(design, 500);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn hardware_only_assertions_read_matches_verilator() {
        // Registers, a signed instance, a sync read from a memory outside
        // and a memory that only assertions read, next to logic they share.
        let source = "module Neg(a: s<4>) -> (y: s<4>) { y = 0 -% a; }
            #[top]
            module Top(a: u<4>, b: u<4>, c: s<4>) -> (y: u<4>, z: u<4>) {
                reg r: u<4> = 0;
                r.next = a;
                y = r ^ b;
                reg first: s<4> = 0;
                first.next = c;
                let n = Neg(first);
                assert n +% first == 0, \"negation\";
                assert r ^ b == y, \"shared\";
                mem m: [u<4>; 4] = [0; 4];
                m.write(a[1:0], b);
                z = m.read(a[1:0]);
                let ahead = m.read(a[1:0] +% 1);
                mem log: [u<4>; 4] = [0; 4];
                log.write(a[1:0], b);
                let logged = log.read(a[1:0]);
                // A sync read is poison until its first edge.
                assert !elapsed() || (ahead == ahead && logged == logged), \"reads\";
            }";
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let verilog: String = emit_verilog(&design)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        let region = verilog
            .split_once("`ifndef SYNTHESIS\n")
            .and_then(|(_, rest)| rest.split_once("`endif"))
            .expect("a region")
            .0;
        for moved in [
            "reg [3:0] first;",
            "Neg n (",
            "reg [3:0] log [0:3];",
            "m_rdata_1 <=",
        ] {
            assert!(region.contains(moved), "{moved}: {verilog}");
        }
        differential_design(design, 500);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn generated_names_match_verilator() {
        // Unnamed instances, their outputs and signed conversions, sync
        // reads, an own reset, a `case` register and temporaries of owners.
        let source = "enum Op: u<2> { Add = 0, Sub = 1, And = 2, Or = 3 }
            module Sync2(d: bool) -> (q: bool) {
                reg first: bool = false;
                reg second: bool = false;
                first.next = d;
                second.next = first;
                q = second;
            }
            module Neg(a: s<4>) -> (y: s<4>) { y = 0 -% a; }
            #[top]
            module Top(we: bool, wa: u<4>, wd: u<8>, ra: u<4>, a: u<8>,
                b: u<8>, code: u<2>, s: bool, n: s<4>)
                -> (rd: u<8>, old: u<8>, alu: u<8>, flag: bool, sum: u<8>,
                    h_out: u<8>, neg: s<4>) {
                #[read(sync), read_during_write(new)]
                mem ram: [u<8>; 16];
                mem back: [u<8>; 16];
                comb { if we { ram.write(wa, wd); back.write(wa, wd ^ a); } }
                rd = ram.read(ra);
                old = back.read(ra);
                alu = match Op::from_bits(code) {
                    Op::Add => a +% b,
                    Op::Sub => a -% b,
                    Op::And => a & b,
                    Op::Or => a | b,
                };
                flag = Sync2(d: s) ^ Sync2(d: !s);
                sum = (a ^ b) +% ((a ^ b) >> 1);
                reg phase: u<2> = 0;
                phase.next = phase +% 1;
                #[reset(phase[1])]
                reg h: u<8> = 0;
                h.next = h +% a;
                h_out = h;
                neg = Neg(n);
            }";
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let verilog: String = emit_verilog(&design)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        for name in [
            "Sync2_1",
            "Neg_0_y_u",
            "n_u",
            "ram_raddr",
            "back_rdata",
            "h_reset",
            "alu_t0",
        ] {
            assert!(verilog.contains(name), "{name}: {verilog}");
        }
        differential_design(design, 500);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn functions_match_verilator() {
        differential(
            "const WIDTH: uint = 12;

            fn clog2(const n: uint) -> uint {
                if n <= 1 { return 0; }
                1 + clog2((n + 1) / 2)
            }

            fn max(a: u<8>, b: u<8>) -> u<8> { if a > b { a } else { b } }

            fn popcount(x: u<8>, const lo: uint, const n: uint) -> u<4> {
                if n == 1 { return x[lo] as u<4>; }
                let half = n / 2;
                popcount(x, lo, half) +% popcount(x, lo + half, n - half)
            }

            module Functions(a: u<8>, b: u<8>) -> (
                big: u<8>, ones: u<4>, bits: u<clog2(WIDTH)>, mean: u<8>
            ) {
                big = max(a, b);
                ones = popcount(a, 0, 8);
                bits = clog2(1000);
                mean = { let sum = a + b; (sum >> 1).trunc::<8>() };
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn standard_library_matches_verilator() {
        differential(
            "fn mix(a: u<8>, b: u<8>) -> u<8> { a *% 3 +% b }

            module Std(a: u<8>, b: u<8>, en: bool) -> (
                d: u<8>, p: u<8>, r: bool, f: bool, s: bool,
                t: u<8>, c: u<8>, w: u<clog2(300)>
            ) {
                d = delay::<3>(a);
                p = past(b);
                r = rose(en);
                f = fell(en);
                s = stable(a);
                t = std::reduce::tree([a, b, 3, a, b], mix);
                c = std::reduce::chain([a, b, 3, a, b], mix);
                w = (a as u<9>) +% (pow2(clog2(300)) - max(1, 2));
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn type_parameters_match_verilator() {
        differential(
            "struct Pair<T, U = T> { hi: T, lo: U }
            enum Maybe<T> { None, Some(T) }
            type Word<const W: uint> = u<W>;

            fn swap<T>(p: Pair<T>) -> Pair<T> { Pair { hi: p.lo, lo: p.hi } }
            fn or_else<T>(m: Maybe<T>, d: T) -> T {
                match m { Maybe::Some(v) => v, Maybe::None => d }
            }
            fn widen<const W: uint>(x: u<W>) -> Word<{W + 1}> { x as u<{W + 1}> }

            module Delay<const N: uint, T>(x: T) -> (y: T) {
                reg r: T;
                r.next = x;
                if N == 1 { y = r; } else { y = Delay::<{N - 1}>(r); }
            }

            #[top]
            module Generic(a: u<8>, b: u<8>, en: bool) -> (
                s: Pair<u<8>>, w: Word<9>, m: u<8>, d: Pair<u<8>>, e: bool,
                k: Maybe<u<4>>
            ) {
                let p = Pair { hi: a, lo: b };
                s = swap(p);
                w = widen(a);
                let mb: Maybe<u<8>> = if en { Maybe::Some(a) } else { Maybe::None };
                m = or_else(mb, 7);
                let late = Delay::<2>(p);
                d = late;
                e = Delay::<1, _>(en);
                k = if en { Maybe::Some(b[3:0]) } else { Maybe::None };
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn comptime_values_match_verilator() {
        differential(
            "struct Cfg { step: u<8>, saturate: bool }
            const CFG: Cfg = Cfg { step: 3, saturate: true };
            const TABLE = [5, 17, 42, 200];
            const NAMES = (\"up\", \"down\");

            fn up(x: u<8>) -> u<8> { x +% CFG.step }
            fn down(x: u<8>) -> u<8> { x -% CFG.step }
            fn twice<T>(x: T) -> T { x +% x }
            fn code(const s: str) -> uint { match s { \"up\" => 1, \"down\" => 2, _ => 0 } }

            module Step<const F: fn(u<8>) -> u<8>, const LIMIT: u<8>>(x: u<8>) -> (y: u<8>) {
                reg r: u<8> = LIMIT;
                r.next = if r == LIMIT { x } else { F(r) };
                y = r;
            }

            #[top]
            module Values(a: u<8>, i: u<2>) -> (
                t: u<8>, u: u<8>, v: u<8>, w: u<8>, c: u<4>
            ) {
                t = TABLE[i];
                u = Step::<up, 250>(a);
                v = Step::<down, {TABLE[0]}>(a);
                w = Step::<twice, 0>(a);
                c = (code(NAMES.0) * 4 + code(NAMES.1)) as u<4>;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn ports_named_after_cpp_words_match_verilator() {
        differential(
            "domain D { clock: int, reset: delete sync high }

            module Words(new: u<8>, sc_in: u<8>, unread: bool) -> (class: u<8>, auto: u<8>) @D {
                reg operator: u<8> = 0;
                operator.next = new +% sc_in;
                class = operator;
                auto = new;
            }",
            100,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn limited_inputs_match_verilator() {
        differential(
            "enum E { A(Index<3>), B, C }
            struct P { e: E, i: Index<5> }
            const T: [u<4>; 3] = [7, 8, 9];

            module Limited(p: P, a: [u<4>; 5], j: Index<6>) -> (
                tag: u<2>, low: u<4>, pick: u<4>, next: Index<6>
            ) {
                tag = match p.e { E::A(_) => 0, E::B => 1, E::C => 2 };
                low = match p.e { E::A(n) => T[n], _ => 0 };
                pick = a[p.i];
                next = j +% 1;
            }",
            300,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn memories_match_verilator() {
        differential(
            "struct Px { hi: u<3>, lo: u<5> }
            const TABLE: [u<8>; 6] = [3, 1, 4, 1, 5, 9];

            module Bank(we: bool, a: Index<6>, d: u<8>) -> (q: u<8>) {
                mem m: [u<8>; 6] = TABLE;
                comb { if we { m.write(a, d); } }
                q = m.read(a);
            }

            #[top]
            module Memories(
                we: bool, wa: u<3>, wd: u<8>, ra: u<3>, i: Index<6>, sel: u<2>,
            ) -> (
                old: u<8>, latest: u<8>, comb_read: u<8>, rom: u<8>,
                one: u<8>, px: u<8>, banked: u<8>, blank: u<8>,
            ) {
                mem plain: [u<8>; 8] = [0; 8];
                #[read_during_write(new)]
                mem fresh: [u<8>; 8];
                #[read(async)]
                mem live: [u<8>; 8];
                #[read(async)]
                mem table: [u<8>; 6] = TABLE;
                mem single: [u<8>; 1];
                #[read(async)]
                mem pixels: [Px; 4] = [Px { hi: 1, lo: 2 }, Px { hi: 3, lo: 4 }, Px { hi: 5, lo: 6 }, Px { hi: 7, lo: 8 }];
                #[read(async)]
                mem empty: [u<8>; 4];

                plain.write(wa, wd);
                comb {
                    if we {
                        fresh.write(wa, wd);
                        live.write(wa, wd +% 1);
                    } else {
                        match sel {
                            0 => { fresh.write(ra, wd); }
                            1 => {}
                            _ => { fresh.write(wa, 7); live.write(wa, 9); }
                        }
                    }
                    // A second port that conflicts with the first on some edges.
                    if sel == 3 { plain.write(ra, 1); }
                }
                single.write(0, wd);
                comb { for k in 0..2 { if sel == k { pixels.write(k, Px::from_bits(wd)); } } }

                old = plain.read(ra);
                latest = fresh.read(ra);
                comb_read = live.read(ra);
                rom = table.read(i);
                one = single.read(0);
                px = pixels.read(sel).bits();
                banked = Bank(we, i, wd);
                blank = empty.read(sel);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn masked_writes_match_verilator() {
        differential(
            "type Bytes = [u<8>; 4];
            type Strobes = [bool; 4];
            type Flags = [bool; 8];
            type Nines = [u<9>; 2];
            type Pair = [bool; 2];
            type Halves = [u<72>; 2];

            #[top]
            module Masked(
                we: bool, wa: u<3>, wd: u<32>, wm: u<4>, ra: u<3>, sel: u<2>,
                ld: u<144>,
            ) -> (
                bytes: u<32>, fresh: u<32>, flags: u<8>, nines: u<18>,
                one: u<32>, halves: u<144>,
            ) {
                #[read(async)]
                mem ram: [Bytes; 8] = [[0; 4]; 8];
                #[read_during_write(new)]
                mem latest: [Bytes; 8];
                #[read(async)]
                mem bits: [Flags; 8] = [[false; 8]; 8];
                mem wide: [Nines; 8];
                #[read(async)]
                mem single: [Bytes; 1];
                // Words of three limbs: the first element fills a limb, the
                // second starts inside one.
                #[read(async)]
                mem long: [Halves; 8] = [[0; 2]; 8];

                comb {
                    if we {
                        ram.write(wa, Bytes::from_bits(wd), Strobes::from_bits(wm));
                        latest.write(wa, Bytes::from_bits(wd), Strobes::from_bits(wm));
                    }
                    // A second port that shares elements with the first on some edges.
                    if sel == 3 {
                        ram.write(ra, Bytes::from_bits(!wd), [true, false, false, true]);
                    }
                    if we {
                        long.write(wa, Halves::from_bits(ld), Pair::from_bits(wm[3:2]));
                    }
                    if sel == 2 {
                        long.write(ra, Halves::from_bits(!ld), [false, true]);
                    }
                }
                bits.write(wa, Flags::from_bits(wd[7:0]), Flags::from_bits(wd[15:8]));
                wide.write(wa, Nines::from_bits(wd[17:0]), Pair::from_bits(wm[1:0]));
                single.write(0, Bytes::from_bits(wd), Strobes::from_bits(wm));

                bytes = ram.read(ra).bits();
                fresh = latest.read(ra).bits();
                flags = bits.read(ra).bits();
                nines = wide.read(ra).bits();
                one = single.read(0).bits();
                halves = long.read(ra).bits();
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn memories_wider_than_a_type_match_verilator() {
        differential(
            "module Deep(we: bool, wa: u<14>, wd: u<8>, sel: bool)
                -> (q: u<8>, r: u<16>, s: u<8>)
            {
                mem ram: [u<8>; 16384] = [0x5a; 16384];
                #[read(async)]
                mem halves: [u<16>; 8192];
                reg last: u<14> = 0;
                last.next = wa;
                comb { if we { ram.write(wa, wd); halves.write(wa[12:0], wd ++ wd); } }
                q = ram.read(if sel { wa } else { last });
                r = halves.read(last[12:0]);
                s = ram.read(wa ^ 0x3fff);
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn contents_assigned_by_loops_match_verilator() {
        // Three nested loops, two, five single words, two other words, two
        // loops, and 1000 words without contents, read at random and in
        // windows across the ends of the runs.
        let directory = scratch_directory();
        let file = directory.join("rom.hex");
        let mut words = String::new();
        for (count, word) in [(3_148_805, "5a"), (1, "01"), (1, "02"), (1_044_497, "33")] {
            for _ in 0..count {
                words.push_str(word);
                words.push('\n');
            }
        }
        fs::write(&file, words).unwrap();
        let source = format!(
            "module Rom(ra: u<22>, lo: u<4>)
                -> (q: u<8>, a: u<8>, b: u<8>, c: u<8>, d: u<8>)
            {{
                #[read(async), init_file(\"{}\")]
                mem rom: [u<8>; 1 << 22];
                let before: u<18> = 0x2ffff;
                let after: u<18> = 0x30000;
                let rest: u<18> = 0x300c0;
                let tail: u<18> = 0x3ffc1;
                q = rom.read(ra);
                a = rom.read(before ++ lo);
                b = rom.read(after ++ lo);
                c = rom.read(rest ++ lo);
                d = rom.read(tail ++ lo);
            }}",
            file.display()
        );
        let design = compile(SourceId::new(0), &source).expect("source compiles");
        let verilog: String = emit_verilog(&design)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert_eq!(verilog.matches("for (").count(), 8, "{verilog}");
        differential_design(design, 200);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn contents_in_a_memory_file_match_verilator() {
        // 3000 unequal words of 100 bits, a run of 500, and 596 words
        // without contents, in a memory with a write port and both reads.
        let directory = scratch_directory();
        let file = directory.join("rom.hex");
        let mut words = String::new();
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for index in 0..3500 {
            if (1000..1500).contains(&index) {
                words.push_str("abc\n");
                continue;
            }
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            writeln!(words, "{:x}{state:016x}", state & 0xf_ffff_ffff).unwrap();
        }
        fs::write(&file, words).unwrap();
        let source = format!(
            "module Rom(we: bool, wa: u<12>, wd: u<100>, ra: u<12>, lo: u<4>)
                -> (q: u<100>, s: u<100>, run: u<100>, end: u<100>)
            {{
                #[read(async), init_file(\"{}\")]
                mem rom: [u<100>; 4096];
                comb {{ if we {{ rom.write(wa, wd); }} }}
                let in_run: u<8> = 0x3e;
                let last: u<8> = 0xda;
                q = rom.read(ra);
                s = rom.read(ra +% 1);
                run = rom.read(in_run ++ lo);
                end = rom.read(last ++ lo);
            }}",
            file.display()
        );
        let design = compile(SourceId::new(0), &source).expect("source compiles");
        let files = emit_files(&design);
        let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Rom.v", "Rom.rom.mem"]);
        assert!(
            files[0]
                .1
                .contains("initial $readmemh(\"Rom.rom.mem\", rom, 0, 3499);"),
            "{}",
            files[0].1
        );
        differential_design(design, 400);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn memories_in_other_domains_match_verilator() {
        differential(
            "domain Fast { clock: fclk, reset: frst async low, edge: falling, period_ps: 4_000 }

            module M(we: bool @Fast, wa: u<2> @Fast, wd: u<4> @Fast, ra: u<2> @Fast)
                -> (q: u<4> @Fast, r: u<4> @Fast)
            {
                mem m: [u<4>; 4] @Fast = [1, 2, 3, 4];
                #[read(async)]
                mem n: [u<4>; 4] @Fast;
                comb { if we { m.write(wa, wd); n.write(wa, wd); } }
                q = m.read(ra);
                r = n.read(ra);
            }",
            300,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn reads_in_another_domain_match_verilator() {
        differential(
            "domain Rd { clock: rclk, reset: rrst_n async low, period_ps: 14_000 }

            #[crossing]
            module M(we: bool, wa: u<2>, wd: [u<4>; 2], mask: [bool; 2], ra: u<2> @Rd)
                -> (q: [u<4>; 2] @Rd, a: [u<4>; 2] @Rd, r: [u<4>; 2] @Rd)
            {
                mem m: [[u<4>; 2]; 4] = [[1, 2], [3, 4], [5, 6], [7, 8]];
                #[read(async)]
                mem n: [[u<4>; 2]; 4] = [[1, 2], [3, 4], [5, 6], [7, 8]];
                comb {
                    if we {
                        m.write(wa, wd, mask);
                        n.write(wa, wd, mask);
                    }
                }
                q = m.read(ra);
                a = n.read(ra);
                reg held: [u<4>; 2] @Rd = [0, 0];
                held.next = n.read(ra);
                r = held;
            }",
            500,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn assertions_match_verilator() {
        differential(
            "module Check(x: u<8>) -> (y: u<8>) {
                y = x;
                assert y == x, \"passes through\";
                cover x[0];
            }
            #[top]
            module M(a: u<8>, b: bool) -> (y: u<8>) {
                let check = Check(x: a);
                reg r: u<8> = 0;
                r.next = a;
                comb {
                    y = check.y;
                    if b {
                        y = r;
                        assert y == r;
                        cover r > 128;
                    }
                }
                assume (a ^ a) == 0;
            }",
            64,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn assertions_on_an_async_reset_match_verilator() {
        differential(
            "domain Hot { clock: hclk, reset: hrst_n async low, period_ps: 5_000 }
            #[top]
            module M(a: u<4> @Hot) -> (y: u<4> @Hot) @Hot {
                reg c: u<4> = 0;
                c.next = c +% a;
                assert (c ^ c) == 0, \"holds\";
                cover c == 3;
                y = c;
            }",
            64,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn resets_read_as_values_match_verilator() {
        differential(
            "domain Hot { clock: hclk, reset: hrst_n async low, period_ps: 5_000 }
            module Gated<domain D>(we: bool @D, d: u<4> @D) -> (y: u<4> @D) @D {
                #[read(async)]
                mem m: [u<4>; 2] = [0, 0];
                comb {
                    if we && !D.in_reset {
                        m.write(d[0:0], m.read(d[0:0]) +% d);
                    }
                }
                y = m.read(d[1:1]);
            }
            #[top]
            module M(we: bool, d: u<4>, hwe: bool @Hot, hd: u<4> @Hot) -> (
                y: u<4>,
                r: bool,
                hy: u<4> @Hot,
                hr: bool @Hot,
                hq: u<4> @Hot,
            ) {
                y = Gated(we, d);
                r = Sys.in_reset;
                hy = Gated(hwe, hd);
                hr = Hot.in_reset;
                #[reset(Hot.in_reset)]
                reg q: u<4> @Hot = 9;
                q.next = q +% hd;
                hq = q;
            }",
            96,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn past_after_resets_matches_verilator() {
        // `A` has an async reset that is pulsed between two of its edges.
        // `Sys` has a sync reset asserted for single edges. Verilator has no
        // poison, so its assertions read `past` only behind `stable`.
        let design = compile(
            SourceId::new(0),
            "use std::cdc::GrayCount;
            domain A { clock: aclk, reset: arst_n async low }
            domain B { clock: bclk, reset: brst_n async low, period_ps: 14_000 }
            #[top]
            module Top() -> (y: u<4> @B, m: u<4>, p: u<4>, s: bool @A) {
                reg n: u<4> @A = 0;
                n.next = n +% 1;
                y = GrayCount::<4, A, B>(n);
                s = stable(n);

                reg c: u<4> = 0;
                c.next = c +% 1;
                assert stable(c) || c == past(c) +% 1, \"steps by one\";
                m = c;
                p = past(c);
            }",
        )
        .expect("source compiles");
        let top = design.top();
        let domain = |name: &str| {
            let index = design.domains.iter().position(|d| d.name.as_str() == name);
            DomainId(index.expect("a declared domain") as u32)
        };
        let (a, sys) = (domain("A"), domain("Sys"));
        let mut simulator = Simulator::new(&design);

        let mut events = Vec::new();
        for index in 0..60 {
            // A pulse on `A`'s reset has no edge in it.
            let pulse = index % 17 == 9;
            let mut resets = vec![false; design.domains.len()];
            resets[a.0 as usize] = pulse;
            resets[sys.0 as usize] = index == 0 || index % 13 == 6;
            for id in top.reset_domains() {
                let reset = design.domain(id).reset.as_ref().unwrap();
                let level = level(reset, resets[id.0 as usize]);
                simulator
                    .set(reset.name.as_str(), Bits::from_bool(level))
                    .unwrap();
            }
            let outputs = top
                .outputs
                .iter()
                .map(|output| simulator.peek(output.name.as_str()).unwrap())
                .collect();
            let edges = match simulator.next_edge() {
                Some((_, edges)) if !pulse => {
                    simulator.step(edges[0]).unwrap();
                    edges
                }
                _ => Vec::new(),
            };
            events.push(Event {
                inputs: Vec::new(),
                resets,
                outputs,
                edges,
            });
        }

        let directory = scratch_directory();
        let files: Vec<(String, String)> = emit_files(&design);
        match run(&directory, &files, &testbench(&design, &events)) {
            Ok(output) if output.lines().any(|line| line == "PASS") => {
                let _ = fs::remove_dir_all(&directory);
            }
            Ok(output) => panic!("{output}\nfiles kept in {}", directory.display()),
            Err(error) => panic!("{error}\nfiles kept in {}", directory.display()),
        }
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn interfaces_match_verilator() {
        differential(
            "interface Stream<T> { valid: out bool, ready: in bool, data: out T }
            interface Bus { req: Stream<s<4>>, resp: in Stream<(bool, u<3>)> }

            module Skid<T>(src: Stream<T>) -> (dst: Stream<T>) {
                reg full: bool = false;
                reg held: T;
                src.ready = !full;
                dst.valid = full || src.valid;
                dst.data = if full { held } else { src.data };
                comb {
                    if full {
                        if dst.ready { full.next = false; }
                    } else if src.valid && !dst.ready {
                        full.next = true;
                        held.next = src.data;
                    }
                }
            }

            module Server(bus: Bus) -> () {
                bus.resp.valid = bus.req.valid;
                bus.resp.data = (bus.req.data < 0, bus.req.data.bits()[2:0]);
                bus.req.ready = bus.resp.ready;
            }

            #[top]
            module M(src: Stream<u<8>>, bus: Bus, go: bool) -> (dst: Stream<u<8>>, served: bool) {
                dst <> Skid(Skid::<u<8>>(src));
                let server = Server(bus: bus);
                served = go && bus.req.valid;
            }",
            128,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn renamed_ports_and_bundles_match_verilator() {
        differential(
            r#"interface Stream<T> { valid: out bool, ready: in bool, data: out T }
            interface Bus { addr: out u<4>, rdata: in u<8> }

            module Skid<T>(
                #[name(valid = "tvalid", ready = "tready", data = "tdata")] src: Stream<T>,
            ) -> (#[name("m_axis")] dst: Stream<T>) {
                reg full: bool = false;
                reg held: T;
                src.ready = !full;
                dst.valid = full || src.valid;
                dst.data = if full { held } else { src.data };
                comb {
                    if full {
                        if dst.ready { full.next = false; }
                    } else if src.valid && !dst.ready {
                        full.next = true;
                        held.next = src.data;
                    }
                }
            }

            #[top]
            module M(
                #[name("s_axis", data = "tdata")] src: Stream<u<8>>,
                go: bool,
            ) -> (
                #[name("mem")] bus: Bus,
                #[name(valid = "tvalid", ready = "tready", data = "tdata")] dst: Stream<u<8>>,
                #[name("count")] n: u<4>,
            ) {
                reg c: u<4> = 0;
                #[name("mid")] let a: Stream<u<8>>;
                a <> Skid(src);
                let b: flip Stream<u<8>>;
                comb {
                    b.valid = a.valid && go;
                    b.data = a.data ^ bus.rdata;
                }
                a.ready = b.ready && go;
                dst <> Skid(b);
                c.next = if a.valid && a.ready { c +% 1 } else { c };
                bus.addr = c;
                n = c;
            }"#,
            128,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn pipelines_match_verilator() {
        differential(
            "struct Pair { lo: u<8>, hi: s<5> }

            pipeline inc<T>(x: T) -> T latency 1 {
              stage;
                x +% 1
            }

            pipeline mix(a: u<8>, b: s<4>, sel: bool) -> Pair latency 3 {
                // `sel` selects in stage 0, where it is defined from the first cycle.
                let wide = inc(a) ++ a;
                let n = -b;
                let lo = if sel { wide[11:4] } else { a ^ wide[7:0] };
              stage;
              stage;
                let r = inc(lo);
              stage;
                Pair { lo: r, hi: n }
            }

            pipeline delay<const N: uint>(x: u<8>) -> u<8> latency N {
                for i in 0..N { stage; }
                x
            }

            #[top]
            module M(a: u<8>, b: s<4>, c: bool) -> (lo: u<8>, hi: s<5>, d: u<8>) {
                let p = mix(a, b, c);
                lo = p.lo;
                hi = p.hi;
                d = delay::<2>(a) +% inc(a);
            }",
            64,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn extern_modules_match_verilator_through_their_models() {
        differential(
            "domain Pix { clock: clk_pix, reset: rst_pix sync high, period_ps: 30_000 }

            extern module Osc() -> (clk: clock @Pix, rst: reset @Pix);

            module MacModel(a: s<6>, b: s<6>) -> (p: s<16>) {
                reg acc: s<16> = 0;
                acc.next = acc +% (a as s<16>) *% (b as s<16>);
                p = acc;
            }

            #[name(\"dsp_mac\"), sim(MacModel)]
            extern module Mac(clk: clock, rst: reset, b: s<6>, a: s<6>) -> (p: s<16>);

            module PadModel(a: bool) -> (y: bool) { y = !a; }

            #[sim(PadModel)]
            extern module Pad(a: bool, io: inout u<2>) -> (y: bool);

            module Count() -> (count: u<5> @Pix) {
                reg c: u<5> @Pix = 0;
                c.next = c +% 1;
                count = c;
            }

            #[top]
            module Top(a: s<6>, b: s<6>, pad: inout u<2>) -> (p: s<16>, y: bool, count: u<5> @Pix) {
                let osc = Osc();
                p = Mac(a: a, b: b);
                y = Pad(a < 0, pad);
                count = Count();
            }",
            64,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn own_resets_match_verilator() {
        differential(
            "domain A { clock: aclk, reset: arst_n async low, period_ps: 7_000 }

            module Src() -> (q: bool) {
                reg r: [bool; 2] = [false, true];
                r.next = [!r[1], r[0]];
                q = r[1];
            }

            #[top]
            #[crossing]
            module Top(go: bool, d: u<4>, e: u<4> @A) -> (
                a: u<4>, b: u<4>, c: u<4>, n: u<4>, f: u<4> @A, g: u<4> @A,
            ) {
                #[reset(go)]
                reg x: u<4> = 3;
                x.next = x +% d;
                a = x;

                let s = Src();
                #[reset(s || go)]
                reg y: u<4> = 5;
                y.next = y +% 1;
                b = y;

                #[reset(false)]
                reg z: u<4> = 9;
                z.next = z ^ d;
                c = z;

                #[reset(true)]
                reg never: u<4> = 6;
                never.next = d;
                n = never;

                reg tick: u<3> @A = 0;
                tick.next = tick +% 1;
                #[reset(!tick[2])]
                reg h: u<4> @A = 1;
                h.next = h +% e;
                f = h;

                #[reset(s)]
                reg other: u<4> @A = 2;
                other.next = other +% 3;
                g = other;
            }",
            400,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn a_port_as_own_reset_and_data_matches_verilator() {
        differential(
            "#[top]
            module Top(a: u<4>, d: u<8>) -> (y: u<8>, z: u<4>) {
                #[reset(d[0])]
                reg own: u<4> = 5;
                own.next = a;
                let next = d +% 1;
                reg q: u<8> = 0;
                q.next = next;
                y = q;
                z = own;
            }",
            200,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn reset_outputs_match_verilator() {
        differential(
            "domain S { clock: sclk, reset: srst_n sync low, period_ps: 9_000 }
            domain A { clock: aclk, reset: arst async high, period_ps: 4_000 }

            module Watchdog(kick: bool @S) -> (expired: reset @S) {
                reg idle: u<2> @S = 0;
                idle.next = if kick { 0 } else { idle.sat_add(1) };
                expired = idle == 3;
            }

            module Count<domain D>() -> (count: u<4> @D) {
                reg c: u<4> @D = 0;
                c.next = c +% 1;
                count = c;
            }

            #[top]
            module Top(kick: bool @S, raw: bool, held: bool @A) -> (
                s: u<4> @S, a: u<4> @A, b: u<4>, level: reset @A,
            ) {
                let w = Watchdog(kick);
                s = Count::<S>();
                let sync = std::reset::Synchronizer::<A, Sys, 3>(raw);
                a = Count::<A>();
                level = held;
                b = Count::<Sys>();
            }",
            400,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn reset_synchronizers_match_verilator() {
        differential(
            "domain A { clock: aclk, reset: arst_n async low, period_ps: 3_000 }
            domain S { clock: sclk, reset: srst sync high, period_ps: 13_000 }

            #[top]
            module Top(raw: bool) -> (a: u<4> @A, s: u<4> @S) {
                let fast = std::reset::Synchronizer::<A>(raw);
                let slow = std::reset::Synchronizer::<S>(raw);
                reg ca: u<4> @A = 0;
                ca.next = ca +% 1;
                a = ca;
                reg cs: u<4> @S = 0;
                cs.next = cs +% 1;
                s = cs;
            }",
            400,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn next_values_and_typed_instances_match_verilator() {
        differential(
            "domain Half { clock: clk_half, reset: rst_half sync high, period_ps: 2 * 10_000 }

            module Pass<const W: uint>(a: u<W>) -> (y: u<W>) { y = a; }

            module Slow(a: bool) -> (y: bool) @Half {
                reg r: bool = false;
                r.next = a;
                y = r;
            }

            #[top]
            module Top(a: u<4>, en: bool, b: bool @Half) -> (
                now: u<4>,
                soon: u<4>,
                pair: [u<4>; 2],
                passed: u<4>,
                slow: bool @Half,
            ) {
                reg c: u<4> = 0;
                comb { if en { c.next = c +% a; } }
                now = c;
                soon = c.next;

                reg p: [u<4>; 2] = [1, 2];
                p.next[1] = c.next;
                pair = p;

                let wide: u<4> = Pass(a);
                passed = wide;

                let held: bool @Half = !b;
                slow = Slow(held);
            }",
            64,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn syncasyncnet_waivers_match_verilator() {
        // Each design lints clean, with or without `SYNTHESIS`, and each
        // waiver in it is at a declaration Verilator reports without it.
        let sources = [
            // An own reset stored by a register: here, below, and above.
            "#[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(raw)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "module Sub(x: bool) -> (y: bool) { reg q: bool = false; q.next = x; y = q; }
            #[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(raw)] reg r: u<4> = 0; r.next = a; y = r;
                z = Sub(raw);
            }",
            "module Sub(x: bool, a: u<4>) -> (y: u<4>) {
                #[reset(x)] reg r: u<4> = 0; r.next = a; y = r;
            }
            #[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                y = Sub(raw, a);
                reg q: bool = false; q.next = raw; z = q;
            }",
            // Through a wire, as a condition, and into a memory.
            "#[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: u<4>) {
                #[reset(raw)] reg r: u<4> = 0; r.next = a; y = r;
                let t = a +% (raw as u<4>);
                reg q: u<4> = 0; q.next = t; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: u<4>) {
                #[reset(raw)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: u<4> = 0; q.next = if raw { a } else { q }; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(raw)] reg r: u<4> = 0; r.next = a; y = r;
                #[read(async)] mem m: [bool; 4];
                m.write(a[1:0], raw);
                z = m.read(a[1:0]);
            }",
            // Read only by an output.
            "#[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(raw)] reg r: u<4> = 0; r.next = a; y = r; z = raw;
            }",
            // Registers that drive own resets.
            "#[top]
            module Top(a: u<4>) -> (y: u<4>) {
                reg c: u<2> = 0; c.next = c +% 1;
                #[reset(c[1])] reg r: u<4> = 0; r.next = a; y = r;
            }",
            "#[top]
            module Top(b: bool, a: u<4>) -> (y: u<4>, z: bool) {
                reg c: bool = false; c.next = b;
                #[reset(c)] reg r: u<4> = 0; r.next = a; y = r; z = c;
            }",
            "#[top]
            module Top(a: u<4>) -> (y: u<4>) {
                reg c: bool = false; c.next = !c;
                #[reset(!c)] reg r: u<4> = 0; r.next = a; y = r;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>) {
                reg c: u<4> = 0; c.next = c +% 1;
                #[reset(c[3] || raw)] reg r: u<4> = 0; r.next = a; y = r;
            }",
            "#[top]
            module Top(a: u<4>, b: bool) -> (y: u<4>) {
                reg c: u<2> = 0; c.next = c +% 1;
                let w = [c[0], b];
                #[reset(w[1])] reg r: u<4> = 0; r.next = a; y = r;
            }",
            // A bit of an array repeat, an array, a concatenation, a slice, an
            // extension or a reversal, which is `raw` or is not, and of a
            // repeat of a value that is computed.
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [raw; 3];
                #[reset(w[2])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [[c[0], raw]; 2];
                #[reset(w[1][1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [[c[0], raw]; 2];
                #[reset(w[1][0])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [c[0], raw];
                #[reset(w[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [c[0], raw];
                #[reset(w[0])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [raw; 2].bits() ++ c[0:0];
                #[reset(w[2])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [raw; 2].bits() ++ c[0:0];
                #[reset(w[0])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [c[0], raw, c[1]]; let s = w.bits()[2:1];
                #[reset(s[0])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [c[0], raw, c[1]]; let s = w.bits()[2:1];
                #[reset(s[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = raw as u<3>;
                #[reset(w[0])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = raw as u<3>;
                #[reset(w[2])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w: u<3> = (raw as u<1>).sign_extend();
                #[reset(w[2])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w: u<5> = (raw as u<1> ++ c[0:0]).sign_extend();
                #[reset(w[4])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w: u<5> = (c[0:0] ++ raw as u<1>).sign_extend();
                #[reset(w[4])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = (raw as u<1> ++ c).reverse();
                #[reset(w[0])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = (raw as u<1> ++ c).reverse();
                #[reset(w[2])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "#[top]
            module Top(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {
                let w = [!raw; 2];
                #[reset(w[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            // A field of a struct, and an element of a port.
            "struct Pair { hi: bool, lo: bool }
            #[top]
            module Top(raw: bool, a: u<4>, c: bool) -> (y: u<4>, z: bool) {
                let w = Pair { hi: c, lo: raw };
                #[reset(w.lo)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "struct Pair { hi: bool, lo: bool }
            #[top]
            module Top(raw: bool, a: u<4>, c: bool) -> (y: u<4>, z: bool) {
                let w = Pair { hi: c, lo: raw };
                #[reset(w.hi)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = raw; z = q;
            }",
            "module Held(go: [bool; 2], a: u<4>) -> (y: u<4>) {
                #[reset(go[1])] reg r: u<4> = 0; r.next = a; y = r;
            }
            #[top]
            module Top(raw: bool, a: u<4>, c: bool) -> (y: u<4>, z: bool) {
                y = Held([c, raw], a);
                reg q: bool = false; q.next = raw; z = q;
            }",
            "module Held(go: [bool; 2], a: u<4>) -> (y: u<4>) {
                #[reset(go[1])] reg r: u<4> = 0; r.next = a; y = r;
            }
            #[top]
            module Top(raw: bool, a: u<4>, c: bool) -> (y: u<4>, z: bool) {
                y = Held([raw, c], a);
                reg q: bool = false; q.next = raw; z = q;
            }",
            // Assertions in an async domain, and one that reads an own reset.
            "domain F { clock: fclk, reset: frst_n async low, period_ps: 5_000 }
            #[top]
            module Top(a: u<4> @F) -> (y: u<4> @F) {
                reg c: u<4> @F = 0; c.next = a; y = c;
                assert c != 15, \"never 15\";
            }",
            "domain F { clock: fclk, reset: frst_n async low, period_ps: 5_000 }
            #[top]
            module Top(a: u<4> @F) -> (y: u<4> @F) {
                reg c: u<4> @F = 0; c.next = a; y = c;
                assert std::past(c) != 15, \"never 15\";
            }",
            "#[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>) {
                #[reset(raw)] reg r: u<4> = 0; r.next = a; y = r;
                assert raw || r != 15, \"never 15\";
            }",
            // A computed value at an instance's port, and a slice of a
            // signed port.
            "module Sub(x: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(x)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = x; z = q;
            }
            #[top]
            module Top(raw: bool, b: bool, a: u<4>) -> (y: u<4>, z: bool) {
                let s = Sub(raw | b, a); y = s.y; z = s.z;
            }",
            "module Sub(x: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(x)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = x; z = q;
            }
            #[top]
            module Top(c: s<2>, a: u<4>) -> (y: u<4>, z: bool) {
                let s = Sub(c[1], a); y = s.y; z = s.z;
            }",
            // A computed reset inside a wider value: an array's element,
            // here, behind another wire, behind another array, below and
            // above, and an extension.
            "#[top]
            module Top(p: bool, n: bool, a: u<4>, s: bool) -> (y: u<4>, z: bool) {
                let v = [s, p || !n];
                #[reset(v[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = v[1]; z = q;
            }",
            "#[top]
            module Top(p: bool, n: bool, a: u<4>, s: bool) -> (y: u<4>, z: bool) {
                let c = [s, p || !n];
                let b = c[1];
                let w = [s, b];
                #[reset(w[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = w[1]; z = q;
            }",
            "#[top]
            module Top(p: bool, n: bool, a: u<4>, s: bool) -> (y: u<4>, z: bool) {
                let e = [s, p || !n];
                let g = [s, e[1]];
                #[reset(g[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = g[1]; z = q;
            }",
            "module Src(p: bool, n: bool, s: bool) -> (v: [bool; 2]) { v = [s, p || !n]; }
            #[top]
            module Top(p: bool, n: bool, a: u<4>, s: bool) -> (y: u<4>, z: bool) {
                let v = Src(p, n, s);
                #[reset(v[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = v[1]; z = q;
            }",
            "module Sub(x: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(x)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = x; z = q;
            }
            #[top]
            module Top(p: bool, n: bool, a: u<4>, s: bool) -> (y: u<4>, z: bool) {
                let v = [s, p || !n];
                let sub = Sub(v[1], a); y = sub.y; z = sub.z;
            }",
            "#[top]
            module Top(p: bool, n: bool, a: u<4>) -> (y: u<4>, z: bool) {
                let e = (p || !n) as u<2>;
                #[reset(e[0])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = e[0]; z = q;
            }",
            // A computed reset that is a module's output.
            "module Src(p: bool, n: bool) -> (g: bool) { g = p || !n; }
            module Sub(x: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(x)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = x; z = q;
            }
            #[top]
            module Top(p: bool, n: bool, a: u<4>) -> (y: u<4>, z: bool) {
                let sub = Sub(Src(p, n), a); y = sub.y; z = sub.z;
            }",
            // A reset synchronizer, whose stages are one register.
            "domain F { clock: fclk, reset: frst async high, period_ps: 5_000 }
            #[top]
            module Top(raw: bool) -> (y: u<4> @F) {
                let sync = std::reset::Synchronizer::<F>(raw);
                reg c: u<4> @F = 0; c.next = c +% 1; y = c;
            }",
        ];
        // Extern modules, which Verilator reads as these stubs.
        let stubs = "/* verilator lint_off DECLFILENAME */
            `timescale 1ns / 1ns
            module Ip(input wire x, output reg go);
                always @(posedge x) go <= ~go;
            endmodule
            module Por(input wire clk, output wire clk_out, output reg rst_out);
                assign clk_out = clk;
                always @(posedge clk) rst_out <= ~rst_out;
            endmodule
            module Wide(input wire x, output reg signed [1:0] go);
                always @(posedge x) go <= ~go;
            endmodule\n";
        let stubs = [("stubs.v".to_string(), stubs.to_string())];
        let externs = [
            // An extern output as an own reset and as data.
            "extern module Ip(x: bool) -> (go: bool);
            #[top]
            module Top(c: bool, a: u<4>) -> (y: u<4>, z: bool) {
                let ip = Ip(c);
                #[reset(ip.go)] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = ip.go; z = q;
            }",
            // A bit of a signed extern output.
            "extern module Wide(x: bool) -> (go: s<2>);
            #[top]
            module Top(c: bool, a: u<4>) -> (y: u<4>, z: bool) {
                let ip = Wide(c);
                #[reset(ip.go[1])] reg r: u<4> = 0; r.next = a; y = r;
                reg q: bool = false; q.next = ip.go[1]; z = q;
            }",
            // A reset an extern module sources, read by an assertion.
            "domain A { clock: aclk, reset: arst async high, period_ps: 7_000 }
            extern module Por(clk: clock @Sys) -> (clk_out: clock @A, rst_out: reset @A);
            #[top]
            module Top(x: u<8> @A) -> (y: u<8> @A) {
                let por = Por();
                reg slow: u<8> @A = 0; slow.next = x; y = slow;
                assert slow != 9, \"slow\";
            }",
        ];
        let mut failures = Vec::new();
        let sources = sources.iter().map(|source| (source, &[][..]));
        for (source, stubs) in sources.chain(externs.iter().map(|source| (source, &stubs[..]))) {
            let design = compile(SourceId::new(0), source).expect("source compiles");
            let files: Vec<(String, String)> = emit_verilog(&design)
                .into_iter()
                .map(|(name, text)| (format!("{name}.v"), text))
                .collect();
            for failure in waiver_failures("Top", &files, stubs) {
                failures.push(format!("{source}\n{failure}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    }

    /// A module of `count` unsigned orderings over random operands built
    /// from ports, constants, and operators that fold: a mux, a complement,
    /// and one operand used twice.
    fn random_orderings(seed: u64, count: usize) -> String {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut next = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as usize % below
        };
        fn operand(next: &mut dyn FnMut(usize) -> usize, depth: usize) -> String {
            if depth == 0 || next(4) == 0 {
                let leaves = ["a", "b", "c", "k0", "k15", "k0", "k15", "k7"];
                return leaves[next(leaves.len())].to_string();
            }
            let twice = ["&", "|", "^", "-%"];
            match next(9) {
                0 => {
                    let select = ["s", "t"][next(2)];
                    let then = operand(next, depth - 1);
                    let otherwise = operand(next, depth - 1);
                    format!("(if {select} {{ {then} }} else {{ {otherwise} }})")
                }
                1 => format!("(!{})", operand(next, depth - 1)),
                2 => {
                    let both = operand(next, depth - 1);
                    format!("({both} {} {both})", twice[next(twice.len())])
                }
                op => {
                    let op = ["&", "|", "^", "+%", "-%", "*%"][op - 3];
                    let left = operand(next, depth - 1);
                    format!("({left} {op} {})", operand(next, depth - 1))
                }
            }
        }

        let outputs: Vec<String> = (0..count).map(|index| format!("y{index}: bool")).collect();
        let mut source = format!(
            "#[top]
            module Top(a: u<4>, b: u<4>, c: u<4>, s: bool, t: bool) -> ({}) {{
                let k0: u<4> = 0;
                let k15: u<4> = 15;
                let k7: u<4> = 7;\n",
            outputs.join(", ")
        );
        for index in 0..count {
            let left = operand(&mut next, 3);
            let op = ["<", "<=", ">", ">="][next(4)];
            let right = operand(&mut next, 3);
            source.push_str(&format!("y{index} = {left} {op} {right};\n"));
        }
        source.push('}');
        source
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn random_orderings_lint_clean() {
        // Whatever Verilator folds, each comparison it reports is waived.
        let mut failures = Vec::new();
        for seed in 0..40 {
            let source = random_orderings(seed, 40);
            let design = compile(SourceId::new(0), &source).expect("source compiles");
            let directory = scratch_directory();
            let files = emit_verilog(&design);
            let mut arguments = vec!["--lint-only", "-Wall", "--top-module", "Top"];
            let names: Vec<String> = files.iter().map(|(name, _)| format!("{name}.v")).collect();
            for (name, (_, text)) in names.iter().zip(&files) {
                fs::write(directory.join(name), text).unwrap();
                arguments.push(name);
            }
            if let Err(report) = verilator(&directory, &arguments) {
                failures.push(format!("seed {seed}:\n{report}"));
            }
            let _ = fs::remove_dir_all(&directory);
        }
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn constant_ordering_waivers_match_verilator() {
        // Each line with a comparison Verilator proves constant has the
        // waiver of its kind, and no other line has one.
        let bodies = [
            "y = a < b;",
            "y = a <= 15;",
            "y = a > 15;",
            "y = a < 0;",
            "y = a >= 0;",
            "y = a < 15;",
            "y = a <= 0;",
            "let k: u<4> = 15; y = a <= k;",
            "const K: u<4> = 15; y = a <= K;",
            "y = a <= (b | 15);",
            "y = (b & 0) <= a;",
            "y = a < (b & 0);",
            "y = a < b -% b;",
            "y = a < (b ^ b);",
            "y = a <= !(b ^ b);",
            "y = a < b *% 0;",
            "y = a < (b >> 3 >> 1);",
            "y = (b & b) ^ b <= a;",
            "let z: u<4> = 0; y = a < (z ^ b) -% (z ^ b);",
            "let w = b ^ 0; y = a < (w ^ b);",
            "let w = b & 0; y = a < w;",
            "let k: u<4> = 15; y = a <= k +% k +% 1;",
            "y = b -% !(b ^ 15) <= a;",
            "y = a < (if s { if s { 0 } else { b } } else { 0 });",
            "y = (if s { if s { 0 } else { b } } else { 0 }) *% 7 <= a;",
            "let z: u<4> = 0; y = z <= (if s { z } else { 8 }) & 7;",
            "y = a < (if s { 0 } else { 8 }) & 7;",
            "let k: u<4> = 15; y = a > (if s { k } else { if s { b } else { k } }) & k;",
            "y = a < (b | b) -% b;",
            "y = a < 8 *% (b << 1);",
            "y = a < (if s { b } else { b }) ^ b;",
            "y = a < [b[1:0], b[3:2]].bits() ^ b;",
            "y = a <= !(!b ^ b) | 15;",
            "let z: u<4> = 0; y = (z & 14) <= (b & 0);",
            "y = (3 +% (b & 14)) < 8 *% (a << 1);",
            "y = a <= (if s { 15 } else { 15 });",
            "let k: u<4> = if s { 15 } else { 15 }; y = a <= k;",
            "y = (if s { a } else { 15 }) <= 15;",
            "y = a < (if s { b & 0 } else { 0 });",
            "let k: u<4> = 14; y = a <= k +% 1;",
            "let k: u<4> = 1; y = a < k -% 1;",
            "y = (a as u<5>) <= 31;",
            "y = (a as u<8>) < 16;",
            "y = a[1:0] <= 3;",
            "y = [a[0], s].bits() <= 3;",
            "y = (a <= 15) == (b < 0);",
            "y = a <= b && b <= 15;",
            "y = (a & 0) <= (b | 15);",
            "y = (a & 0) < (b & 0);",
            "y = (a | 15) < (b | 15);",
            "let z: u<4> = 0; let k: u<4> = 3; y = z <= k;",
            "let z: u<4> = 0; let k: u<4> = 15; y = z <= k;",
            "let z: u<4> = 0; y = z <= a && b < 3;",
            "reg r: bool = false; r.next = a <= 15; y = r;",
            "assert a <= 15, \"limited\"; y = s;",
            "y = c >= -8;",
            "y = c <= 7;",
            "y = c < 0;",
            "y = match a { 0..=7 => true, 8..=15 => false };",
            "y = match a { 3..=7 => true, _ => false };",
            "y = match a { 0..=3 => s, 12..=15 => !s, _ => false };",
        ];
        let mut failures = Vec::new();
        for body in bodies {
            let source = format!(
                "#[top]
                module Top(a: u<4>, b: u<4>, s: bool, c: s<4>) -> (y: bool) {{ {body} }}"
            );
            let design = compile(SourceId::new(0), &source).expect("source compiles");
            let files: Vec<(String, String)> = emit_verilog(&design)
                .into_iter()
                .map(|(name, text)| (format!("{name}.v"), text))
                .collect();
            for failure in waiver_failures("Top", &files, &[]) {
                failures.push(format!("{body}\n{failure}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    }

    /// The names the top level of the package `std` declares in the
    /// installed Verilator's `verilated_std.sv`.
    fn verilator_std_names() -> Vec<String> {
        let output = Command::new("verilator")
            .args(["--getenv", "VERILATOR_ROOT"])
            .output()
            .expect("run verilator");
        let root = String::from_utf8_lossy(&output.stdout);
        let path = Path::new(root.trim()).join("include/verilated_std.sv");
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", path.display()));

        let mut names = Vec::new();
        let mut inside = false;
        let mut blocks = 0usize;
        let mut braces = 0usize;
        for line in text.lines() {
            let line = line.split("//").next().unwrap_or("");
            let words: Vec<&str> = line
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                .filter(|word| !word.is_empty())
                .collect();
            let qualifiers = ["static", "virtual", "local", "protected", "automatic"];
            let mut rest = words
                .iter()
                .copied()
                .skip_while(|word| qualifiers.contains(word));
            let first = rest.next();
            let top = inside && blocks == 0 && braces == 0;
            match first {
                Some("package") if words.get(1) == Some(&"std") => inside = true,
                Some("endpackage") => inside = false,
                Some("class") => {
                    if top {
                        names.extend(rest.next().map(str::to_owned));
                    }
                    blocks += 1;
                }
                Some("function" | "task") => {
                    if top {
                        let head = line.split(['(', ';']).next().unwrap_or(line);
                        let mut words = head
                            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                            .filter(|word| !word.is_empty());
                        names.extend(words.next().map(str::to_owned));
                    }
                    // A `pure` or `extern` method has no body.
                    if !words.contains(&"pure") && !words.contains(&"extern") {
                        blocks += 1;
                    }
                }
                Some("endclass" | "endfunction" | "endtask") => blocks -= 1,
                Some("typedef") if top && !line.contains('{') => {
                    names.extend(words.last().map(|word| (*word).to_owned()));
                }
                _ => {}
            }
            let closed = line.matches('}').count();
            if inside && blocks == 0 && braces > 0 && braces <= closed {
                names.extend(words.first().map(|word| (*word).to_owned()));
            }
            braces = (braces + line.matches('{').count()).saturating_sub(closed);
        }
        for item in ["mailbox", "process", "randomize", "semaphore"] {
            assert!(
                names.iter().any(|name| name == item),
                "no `{item}` in `{}`: {names:?}",
                path.display()
            );
        }
        names
    }

    /// A Wire source with `names` in one position of the Verilog output.
    type Position = fn(&[&str]) -> String;

    /// `a ^ b ^ ...`, or `false` for no terms.
    fn xor(terms: impl IntoIterator<Item = String>) -> String {
        let terms: Vec<String> = terms.into_iter().collect();
        match terms.is_empty() {
            true => "false".to_owned(),
            false => terms.join(" ^ "),
        }
    }

    /// Bit `i % 8` of the input `a`.
    fn bit(i: usize) -> String {
        format!("a[{}]", i % 8)
    }

    const NAME_POSITIONS: &[(&str, Position)] = &[
        ("top input", |names| {
            let ports: Vec<String> = names.iter().map(|n| format!("{n}: bool")).collect();
            let y = xor(names.iter().map(|n| n.to_string()));
            format!(
                "#[top] module Top({}) -> (y: bool) {{ y = {y}; }}",
                ports.join(", ")
            )
        }),
        ("top output", |names| {
            let ports: Vec<String> = names.iter().map(|n| format!("{n}: bool")).collect();
            let body: String = names.iter().map(|n| format!("{n} = a; ")).collect();
            format!(
                "#[top] module Top(a: bool) -> ({}) {{ {body}}}",
                ports.join(", ")
            )
        }),
        ("top inout", |names| {
            let ports: String = names.iter().map(|n| format!(", {n}: inout bool")).collect();
            let body: String = names.iter().map(|n| format!("Pad(a, {n}); ")).collect();
            format!(
                "extern module Pad(o: bool, io: inout bool) -> ();
                #[top] module Top(a: bool{ports}) -> () {{ {body}}}"
            )
        }),
        ("submodule port", |names| {
            let inputs: Vec<String> = names.iter().map(|n| format!("{n}: bool")).collect();
            let outputs: Vec<String> = names.iter().map(|n| format!("{n}: bool")).collect();
            let drive: String = names.iter().map(|n| format!("{n} = a; ")).collect();
            let read = xor(names.iter().map(|n| n.to_string()));
            let fields: Vec<String> = names.iter().map(|n| format!("s.{n}")).collect();
            format!(
                "module In({}) -> (y: bool) {{ y = {read}; }}
                module Out(a: bool) -> ({}) {{ {drive}}}
                #[top] module Top(a: bool) -> (y: bool) {{ let s = Out(a); y = In({}); }}",
                inputs.join(", "),
                outputs.join(", "),
                fields.join(", ")
            )
        }),
        ("let", |names| {
            let body: String = (names.iter().enumerate())
                .map(|(i, n)| format!("let {n} = {} ^ b[{}]; ", bit(i), i / 8 % 8))
                .collect();
            let y = xor(names.iter().map(|n| n.to_string()));
            format!("#[top] module Top(a: u<8>, b: u<8>) -> (y: bool) {{ {body}y = {y}; }}")
        }),
        ("reg", |names| {
            let body: String = (names.iter().enumerate())
                .map(|(i, n)| format!("reg {n}: bool = false; {n}.next = {}; ", bit(i)))
                .collect();
            let y = xor(names.iter().map(|n| n.to_string()));
            format!("#[top] module Top(a: u<8>) -> (y: bool) {{ {body}y = {y}; }}")
        }),
        ("mem", |names| {
            let body: String = (names.iter().enumerate())
                .map(|(i, n)| format!("mem {n}: [bool; 2]; {n}.write(w, {}); ", bit(i)))
                .collect();
            let y = xor(names.iter().map(|n| format!("{n}.read(r)")));
            format!(
                "#[top] module Top(a: u<8>, w: u<1>, r: u<1>) -> (y: bool) {{ {body}y = {y}; }}"
            )
        }),
        ("instance", |names| {
            let body: String = (names.iter().enumerate())
                .map(|(i, n)| format!("let {n} = Inner({}); ", bit(i)))
                .collect();
            let y = xor(names.iter().map(|n| format!("{n}.y")));
            format!(
                "module Inner(x: bool) -> (y: bool) {{ y = !x; }}
                #[top] module Top(a: u<8>) -> (y: bool) {{ {body}y = {y}; }}"
            )
        }),
        ("pinned name", |names| {
            let mut body = String::new();
            let mut reads = Vec::new();
            for (i, n) in names.iter().enumerate() {
                let (statement, read) = match i % 4 {
                    0 => (format!("let v{i} = {};", bit(i)), format!("v{i}")),
                    1 => (
                        format!("reg v{i}: bool = false; v{i}.next = {};", bit(i)),
                        format!("v{i}"),
                    ),
                    2 => (
                        format!("mem v{i}: [bool; 2]; v{i}.write(w, {});", bit(i)),
                        format!("v{i}.read(r)"),
                    ),
                    _ => (format!("let v{i} = Inner({});", bit(i)), format!("v{i}.y")),
                };
                body += &format!("#[name(\"{n}\")] {statement} ");
                reads.push(read);
            }
            format!(
                "module Inner(x: bool) -> (y: bool) {{ y = !x; }}
                #[top] module Top(a: u<8>, w: u<1>, r: u<1>) -> (y: bool) {{ {body}y = {}; }}",
                xor(reads)
            )
        }),
        ("pinned port name", |names| {
            let ports: Vec<String> = (names.iter().enumerate())
                .map(|(i, n)| format!("#[name(\"{n}\")] p{i}: bool"))
                .collect();
            let y = xor((0..names.len()).map(|i| format!("p{i}")));
            format!(
                "#[top] module Top({}) -> (y: bool) {{ y = {y}; }}",
                ports.join(", ")
            )
        }),
        ("module name", |names| {
            let modules: String = names
                .iter()
                .map(|n| format!("module {n}(x: bool) -> (y: bool) {{ y = !x; }}\n"))
                .collect();
            let y = xor(names
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{n}({})", bit(i))));
            format!("{modules}#[top] module Top(a: u<8>) -> (y: bool) {{ y = {y}; }}")
        }),
        ("clock name", |names| {
            let domains: String = (names.iter().enumerate())
                .map(|(i, n)| format!("domain D{i} {{ clock: {n} }}\n"))
                .collect();
            let outputs: Vec<String> = (0..names.len())
                .map(|i| format!("o{i}: bool @D{i}"))
                .collect();
            let body: String = (0..names.len())
                .map(|i| format!("reg r{i}: bool @D{i} = false; r{i}.next = !r{i}; o{i} = r{i}; "))
                .collect();
            format!(
                "{domains}#[top] module Top() -> ({}) {{ {body}}}",
                outputs.join(", ")
            )
        }),
        ("reset name", |names| {
            let domains: String = (names.iter().enumerate())
                .map(|(i, n)| {
                    let kind = if i % 2 == 0 { "sync" } else { "async" };
                    format!("domain D{i} {{ clock: c{i}, reset: {n} {kind} high }}\n")
                })
                .collect();
            let outputs: Vec<String> = (0..names.len())
                .map(|i| format!("o{i}: bool @D{i}"))
                .collect();
            let body: String = (0..names.len())
                .map(|i| format!("reg r{i}: bool @D{i} = false; r{i}.next = !r{i}; o{i} = r{i}; "))
                .collect();
            format!(
                "{domains}#[top] module Top() -> ({}) {{ {body}}}",
                outputs.join(", ")
            )
        }),
        ("extern module", |names| {
            let mut items = String::new();
            let mut reads = Vec::new();
            for (i, n) in names.iter().enumerate() {
                items += &format!("extern module {n}(x: bool) -> (y: bool);\n");
                items += &format!("#[name(\"{n}\")] extern module E{i}(x: bool) -> (y: bool);\n");
                reads.push(format!("{n}({})", bit(i)));
                reads.push(format!("E{i}({})", bit(i)));
            }
            let ports: Vec<String> = names.iter().map(|n| format!("{n}: bool")).collect();
            let params: Vec<String> = (names.iter().enumerate())
                .map(|(i, n)| format!("{n} = {i}"))
                .collect();
            items += &format!("extern module P({}) -> (y: bool);\n", ports.join(", "));
            items += &format!(
                "#[params({})] extern module Q(x: bool) -> (y: bool);\n",
                params.join(", ")
            );
            let arguments: Vec<String> = (0..names.len()).map(bit).collect();
            reads.push(format!("P({})", arguments.join(", ")));
            reads.push("Q(a[0])".to_owned());
            format!(
                "{items}#[top] module Top(a: u<8>) -> (y: bool) {{ y = {}; }}",
                xor(reads)
            )
        }),
    ];

    /// Modules that stand for the extern modules of `NAME_POSITIONS`.
    fn black_boxes(position: &str, names: &[&str]) -> Vec<(String, String)> {
        let module = |name: &str, text: String| {
            (
                format!("{name}.v"),
                format!("{TIMESCALE}\n{text}\nendmodule\n"),
            )
        };
        let mut files = Vec::new();
        match position {
            "top inout" => files.push(module(
                "Pad",
                "module Pad(input wire o, inout wire io);\n    assign io = o;".to_owned(),
            )),
            "extern module" => {
                for name in names {
                    files.push(module(
                        name,
                        format!(
                            "module {}(input wire x, output wire y);\n    assign y = x;",
                            ident(&Symbol::from(*name))
                        ),
                    ));
                }
                let ports: Vec<String> = names
                    .iter()
                    .map(|n| format!("input wire {}", ident(&Symbol::from(*n))))
                    .collect();
                let read: Vec<String> = names
                    .iter()
                    .map(|n| ident(&Symbol::from(*n)).into_owned())
                    .collect();
                files.push(module(
                    "P",
                    format!(
                        "module P({}, output wire y);\n    assign y = {};",
                        ports.join(", "),
                        read.join(" ^ ")
                    ),
                ));
                let params: Vec<String> = names
                    .iter()
                    .map(|n| format!("parameter {} = 0", ident(&Symbol::from(*n))))
                    .collect();
                files.push(module(
                    "Q",
                    format!(
                        "/* verilator lint_off UNUSEDPARAM */\nmodule Q #({}) (input wire x, output wire y);\n    assign y = x;",
                        params.join(", ")
                    ),
                ));
            }
            _ => {}
        }
        files
    }

    /// Every Verilog keyword, reserved name and name of Verilator's package
    /// `std` that Wire accepts in a position lints there. An extern module's
    /// parameter is declared in Verilog the design doesn't emit, so a name is
    /// tried as one only where Wire accepts it as an extern module's name.
    #[test]
    #[ignore = "needs Verilator 5"]
    fn names_wire_accepts_lint_in_every_position() {
        let std_names = verilator_std_names();
        let mut candidates: Vec<&str> = crate::verilog::KEYWORDS.to_vec();
        candidates.extend(crate::spool::RESERVED_NAMES);
        candidates.extend(std_names.iter().map(String::as_str));
        candidates.sort_unstable();
        candidates.dedup();

        let mut failures = Vec::new();
        for &(position, source) in NAME_POSITIONS {
            let accepted: Vec<&str> = candidates
                .iter()
                .copied()
                .filter(|name| compile(SourceId::new(0), &source(&[name])).is_ok())
                .collect();
            for reserved in crate::spool::RESERVED_NAMES {
                if accepted.contains(&reserved) {
                    failures.push(format!(
                        "{position}: Wire accepts the reserved name `{reserved}`"
                    ));
                }
            }
            if !accepted.contains(&"wire")
                && position != "module name"
                && position != "extern module"
            {
                failures.push(format!("{position}: Wire rejects the keyword `wire`"));
            }
            let design = match compile(SourceId::new(0), &source(&accepted)) {
                Ok(design) => design,
                Err(_) => {
                    failures.push(format!(
                        "{position}: the names Wire accepts one by one don't compile together"
                    ));
                    continue;
                }
            };
            let mut files: Vec<(String, String)> = emit_verilog(&design)
                .into_iter()
                .map(|(name, text)| (format!("{name}.v"), text))
                .collect();
            files.extend(black_boxes(position, &accepted));
            if let Err(error) = lint(&files) {
                failures.push(format!("{position}:\n{error}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn replications_above_8192_copies_lint_clean() {
        let source = "module Fill(b: bool, k: u<4>) -> (
                bits: [bool; 20000], words: [u<4>; 9000]
            ) {
                bits = [b; 20000];
                words = [k; 9000];
            }
            #[top]
            module Top(b: s<1>, c: s<4>) -> (
                zeros: [u<4>; 9000], free: u<9000>, ones: s<9000>,
                wide: s<8200>, bits: [bool; 20000], words: [u<4>; 9000]
            ) {
                zeros = [0; 9000];
                free = dontcare;
                ones = b as s<9000>;
                wide = c as s<8200>;
                let fill = Fill(false, 3);
                bits = fill.bits;
                words = fill.words;
            }";
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let files: Vec<(String, String)> = emit_verilog(&design)
            .into_iter()
            .map(|(name, text)| (format!("{name}.v"), text))
            .collect();
        lint(&files).unwrap();
    }

    /// Runs `verilator --lint-only -Wall` on `files` in a scratch directory.
    fn lint(files: &[(String, String)]) -> Result<(), String> {
        let directory = scratch_directory();
        for (file, text) in files {
            fs::write(directory.join(file), text).map_err(|error| error.to_string())?;
        }
        let mut arguments = vec!["--lint-only", "-Wall", "--top-module", "Top"];
        arguments.extend(files.iter().map(|(file, _)| file.as_str()));
        let result = verilator(&directory, &arguments);
        if result.is_ok() {
            let _ = fs::remove_dir_all(&directory);
        }
        result
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn extern_instances_lint_against_black_boxes() {
        let source = r#"domain Pix { clock: clk_pix, reset: rst_pix sync high, period_ps: 40_000 }
            domain Fb { clock: clk_fb, period_ps: 10_000 }
            const OFF: s<4> = -3;

            #[name("PLLE2_BASE"), params(MULT = 10, BIG = 1 << 40, OFF = OFF, MODE = "fast")]
            extern module Pll(
                #[name("CLKIN1")] clk_in: clock @Sys,
                #[name("CLKFBIN")] fb_in: clock @Fb,
            ) -> (
                #[name("CLKOUT0")] clk_out: clock @Pix,
                #[name("CLKFBOUT")] fb_out: clock @Fb,
                #[name("LOCKED")] locked: bool,
            );

            extern module Pad(i: bool, io: inout u<2>) -> (o: bool);

            module Count() -> (count: u<4> @Pix) {
                reg c: u<4> @Pix = 0;
                c.next = c +% 1;
                count = c;
            }

            #[top]
            module Top(a: bool, pad: inout u<2>, spare: inout bool) -> (count: u<4> @Pix, o: bool, locked: bool) {
                let pll = Pll();
                locked = pll.locked;
                o = Pad(a, pad);
                count = Count();
            }"#;
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let mut files: Vec<(String, String)> = emit_verilog(&design)
            .into_iter()
            .map(|(name, text)| (format!("{name}.v"), text))
            .collect();
        // The PLL's feedback input is read, but not combinationally.
        let pll = [
            "`timescale 1ns / 1ps",
            "/* verilator lint_off UNUSEDPARAM */",
            "module PLLE2_BASE #(parameter MULT = 1, parameter BIG = 0, parameter OFF = 0, parameter MODE = \"\") (",
            "    input wire CLKIN1, input wire CLKFBIN,",
            "    output wire CLKOUT0, output wire CLKFBOUT, output wire LOCKED",
            ");",
            "    reg lock_q;",
            "    always @(posedge CLKFBIN) lock_q <= 1'b1;",
            "    assign CLKOUT0 = CLKIN1;",
            "    assign CLKFBOUT = CLKIN1;",
            "    assign LOCKED = lock_q;",
            "endmodule",
            "/* verilator lint_on UNUSEDPARAM */",
        ];
        let pad = [
            "`timescale 1ns / 1ps",
            "module Pad (input wire i, inout wire [1:0] io, output wire o);",
            "    assign io = i ? 2'b11 : 2'bzz;",
            "    assign o = io[0];",
            "endmodule",
        ];
        files.push(("PLLE2_BASE.v".into(), pll.join("\n") + "\n"));
        files.push(("Pad.v".into(), pad.join("\n") + "\n"));
        if let Err(error) = lint(&files) {
            let text: Vec<String> = files.iter().map(|(_, text)| text.clone()).collect();
            panic!("{error}\n{}", text.join("\n"));
        }
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn emitted_modules_lint_next_to_a_module_with_a_timescale() {
        let design = compile(
            SourceId::new(0),
            "module Counter(en: bool) -> (count: u<8>) {
                reg c: u<8> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }",
        )
        .expect("source compiles");
        let emitted: Vec<(String, String)> = emit_verilog(&design)
            .into_iter()
            .map(|(name, text)| (format!("{name}.v"), text))
            .collect();
        assert_eq!(emitted.len(), 1);
        let wrapper = [
            "`timescale 1ns / 1ps",
            "`default_nettype none",
            "module Top (",
            "    input wire clk,",
            "    input wire rst,",
            "    input wire en,",
            "    output wire [7:0] count",
            ");",
            "    Counter u_counter (.clk(clk), .rst(rst), .en(en), .count(count));",
            "endmodule",
        ];
        let wrapper = ("Top.v".to_string(), wrapper.join("\n") + "\n");

        // Verilator reports any warning of `-Wall` as a failure.
        let emitted_first = [emitted[0].clone(), wrapper.clone()];
        let wrapper_first = [wrapper.clone(), emitted[0].clone()];
        for files in [&emitted_first, &wrapper_first] {
            if let Err(error) = lint(files) {
                panic!("{error}\n{}\n{}", files[0].1, files[1].1);
            }
        }

        // Without its time scale line, the emitted module is the only one
        // without a time scale.
        let (file, text) = &emitted[0];
        let line = format!("{TIMESCALE}\n");
        assert_eq!(text.matches(&line).count(), 1, "{text}");
        let bare = text.replacen(&line, "", 1);
        let error = lint(&[(file.clone(), bare), wrapper])
            .expect_err("a module without a time scale next to one with it");
        assert!(error.contains("TIMESCALEMOD"), "{error}");
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn pinned_names_match_verilator() {
        differential(
            r#"module Inner(x: u<4>) -> (y: u<4>) {
                reg acc: u<4> = 0;
                acc.next = acc +% x;
                y = acc;
            }

            #[top]
            module Top(a: u<4>, sel: u<2>) -> (b: u<4>, c: u<4>) {
                #[name("u_inner")] let i = Inner(a);
                #[name("total_q")] reg total: u<4> = 0;
                #[name("wire")] let s = i +% total;
                #[name("store")] mem m: [u<4>; 4] = [1, 2, 3, 4];
                let total_q = s ^ a;
                total.next = s;
                b = m.read(sel) +% total_q;
                c = s;
            }"#,
            200,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn verilog_attributes_match_verilator() {
        differential(
            r#"module Inner(x: u<4>) -> (y: u<4>) {
                #[verilog(keep)]
                reg acc: u<4> = 0;
                acc.next = acc +% x;
                y = acc;
            }

            #[top]
            #[verilog(keep_hierarchy = "yes")]
            module Top(#[verilog(mark_debug = "true")] a: u<4>, sel: u<2>, we: bool) -> (
                #[verilog(keep)] b: u<4>,
                c: u<4>,
            ) {
                #[verilog(dont_touch = "true")] let i = Inner(a);
                #[verilog(ASYNC_REG = "TRUE", note = "a*)b")] reg first: u<4> = 0;
                #[verilog(ASYNC_REG = "TRUE")] reg second: u<4> = 0;
                #[verilog(ram_style = "distributed")] mem m: [u<4>; 4];
                #[verilog(keep)] let s = i +% second;
                #[verilog(keep)] let unread = a ^ s;
                #[verilog(keep)] reg checked: u<4> = 0;
                #[verilog(keep)] let pick = match sel { 0 => a, 1 => s, 2 => first, _ => 0 };
                checked.next = a;
                assert checked != 15 || true;
                comb { if we { m.write(sel, a); } }
                first.next = a;
                second.next = first;
                b = m.read(sel) +% pick;
                c = s;
            }"#,
            200,
        );
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn constant_orderings_pass_lint() {
        differential(
            "const TOP: u<4> = 15;
            module M(b: u<4>, x: u<2>, y: u<2>) -> (z: bool, w: bool, v: bool) {
                z = TOP < b;
                w = b <= TOP;
                v = (x | 3) < y;
            }",
            50,
        );
    }
}
