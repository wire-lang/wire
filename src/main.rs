mod ast;
mod bits;
mod compile;
mod diagnostics;
mod elab;
mod ir;
mod lexer;
mod parser;
mod sim;
mod source;
mod testbench;
mod testing;
mod verilog;

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    str::FromStr,
};

use bpaf::Bpaf;
use num_bigint::BigInt;

use crate::bits::Bits;
use crate::compile::{compile_in, compile_tests};
use crate::diagnostics::Diagnostic;
use crate::ir::{Design, Port};
use crate::sim::{SimError, Value};
use crate::source::{SourceId, SourceMap};
use crate::testing::{Failure as TestFailure, missing_model, run_test, sim_diagnostic};

/// Compile and simulate wire designs
#[derive(Debug, Clone, Bpaf)]
#[bpaf(options, version)]
enum Command {
    /// Emit Verilog for the top module and everything it instantiates
    #[bpaf(command)]
    Verilog {
        /// Write each module to DIR/Name.v instead of printing them
        #[bpaf(long, argument("DIR"))]
        out: Option<PathBuf>,

        /// Source file
        #[bpaf(positional("FILE"))]
        file: PathBuf,
    },

    /// Simulate the top module with constant inputs
    #[bpaf(command)]
    Sim {
        /// Clock edges to simulate
        #[bpaf(short, long, argument("N"), fallback(8), display_fallback)]
        cycles: usize,

        /// Drive an input or reset port
        #[bpaf(short, long, argument("PORT=VALUE"))]
        set: Vec<Assignment>,

        /// Source file
        #[bpaf(positional("FILE"))]
        file: PathBuf,
    },

    /// Run the test modules
    #[bpaf(command)]
    Test {
        /// Also run each test in Verilator on the emitted Verilog
        #[bpaf(long)]
        verilator: bool,

        /// Source file
        #[bpaf(positional("FILE"))]
        file: PathBuf,

        /// Run only the tests whose names contain FILTER
        #[bpaf(positional("FILTER"))]
        filter: Option<String>,
    },
}

/// A `--set PORT=VALUE` argument.
#[derive(Debug, Clone)]
struct Assignment {
    name: String,
    value: BigInt,
}

impl FromStr for Assignment {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (name, value) = text
            .split_once('=')
            .ok_or_else(|| format!("`{text}` is not of the form PORT=VALUE"))?;

        let value = value
            .parse()
            .map_err(|_| format!("`{value}` is not a number (port `{name}`)"))?;

        Ok(Assignment {
            name: name.to_owned(),
            value,
        })
    }
}

