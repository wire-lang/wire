use std::fmt::Write;

use crate::ir::{BinaryOp, Module, NodeId, NodeKind, ShiftKind};

pub fn emit_verilog(module: &Module) -> String {
    let mut out = String::new();

    let has_registers = module
        .nodes
        .iter()
        .any(|node| matches!(node.kind, NodeKind::Reg { .. }));

    let mut ports = Vec::new();

    if has_registers {
        ports.push("input wire clk".to_string());
        ports.push("input wire rst".to_string());
    }

    for port in &module.inputs {
        ports.push(format!(
            "input wire {}{}{}",
            signedness(port.signed),
            range(port.width),
            port.name
        ));
    }

    for output in &module.outputs {
        ports.push(format!(
            "output wire {}{}{}",
            signedness(output.signed),
            range(output.width),
            output.name
        ));
    }

    writeln!(out, "module {} (", module.name).unwrap();
    writeln!(out, "    {}", ports.join(",\n    ")).unwrap();
    writeln!(out, ");").unwrap();

    if module
        .nodes
        .iter()
        .any(|node| matches!(node.kind, NodeKind::Slice { .. }))
    {
        writeln!(out, "    /* verilator lint_off UNUSEDSIGNAL */").unwrap();
    }

    for (index, node) in module.nodes.iter().enumerate() {
        if matches!(node.kind, NodeKind::Reg { .. }) {
            let reg = name(module, NodeId(index as u32));
            writeln!(out, "    reg {}{reg};", range(node.width)).unwrap();
        }
    }

    for &id in &module.order {
        let node = module.node(id);
        let value = match node.kind {
            NodeKind::Input(port) if module.inputs[port].signed => {
                format!("$unsigned({})", module.inputs[port].name)
            }
            NodeKind::Input(_) | NodeKind::Reg { .. } => continue,
            NodeKind::Const(value) => format!("{}'d{value}", node.width),
            NodeKind::Not(operand) => format!("~{}", name(module, operand)),
            NodeKind::Extend { value, signed } => {
                let source = module.node(value).width;
                let pad = node.width - source;
                let operand = name(module, value);
                if signed {
                    let sign = if source == 1 {
                        operand.clone()
                    } else {
                        format!("{operand}[{}]", source - 1)
                    };
                    format!("{{{{{pad}{{{sign}}}}}, {operand}}}")
                } else {
                    format!("{{{pad}'d0, {operand}}}")
                }
            }
            NodeKind::Slice { value, lo } => {
                if node.width == 1 {
                    format!("{}[{lo}]", name(module, value))
                } else {
                    format!("{}[{}:{lo}]", name(module, value), lo + node.width - 1)
                }
            }
            NodeKind::Shift {
                kind,
                value,
                amount,
            } => {
                let value = name(module, value);
                let amount = name(module, amount);
                match kind {
                    ShiftKind::Left => format!("{value} << {amount}"),
                    ShiftKind::RightLogical => format!("{value} >> {amount}"),
                    ShiftKind::RightArithmetic => {
                        format!("$unsigned($signed({value}) >>> {amount})")
                    }
                }
            }
            NodeKind::Concat { high, low } => {
                format!("{{{}, {}}}", name(module, high), name(module, low))
            }
            NodeKind::Wire { driver } => name(module, driver),
            NodeKind::Binary(op @ (BinaryOp::LtS | BinaryOp::LeS), left, right) => format!(
                "$signed({}) {} $signed({})",
                name(module, left),
                operator(op),
                name(module, right)
            ),
            NodeKind::Binary(op, left, right) => format!(
                "{} {} {}",
                name(module, left),
                operator(op),
                name(module, right)
            ),
            NodeKind::Mux {
                select,
                then,
                otherwise,
            } => format!(
                "{} ? {} : {}",
                name(module, select),
                name(module, then),
                name(module, otherwise)
            ),
        };
        writeln!(
            out,
            "    wire {}{} = {value};",
            range(node.width),
            name(module, id)
        )
        .unwrap();
    }

    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Reg { init, next } = node.kind {
            let reg = name(module, NodeId(index as u32));
            writeln!(out, "    always @(posedge clk) begin").unwrap();
            writeln!(out, "        if (rst) {reg} <= {}'d{init};", node.width).unwrap();
            writeln!(out, "        else {reg} <= {};", name(module, next)).unwrap();
            writeln!(out, "    end").unwrap();
        }
    }

    for output in &module.outputs {
        let driver = name(module, output.driver);
        let value = if output.signed {
            format!("$signed({driver})")
        } else {
            driver
        };
        writeln!(out, "    assign {} = {value};", output.name).unwrap();
    }

    writeln!(out, "endmodule").unwrap();
    out
}

