use std::fmt::Write;

use crate::ir::{BinaryOp, Module, NodeId, NodeKind};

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
        ports.push(format!("input wire {}{}", range(port.width), port.name));
    }

    for output in &module.outputs {
        ports.push(format!(
            "output wire {}{}",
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
            NodeKind::Input(_) | NodeKind::Reg { .. } => continue,
            NodeKind::Const(value) => format!("{}'d{value}", node.width),
            NodeKind::Not(operand) => format!("~{}", name(module, operand)),
            NodeKind::Extend(value) => {
                let pad = node.width - module.node(value).width;
                format!("{{{pad}'d0, {}}}", name(module, value))
            }
            NodeKind::Slice { value, lo } => {
                if node.width == 1 {
                    format!("{}[{lo}]", name(module, value))
                } else {
                    format!("{}[{}:{lo}]", name(module, value), lo + node.width - 1)
                }
            }
            NodeKind::Wire { driver } => name(module, driver),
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
        writeln!(
            out,
            "    assign {} = {};",
            output.name,
            name(module, output.driver)
        )
        .unwrap();
    }

    writeln!(out, "endmodule").unwrap();
    out
}

fn name(module: &Module, id: NodeId) -> String {
    match module.node(id).kind {
        NodeKind::Input(port) => module.inputs[port].name.to_string(),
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
    }
}
