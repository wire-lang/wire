//! Self-checking Verilog testbenches. Each one drives a module with fixed
//! inputs and compares every output, every cycle, with expected values.

use std::fmt::Write;

use crate::bits::Bits;
use crate::ir::Module;
use crate::verilog::{ident, range};

/// One clock cycle: the inputs to apply and the outputs they must produce.
pub struct Cycle {
    pub inputs: Vec<Bits>,
    pub outputs: Vec<Bits>,
}

/// A sized hex literal: `9'h1ff`.
fn literal(bits: &Bits) -> String {
    format!("{}'h{:x}", bits.width(), bits.to_biguint())
}

/// A testbench module `wire_testbench` that applies `cycles` to `module` and
/// prints `PASS` if every output matched, or each mismatch and `FAIL`.
pub fn testbench(module: &Module, cycles: &[Cycle]) -> String {
    let clocked = module.clocked;
    let mut out = String::new();

    // Names in wire source can't contain `$`, so these can't collide with a
    // port.
    writeln!(out, "module wire_testbench;").unwrap();
    if clocked {
        writeln!(out, "    reg tb$clk = 0;").unwrap();
        writeln!(out, "    reg tb$rst = 1;").unwrap();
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

    let mut connections = Vec::new();
    if clocked {
        connections.push(".clk(tb$clk)".to_string());
        connections.push(".rst(tb$rst)".to_string());
    }
    let names = module
        .inputs
        .iter()
        .map(|port| &port.name)
        .chain(module.outputs.iter().map(|output| &output.name));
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

    writeln!(out, "    initial begin").unwrap();
    if clocked {
        // One edge with reset held: every register takes its reset value,
        // which is where the simulator starts.
        writeln!(out, "        #1 tb$clk = 1;").unwrap();
        writeln!(out, "        #1 tb$clk = 0;").unwrap();
        writeln!(out, "        tb$rst = 0;").unwrap();
    }
    for (index, cycle) in cycles.iter().enumerate() {
        for (port, value) in module.inputs.iter().zip(&cycle.inputs) {
            writeln!(out, "        {} = {};", ident(&port.name), literal(value)).unwrap();
        }
        // Let the combinational logic settle, then check it before the edge,
        // like `Simulator::step`.
        writeln!(out, "        #1;").unwrap();
        for (output, value) in module.outputs.iter().zip(&cycle.outputs) {
            let name = ident(&output.name);
            let expected = literal(value);
            writeln!(out, "        if ({name} !== {expected}) begin").unwrap();
            writeln!(
                out,
                "            $display(\"cycle {index}: {} = %h, expected %h\", {name}, {expected});",
                output.name
            )
            .unwrap();
            writeln!(out, "            tb$errors = tb$errors + 1;").unwrap();
            writeln!(out, "        end").unwrap();
        }
        if clocked {
            writeln!(out, "        tb$clk = 1;").unwrap();
            writeln!(out, "        #1 tb$clk = 0;").unwrap();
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::{env, fs, process};

    use num_bigint::{BigInt, BigUint};

    use super::*;
    use crate::compile::compile;
    use crate::sim::Simulator;
    use crate::source::SourceId;
    use crate::verilog::emit_verilog;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        /// Random `width`-bit values, half of them edge values: uniform
        /// random values almost never hit 0, all ones or the sign bit.
        fn bits(&mut self, width: u32) -> Bits {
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

    /// A fresh directory per run, so parallel tests don't share files.
    fn scratch_directory() -> PathBuf {
        static RUNS: AtomicUsize = AtomicUsize::new(0);
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        let directory = env::temp_dir().join(format!("wire-verilator-{}-{run}", process::id()));
        fs::create_dir_all(&directory).expect("create a scratch directory");
        directory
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

    /// Lints `files` with `-Wall`, builds them with `testbench`, and returns
    /// what the simulation prints. Each file is named after its module.
    fn run(
        directory: &Path,
        files: &[(String, String)],
        testbench: &str,
    ) -> Result<String, String> {
        for (file, text) in files {
            fs::write(directory.join(file), text).map_err(|error| error.to_string())?;
        }
        fs::write(directory.join("testbench.v"), testbench).map_err(|error| error.to_string())?;
        let names: Vec<&str> = files.iter().map(|(file, _)| file.as_str()).collect();

        let mut lint = vec!["--lint-only", "-Wall"];
        lint.extend(&names);
        verilator(directory, &lint)?;

        let mut build = vec![
            "--binary",
            "--timing",
            "--timescale",
            "1ns/1ns",
            "-Wno-fatal",
            "-j",
            "0",
            "--top-module",
            "wire_testbench",
            "-o",
            "testbench",
            "testbench.v",
        ];
        build.extend(&names);
        verilator(directory, &build)?;

        let output = Command::new(directory.join("obj_dir/testbench"))
            .output()
            .map_err(|error| format!("cannot run the testbench: {error}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            Ok(stdout)
        } else {
            Err(format!(
                "the testbench failed:\n{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            ))
        }
    }

    /// Runs `source` for `cycles` random cycles in the simulator, then
    /// requires the emitted Verilog to produce the same outputs in Verilator.
    fn differential(source: &str, cycles: usize) {
        let design = compile(SourceId::new(0), source).expect("source compiles");
        let top = design.top();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut simulator = Simulator::new(&design);
        let cycles: Vec<Cycle> = (0..cycles)
            .map(|_| {
                let inputs: Vec<Bits> =
                    top.inputs.iter().map(|port| rng.bits(port.width)).collect();
                let outputs = simulator.step(&inputs);
                Cycle { inputs, outputs }
            })
            .collect();

        let directory = scratch_directory();
        let files: Vec<(String, String)> = emit_verilog(&design)
            .into_iter()
            .map(|(name, text)| (format!("{name}.v"), text))
            .collect();
        let result = run(&directory, &files, &testbench(top, &cycles));

        match result {
            Ok(output) if output.lines().any(|line| line == "PASS") => {
                let _ = fs::remove_dir_all(&directory);
            }
            Ok(output) => panic!("{output}\nfiles kept in {}", directory.display()),
            Err(error) => panic!("{error}\nfiles kept in {}", directory.display()),
        }
    }

    #[test]
    fn testbench_drives_inputs_and_checks_outputs() {
        let design = compile(
            SourceId::new(0),
            "module M(a: in u<8>, b: in u<8>) -> (y: out u<9>) { y = a + b; }",
        )
        .unwrap();
        let cycles = [Cycle {
            inputs: vec![Bits::from_u64(0xff, 8), Bits::from_u64(0xff, 8)],
            outputs: vec![Bits::from_u64(0x1fe, 9)],
        }];
        let out = testbench(design.top(), &cycles);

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
    #[ignore = "needs Verilator 5"]
    fn arithmetic_matches_verilator() {
        differential(
            "module Arith(a: in u<8>, b: in u<8>, c: in s<8>, d: in s<8>) -> (
                sum: out u<9>, difference: out s<9>, product: out u<16>, wrapped: out u<8>,
                signed_sum: out s<9>, signed_product: out s<16>,
                less: out bool, signed_less: out bool, at_most: out bool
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
    fn shifts_and_bit_access_match_verilator() {
        differential(
            "module Shifts(x: in u<8>, s: in s<8>, n: in u<4>, m: in u<3>) -> (
                left: out u<8>, right: out u<8>, arithmetic: out s<8>,
                bit: out bool, top: out u<4>, joined: out u<8>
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
    fn wide_values_match_verilator() {
        differential(
            "module Wide(a: in u<64>, b: in u<64>, c: in s<70>, n: in u<7>) -> (
                product: out u<128>, sum: out u<65>, shifted: out s<70>, high: out u<64>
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
    fn index_counters_and_comb_match_verilator() {
        differential(
            "module Ring(step: in Index<10>, en: in bool, clear: in bool) -> (
                count: out Index<10>, wrapped: out bool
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
                we: in bool, waddr: in Index<4>, wdata: in u<8>, raddr: in Index<4>,
                pick: in [u<3>; 5], at: in Index<5>
            ) -> (rdata: out u<8>, picked: out u<3>, all: out [u<8>; 4]) {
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
    fn instance_named_clk_matches_verilator() {
        differential(
            "module Counter(en: in bool) -> (count: out u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }
            #[top]
            module Top(en: in bool) -> (y: out u<4>) {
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
            "module Acc(d: in s<8>, en: in bool) -> (total: out s<12>, big: out bool) {
                reg t: s<12> = 0;
                comb {
                    t.next = t;
                    if en { t.next = t +% (d as s<12>); }
                }
                total = t;
                big = t > 100;
            }
            module Pick(a: in u<8>, b: in u<8>, s: in bool) -> (y: out u<8>) {
                y = if s { a } else { b };
            }
            #[top]
            module Top(a: in u<8>, b: in u<8>, d: in s<8>, en: in bool, s: in bool)
                -> (picked: out u<8>, total: out s<12>, nested: out u<8>) {
                let acc = Acc(d: d, en: en);
                total = acc.total;
                picked = Pick(a, b, s);
                nested = Pick(a: Pick(a, b, s), b: a, s: !s);
            }",
            500,
        );
    }
}