fn main() -> ExitCode {
    match run(command().run()) {
        Ok(code) => code,
        Err(error) => {
            match error.downcast_ref::<Rendered>() {
                Some(Rendered(text)) => eprint!("{text}"),
                None => eprintln!("error: {error}"),
            }
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<ExitCode, Box<dyn Error>> {
    match command {
        Command::Verilog { out, file } => emit(&load(&file)?.0, out.as_deref()),
        Command::Sim { cycles, set, file } => {
            let (design, sources) = load(&file)?;
            let design = design
                .simulation()
                .map_err(|missing| Rendered(missing_model(&missing).render(&sources)))?;
            simulate(&design, cycles, &set).map_err(|error| match error {
                Failure::Sim(
                    error @ (SimError::PoisonObserved { .. } | SimError::AssertionFailed { .. }),
                ) => Box::new(Rendered(sim_diagnostic(&error).render(&sources))) as Box<dyn Error>,
                error => error.into(),
            })?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Test {
            verilator,
            file,
            filter,
        } => test(&file, filter.as_deref().unwrap_or(""), verilator),
    }
}

/// Reads `path` into a source map, and returns it with the source's id.
fn read(path: &Path) -> Result<(SourceMap, SourceId), Box<dyn Error>> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;

    let mut sources = SourceMap::default();
    let source_id = sources.add(path.display().to_string(), text);
    Ok((sources, source_id))
}

/// Reads and compiles the design in `path`, and returns it with its sources.
fn load(path: &Path) -> Result<(Design, SourceMap), Box<dyn Error>> {
    let (sources, source_id) = read(path)?;

    let directory = path.parent().unwrap_or(Path::new(""));
    let design = compile_in(source_id, &sources.file(source_id).text, directory)
        .map_err(|error| Rendered(Diagnostic::from(error).render(&sources)))?;

    Ok((design, sources))
}

/// Runs the test modules in `path` whose names contain `filter`, and prints
/// each one's result and a summary. Fails if a test fails.
fn test(path: &Path, filter: &str, verilator: bool) -> Result<ExitCode, Box<dyn Error>> {
    let (sources, source_id) = read(path)?;
    let directory = path.parent().unwrap_or(Path::new(""));
    let tests = compile_tests(source_id, &sources.file(source_id).text, directory, filter)
        .map_err(|error| Rendered(Diagnostic::from(error).render(&sources)))?;

    let mut passed = 0;
    let mut failed = 0;
    for test in tests {
        let failures = match test.result {
            Ok((design, settings)) => run_test(&design, settings, verilator),
            Err(error) => vec![TestFailure::Diagnostic(Diagnostic::from(error))],
        };
        if failures.is_empty() {
            println!("test {} ... ok", test.name);
            passed += 1;
            continue;
        }
        println!("test {} ... FAILED", test.name);
        for failure in failures {
            match failure {
                TestFailure::Diagnostic(diagnostic) => print!("{}", diagnostic.render(&sources)),
                TestFailure::Verilator(output) => println!("{}", output.trim_end()),
            }
        }
        failed += 1;
    }

    let (result, code) = match failed {
        0 => ("ok", ExitCode::SUCCESS),
        _ => ("FAILED", ExitCode::FAILURE),
    };
    println!("test result: {result}. {passed} passed; {failed} failed");
    Ok(code)
}

/// Prints every module, or writes each to `out/Name.v`.
fn emit(design: &Design, out: Option<&Path>) -> Result<ExitCode, Box<dyn Error>> {
    let modules = verilog::emit_verilog(design);

    let Some(directory) = out else {
        for (_, text) in &modules {
            print!("{text}");
        }
        return Ok(ExitCode::SUCCESS);
    };

    fs::create_dir_all(directory)?;
    for (name, text) in &modules {
        fs::write(directory.join(format!("{name}.v")), text)?;
    }

    Ok(ExitCode::SUCCESS)
}

/// Why `simulate` stopped early: an error of the simulator, which may need
/// the sources to render, or any other.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Sim(#[from] SimError),
    #[error("{0}")]
    Other(String),
}

fn simulate(design: &Design, cycles: usize, set: &[Assignment]) -> Result<(), Failure> {
    let module = design.top();
    let mut simulator = sim::Simulator::new(design);

    for Assignment { name, value } in set {
        if simulator.is_reset_port(name) {
            let level = match u8::try_from(value) {
                Ok(0) => false,
                Ok(1) => true,
                _ => {
                    return Err(Failure::Other(format!(
                        "`{value}` is not a level for `{name}`; use 0 or 1"
                    )));
                }
            };
            simulator.set(name, Bits::from_bool(level))?;
            continue;
        }

        let port = module
            .inputs
            .iter()
            .find(|port| port.name.as_str() == name)
            .ok_or_else(|| Failure::Other(format!("no input named `{name}`")))?;

        let (bits, fits) = input_bits(port, value);

        if !fits {
            eprintln!(
                "warning: `{name}={value}` does not fit in {}, using {}",
                port_type(port),
                shown(&Value::defined(bits.clone()), port.signed)
            );
        }
        simulator.set(name, bits)?;
    }

    let mut warned = vec![false; module.outputs.len()];

    for _ in 0..cycles {
        let mut values = Vec::new();

        for (index, output) in module.outputs.iter().enumerate() {
            let value = simulator.peek(output.name.as_str())?;
            if !value.is_defined() && !warned[index] {
                eprintln!("warning: output `{}` holds poison", output.name);
                warned[index] = true;
            }
            values.push(format!("{}={}", output.name, shown(&value, output.signed)));
        }

        let values = values.join(" ");

        let Some((time, domains)) = simulator.next_edge() else {
            println!("{values}");
            return Ok(());
        };

        let ticking: Vec<&str> = domains
            .iter()
            .map(|&id| design.domain(id).name.as_str())
            .collect();
        println!("{time:>9} ps [{}]: {values}", ticking.join(", "));
        simulator.step(domains[0])?;
    }

    Ok(())
}

/// The low bits of `value` for `port`, and whether `value` fits in it.
fn input_bits(port: &Port, value: &BigInt) -> (Bits, bool) {
    (
        Bits::from_bigint(value, port.width),
        crate::bits::fits(value, port.width, port.signed),
    )
}

fn port_type(port: &Port) -> String {
    let prefix = if port.signed { 's' } else { 'u' };
    format!("{prefix}<{}>", port.width)
}

/// `value` in decimal if it is defined, else `x` if it is all poison, else binary with an `x` per poisoned bit.
fn shown(value: &Value, signed: bool) -> String {
    if value.is_defined() {
        return value.bits.to_bigint(signed).to_string();
    }
    if value.is_poison() {
        return "x".to_string();
    }
    let digits: String = (0..value.width())
        .rev()
        .map(
            |index| match (value.poison.bit(index), value.bits.bit(index)) {
                (true, _) => 'x',
                (false, true) => '1',
                (false, false) => '0',
            },
        )
        .collect();
    format!("0b{digits}")
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
/// A compile error, already rendered with its source location.
struct Rendered(String);

#[cfg(test)]
mod tests {
    use crate::ir::DomainId;

    use super::*;

    fn port(width: u32, signed: bool) -> Port {
        Port {
            name: "a".into(),
            width,
            signed,
            domain: DomainId(0),
            limits: Vec::new(),
        }
    }

    #[test]
    fn inputs_wrap_and_report_whether_they_fit() {
        let input = |port: &Port, value: i128| {
            let (bits, fits) = input_bits(port, &BigInt::from(value));
            (u64::try_from(bits.to_biguint()).unwrap(), fits)
        };

        let unsigned = port(4, false);
        assert_eq!(input(&unsigned, 15), (15, true));
        assert_eq!(input(&unsigned, 16), (0, false));
        assert_eq!(input(&unsigned, -1), (15, false));

        let signed = port(4, true);
        assert_eq!(input(&signed, -8), (0b1000, true));
        assert_eq!(input(&signed, 7), (7, true));
        assert_eq!(input(&signed, 8), (0b1000, false));

        let wide = port(64, true);
        assert_eq!(input(&wide, i128::from(i64::MIN)), (1 << 63, true));
        assert_eq!(input(&wide, 1 << 63), (1 << 63, false));

        let huge = port(100, false);
        let (bits, fits) = input_bits(&huge, &(BigInt::from(1) << 99));
        assert!(fits);
        assert_eq!(bits.to_bigint(false), BigInt::from(1) << 99);
        let (bits, fits) = input_bits(&huge, &(BigInt::from(1) << 100));
        assert!(!fits);
        assert_eq!(bits, Bits::zero(100));
    }

    #[test]
    fn poison_is_shown_as_x() {
        let partly = Value {
            bits: Bits::from_u64(0b1000, 4),
            poison: Bits::from_u64(0b0101, 4),
        };
        assert_eq!(shown(&partly, false), "0b1x0x");
        assert_eq!(shown(&Value::poison(4), false), "x");
        assert_eq!(
            shown(&Value::defined(Bits::from_u64(0b1111, 4)), true),
            "-1"
        );
    }
}