fn name(module: &Module, id: NodeId) -> String {
    match module.node(id).kind {
        NodeKind::Input(port) if !module.inputs[port].signed => {
            module.inputs[port].name.to_string()
        }
        _ => format!("n{}", id.0),
    }
}

fn range(width: u32) -> String {
    if width == 1 {
        String::new()
    } else {
        format!("[{}:0] ", width - 1)
    }
}

fn operator(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::And => "&",
        BinaryOp::Or => "|",
        BinaryOp::Xor => "^",
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::LtU | BinaryOp::LtS => "<",
        BinaryOp::LeU | BinaryOp::LeS => "<=",
    }
}

fn signedness(signed: bool) -> &'static str {
    if signed { "signed " } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::compile;
    use crate::source::SourceId;

    fn verilog(source: &str) -> String {
        emit_verilog(&compile(SourceId::new(0), source).unwrap())
    }

    #[test]
    fn sign_extension_replicates_the_top_bit() {
        let out = verilog(
            "module M(a: in s<4>, b: in s<1>, c: in u<4>)
                -> (x: out s<8>, y: out s<4>, z: out u<8>) {
                x = a as s<8>;
                y = b as s<4>;
                z = c as u<8>;
            }",
        );
        // Signed inputs are read through unsigned copies. Inputs come first.
        assert!(out.contains("wire [3:0] n0 = $unsigned(a);"), "{out}");
        assert!(out.contains("wire n1 = $unsigned(b);"), "{out}");
        assert!(out.contains("= {{4{n0[3]}}, n0};"), "{out}");
        assert!(out.contains("= {{3{n1}}, n1};"), "{out}");
        assert!(out.contains("= {4'd0, c};"), "{out}");
    }

    #[test]
    fn only_signed_comparisons_use_signed() {
        let out = verilog(
            "module M(a: in s<4>, b: in s<4>, c: in u<4>, d: in u<4>)
                -> (signed_less: out bool, unsigned_less: out bool, greater: out bool) {
                signed_less = a < b;
                unsigned_less = c < d;
                greater = a > b;
            }",
        );
        assert!(out.contains("= $signed(n0) < $signed(n1);"), "{out}");
        assert!(out.contains("= c < d;"), "{out}");
        assert!(out.contains("= $signed(n1) < $signed(n0);"), "{out}");
    }

    #[test]
    fn signed_ports_convert_explicitly_at_the_boundary() {
        let out = verilog(
            "module M(a: in s<4>, b: in u<4>) -> (y: out s<5>, z: out u<4>) {
                y = a as s<5>;
                z = b;
            }",
        );

        assert!(out.contains("input wire signed [3:0] a,"));
        assert!(out.contains("input wire [3:0] b,"));
        assert!(out.contains("output wire signed [4:0] y,"));
        assert!(out.contains("output wire [3:0] z\n"));

        assert!(out.contains("wire [3:0] n0 = $unsigned(a);"));
        assert!(out.contains("wire [4:0] n4 = {{1{n0[3]}}, n0};"));
        assert!(out.contains("assign y = $signed(n2);"));
        assert!(out.contains("assign z = n3;"));
    }

    #[test]
    fn shifts_and_concatenation() {
        let out = verilog(
            "module M(a: in u<4>, b: in s<4>, n: in u<2>)
                -> (left: out u<4>, right: out u<4>, arithmetic: out s<4>, both: out u<8>) {
                left = a << n;
                right = a >> n;
                arithmetic = b >> n;
                both = a ++ a;
            }",
        );
        assert!(out.contains("= a << n;"), "{out}");
        assert!(out.contains("= a >> n;"), "{out}");
        assert!(out.contains("= $unsigned($signed(n1) >>> n);"), "{out}");
        assert!(out.contains("= {a, a};"), "{out}");
    }

    #[test]
    fn index_ports_are_plain_vectors() {
        let out = verilog(
            "module M(at: in Index<10>) -> (ahead: out Index<10>) {
                ahead = at +% 1;
            }",
        );
        assert!(out.contains("input wire [3:0] at,"), "{out}");
        assert!(out.contains("output wire [3:0] ahead\n"), "{out}");
        assert!(out.contains("= 4'd10;"), "{out}");
    }
}
