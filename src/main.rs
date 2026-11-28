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
mod verilog;

#[cfg(test)]
mod testbench;

use std::{env, error::Error, fs, process::ExitCode};

use num_bigint::BigInt;

use crate::bits::Bits;
use crate::compile::compile;
use crate::diagnostics::Diagnostic;
use crate::ir::{Design, DomainId, Port, ResetPolarity};
use crate::source::SourceMap;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            match error.downcast_ref::<Rendered>() {
                Some(Rendered(text)) => eprint!("{text}"),
                None => eprintln!("error: {error}"),
            }
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [command, path, rest @ ..] = args.as_slice() else {
        return Err("usage: wire <verilog|sim> <file> [cycles] [port=value ...]".into());
    };

    let text = fs::read_to_string(path)?;
    let mut sources = SourceMap::default();
    let source_id = sources.add(path.as_str(), text);
    let design = compile(source_id, &sources.file(source_id).text)
        .map_err(|error| Rendered(Diagnostic::from(error).render(&sources)))?;

    match command.as_str() {
        "verilog" => emit(&design, rest)?,
        "sim" => simulate(&design, rest)?,
        _ => return Err(format!("unknown command `{command}`").into()),
    }

    Ok(())
}

/// Prints every module, or with `--out DIR` writes each to `DIR/Name.v`,
/// the layout Verilator's `DECLFILENAME` expects.
fn emit(design: &Design, args: &[String]) -> Result<(), Box<dyn Error>> {
    let modules = verilog::emit_verilog(design);
    match args {
        [] => {
            for (_, text) in &modules {
                print!("{text}");
            }
        }
        [flag, directory] if flag == "--out" => {
            let directory = std::path::Path::new(directory);
            fs::create_dir_all(directory)?;
            for (name, text) in &modules {
                fs::write(directory.join(format!("{name}.v")), text)?;
            }
        }
        _ => return Err("usage: wire verilog <file> [--out DIR]".into()),
    }
    Ok(())
}

fn simulate(design: &Design, args: &[String]) -> Result<(), Box<dyn Error>> {
    let module = design.top();
    let mut simulator = sim::Simulator::new(design)?;

    let cycles: usize = args
        .first()
        .map(|cycles| cycles.parse())
        .transpose()?
        .unwrap_or(8);

    let mut inputs: Vec<Bits> = module
        .inputs
        .iter()
        .map(|port| Bits::zero(port.width))
        .collect();

    let mut resets = vec![false; design.domains.len()];

    for assignment in args.iter().skip(1) {
        let (name, value) = assignment
            .split_once('=')
            .ok_or("inputs are given as name=value")?;

        // A reset port is held at its level for the whole run.
        let reset = module.domains.iter().find_map(|&id| {
            let reset = design.domain(id).reset.as_ref()?;
            (reset.name.as_str() == name).then_some((id, reset))
        });

        if let Some((id, reset)) = reset {
            let level = match value {
                "0" => false,
                "1" => true,
                _ => {
                    return Err(
                        format!("`{value}` is not a level (reset `{name}`); use 0 or 1").into(),
                    );
                }
            };
            resets[id.0 as usize] = level == (reset.polarity == ResetPolarity::High);
            continue;
        }

        let index = module
            .inputs
            .iter()
            .position(|port| port.name.as_str() == name)
            .ok_or_else(|| format!("no input named `{name}`"))?;

        let port = &module.inputs[index];

        let number = value
            .parse()
            .map_err(|_| format!("`{value}` is not a number (input `{name}`)"))?;

        let (bits, fits) = input_bits(port, &number);

        if !fits {
            eprintln!(
                "warning: `{assignment}` does not fit in {}, using {}",
                port_type(port),
                shown(&bits, port.signed)
            );
        }
        inputs[index] = bits;
    }

    for (index, &asserted) in resets.iter().enumerate() {
        simulator.set_reset(DomainId(index as u32), asserted);
    }

    for cycle in 0..cycles {
        let outputs = simulator.step(&inputs);
        let values: Vec<String> = module
            .outputs
            .iter()
            .zip(&outputs)
            .map(|(output, value)| format!("{}={}", output.name, shown(value, output.signed)))
            .collect();
        println!("{cycle:>4}: {}", values.join(" "));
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

fn shown(bits: &Bits, signed: bool) -> String {
    bits.to_bigint(signed).to_string()
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
/// A compile error, already rendered with its source location.
struct Rendered(String);

#[cfg(test)]
mod tests {
    use super::*;

    fn port(width: u32, signed: bool) -> Port {
        Port {
            name: "a".into(),
            width,
            signed,
            domain: DomainId(0),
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
}
