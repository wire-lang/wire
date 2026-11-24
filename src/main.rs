mod ast;
mod compile;
mod elab;
mod ir;
mod lexer;
mod parser;
mod sim;
mod source;
mod verilog;

use std::{env, error::Error, fs, process::ExitCode};

use crate::compile::compile;
use crate::ir::Module;
use crate::source::SourceId;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [command, path, rest @ ..] = args.as_slice() else {
        return Err("usage: wire <verilog|sim> <file> [cycles] [input=value ...]".into());
    };

    let module = compile(SourceId::new(0), &fs::read_to_string(path)?)?;

    match command.as_str() {
        "verilog" => print!("{}", verilog::emit_verilog(&module)),
        "sim" => simulate(&module, rest)?,
        _ => return Err(format!("unknown command `{command}`").into()),
    }

    Ok(())
}

fn simulate(module: &Module, args: &[String]) -> Result<(), Box<dyn Error>> {
    let cycles: usize = args
        .first()
        .map(|cycles| cycles.parse())
        .transpose()?
        .unwrap_or(8);

    let mut inputs = vec![0; module.inputs.len()];
    for assignment in args.iter().skip(1) {
        let (name, value) = assignment
            .split_once('=')
            .ok_or("inputs are given as name=value")?;
        let index = module
            .inputs
            .iter()
            .position(|port| port.name.as_str() == name)
            .ok_or_else(|| format!("no input named `{name}`"))?;
        inputs[index] = value.parse()?;
    }

    let mut simulator = sim::Simulator::new(module);
    for cycle in 0..cycles {
        let outputs = simulator.step(&inputs);
        let shown: Vec<String> = module
            .outputs
            .iter()
            .zip(&outputs)
            .map(|(output, value)| format!("{}={value}", output.name))
            .collect();
        println!("{cycle:>4}: {}", shown.join(" "));
    }
    Ok(())
}
