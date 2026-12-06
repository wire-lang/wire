use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use num_bigint::{BigInt, BigUint, Sign};

use crate::bits::Bits;
use crate::ir::{
    AssertionKind, BinaryOp, Clocking, Design, Domain, DomainId, Edge, Extern, Init, Memory,
    Module, Node, NodeId, NodeKind, Param, ReadDuringWrite, ReadKind, ReduceOp, Reset, ResetKind,
    ResetPolarity, ShiftKind, Signal, loop_suffix,
};
use crate::lexer::Symbol;

/// The first line of every module's text. Other tools reject or warn about
/// a design in which only some modules have a time scale. The modules have
/// no delays, and a precision of 1 ns refines no design that has 1 ns or
/// finer.
pub const TIMESCALE: &str = "`timescale 1ns / 1ns";

/// One Verilog module per emitted module, with its name: each module the
/// top module reaches through instances, other than extern modules. A
/// module comes after every module it instantiates. Each text starts with
/// `TIMESCALE`.
pub fn emit_verilog(design: &Design) -> Vec<(Symbol, String)> {
    emit(design).0
}

/// The names of a module's nodes and instances in its Verilog, as
/// identifiers: an escaped one is `\name ` with its terminating space.
pub struct SignalNames {
    pub nodes: Vec<String>,
    pub instances: Vec<String>,
}

/// The names in the Verilog of each emitted module of `design`, by module
/// id, or `None` for a module that is not emitted.
pub fn signal_names(design: &Design) -> Vec<Option<SignalNames>> {
    emit(design).1
}

/// The emitted modules, and the names in each, by module id.
fn emit(design: &Design) -> (Vec<(Symbol, String)>, Vec<Option<SignalNames>>) {
    let mut emitted = vec![false; design.modules.len()];
    let mut stack = vec![design.top];
    while let Some(id) = stack.pop() {
        let module = design.module(id);
        if module.as_extern().is_none() && !std::mem::replace(&mut emitted[id.0 as usize], true) {
            stack.extend(module.instances.iter().map(|instance| instance.module));
        }
    }
    // The pinned names of each module's instances, which nothing inside the
    // module may take.
    let mut reserved: Vec<HashSet<String>> = vec![HashSet::new(); design.modules.len()];
    for module in &design.modules {
        for instance in module.instances.iter().filter(|instance| instance.pinned) {
            let name = instance
                .name
                .as_ref()
                .expect("a pinned instance has a name");
            reserved[instance.module.0 as usize].insert(name.to_string());
        }
    }
    let asynchronous = design
        .modules
        .iter()
        .enumerate()
        .any(|(index, module)| emitted[index] && async_block(design, module));
    // The names each emitted module declares, which its instances avoid.
    let mut declared: Vec<HashSet<String>> = vec![HashSet::new(); design.modules.len()];
    let mut modules = Vec::new();
    let mut signals: Vec<Option<SignalNames>> = (0..design.modules.len()).map(|_| None).collect();
    for (index, module) in design.modules.iter().enumerate() {
        if let Some(definition) = module.as_extern() {
            declared[index] = extern_names(module, definition);
        } else if emitted[index] {
            let (text, names, signal) =
                emit_module(design, module, &declared, &reserved[index], asynchronous);
            declared[index] = names;
            signals[index] = Some(signal);
            modules.push((module.name.clone(), text));
        }
    }
    (modules, signals)
}

/// The names an extern module declares: its ports, by external name.
fn extern_names(module: &Module, definition: &Extern) -> HashSet<String> {
    module
        .inputs
        .iter()
        .map(|port| port.name.to_string())
        .chain(module.outputs.iter().map(|output| output.name.to_string()))
        .chain(module.inouts.iter().map(|inout| inout.name.to_string()))
        .chain(definition.clocks.iter().map(|clock| clock.name.to_string()))
        .collect()
}

/// The name of a domain's clock or reset.
fn clocking_name(design: &Design, clocking: Clocking) -> &Symbol {
    let domain = design.domain(clocking.domain);
    match clocking.signal {
        Signal::Clock => &domain.clock,
        Signal::Reset => &domain.reset.as_ref().expect("a domain with a reset").name,
    }
}

/// The domains whose clock `module` needs, ascending.
fn clocked(module: &Module) -> impl Iterator<Item = DomainId> + '_ {
    module
        .needs
        .iter()
        .filter(|clocking| clocking.signal == Signal::Clock)
        .map(|clocking| clocking.domain)
}

/// Whether an `always` block of `module` has an async reset in its
/// sensitivity list: a domain's or a register's own. An extern instance
/// with an async reset input counts as one, since its blocks are not visible.
fn async_block(design: &Design, module: &Module) -> bool {
    let async_reset = |domain| {
        design
            .domain(domain)
            .reset
            .as_ref()
            .is_some_and(|reset| reset.kind == ResetKind::Async)
    };
    let literals = literals(module);
    let printing = Printing::new(module, &literals);
    let registers = module
        .nodes
        .iter()
        .enumerate()
        .any(|(index, node)| match node.kind {
            NodeKind::Reg {
                domain,
                init: Some(_),
                reset,
                ..
            } if printing.emitted(NodeId(index as u32)) => match own_reset(module, reset) {
                OwnReset::Node(_) => true,
                OwnReset::None => async_reset(domain),
                OwnReset::Constant(_) => false,
            },
            _ => false,
        });
    let externs = module
        .instances
        .iter()
        .filter_map(|instance| design.module(instance.module).as_extern())
        .flat_map(|definition| &definition.clocks)
        .any(|port| {
            !port.output
                && port.clocking.signal == Signal::Reset
                && async_reset(port.clocking.domain)
        });
    registers || externs
}

/// The text of `module`, every name it declares, and the names of its
/// nodes and instances. `declarations` holds the names of the modules
/// before it in the design, and `reserved` the pinned names of the
/// module's instances, which no name inside it takes. `asynchronous` says
/// whether the design has an async reset in a sensitivity list.
fn emit_module(
    design: &Design,
    module: &Module,
    declarations: &[HashSet<String>],
    reserved: &HashSet<String>,
    asynchronous: bool,
) -> (String, HashSet<String>, SignalNames) {
    let mut out = String::new();

    let mut taken: HashSet<String> = module
        .inputs
        .iter()
        .map(|port| port.name.to_string())
        .chain(module.outputs.iter().map(|output| output.name.to_string()))
        .chain(module.inouts.iter().map(|inout| inout.name.to_string()))
        .chain(reserved.iter().cloned())
        .collect();

    // The clocks and resets it needs are ports, or wires for those it sources.
    for &clocking in &module.needs {
        taken.insert(clocking_name(design, clocking).to_string());
    }

    let inside = |index: usize| &declarations[module.instances[index].module.0 as usize];
    let (names, instance_names, memory_names) = node_names(module, &mut taken, &inside);
    let name = |id: NodeId| names[id.0 as usize].as_str();

    // Constants and poison print in place, except where a select needs a
    // name. Aliases print as their drivers, and named wires and outputs take
    // the temporaries that feed them.
    let literals = literals(module);
    let printing = Printing::new(module, &literals);
    let bases = select_bases(module, &literals, &printing);

    // What a select prints as its base, and what any other reader prints.
    let base = |id: NodeId| name(printing.shown(id));
    let text = |id: NodeId| match &literals[printing.canon[id.0 as usize].0 as usize] {
        Some(literal) => literal.as_str(),
        None => base(id),
    };

    let (read, unused) = reads(module, &literals, &printing);

    // A constant shift amount that fits a Verilog integer is a plain number.
    let shift_amount = |id: NodeId| match module.node(printing.canon[id.0 as usize]).kind {
        NodeKind::Const(constant) => {
            let value = module.constant(constant).to_biguint();
            match value < BigUint::from(1u32 << 31) {
                true => Cow::Owned(value.to_string()),
                false => Cow::Borrowed(text(id)),
            }
        }
        _ => Cow::Borrowed(text(id)),
    };

    // The register holding the address of each sync read with `new`.
    let mut registered: HashMap<NodeId, String> = HashMap::new();
    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::MemRead {
            memory,
            kind: ReadKind::Sync(ReadDuringWrite::New),
            ..
        } = node.kind
            && declared(module.memory(memory))
            && printing.emitted(NodeId(index as u32))
        {
            registered.insert(
                NodeId(index as u32),
                fresh(&mut taken, format!("_t{index}_address")),
            );
        }
    }

    // The conversion wires at the signed ports of instances, claimed by
    // instance and then by port, inputs first. Inputs are keyed by instance
    // and port, outputs by their node. An unread output is not connected, so
    // it has none.
    let mut signed_inputs: HashMap<(usize, usize), String> = HashMap::new();
    let mut signed_outputs: HashMap<NodeId, String> = HashMap::new();
    for (index, instance) in module.instances.iter().enumerate() {
        let submodule = design.module(instance.module);
        let instance_name = unescaped(&instance_names[index]);
        let mut conversion = |port: &Symbol| {
            let unique = fresh(&mut taken, format!("{instance_name}_{port}"));
            ident(&Symbol::from(unique.as_str())).into_owned()
        };
        for (port, input) in submodule.inputs.iter().enumerate() {
            if input.signed {
                signed_inputs.insert((index, port), conversion(&input.name));
            }
        }
        for (port, &id) in submodule.outputs.iter().zip(&instance.outputs) {
            if port.signed && read[id.0 as usize] {
                signed_outputs.insert(id, conversion(&port.name));
            }
        }
    }

    // A signed input is read whole by its conversion wire.
    let mut unread_inputs = vec![false; module.inputs.len()];
    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Input(port) = node.kind {
            unread_inputs[port] = match module.inputs[port].signed {
                true => !printing.emitted(NodeId(index as u32)),
                false => unused[index],
            };
        }
    }

    // A domain's clock is read by its emitted registers, the emitted
    // memories it writes or reads, its assertions and the instances with a
    // port for it. Its reset is read by the emitted registers it loads, its
    // assertions and the instances with a port for it.
    let clocking_read = |clocking: Clocking| {
        let id = clocking.domain;
        let registers = module.nodes.iter().enumerate().any(|(index, node)| {
            printing.emitted(NodeId(index as u32))
                && match node.kind {
                    NodeKind::Reg {
                        domain,
                        init,
                        reset,
                        ..
                    } if domain == id => match clocking.signal {
                        Signal::Clock => true,
                        Signal::Reset => init.is_some() && reset.is_none(),
                    },
                    NodeKind::MemRead {
                        memory,
                        kind: ReadKind::Sync(_),
                        ..
                    } => {
                        let memory = module.memory(memory);
                        clocking.signal == Signal::Clock && memory.domain == id && declared(memory)
                    }
                    _ => false,
                }
        });
        let writes = clocking.signal == Signal::Clock
            && module.memories.iter().enumerate().any(|(index, memory)| {
                printing.memories[index] && memory.domain == id && !memory.writes.is_empty()
            });
        registers
            || writes
            || module
                .assertions
                .iter()
                .any(|assertion| assertion.domain == id)
            || module.instances.iter().any(|instance| {
                design
                    .module(instance.module)
                    .clock_ports()
                    .any(|port| port == clocking)
            })
    };
    let unread = |clocking: Clocking| !clocking_read(clocking);

    // Each port's declaration, whether nothing reads it, and its name.
    let mut ports: Vec<(String, bool, &Symbol)> = Vec::new();

    for clocking in module.clock_ports() {
        let name = clocking_name(design, clocking);
        let declaration = format!("input wire {}", ident(name));
        ports.push((declaration, unread(clocking), name));
    }

    for (port, &unread) in module.inputs.iter().zip(&unread_inputs) {
        let declaration = format!(
            "input wire {}{}{}",
            signedness(port.signed),
            range(port.width),
            ident(&port.name)
        );
        ports.push((declaration, unread, &port.name));
    }

    for output in &module.outputs {
        let declaration = format!(
            "output wire {}{}{}",
            signedness(output.signed),
            range(output.width),
            ident(&output.name)
        );
        ports.push((declaration, false, &output.name));
    }

    for inout in &module.inouts {
        let declaration = format!("inout wire {}{}", range(inout.width), ident(&inout.name));
        ports.push((declaration, false, &inout.name));
    }

    writeln!(out, "{TIMESCALE}").unwrap();
    writeln!(out, "module {} (", ident(&module.name).trim_end()).unwrap();
    for (index, (port, unread, name)) in ports.iter().enumerate() {
        // An escaped name's terminating space is redundant before a line break.
        let line = if index + 1 == ports.len() {
            port.trim_end().to_string()
        } else {
            format!("{port},")
        };
        // Verilator reserves these names in the C++ model of a top module.
        let reserved = VERILATOR_RESERVED.binary_search(&name.as_str()).is_ok();
        if reserved {
            writeln!(out, "    /* verilator lint_off SYMRSVDWORD */").unwrap();
        }
        declare(&mut out, *unread, &line);
        if reserved {
            writeln!(out, "    /* verilator lint_on SYMRSVDWORD */").unwrap();
        }
    }
    writeln!(out, ");").unwrap();

    // Verilator reports a signal that is both an async reset and data
    // wherever inlining leaves it.
    if asynchronous {
        writeln!(out, "    /* verilator lint_off SYNCASYNCNET */").unwrap();
    }

    // Verilator reports orderings it proves constant.
    let ordering = module.nodes.iter().enumerate().any(|(index, node)| {
        printing.emitted(NodeId(index as u32))
            && matches!(
                node.kind,
                NodeKind::Binary(
                    BinaryOp::LtU | BinaryOp::LeU | BinaryOp::LtS | BinaryOp::LeS,
                    ..
                )
            )
    });
    if ordering {
        writeln!(out, "    /* verilator lint_off CMPCONST */").unwrap();
        writeln!(out, "    /* verilator lint_off UNSIGNED */").unwrap();
    }

    // The clocks and resets the module sources or drives and needs.
    for &clocking in &module.needs {
        let driven = clocking.signal == Signal::Reset && module.driver(clocking.domain).is_some();
        if driven
            || module
                .sources
                .iter()
                .any(|source| source.clocking == clocking)
        {
            let declaration = format!("wire {};", ident(clocking_name(design, clocking)));
            declare(&mut out, unread(clocking), &declaration);
        }
    }

    for (index, memory) in module.memories.iter().enumerate() {
        if !printing.memories[index] {
            continue;
        }
        let memory_name = memory_names[index].as_str();
        writeln!(
            out,
            "    reg {}{memory_name} [0:{}];",
            range(memory.width),
            memory.depth - 1
        )
        .unwrap();
        if !memory.init.is_empty() {
            writeln!(out, "    initial begin").unwrap();
            for (word, bits) in memory.init.iter().enumerate() {
                writeln!(
                    out,
                    "        {memory_name}[{word}] = {};",
                    constant_literal(bits)
                )
                .unwrap();
            }
            writeln!(out, "    end").unwrap();
        }
    }

    for (index, node) in module.nodes.iter().enumerate() {
        let id = NodeId(index as u32);
        if let NodeKind::MemRead {
            memory,
            address,
            kind: ReadKind::Sync(policy),
        } = node.kind
            && declared(module.memory(memory))
            && printing.emitted(id)
        {
            match policy {
                ReadDuringWrite::Old => {
                    let declaration = format!("reg {}{};", range(node.width), name(id));
                    declare(&mut out, unused[index], &declaration);
                }
                ReadDuringWrite::New => {
                    let width = module.node(address).width;
                    writeln!(out, "    reg {}{};", range(width), registered[&id]).unwrap();
                }
            }
        }
    }

    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Reg {
            domain,
            init,
            reset,
            ..
        } = node.kind
            && printing.emitted(NodeId(index as u32))
        {
            let reg = name(NodeId(index as u32));
            declare(
                &mut out,
                unused[index],
                &format!("reg {}{reg};", range(node.width)),
            );
            // A register always in reset starts in it.
            let held = own_reset(module, reset) == OwnReset::Constant(true);
            if let Some(init) = init
                && (design.domain(domain).init == Init::Defined || held)
            {
                writeln!(
                    out,
                    "    initial {} = {};",
                    reg.trim_end(),
                    constant_literal(module.constant(init))
                )
                .unwrap();
            }
        }
    }

    // The operator of a node that is declared with one, over its operands.
    let expression = |id: NodeId| {
        let node = module.node(id);
        match node.kind {
            NodeKind::MemRead {
                memory, address, ..
            } => {
                let address = registered.get(&id).map_or(text(address), String::as_str);
                // An escaped name keeps its terminating space before `[`.
                format!("{}[{address}]", memory_names[memory.0 as usize])
            }
            NodeKind::Not(operand) => format!("~{}", text(operand)),
            NodeKind::Extend { value, signed } => {
                let source = module.node(value).width;
                let pad = node.width - source;
                let operand = match signed && source > 1 {
                    true => base(value),
                    false => text(value),
                };
                if signed {
                    let sign = if source == 1 {
                        operand.to_string()
                    } else {
                        format!("{operand}[{}]", source - 1)
                    };
                    format!("{{{{{pad}{{{sign}}}}}, {operand}}}")
                } else {
                    let zero = constant_literal(&Bits::zero(pad));
                    format!("{{{zero}, {operand}}}")
                }
            }
            NodeKind::Slice { value, lo } => {
                if node.width == 1 {
                    format!("{}[{lo}]", base(value))
                } else {
                    format!("{}[{}:{lo}]", base(value), lo + node.width - 1)
                }
            }
            NodeKind::Shift {
                kind,
                value,
                amount,
            } => {
                // An escaped name keeps its terminating space before `)`.
                let (value, amount) = (text(value), shift_amount(amount));
                let bare = value.trim_end();
                match kind {
                    ShiftKind::Left => format!("{bare} << {amount}"),
                    ShiftKind::RightLogical => format!("{bare} >> {amount}"),
                    ShiftKind::RightArithmetic => {
                        format!("$unsigned($signed({value}) >>> {amount})")
                    }
                }
            }
            NodeKind::Concat { high, low } => {
                format!("{{{}, {}}}", text(high), text(low))
            }
            NodeKind::Reverse(value) if node.width == 1 => text(value).to_string(),
            NodeKind::Reverse(value) => {
                let bits: Vec<String> = (0..node.width)
                    .map(|index| format!("{}[{index}]", base(value)))
                    .collect();
                format!("{{{}}}", bits.join(", "))
            }
            NodeKind::Binary(op @ (BinaryOp::LtS | BinaryOp::LeS), left, right) => format!(
                "$signed({}) {} $signed({})",
                text(left),
                operator(op),
                text(right)
            ),
            NodeKind::Binary(op @ (BinaryOp::DivS | BinaryOp::RemS), left, right) => format!(
                "$unsigned($signed({}) {} $signed({}))",
                text(left),
                operator(op),
                text(right)
            ),
            NodeKind::Reduce(op, value) => {
                let op = match op {
                    ReduceOp::And => "&",
                    ReduceOp::Or => "|",
                    ReduceOp::Xor => "^",
                };
                format!("{op}{}", text(value))
            }
            NodeKind::Binary(op, left, right) => {
                format!("{} {} {}", text(left).trim_end(), operator(op), text(right))
            }
            NodeKind::Mux {
                select,
                then,
                otherwise,
            } => format!(
                "{} ? {} : {}",
                text(select).trim_end(),
                text(then).trim_end(),
                text(otherwise)
            ),
            NodeKind::Input(_)
            | NodeKind::Const(_)
            | NodeKind::Poison
            | NodeKind::Wire { .. }
            | NodeKind::Reg { .. }
            | NodeKind::InstanceOutput { .. } => unreachable!("not an operator"),
        }
    };

    for &id in &module.order {
        let index = id.0 as usize;
        let node = module.node(id);
        // An alias or a duplicate prints as another node, and a node that
        // nothing reads is not emitted.
        if !printing.emitted(id) {
            continue;
        }
        let value = match node.kind {
            NodeKind::Input(port) if module.inputs[port].signed => {
                format!("$unsigned({})", ident(&module.inputs[port].name))
            }
            NodeKind::Input(_) | NodeKind::Reg { .. } => continue,
            _ if literals[index].is_some() => match bases[index] {
                true => text(id).to_string(),
                false => continue,
            },
            NodeKind::MemRead {
                kind: ReadKind::Sync(ReadDuringWrite::Old),
                ..
            } => continue,
            // A named wire that takes a temporary is declared in its place.
            NodeKind::Wire { .. } if printing.took[index].is_some() => continue,
            NodeKind::Wire { driver } => text(driver).to_string(),
            NodeKind::InstanceOutput { .. } if !read[index] => continue,
            NodeKind::InstanceOutput { .. } => match signed_outputs.get(&id) {
                Some(signed) => {
                    writeln!(out, "    wire signed {}{signed};", range(node.width)).unwrap();
                    format!("$unsigned({signed})")
                }
                None => {
                    let declaration = format!("wire {}{};", range(node.width), name(id));
                    declare(&mut out, unused[index], &declaration);
                    continue;
                }
            },
            // An output that takes a temporary prints its operator.
            _ if printing.assigned[index].is_some() => continue,
            _ => expression(id),
        };
        let declared = printing.shown(id);
        let declaration = format!(
            "wire {}{} = {value};",
            range(node.width),
            name(declared).trim_end()
        );
        declare(&mut out, unused[declared.0 as usize], &declaration);
    }

    // Per domain, one `always` block for the registers its reset loads, one
    // per own reset for the registers it loads, and one for every other
    // register of the domain.
    for id in clocked(module) {
        let domain = design.domain(id);
        // The assignments each reset register gets in reset and out of it.
        let mut resets = Vec::new();
        let mut updates = Vec::new();
        // The same for each own reset, in node order.
        let mut owned: Vec<(NodeId, Vec<String>, Vec<String>)> = Vec::new();
        // Registers that load `.next` at every edge, or their reset value
        // if they are always in reset.
        let mut free = Vec::new();

        for (index, node) in module.nodes.iter().enumerate() {
            let NodeKind::Reg {
                domain: owner,
                init,
                next,
                reset,
            } = node.kind
            else {
                continue;
            };
            if owner != id || !printing.emitted(NodeId(index as u32)) {
                continue;
            }

            let reg = name(NodeId(index as u32)).trim_end();
            let update = format!("{reg} <= {};", text(next));
            let Some(init) = init else {
                free.push(update);
                continue;
            };
            let load = format!("{reg} <= {};", constant_literal(module.constant(init)));
            match own_reset(module, reset) {
                OwnReset::None if domain.reset.is_some() => {
                    resets.push(load);
                    updates.push(update);
                }
                OwnReset::None | OwnReset::Constant(false) => free.push(update),
                OwnReset::Constant(true) => free.push(load),
                OwnReset::Node(reset) => {
                    match owned.iter_mut().find(|(other, ..)| *other == reset) {
                        Some((_, loads, nexts)) => {
                            loads.push(load);
                            nexts.push(update);
                        }
                        None => owned.push((reset, vec![load], vec![update])),
                    }
                }
            }
        }

        if let Some(reset) = &domain.reset
            && !updates.is_empty()
        {
            let condition = asserted(reset);
            reset_block(&mut out, &events(domain), &condition, &resets, &updates);
        }

        for (reset, loads, nexts) in &owned {
            let reset = text(*reset);
            let events = format!("{} or posedge {reset}", clock_event(domain).trim_end());
            reset_block(&mut out, &events, reset, loads, nexts);
        }

        if !free.is_empty() {
            writeln!(out, "    always @({}) begin", clock_event(domain)).unwrap();
            for line in &free {
                writeln!(out, "        {line}").unwrap();
            }
            writeln!(out, "    end").unwrap();
        }
    }

    // Per memory, one `always` block for its write ports and sync reads.
    for (index, memory) in module.memories.iter().enumerate() {
        if !printing.memories[index] {
            continue;
        }
        let memory_name = memory_names[index].as_str();
        let mut lines = Vec::new();
        for port in &memory.writes {
            let write = format!(
                "{memory_name}[{}] <= {};",
                text(port.address),
                text(port.data)
            );
            lines.push(format!("if ({}) {write}", text(port.enable)));
        }
        for (id, node) in module.nodes.iter().enumerate() {
            let id = NodeId(id as u32);
            match node.kind {
                NodeKind::MemRead {
                    memory,
                    address,
                    kind: ReadKind::Sync(policy),
                } if memory.0 as usize == index && printing.emitted(id) => {
                    lines.push(match policy {
                        ReadDuringWrite::Old => format!(
                            "{} <= {memory_name}[{}];",
                            name(id).trim_end(),
                            text(address)
                        ),
                        ReadDuringWrite::New => {
                            format!("{} <= {};", registered[&id], text(address))
                        }
                    })
                }
                _ => {}
            }
        }
        if lines.is_empty() {
            continue;
        }
        let domain = design.domain(memory.domain);
        writeln!(out, "    always @({}) begin", clock_event(domain)).unwrap();
        for line in &lines {
            writeln!(out, "        {line}").unwrap();
        }
        writeln!(out, "    end").unwrap();
    }

    for (index, instance) in module.instances.iter().enumerate() {
        let submodule = design.module(instance.module);
        let mut connections = Vec::new();
        let mut unconnected = false;

        match submodule.as_extern() {
            Some(definition) => {
                for clock in &definition.clocks {
                    let net = match clock.output && !module.needs.contains(&clock.clocking) {
                        true => {
                            unconnected = true;
                            String::new()
                        }
                        false => ident(clocking_name(design, clock.clocking)).into_owned(),
                    };
                    connections.push(format!(".{}({net})", ident(&clock.name)));
                }
            }
            None => {
                for clocking in submodule.clock_ports() {
                    let name = ident(clocking_name(design, clocking));
                    connections.push(format!(".{name}({name})"));
                }
            }
        }

        let mut conversions = Vec::new();
        for (port, (input, &value)) in submodule.inputs.iter().zip(&instance.inputs).enumerate() {
            let net = match signed_inputs.get(&(index, port)) {
                Some(signed) => {
                    conversions.push(format!(
                        "wire signed {}{} = $signed({});",
                        range(input.width),
                        signed.trim_end(),
                        text(value)
                    ));
                    signed.as_str()
                }
                None => text(value),
            };
            connections.push(format!(".{}({net})", ident(&input.name)));
        }

        for (port, &node) in submodule.outputs.iter().zip(&instance.outputs) {
            let reset = Clocking::new(port.domain, Signal::Reset);
            let net = if port.reset && module.needs.contains(&reset) {
                ident(clocking_name(design, reset))
            } else if !port.reset && read[node.0 as usize] {
                Cow::Borrowed(signed_outputs.get(&node).map_or(name(node), String::as_str))
            } else {
                unconnected = true;
                Cow::Borrowed("")
            };
            connections.push(format!(".{}({net})", ident(&port.name)));
        }

        for (port, &inout) in submodule.inouts.iter().zip(&instance.inouts) {
            let net = ident(&module.inouts[inout].name);
            connections.push(format!(".{}({net})", ident(&port.name)));
        }

        let (instantiated, params) = match submodule.as_extern() {
            Some(definition) if !definition.params.is_empty() => {
                let params: Vec<String> = definition
                    .params
                    .iter()
                    .map(|(name, value)| format!(".{}({})", ident(name), param_literal(value)))
                    .collect();
                (&definition.name, format!(" #({})", params.join(", ")))
            }
            Some(definition) => (&definition.name, String::new()),
            None => (&submodule.name, String::new()),
        };
        let line = format!(
            "    {}{params} {} ({});",
            ident(instantiated).trim_end(),
            instance_names[index].trim_end(),
            connections.join(", ")
        );
        for conversion in &conversions {
            writeln!(out, "    {conversion}").unwrap();
        }
        if unconnected {
            writeln!(out, "    /* verilator lint_off PINCONNECTEMPTY */").unwrap();
            writeln!(out, "{line}").unwrap();
            writeln!(out, "    /* verilator lint_on PINCONNECTEMPTY */").unwrap();
        } else {
            writeln!(out, "{line}").unwrap();
        }
    }

    emit_assertions(&mut out, design, module, &text, &mut taken);

    for (index, output) in module.outputs.iter().enumerate() {
        let driver = output.node();
        let canon = printing.canon[driver.0 as usize];
        let value = if printing.assigned[canon.0 as usize] == Some(index) {
            expression(canon)
        } else if output.signed {
            format!("$signed({})", text(driver))
        } else {
            text(driver).to_string()
        };
        writeln!(
            out,
            "    assign {} = {value};",
            ident(&output.name).trim_end()
        )
        .unwrap();
    }

    if ordering {
        writeln!(out, "    /* verilator lint_on UNSIGNED */").unwrap();
        writeln!(out, "    /* verilator lint_on CMPCONST */").unwrap();
    }
    if asynchronous {
        writeln!(out, "    /* verilator lint_on SYNCASYNCNET */").unwrap();
    }
    writeln!(out, "endmodule").unwrap();
    let signals = SignalNames {
        nodes: names,
        instances: instance_names,
    };
    (out, taken, signals)
}

/// Verilog names of nodes, instances and memories: pinned names first, then
/// written names, then loop-suffixed ones, then generated ones, then
/// numbered duplicates. Instance `i` also avoids the names `inside(i)` its
/// module declares.
fn node_names<'d>(
    module: &Module,
    taken: &mut HashSet<String>,
    inside: &dyn Fn(usize) -> &'d HashSet<String>,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut names: Vec<Option<String>> = vec![None; module.nodes.len()];
    let mut instances: Vec<Option<String>> = vec![None; module.instances.len()];
    let mut memories: Vec<Option<String>> = vec![None; module.memories.len()];
    let mut duplicates = Vec::new();
    let mut duplicate_instances = Vec::new();
    let mut duplicate_memories = Vec::new();

    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Input(port) = node.kind
            && !module.inputs[port].signed
        {
            names[index] = Some(ident(&module.inputs[port].name).into_owned());
        }
    }

    // Elaboration has checked that pinned names are free.
    let mut pin = |name: &Option<Symbol>| {
        let name = name.as_ref().expect("a pinned name");
        taken.insert(name.to_string());
        Some(ident(name).into_owned())
    };
    for (index, node) in module.nodes.iter().enumerate() {
        if node.pinned {
            names[index] = pin(&node.name);
        }
    }
    for (index, instance) in module.instances.iter().enumerate() {
        if instance.pinned {
            instances[index] = pin(&instance.name);
        }
    }
    for (index, memory) in module.memories.iter().enumerate() {
        if memory.pinned {
            memories[index] = pin(&Some(memory.name.clone()));
        }
    }

    // The names of written nodes, or of generated ones if `generated`.
    let nodes = |generated: bool| {
        module.nodes.iter().map(
            move |node| match node.generated == generated && !node.pinned {
                true => (&node.name, node.iteration.as_slice()),
                false => (&None, &[][..]),
            },
        )
    };
    let named = module
        .instances
        .iter()
        .map(|instance| match instance.pinned {
            true => (&None, &[][..]),
            false => (&instance.name, instance.iteration.as_slice()),
        });
    let memory_names: Vec<Option<Symbol>> = module
        .memories
        .iter()
        .map(|memory| (!memory.pinned).then(|| memory.name.clone()))
        .collect();
    let stored = module
        .memories
        .iter()
        .zip(&memory_names)
        .map(|(memory, name)| (name, memory.iteration.as_slice()));
    let nowhere = |_: usize, _: &str| false;
    let in_instance = |index: usize, name: &str| inside(index).contains(name);
    for suffixed in [false, true] {
        let mut claim = Claim {
            suffixed,
            taken: &mut *taken,
            avoid: &nowhere,
        };
        claim.names(nodes(false), &mut names, &mut duplicates);
        claim.avoid = &in_instance;
        claim.names(named.clone(), &mut instances, &mut duplicate_instances);
        claim.avoid = &nowhere;
        claim.names(stored.clone(), &mut memories, &mut duplicate_memories);
    }

    for suffixed in [false, true] {
        let mut claim = Claim {
            suffixed,
            taken: &mut *taken,
            avoid: &nowhere,
        };
        claim.names(nodes(true), &mut names, &mut duplicates);
    }

    for (index, source) in duplicates {
        let unique = Symbol::from(fresh(taken, source).as_str());
        names[index] = Some(ident(&unique).into_owned());
    }

    for (index, source) in duplicate_instances {
        let unique = fresh_avoiding(taken, source, inside(index));
        instances[index] = Some(ident(&Symbol::from(unique.as_str())).into_owned());
    }

    for (index, source) in duplicate_memories {
        let unique = Symbol::from(fresh(taken, source).as_str());
        memories[index] = Some(ident(&unique).into_owned());
    }

    let names = names
        .into_iter()
        .enumerate()
        .map(|(index, name)| name.unwrap_or_else(|| fresh(taken, format!("_t{index}"))))
        .collect();
    let instances = instances
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            name.unwrap_or_else(|| fresh_avoiding(taken, format!("_i{index}"), inside(index)))
        })
        .collect();
    let memories = memories
        .into_iter()
        .map(|name| name.expect("every memory has a source name"))
        .collect();
    (names, instances, memories)
}

/// Claims source names: those of entries inside loops if `suffixed`, else
/// outside them. A name already taken, or one `avoid` rejects for its
/// entry's index, goes to the duplicates instead.
struct Claim<'c> {
    suffixed: bool,
    taken: &'c mut HashSet<String>,
    avoid: &'c dyn Fn(usize, &str) -> bool,
}

impl Claim<'_> {
    fn names<'m>(
        &mut self,
        entries: impl Iterator<Item = (&'m Option<Symbol>, &'m [BigInt])>,
        names: &mut [Option<String>],
        duplicates: &mut Vec<(usize, String)>,
    ) {
        for (index, (name, iteration)) in entries.enumerate() {
            let Some(source) = name else {
                continue;
            };
            if iteration.is_empty() == self.suffixed {
                continue;
            }
            let name = format!("{source}{}", loop_suffix(iteration));
            if !(self.avoid)(index, &name) && self.taken.insert(name.clone()) {
                names[index] = Some(ident(&Symbol::from(name.as_str())).into_owned());
            } else {
                duplicates.push((index, name));
            }
        }
    }
}

/// Whether a memory is declared: one without write ports or contents holds
/// only poison, so its reads are `x`.
fn declared(memory: &Memory) -> bool {
    !memory.writes.is_empty() || !memory.init.is_empty()
}

/// `1'b0` or `1'b1` for one bit, `W'dV` in decimal for a value below 10,
/// and `W'hV` in lowercase hex for any other.
fn constant_literal(bits: &Bits) -> String {
    let value = bits.to_biguint();
    if bits.width() == 1 {
        format!("1'b{value}")
    } else if value < BigUint::from(10u8) {
        format!("{}'d{value}", bits.width())
    } else {
        format!("{}'h{value:x}", bits.width())
    }
}

/// `W'dV`, as an extern module's parameter prints a constant.
fn decimal_literal(bits: &Bits) -> String {
    format!("{}'d{}", bits.width(), bits.to_biguint())
}

/// An extern module's parameter value. An integer that fits in 32-bit two's
/// complement is decimal, any other a sized literal.
fn param_literal(param: &Param) -> String {
    match param {
        Param::Int(value) if i32::try_from(value).is_ok() => value.to_string(),
        Param::Int(value) => match value.sign() {
            Sign::Minus => {
                let magnitude = value.magnitude();
                format!("-{}'sd{magnitude}", magnitude.bits() + 1)
            }
            _ => format!("{}'d{value}", value.bits()),
        },
        Param::Bool(value) => format!("1'b{}", u8::from(*value)),
        Param::Str(text) => param_string(text),
        Param::Constant {
            bits,
            signed: false,
        } => decimal_literal(bits),
        Param::Constant { bits, signed: true } => {
            let value = bits.to_bigint(true);
            match value.sign() {
                Sign::Minus => format!("-{}'sd{}", bits.width(), value.magnitude()),
                _ => format!("{}'sd{value}", bits.width()),
            }
        }
    }
}

/// `text` as a Verilog string literal for a parameter, with `\`, `"` and every byte
/// outside printable ASCII escaped.
fn param_string(text: &str) -> String {
    let mut literal = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'\\' => literal.push_str("\\\\"),
            b'"' => literal.push_str("\\\""),
            b'\n' => literal.push_str("\\n"),
            b'\t' => literal.push_str("\\t"),
            b' '..=b'~' => literal.push(byte as char),
            _ => write!(literal, "\\{byte:03o}").unwrap(),
        }
    }
    literal.push('"');
    literal
}

/// Per domain with assertions, an `always` block that checks them where
/// they run while the domain's reset is deasserted, outside synthesis.
/// Each cover reports its first hit once.
fn emit_assertions<'n>(
    out: &mut String,
    design: &Design,
    module: &Module,
    name: &impl Fn(NodeId) -> &'n str,
    taken: &mut HashSet<String>,
) {
    if module.assertions.is_empty() {
        return;
    }
    writeln!(out, "`ifndef SYNTHESIS").unwrap();

    let covers: Vec<usize> = (0..module.assertions.len())
        .filter(|&index| module.assertions[index].kind == AssertionKind::Cover)
        .collect();
    let mut flags = HashMap::new();
    for &index in &covers {
        let flag = fresh(taken, format!("_cover{}", flags.len()));
        writeln!(out, "    reg {flag};").unwrap();
        writeln!(out, "    initial {flag} = 1'b0;").unwrap();
        flags.insert(index, flag);
    }

    for id in clocked(module) {
        let assertions = module
            .assertions
            .iter()
            .enumerate()
            .filter(|(_, assertion)| assertion.domain == id);
        let mut lines = Vec::new();
        for (index, assertion) in assertions {
            // An escaped name keeps its terminating space before `&&` and `)`.
            let mut terms: Vec<String> = assertion
                .path
                .iter()
                .map(|&(node, value)| match value {
                    true => name(node).to_string(),
                    false => format!("!{}", name(node)),
                })
                .collect();
            let condition = name(assertion.condition);
            match assertion.kind {
                AssertionKind::Cover => {
                    let flag = &flags[&index];
                    let number = covers.iter().position(|&cover| cover == index);
                    let number = number.expect("a cover");
                    terms.push(condition.to_string());
                    terms.push(format!("!{flag}"));
                    lines.push(format!("if ({}) begin", terms.join(" && ")));
                    lines.push(format!("    {flag} <= 1'b1;"));
                    lines.push(format!("    $display(\"wire$cover %m {number}\");"));
                    lines.push("end".to_string());
                }
                kind => {
                    terms.push(format!("!{condition}"));
                    let message = match &assertion.message {
                        Some(message) => string_literal(message),
                        None => string_literal(&format!("{} failed", kind.keyword())),
                    };
                    lines.push(format!("if ({}) $error({message});", terms.join(" && ")));
                }
            }
        }
        if lines.is_empty() {
            continue;
        }

        let domain = design.domain(id);
        writeln!(out, "    always @({}) begin", clock_event(domain)).unwrap();
        let indent = match &domain.reset {
            Some(reset) => {
                writeln!(out, "        if (!({})) begin", asserted(reset)).unwrap();
                "            "
            }
            None => "        ",
        };
        for line in &lines {
            writeln!(out, "{indent}{line}").unwrap();
        }
        if domain.reset.is_some() {
            writeln!(out, "        end").unwrap();
        }
        writeln!(out, "    end").unwrap();
    }
    writeln!(out, "`endif").unwrap();
}

/// `text` as a Verilog string literal that `$display` and `$error` print
/// as written: `%` is doubled, and quotes, backslashes, backticks and
/// characters outside printable ASCII are escaped.
fn string_literal(text: &str) -> String {
    let mut literal = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'"' => literal.push_str("\\\""),
            b'\\' => literal.push_str("\\\\"),
            b'%' => literal.push_str("%%"),
            b'\n' => literal.push_str("\\n"),
            b'\t' => literal.push_str("\\t"),
            b'`' => literal.push_str("\\140"),
            b' '..=b'~' => literal.push(byte as char),
            _ => write!(literal, "\\{byte:03o}").unwrap(),
        }
    }
    literal.push('"');
    literal
}

/// The nodes a module reads at clock edges: the next values of the
/// registers and the addresses of the sync reads from declared memories
/// that `emitted` accepts, the write-port operands of the memories that
/// `memory_emitted` accepts, and the conditions of assertions and those
/// they run under.
fn edge_operands(
    module: &Module,
    emitted: impl Fn(NodeId) -> bool,
    memory_emitted: impl Fn(usize) -> bool,
) -> Vec<NodeId> {
    let mut operands = Vec::new();
    for assertion in &module.assertions {
        operands.push(assertion.condition);
        operands.extend(assertion.path.iter().map(|&(node, _)| node));
    }
    for (index, node) in module.nodes.iter().enumerate() {
        if let Some(operand) = edge_operand(module, node)
            && emitted(NodeId(index as u32))
        {
            operands.push(operand);
        }
    }
    for (index, memory) in module.memories.iter().enumerate() {
        if memory_emitted(index) {
            operands.extend(write_operands(memory));
        }
    }
    operands
}

/// The address, data and enable of each write port of `memory`.
fn write_operands(memory: &Memory) -> impl Iterator<Item = NodeId> + '_ {
    memory
        .writes
        .iter()
        .flat_map(|port| [port.address, port.data, port.enable])
}

/// What a register or a sync read from a declared memory reads at a clock
/// edge: its next value or its address.
fn edge_operand(module: &Module, node: &Node) -> Option<NodeId> {
    match node.kind {
        NodeKind::Reg { next, .. } => Some(next),
        NodeKind::MemRead {
            memory,
            address,
            kind: ReadKind::Sync(_),
        } if declared(module.memory(memory)) => Some(address),
        _ => None,
    }
}

/// The combinational operands Verilog reads: a read from a memory that
/// isn't declared reads no address, and a register doesn't read a
/// constant own reset.
fn verilog_operands(module: &Module, kind: NodeKind) -> impl Iterator<Item = NodeId> {
    let reads = match kind {
        NodeKind::MemRead { memory, .. } => declared(module.memory(memory)),
        NodeKind::Reg { reset, .. } => !matches!(own_reset(module, reset), OwnReset::Constant(_)),
        _ => true,
    };
    kind.operands().filter(move |_| reads)
}

/// A register's own reset, as the Verilog sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnReset {
    None,
    Constant(bool),
    Node(NodeId),
}

/// What `reset`, a register's own reset, is in `module`.
fn own_reset(module: &Module, reset: Option<NodeId>) -> OwnReset {
    let Some(mut reset) = reset else {
        return OwnReset::None;
    };
    while let NodeKind::Wire { driver } = module.node(reset).kind
        && module.node(reset).name.is_none()
    {
        reset = driver;
    }
    match module.node(reset).kind {
        NodeKind::Const(constant) => OwnReset::Constant(!module.constant(constant).is_zero()),
        _ => OwnReset::Node(reset),
    }
}

/// An `always` block on `events` that loads `resets` while `condition`
/// holds and `updates` otherwise.
fn reset_block(
    out: &mut String,
    events: &str,
    condition: &str,
    resets: &[String],
    updates: &[String],
) {
    writeln!(out, "    always @({events}) begin").unwrap();
    writeln!(out, "        if ({condition}) begin").unwrap();
    for line in resets {
        writeln!(out, "            {line}").unwrap();
    }
    writeln!(out, "        end else begin").unwrap();
    for line in updates {
        writeln!(out, "            {line}").unwrap();
    }
    writeln!(out, "        end").unwrap();
    writeln!(out, "    end").unwrap();
}

/// Which nodes the Verilog names where something reads them, and whether
/// some bit of each is never read. A reader names what a node prints as.
/// A slice reads its range of its operand, and every other reader all of
/// it, except that a reader that prints a literal in place names nothing.
fn reads(
    module: &Module,
    literals: &[Option<String>],
    printing: &Printing,
) -> (Vec<bool>, Vec<bool>) {
    let mut whole = vec![false; module.nodes.len()];
    let mut ranges = vec![Vec::new(); module.nodes.len()];
    let literal = |id: NodeId| literals[printing.canon[id.0 as usize].0 as usize].is_some();

    for (index, node) in module.nodes.iter().enumerate() {
        if !printing.reads_operands(module, NodeId(index as u32)) {
            continue;
        }
        for operand in verilog_operands(module, node.kind) {
            let selects = selected(module, node) == Some(operand);
            if literal(operand) && !selects {
                continue;
            }
            let shown = printing.shown(operand).0 as usize;
            match node.kind {
                NodeKind::Slice { lo, .. } => ranges[shown].push((lo, lo + node.width)),
                _ => whole[shown] = true,
            }
        }
    }

    let outputs = module.outputs.iter().map(|output| output.node());
    let inputs = module
        .instances
        .iter()
        .flat_map(|instance| &instance.inputs);
    for operand in edge_operands(
        module,
        |id| printing.live[id.0 as usize],
        |index| printing.memories[index],
    )
    .into_iter()
    .chain(outputs)
    .chain(inputs.copied())
    {
        if !literal(operand) {
            whole[printing.shown(operand).0 as usize] = true;
        }
    }

    let read = (0..module.nodes.len())
        .map(|index| whole[index] || !ranges[index].is_empty())
        .collect();
    let unused = module
        .nodes
        .iter()
        .zip(whole)
        .zip(ranges)
        .map(|((node, whole), mut ranges)| {
            if whole {
                return false;
            }
            ranges.sort_unstable();
            let mut covered = 0;
            for (lo, hi) in ranges {
                if lo > covered {
                    return true;
                }
                covered = covered.max(hi);
            }
            covered < node.width
        })
        .collect();
    (read, unused)
}

/// How the nodes of a module print where they are read.
struct Printing {
    /// The node each node prints as: itself, or for an alias, what its
    /// driver prints as.
    canon: Vec<NodeId>,
    /// For a temporary, the named `Wire` declared in its place.
    taker: Vec<Option<NodeId>>,
    /// For a named `Wire`, the temporary it is declared in place of.
    took: Vec<Option<NodeId>>,
    /// For a temporary, the output whose `assign` takes its operator.
    assigned: Vec<Option<usize>>,
    /// Whether each node is emitted: whether it is read.
    live: Vec<bool>,
    /// Whether each memory is emitted: whether an emitted read reads it.
    memories: Vec<bool>,
}

impl Printing {
    fn new(module: &Module, literals: &[Option<String>]) -> Self {
        let count = module.nodes.len();
        // An alias prints as its driver does. A temporary or literal equal to
        // an earlier one, by operator, width and what its operands print as,
        // prints as that one.
        let mut canon: Vec<NodeId> = (0..count as u32).map(NodeId).collect();
        let mut first: HashMap<(u32, Shared), NodeId> = HashMap::new();
        for &id in &module.order {
            let node = module.node(id);
            let index = id.0 as usize;
            if let NodeKind::Wire { driver } = node.kind
                && node.name.is_none()
            {
                canon[index] = canon[driver.0 as usize];
            } else if let Some(key) = shared(module, literals, id, &canon) {
                canon[index] = *first.entry((node.width, key)).or_insert(id);
            }
        }

        let (live, memories) = live(module, &canon);
        let mut printing = Self {
            canon,
            taker: vec![None; count],
            took: vec![None; count],
            assigned: vec![None; count],
            live,
            memories,
        };

        // An emitted named wire takes the temporary its driver prints as,
        // unless an earlier one took it.
        for &id in &module.order {
            let node = module.node(id);
            if let NodeKind::Wire { driver } = node.kind
                && node.name.is_some()
                && printing.live[id.0 as usize]
            {
                let temporary = printing.canon[driver.0 as usize];
                let index = temporary.0 as usize;
                if temporary_kind(module, literals, temporary) && printing.taker[index].is_none() {
                    printing.taker[index] = Some(id);
                    printing.took[id.0 as usize] = Some(temporary);
                }
            }
        }

        // An unsigned output takes the temporary its driver prints as when
        // nothing else reads it.
        let mut readers = vec![0usize; count];
        for (index, node) in module.nodes.iter().enumerate() {
            if printing.reads_operands(module, NodeId(index as u32)) {
                for operand in verilog_operands(module, node.kind) {
                    readers[printing.canon[operand.0 as usize].0 as usize] += 1;
                }
            }
        }
        let outputs = module.outputs.iter().map(|output| output.node());
        let inputs = module
            .instances
            .iter()
            .flat_map(|instance| &instance.inputs);
        for operand in edge_operands(
            module,
            |id| printing.live[id.0 as usize],
            |index| printing.memories[index],
        )
        .into_iter()
        .chain(outputs)
        .chain(inputs.copied())
        {
            readers[printing.canon[operand.0 as usize].0 as usize] += 1;
        }
        for (index, output) in module.outputs.iter().enumerate() {
            let temporary = printing.canon[output.node().0 as usize];
            let at = temporary.0 as usize;
            if !output.signed
                && temporary_kind(module, literals, temporary)
                && printing.taker[at].is_none()
                && readers[at] == 1
            {
                printing.assigned[at] = Some(index);
            }
        }
        printing
    }

    /// The node whose name a reader of `id` prints, unless it prints a
    /// literal: the node `id` prints as, or the named wire that took it.
    fn shown(&self, id: NodeId) -> NodeId {
        let canon = self.canon[id.0 as usize];
        self.taker[canon.0 as usize].unwrap_or(canon)
    }

    /// Whether `id` is emitted as itself: it is read, and it is not an alias
    /// or a duplicate.
    fn emitted(&self, id: NodeId) -> bool {
        let index = id.0 as usize;
        self.canon[index] == id && self.live[index]
    }

    /// Whether the Verilog of `id` reads its operands: every emitted node
    /// except a named wire declared in its temporary's place.
    fn reads_operands(&self, module: &Module, id: NodeId) -> bool {
        let index = id.0 as usize;
        self.emitted(id)
            && !(matches!(module.node(id).kind, NodeKind::Wire { .. })
                && self.took[index].is_some())
    }
}

/// Which nodes and memories are emitted: what an output, an instance input
/// or an assertion reads, as printed, and what an emitted node or memory
/// reads in turn. An emitted register also reads its next value, an
/// emitted sync read its address, and an emitted memory its write ports'
/// operands. A memory is emitted when an emitted read reads it.
fn live(module: &Module, canon: &[NodeId]) -> (Vec<bool>, Vec<bool>) {
    let mut live = vec![false; module.nodes.len()];
    let mut memories = vec![false; module.memories.len()];
    let outputs = module.outputs.iter().map(|output| output.node());
    let inputs = module
        .instances
        .iter()
        .flat_map(|instance| &instance.inputs);
    let mut stack: Vec<NodeId> = edge_operands(module, |_| false, |_| false)
        .into_iter()
        .chain(outputs)
        .chain(inputs.copied())
        .map(|operand| canon[operand.0 as usize])
        .collect();
    while let Some(id) = stack.pop() {
        if std::mem::replace(&mut live[id.0 as usize], true) {
            continue;
        }
        let node = module.node(id);
        let operands = verilog_operands(module, node.kind).chain(edge_operand(module, node));
        stack.extend(operands.map(|operand| canon[operand.0 as usize]));
        if let NodeKind::MemRead { memory, .. } = node.kind
            && declared(module.memory(memory))
            && !std::mem::replace(&mut memories[memory.0 as usize], true)
        {
            let operands = write_operands(module.memory(memory));
            stack.extend(operands.map(|operand| canon[operand.0 as usize]));
        }
    }
    (live, memories)
}

/// What makes two nodes print as one: the value of a constant, poison, or
/// an operator over what its operands print as.
#[derive(PartialEq, Eq, Hash)]
enum Shared {
    Const(Bits),
    Poison,
    Operator(NodeKind),
}

/// The key under which `id` prints as the first node with the same key and
/// width, or `None` for a node that prints as itself: one with a source
/// name, and every node but a temporary and a literal. A sync read stays
/// apart, since each has its own address register.
fn shared(
    module: &Module,
    literals: &[Option<String>],
    id: NodeId,
    canon: &[NodeId],
) -> Option<Shared> {
    let node = module.node(id);
    if node.name.is_some() {
        return None;
    }
    match node.kind {
        NodeKind::Const(constant) => Some(Shared::Const(module.constant(constant).clone())),
        _ if literals[id.0 as usize].is_some() => Some(Shared::Poison),
        NodeKind::MemRead {
            kind: ReadKind::Sync(_),
            ..
        } => None,
        kind if temporary_kind(module, literals, id) => {
            let operand = |operand: NodeId| canon[operand.0 as usize];
            Some(Shared::Operator(with_operands(kind, operand)))
        }
        _ => None,
    }
}

/// `kind` with each combinational operand replaced by `f` of it.
fn with_operands(kind: NodeKind, f: impl Fn(NodeId) -> NodeId) -> NodeKind {
    match kind {
        NodeKind::Not(operand) => NodeKind::Not(f(operand)),
        NodeKind::Reduce(op, operand) => NodeKind::Reduce(op, f(operand)),
        NodeKind::Binary(op, left, right) => NodeKind::Binary(op, f(left), f(right)),
        NodeKind::Extend { value, signed } => NodeKind::Extend {
            value: f(value),
            signed,
        },
        NodeKind::Slice { value, lo } => NodeKind::Slice {
            value: f(value),
            lo,
        },
        NodeKind::Shift {
            kind,
            value,
            amount,
        } => NodeKind::Shift {
            kind,
            value: f(value),
            amount: f(amount),
        },
        NodeKind::Concat { high, low } => NodeKind::Concat {
            high: f(high),
            low: f(low),
        },
        NodeKind::Reverse(operand) => NodeKind::Reverse(f(operand)),
        NodeKind::Mux {
            select,
            then,
            otherwise,
        } => NodeKind::Mux {
            select: f(select),
            then: f(then),
            otherwise: f(otherwise),
        },
        NodeKind::Wire { driver } => NodeKind::Wire { driver: f(driver) },
        NodeKind::MemRead {
            memory,
            address,
            kind: ReadKind::Async,
        } => NodeKind::MemRead {
            memory,
            address: f(address),
            kind: ReadKind::Async,
        },
        NodeKind::Reg {
            domain,
            init,
            next,
            reset,
        } => NodeKind::Reg {
            domain,
            init,
            next,
            reset: reset.map(&f),
        },
        NodeKind::Input(_)
        | NodeKind::Const(_)
        | NodeKind::Poison
        | NodeKind::InstanceOutput { .. }
        | NodeKind::MemRead { .. } => kind,
    }
}

/// Whether `id` is a temporary: a node without a source name that is
/// declared with an operator. A sync read is not one, since it holds a
/// register.
fn temporary_kind(module: &Module, literals: &[Option<String>], id: NodeId) -> bool {
    let node = module.node(id);
    node.name.is_none()
        && literals[id.0 as usize].is_none()
        && match node.kind {
            NodeKind::Input(_)
            | NodeKind::Const(_)
            | NodeKind::Poison
            | NodeKind::Wire { .. }
            | NodeKind::Reg { .. }
            | NodeKind::InstanceOutput { .. }
            | NodeKind::MemRead {
                kind: ReadKind::Sync(_),
                ..
            } => false,
            NodeKind::MemRead {
                kind: ReadKind::Async,
                ..
            }
            | NodeKind::Not(_)
            | NodeKind::Reduce(..)
            | NodeKind::Binary(..)
            | NodeKind::Extend { .. }
            | NodeKind::Slice { .. }
            | NodeKind::Shift { .. }
            | NodeKind::Concat { .. }
            | NodeKind::Reverse(_)
            | NodeKind::Mux { .. } => true,
        }
}

/// The literal each node prints as where it is read: a constant, poison, or
/// a read from a memory that is not declared. `None` for every other node.
fn literals(module: &Module) -> Vec<Option<String>> {
    let poison = |width: u32| format!("{{{width}{{1'bx}}}}");
    module
        .nodes
        .iter()
        .map(|node| match node.kind {
            NodeKind::Const(constant) => Some(constant_literal(module.constant(constant))),
            NodeKind::Poison => Some(poison(node.width)),
            NodeKind::MemRead { memory, .. } if !declared(module.memory(memory)) => {
                Some(poison(node.width))
            }
            _ => None,
        })
        .collect()
}

/// The operand `node` prints a select of: a slice's value, the operand of a
/// reversal wider than one bit, or a sign-extended value wider than one bit.
fn selected(module: &Module, node: &Node) -> Option<NodeId> {
    match node.kind {
        NodeKind::Slice { value, .. } => Some(value),
        NodeKind::Reverse(value) if node.width > 1 => Some(value),
        NodeKind::Extend {
            value,
            signed: true,
        } if module.node(value).width > 1 => Some(value),
        _ => None,
    }
}

/// Which literal nodes are declared as a `wire`, because a select reads them.
/// Verilog selects bits only from a name.
fn select_bases(module: &Module, literals: &[Option<String>], printing: &Printing) -> Vec<bool> {
    let mut bases = vec![false; module.nodes.len()];
    for (index, node) in module.nodes.iter().enumerate() {
        if printing.reads_operands(module, NodeId(index as u32))
            && let Some(value) = selected(module, node)
        {
            let canon = printing.canon[value.0 as usize].0 as usize;
            if literals[canon].is_some() {
                bases[canon] = true;
            }
        }
    }
    bases
}

/// Writes `declaration`, between UNUSEDSIGNAL waivers if `unread`.
fn declare(out: &mut String, unread: bool, declaration: &str) {
    if unread {
        writeln!(out, "    /* verilator lint_off UNUSEDSIGNAL */").unwrap();
    }
    writeln!(out, "    {declaration}").unwrap();
    if unread {
        writeln!(out, "    /* verilator lint_on UNUSEDSIGNAL */").unwrap();
    }
}

/// The active edge of a domain's clock.
fn clock_event(domain: &Domain) -> String {
    let edge = match domain.edge {
        Edge::Rising => "posedge",
        Edge::Falling => "negedge",
    };
    format!("{edge} {}", ident(&domain.clock))
}

/// The sensitivity list of the `always` block a domain's reset loads: its
/// clock's active edge, and an async reset's asserting edge.
fn events(domain: &Domain) -> String {
    let mut events = clock_event(domain);
    if let Some(reset) = &domain.reset
        && reset.kind == ResetKind::Async
    {
        let edge = match reset.polarity {
            ResetPolarity::High => "posedge",
            ResetPolarity::Low => "negedge",
        };
        events = format!("{} or {edge} {}", events.trim_end(), ident(&reset.name));
    }
    events
}

/// A condition that holds while `reset` is asserted.
fn asserted(reset: &Reset) -> String {
    match reset.polarity {
        ResetPolarity::High => ident(&reset.name).into_owned(),
        ResetPolarity::Low => format!("!{}", ident(&reset.name)),
    }
}

/// `fresh`, also skipping the names in `avoid`.
fn fresh_avoiding(taken: &mut HashSet<String>, base: String, avoid: &HashSet<String>) -> String {
    let mut name = base.clone();
    let mut suffix = 1;
    while taken.contains(&name) || avoid.contains(&name) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    taken.insert(name.clone());
    name
}

/// A name as `ident` wrote it, without the escape: `\bit ` is `bit`.
fn unescaped(name: &str) -> &str {
    name.strip_prefix('\\').map_or(name, str::trim_end)
}

/// `base`, or `base_1`, `base_2`, ... if that name is taken. Marks the result taken.
fn fresh(taken: &mut HashSet<String>, base: String) -> String {
    fresh_avoiding(taken, base, &HashSet::new())
}

/// Escapes names that are reserved in Verilog or SystemVerilog, e.g. `bit`
/// becomes `\bit `. The trailing space ends the escaped identifier.
pub fn ident(name: &Symbol) -> Cow<'_, str> {
    let name = name.as_str();
    if KEYWORDS.binary_search(&name).is_ok() {
        Cow::Owned(format!("\\{name} "))
    } else {
        Cow::Borrowed(name)
    }
}

/// Sorted list of the C++ and SystemC words Verilator reports as `SYMRSVDWORD`
/// when a top module's port has one as its name.
#[rustfmt::skip]
const VERILATOR_RESERVED: &[&str] = &[
    "alignas", "alignof", "and", "and_eq", "asm", "atomic_cancel", "atomic_commit",
    "atomic_noexcept", "auto", "bit_vector", "bitand", "bitor", "bool", "break", "case", "catch",
    "cdecl", "char", "char16_t", "char32_t", "class", "compl", "complex", "concept", "const",
    "const_cast", "const_iterator", "constexpr", "continue", "decltype", "default", "delete", "do",
    "double", "dynamic_cast", "else", "enum", "explicit", "export", "extern", "false", "far",
    "float", "for", "friend", "goto", "huge", "if", "import", "inline", "int", "interrupt", "long",
    "module", "mutable", "namespace", "near", "new", "noexcept", "not", "not_eq", "nullptr",
    "operator", "or", "or_eq", "override", "pascal", "private", "protected", "public", "queue",
    "reference", "register", "requires", "restrict", "return", "sc_clock", "sc_in", "sc_inout",
    "sc_out", "sc_signal", "sensitive", "sensitive_neg", "sensitive_pos", "short", "signed",
    "sizeof", "stack", "static", "static_assert", "static_cast", "struct", "switch", "synchronized",
    "template", "thread_local", "throw", "transaction_safe", "transaction_safe_dynamic", "true",
    "try", "type_info", "typedef", "typeid", "typename", "uint8_t", "union", "unsigned", "using",
    "virtual", "void", "volatile", "wchar_t", "while", "xor", "xor_eq",
];

/// Sorted list of reserved keywords (IEEE 1800-2017, a superset of IEEE 1364-2005).
#[rustfmt::skip]
const KEYWORDS: &[&str] = &[
    "accept_on", "alias", "always", "always_comb", "always_ff", "always_latch", "and", "assert",
    "assign", "assume", "automatic", "before", "begin", "bind", "bins", "binsof", "bit", "break",
    "buf", "bufif0", "bufif1", "byte", "case", "casex", "casez", "cell", "chandle", "checker",
    "class", "clocking", "cmos", "config", "const", "constraint", "context", "continue", "cover",
    "covergroup", "coverpoint", "cross", "deassign", "default", "defparam", "design", "disable",
    "dist", "do", "edge", "else", "end", "endcase", "endchecker", "endclass", "endclocking",
    "endconfig", "endfunction", "endgenerate", "endgroup", "endinterface", "endmodule",
    "endpackage", "endprimitive", "endprogram", "endproperty", "endsequence", "endspecify",
    "endtable", "endtask", "enum", "event", "eventually", "expect", "export", "extends", "extern",
    "final", "first_match", "for", "force", "foreach", "forever", "fork", "forkjoin", "function",
    "generate", "genvar", "global", "highz0", "highz1", "if", "iff", "ifnone", "ignore_bins",
    "illegal_bins", "implements", "implies", "import", "incdir", "include", "initial", "inout",
    "input", "inside", "instance", "int", "integer", "interconnect", "interface", "intersect",
    "join", "join_any", "join_none", "large", "let", "liblist", "library", "local", "localparam",
    "logic", "longint", "macromodule", "matches", "medium", "modport", "module", "nand", "negedge",
    "nettype", "new", "nexttime", "nmos", "nor", "noshowcancelled", "not", "notif0", "notif1",
    "null", "or", "output", "package", "packed", "parameter", "pmos", "posedge", "primitive",
    "priority", "program", "property", "protected", "pull0", "pull1", "pulldown", "pullup",
    "pulsestyle_ondetect", "pulsestyle_onevent", "pure", "rand", "randc", "randcase",
    "randsequence", "rcmos", "real", "realtime", "ref", "reg", "reject_on", "release", "repeat",
    "restrict", "return", "rnmos", "rpmos", "rtran", "rtranif0", "rtranif1", "s_always",
    "s_eventually", "s_nexttime", "s_until", "s_until_with", "scalared", "sequence", "shortint",
    "shortreal", "showcancelled", "signed", "small", "soft", "solve", "specify", "specparam",
    "static", "string", "strong", "strong0", "strong1", "struct", "super", "supply0", "supply1",
    "sync_accept_on", "sync_reject_on", "table", "tagged", "task", "this", "throughout", "time",
    "timeprecision", "timeunit", "tran", "tranif0", "tranif1", "tri", "tri0", "tri1", "triand",
    "trior", "trireg", "type", "typedef", "union", "unique", "unique0", "unsigned", "until",
    "until_with", "untyped", "use", "uwire", "var", "vectored", "virtual", "void", "wait",
    "wait_order", "wand", "weak", "weak0", "weak1", "while", "wildcard", "wire", "with", "within",
    "wor", "xnor", "xor",
];

pub fn range(width: u32) -> String {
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
        BinaryOp::DivU | BinaryOp::DivS => "/",
        BinaryOp::RemU | BinaryOp::RemS => "%",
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
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    }

    #[test]
    fn every_module_starts_with_the_timescale() {
        let design = compile(
            SourceId::new(0),
            "module Counter(en: in bool) -> (count: out u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
                assert c != 15, \"wraps\";
            }
            #[top]
            module Top(go: in bool) -> (leds: out u<4>) { leds = Counter(en: go); }",
        )
        .unwrap();
        let modules = emit_verilog(&design);
        assert_eq!(modules.len(), 2);
        for (name, text) in &modules {
            let mut lines = text.lines();
            assert_eq!(lines.next(), Some("`timescale 1ns / 1ns"), "{text}");
            assert_eq!(
                lines.next(),
                Some(format!("module {name} (").as_str()),
                "{text}"
            );
            assert_eq!(text.matches("`timescale").count(), 1, "{text}");
        }
    }

    #[test]
    fn a_module_with_an_ordering_waives_constant_comparisons() {
        let out = verilog(
            "module M(a: in u<4>, b: in u<4>) -> (y: out bool, z: out u<4>) {
                y = a < b;
                z = a ^ b;
            }",
        );
        let lines: Vec<&str> = out.lines().map(str::trim).collect();
        let header = lines.iter().position(|line| *line == ");").unwrap();
        assert_eq!(
            lines[header + 1..header + 3],
            [
                "/* verilator lint_off CMPCONST */",
                "/* verilator lint_off UNSIGNED */"
            ],
            "{out}"
        );
        let end = lines.len() - 1;
        assert_eq!(
            lines[end - 2..],
            [
                "/* verilator lint_on UNSIGNED */",
                "/* verilator lint_on CMPCONST */",
                "endmodule"
            ],
            "{out}"
        );

        let plain = verilog("module M(a: in u<4>, b: in u<4>) -> (y: out bool) { y = a == b; }");
        assert!(!plain.contains("CMPCONST"), "{plain}");
    }

    #[test]
    fn a_one_bit_reverse_is_its_operand() {
        let mut design = compile(
            SourceId::new(0),
            "module M(a: in bool) -> (y: out bool) { y = a; }",
        )
        .unwrap();
        let module = design.modules.last_mut().unwrap();
        let driver = module.outputs[0].driver.unwrap();
        let mut node = module.nodes[driver.0 as usize].clone();
        node.kind = NodeKind::Reverse(driver);
        node.name = None;
        module.nodes.push(node);
        module.outputs[0].driver = Some(NodeId(module.nodes.len() as u32 - 1));
        let out: String = emit_verilog(&design)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert!(!out.contains("[0]"), "{out}");
    }

    /// Whether a line starting with `declaration` sits between UNUSEDSIGNAL
    /// waivers.
    fn waived(out: &str, declaration: &str) -> bool {
        let lines: Vec<&str> = out.lines().map(str::trim).collect();
        lines.windows(3).any(|window| {
            window[0] == "/* verilator lint_off UNUSEDSIGNAL */"
                && window[1].starts_with(declaration)
                && window[2] == "/* verilator lint_on UNUSEDSIGNAL */"
        })
    }

    #[test]
    fn unread_signals_are_waived_where_they_are_declared() {
        let out = verilog(
            "module Spare(a: in u<8>, b: in u<8>) -> (y: out u<8>, z: out u<4>) {
                reg r: u<8> = 0;
                r.next = a;
                let spare = a +% 1;
                y = a;
                z = r[3:0];
            }",
        );
        assert!(waived(&out, "input wire [7:0] b,"), "{out}");
        assert!(waived(&out, "reg [7:0] r;"), "{out}");
        assert!(!out.contains("spare"), "{out}");
        assert!(!waived(&out, "input wire [7:0] a,"), "{out}");
        assert!(!waived(&out, "input wire clk,"), "{out}");
        assert_eq!(out.matches("lint_off UNUSEDSIGNAL").count(), 2, "{out}");
    }

    #[test]
    fn a_signal_read_through_slices_is_waived_unless_they_cover_it() {
        let out = verilog("module Low(x: in u<8>) -> (low: out u<4>) { low = x[3:0]; }");
        assert!(waived(&out, "input wire [7:0] x,"), "{out}");

        let out = verilog(
            "module Halves(x: in u<8>) -> (low: out u<4>, high: out u<4>) {
                low = x[3:0];
                high = x[7:4];
            }",
        );
        assert!(!out.contains("UNUSEDSIGNAL"), "{out}");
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
        assert!(out.contains("wire [3:0] _t0 = $unsigned(a);"), "{out}");
        assert!(out.contains("wire _t1 = $unsigned(b);"), "{out}");
        assert!(out.contains("= {{4{_t0[3]}}, _t0};"), "{out}");
        assert!(out.contains("= {{3{_t1}}, _t1};"), "{out}");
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
        assert!(out.contains("= $signed(_t0) < $signed(_t1);"), "{out}");
        assert!(out.contains("= c < d;"), "{out}");
        assert!(out.contains("= $signed(_t1) < $signed(_t0);"), "{out}");
    }

    #[test]
    fn division_and_reductions() {
        let out = verilog(
            "module M(a: in u<8>, b: in u<8>, c: in s<8>, d: in s<8>)
                -> (q: out u<8>, sq: out s<9>, x: out bool, y: out bool, z: out bool) {
                q = a / b;
                sq = c / d;
                x = a.any();
                y = a.all();
                z = a.parity();
            }",
        );
        assert!(out.contains(" = a / b;"), "{out}");
        assert!(out.contains("$unsigned($signed(_t"), "{out}");
        assert!(out.contains(") / $signed(_t"), "{out}");
        assert!(out.contains(" = |a;"), "{out}");
        assert!(out.contains(" = &a;"), "{out}");
        assert!(out.contains(" = ^a;"), "{out}");
    }

    #[test]
    fn reverse_concatenates_bit_0_first() {
        let out = verilog("module M(a: in u<4>) -> (y: out u<4>) { y = a.reverse(); }");
        assert!(out.contains(" = {a[0], a[1], a[2], a[3]};"), "{out}");

        let out = verilog("module M(a: in u<1>) -> (y: out u<1>) { y = a.reverse(); }");
        assert!(!out.contains("{a[0]}"), "{out}");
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

        assert!(out.contains("wire [3:0] _t0 = $unsigned(a);"));
        assert!(out.contains("wire [4:0] _t4 = {{1{_t0[3]}}, _t0};"));
        assert!(out.contains("assign y = $signed(_t4);"));
        assert!(out.contains("assign z = b;"));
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
        assert!(out.contains("= $unsigned($signed(_t1) >>> n);"), "{out}");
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
        assert!(out.contains("= 4'ha - 4'd1;"), "{out}");
    }

    #[test]
    fn an_escaped_name_keeps_its_space_in_an_arithmetic_shift() {
        let out = verilog(
            "module Top(a: in s<8>, b: in u<3>) -> (y: out s<8>) {
                let new = a +% 1;
                y = new >> b;
            }",
        );
        assert!(out.contains("$signed(\\new ) >>> b"), "{out}");
    }

    #[test]
    fn escaped_memory_addresses_keep_their_space() {
        let out = verilog(
            "module Top(a: in u<2>, d: in u<8>) -> (y: out u<8>, z: out u<8>) {
                let new = a;
                mem m: [u<8>; 4];
                #[read(async)] mem n: [u<8>; 4];
                m.write(new, d);
                n.write(new, d);
                y = m.read(new);
                z = n.read(new);
            }",
        );
        assert!(out.contains("= n[\\new ];"), "{out}");
        assert!(out.contains("m[\\new ] <= d;"), "{out}");
        assert!(out.contains("<= m[\\new ];"), "{out}");
        assert!(!out.contains("\\new]"), "{out}");
    }

    #[test]
    fn keyword_names_are_escaped() {
        let out = verilog(
            "module M(wire: in u<4>, logic: in s<4>) -> (bit: out bool, ok: out s<4>) {
                bit = wire[0];
                ok = logic;
            }",
        );
        assert!(out.contains("input wire [3:0] \\wire ,"), "{out}");
        assert!(out.contains("= $unsigned(\\logic );"), "{out}");
        assert!(out.contains("output wire \\bit ,"), "{out}");
        assert!(out.contains("= \\wire [0];"), "{out}");
        assert!(out.contains("assign \\bit = "), "{out}");
        assert!(out.contains("assign ok = "), "{out}");
    }

    #[test]
    fn escaped_names_have_one_terminating_space() {
        let out = verilog(
            "module logic(bit: in bool, byte: in u<4>, int: in u<2>, begin: in bool)
                -> (wire: out u<4>, end: out bool) {
                wire = if bit { byte } else { byte << int };
                end = bit & begin;
            }",
        );
        assert!(
            out.starts_with(&format!("{TIMESCALE}\nmodule \\logic (\n")),
            "{out}"
        );
        assert!(out.contains("output wire \\end\n);"), "{out}");
        assert!(out.contains("= \\bit ? \\byte : "), "{out}");
        assert!(out.contains("= \\byte << \\int ;"), "{out}");
        assert!(out.contains("= \\bit & \\begin ;"), "{out}");
        assert!(out.contains("assign \\wire = "), "{out}");
        for line in out.lines() {
            assert!(!line.ends_with(' '), "trailing space in {line:?}");
            assert!(
                !line.trim_start().contains("  "),
                "double space in {line:?}"
            );
        }
    }

    #[test]
    fn verilator_reserved_list_is_sorted() {
        assert!(VERILATOR_RESERVED.is_sorted());
    }

    #[test]
    fn keyword_list_is_sorted() {
        assert!(KEYWORDS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn internal_names_avoid_port_names() {
        // Node 4 is the sum the register loads. It would be `_t4`, like the input.
        let out = verilog(
            "module M(_t4: in u<4>, b: in u<4>) -> (y: out u<4>) {
                reg r: u<4> = 0;
                r.next = _t4 +% b;
                y = r;
            }",
        );
        assert!(out.contains("input wire [3:0] _t4,"), "{out}");
        assert!(out.contains("wire [3:0] _t4_1 = _t4 + b;"), "{out}");
        assert!(out.contains("r <= _t4_1;"), "{out}");
    }

    #[test]
    fn registers_and_lets_keep_their_names() {
        let out = verilog(
            "module M(a: in u<4>) -> (y: out u<4>) {
                reg count: u<4> = 0;
                let sum: u<4> = count +% a;
                let wire = sum;
                count.next = wire;
                y = count;
            }",
        );
        assert!(
            out.contains("    reg [3:0] count;\n    initial count = 4'd0;\n"),
            "{out}"
        );
        assert!(out.contains("wire [3:0] sum = count + a;"), "{out}");
        assert!(out.contains("wire [3:0] \\wire = sum;"), "{out}");
        assert!(out.contains("            count <= \\wire ;"), "{out}");
        assert!(out.contains("assign y = count;"), "{out}");

        let out = verilog(
            "module M(a: in bool) -> (y: out bool) {
                reg logic: bool = false;
                let wire = logic ^ a;
                logic.next = wire;
                y = wire;
            }",
        );
        assert!(
            out.contains("    reg \\logic ;\n    initial \\logic = 1'b0;\n"),
            "{out}"
        );
        assert!(out.contains("wire \\wire = "), "{out}");
        assert!(
            out.contains("        if (rst) begin\n            \\logic <= 1'b0;\n"),
            "{out}"
        );
        assert!(
            out.contains("        end else begin\n            \\logic <= \\wire ;\n"),
            "{out}"
        );
        for line in out.lines() {
            assert!(
                !line.trim_start().contains("  "),
                "double space in {line:?}"
            );
        }
    }

    #[test]
    fn stage_registers_yield_written_names() {
        let out = verilog(
            "pipeline p(a: u<8>) -> u<8> latency 1 { stage; let a_s1 = a +% 1; a_s1 }
            module M(a: in u<8>) -> (y: out u<8>) { y = p(a); }",
        );
        assert!(out.contains("reg [7:0] a_s1_1;"), "{out}");
        assert!(out.contains("wire [7:0] a_s1 = "), "{out}");
    }

    #[test]
    fn source_names_avoid_clock_and_reset_ports() {
        // `_t3` is reserved before temporaries, which then avoid it.
        let out = verilog(
            "module M(a: in u<4>) -> (y: out u<4>) {
                reg clk: u<4> = 0;
                let rst = clk +% a;
                let _t3 = rst;
                clk.next = _t3;
                y = clk;
            }",
        );
        assert!(out.contains("    reg [3:0] clk_1;\n"), "{out}");
        assert!(out.contains("wire [3:0] rst_1 = "), "{out}");
        assert!(out.contains("wire [3:0] _t3 = rst_1;"), "{out}");
        assert!(
            out.contains("    always @(posedge clk) begin\n        if (rst) begin\n            clk_1 <= 4'd0;\n"),
            "{out}"
        );
    }

    #[test]
    fn wide_constants_are_written_in_full() {
        let out = verilog("module M() -> (y: out u<100>) { y = 0x8000000000000000000000001; }");
        assert!(
            out.contains("assign y = 100'h8000000000000000000000001;"),
            "{out}"
        );
    }

    #[test]
    fn array_ports_are_flat_vectors() {
        let out = verilog(
            "module M(words: in [u<8>; 4], at: in Index<4>) -> (picked: out u<8>) {
                picked = words[at];
            }",
        );
        assert!(out.contains("input wire [31:0] words,"), "{out}");
        // A power-of-two element width scales the index by appending zeros.
        assert!(out.contains("wire [4:0] _t4 = {at, 3'd0};"), "{out}");
        assert!(out.contains("wire [31:0] _t5 = words >> _t4;"), "{out}");
        assert!(out.contains("assign picked = _t5[7:0];"), "{out}");
    }

    #[test]
    fn struct_ports_are_flat_vectors() {
        let out = verilog(
            "struct P { x: u<4>, y: bool }
            module M(p: in P) -> (y: out u<4>) { y = p.x; }",
        );
        assert!(out.contains("input wire [4:0] p"), "{out}");
    }

    #[test]
    fn other_element_widths_scale_the_index_by_multiplying() {
        let out = verilog(
            "module M(words: in [u<3>; 5], at: in Index<5>) -> (picked: out u<3>) {
                picked = words[at];
            }",
        );
        assert!(out.contains("input wire [14:0] words,"), "{out}");
        assert!(out.contains("wire [4:0] _t3 = {2'd0, at};"), "{out}");
        assert!(out.contains("wire [4:0] _t5 = _t3 * 5'd3;"), "{out}");
        assert!(out.contains("wire [14:0] _t6 = words >> _t5;"), "{out}");
        assert!(out.contains("assign picked = _t6[2:0];"), "{out}");
    }

    #[test]
    fn instances_become_verilog_instances() {
        let out = verilog(
            "module Counter(en: in bool) -> (count: out u<4>, wrap: out bool) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
                wrap = c == 15;
            }
            #[top]
            module Top(go: in bool) -> (leds: out u<4>) {
                let ctr = Counter(en: go);
                leds = ctr.count;
            }",
        );
        assert!(out.find("module Counter").unwrap() < out.find("module Top").unwrap());
        assert!(
            out.contains("module Top (\n    input wire clk,\n    input wire rst,"),
            "{out}"
        );
        assert!(
            out.contains("    Counter ctr (.clk(clk), .rst(rst), .en(go), .count(_t"),
            "{out}"
        );
        assert!(out.contains(", .count(_t"), "{out}");
        assert!(
            out.contains(", .wrap());"),
            "`ctr.wrap` is never read: {out}"
        );
        assert!(out.contains("lint_off PINCONNECTEMPTY"), "{out}");
        assert!(!out.contains("UNUSEDSIGNAL"), "{out}");
    }

    #[test]
    fn instance_names_avoid_clock_and_reset_ports() {
        let out = verilog(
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
        );
        assert!(
            out.contains("    Counter clk_1 (.clk(clk), .rst(rst), "),
            "{out}"
        );
    }

    #[test]
    fn instance_names_avoid_names_inside_their_module() {
        let out = verilog(
            "module Counter(en: in bool) -> (count: out u<4>) {
                reg c: u<4> = 0;
                let c_1 = c +% 1;
                c.next = if en { c_1 } else { c };
                count = c;
            }
            #[top]
            module Top(en: in bool) -> (y: out u<4>, z: out u<4>) {
                let count = Counter(en);
                let c = Counter(en);
                y = count;
                z = c;
            }",
        );
        assert!(out.contains("    Counter count_1 ("), "{out}");
        assert!(out.contains("    Counter c_2 ("), "{out}");
    }

    #[test]
    fn signed_instance_ports_convert_at_the_boundary() {
        let out = verilog(
            "module Neg(a: in s<4>) -> (y: out s<5>) { y = -a; }
            #[top]
            module Top(a: in s<4>) -> (y: out s<5>) { y = Neg(a); }",
        );
        assert!(
            out.contains(
                "    wire signed [4:0] _i0_y;\n    \
                 wire [4:0] _t3 = $unsigned(_i0_y);\n"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "    wire signed [3:0] _i0_a = $signed(_t0);\n    \
                 Neg _i0 (.a(_i0_a), .y(_i0_y));\n"
            ),
            "{out}"
        );
        assert!(!out.contains("($signed("), "{out}");
    }

    #[test]
    fn signed_conversion_wires_take_suffixes_and_escapes() {
        let out = verilog(
            "module Neg(a: in s<4>, ff: in s<4>) -> (y: out s<5>) { y = -a +% (ff as s<5>); }
            #[top]
            module Top(a: in s<4>) -> (y: out s<5>, z: out s<5>, w: out u<4>) {
                let always = Neg(a, a);
                let n_a = 3 as u<4>;
                let n = Neg(a, a);
                y = always;
                z = n;
                w = n_a;
            }",
        );
        assert!(out.contains("    wire signed [4:0] always_y;\n"), "{out}");
        assert!(
            out.contains(
                "    wire signed [3:0] always_a = $signed(_t0);\n    \
                 wire signed [3:0] \\always_ff = $signed(_t0);\n    \
                 Neg \\always (.a(always_a), .ff(\\always_ff ), .y(always_y));\n"
            ),
            "{out}"
        );
        assert!(out.contains("    wire [3:0] n_a = "), "{out}");
        assert!(
            out.contains("    Neg n (.a(n_a_1), .ff(n_ff), .y(n_y));\n"),
            "{out}"
        );
    }

    #[test]
    fn signed_extern_ports_convert_under_their_external_names() {
        let out = verilog(
            "#[name(\"MAC\")]
            extern module Mac(#[name(\"A\")] a: in s<8>) -> (#[name(\"P\")] p: out s<16>);
            #[top]
            module Top(a: in s<8>) -> (p: out s<16>) { let m = Mac(a); p = m; }",
        );
        assert!(out.contains("    wire signed [15:0] m_P;\n"), "{out}");
        assert!(out.contains("    MAC m (.A(m_A), .P(m_P));\n"), "{out}");
        assert!(
            out.contains("    wire signed [7:0] m_A = $signed(_t"),
            "{out}"
        );
    }

    #[test]
    fn domain_settings_in_verilog() {
        let out = verilog(
            "domain Fast { clock: fclk, reset: fast_n async low, edge: falling }
            module M(a: in u<4>) -> (y: out u<4>) @Fast {
                reg r: u<4> = 3;
                r.next = a;
                y = r;
            }",
        );
        assert!(
            out.contains(
                "module M (\n    input wire fclk,\n    input wire fast_n,\n    input wire [3:0] a,"
            ),
            "{out}"
        );
        assert!(out.contains("    initial r = 4'd3;"), "{out}");
        assert!(
            out.contains(
                "    always @(negedge fclk or negedge fast_n) begin\n        if (!fast_n) begin\n            r <= 4'd3;\n        end else begin\n            r <= a;\n        end\n    end"
            ),
            "{out}"
        );

        let out = verilog(
            "domain Free { clock: tick, reset: none }
            module M(a: in bool) -> (y: out bool) @Free { reg r: bool = false; r.next = a; y = r; }",
        );
        assert!(
            out.contains("module M (\n    input wire tick,\n    input wire a,"),
            "{out}"
        );
        assert!(
            out.contains("    always @(posedge tick) begin\n        r <= a;\n    end"),
            "{out}"
        );
    }

    #[test]
    fn one_always_block_per_domain() {
        let out = verilog(
            "domain Other { clock: clk2, reset: rst2 sync high }
            module M(a: in bool, b: in bool @Other)
                -> (x: out bool, y: out bool, z: out bool @Other) {
                reg p: bool = false;
                reg q: bool = true;
                reg o: bool @Other = false;
                p.next = a;
                q.next = !a;
                o.next = b;
                x = p;
                y = q;
                z = o;
            }",
        );
        assert!(
            out.contains("module M (\n    input wire clk,\n    input wire rst,\n    input wire clk2,\n    input wire rst2,"),
            "{out}"
        );
        assert_eq!(out.matches("always @(posedge clk)").count(), 1, "{out}");
        assert!(
            out.contains("            p <= 1'b0;\n            q <= 1'b1;\n"),
            "{out}"
        );
        assert!(
            out.contains(
                "    always @(posedge clk2) begin\n        if (rst2) begin\n            o <= 1'b0;"
            ),
            "{out}"
        );
    }

    #[test]
    fn registers_without_a_reset_value_ignore_reset() {
        let out = verilog(
            "module M(d: in u<8>) -> (q: out u<8>, r: out u<8>) {
                reg free: u<8>;
                free.next = d;
                reg kept: u<8> = 3;
                kept.next = d;
                q = free;
                r = kept;
            }",
        );
        assert!(!out.contains("initial free"), "{out}");
        assert!(out.contains("    initial kept = 8'd3;"), "{out}");
        let blocks = [
            "    always @(posedge clk) begin",
            "        if (rst) begin",
            "            kept <= 8'd3;",
            "        end else begin",
            "            kept <= d;",
            "        end",
            "    end",
            "    always @(posedge clk) begin",
            "        free <= d;",
            "    end",
        ];
        assert!(out.contains(&blocks.join("\n")), "{out}");

        let out = verilog(
            "module M(d: in u<8>) -> (q: out u<8>) { reg free: u<8>; free.next = d; q = free; }",
        );
        assert!(waived(&out, "input wire rst,"), "{out}");
    }

    #[test]
    fn an_async_reset_leaves_registers_without_a_reset_value_alone() {
        let out = verilog(
            "domain A { clock: clk, reset: rst_n async low }
            module M(d: in u<8>) -> (q: out u<8>, r: out u<8>) @A {
                reg free: u<8>;
                free.next = d;
                reg kept: u<8> = 3;
                kept.next = d;
                q = free;
                r = kept;
            }",
        );
        assert!(
            out.contains("    always @(posedge clk or negedge rst_n) begin"),
            "{out}"
        );
        assert!(
            out.contains("    always @(posedge clk) begin\n        free <= d;\n    end"),
            "{out}"
        );
    }

    #[test]
    fn init_unknown_writes_no_initial_values() {
        let out = verilog(
            "domain Cold { clock: clk, reset: rst sync high, init: unknown }
            module M(d: in u<8>) -> (q: out u<8>) @Cold { reg kept: u<8> = 3; kept.next = d; q = kept; }",
        );
        assert!(!out.contains("initial"), "{out}");
        assert!(out.contains("kept <= 8'd3;"), "{out}");
    }

    #[test]
    fn dontcare_is_x() {
        let out = verilog(
            "module M(s: in bool, d: in u<8>) -> (y: out u<8>) { y = if s { d } else { dontcare }; }",
        );
        assert!(out.contains(" = s ? d : {8{1'bx}};"), "{out}");
    }

    #[test]
    fn memories_use_the_inference_templates() {
        let out = verilog(
            "module M(we: in bool, a: in u<2>, d: in u<4>) -> (old: out u<4>, fresh: out u<4>, now: out u<4>, blank: out u<4>) {
                mem table: [u<4>; 4] = [1, 2, 3, 4];
                #[read_during_write(new)]
                mem ram: [u<4>; 4];
                #[read(async)]
                mem sink: [u<4>; 2];
                #[read(async)]
                mem empty: [u<4>; 4];
                comb { if we { table.write(a, d); ram.write(a, d); } }
                sink.write(0, d);
                old = table.read(a);
                fresh = ram.read(a);
                now = table.read(a);
                blank = empty.read(a);
            }",
        );
        assert!(
            out.contains(
                "    reg [3:0] \\table  [0:3];\n    initial begin\n        \\table [0] = 4'd1;"
            ),
            "{out}"
        );
        assert!(out.contains("    reg [3:0] ram [0:3];\n"), "{out}");
        assert!(
            !out.contains("sink"),
            "a memory nothing reads is not emitted: {out}"
        );
        assert!(
            !out.contains("empty"),
            "a memory nothing writes holds only x: {out}"
        );
        assert!(out.contains(" = {4{1'bx}};"), "{out}");

        let table_block = out
            .split("    always @(posedge clk) begin\n")
            .find(|block| block.contains("\\table [a] <= d;"))
            .expect("table has an always block");
        assert!(table_block.starts_with("        if (_t"), "{table_block}");
        assert!(table_block.contains(" <= \\table [a];"), "{table_block}");

        let address = out
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("reg [1:0] ")
                    .filter(|name| name.ends_with("_address;"))
            })
            .expect("the `new` read registers its address")
            .trim_end_matches(';');
        assert!(out.contains(&format!(" = ram[{address}];")), "{out}");
        assert!(out.contains(&format!("{address} <= a;")), "{out}");
    }

    #[test]
    fn assertions_are_checked_outside_reset_and_synthesis() {
        let out = verilog(
            "domain D { clock: c, reset: r_n async low }
            module M(a: in u<4> @D) -> (y: out u<4> @D) @D {
                y = a;
                assert a != 1, \"not one\";
                comb {
                    if a > 2 {
                        assume a != 7;
                        cover a == 9;
                    }
                }
            }",
        );
        let block = "`ifndef SYNTHESIS
    reg _cover0;
    initial _cover0 = 1'b0;
    always @(posedge c) begin
        if (!(!r_n)) begin
            if (!_t3) $error(\"not one\");
            if (_t5 && !_t7) $error(\"assume failed\");
            if (_t5 && _t9 && !_cover0) begin
                _cover0 <= 1'b1;
                $display(\"wire$cover %m 0\");
            end
        end
    end
`endif
";
        assert!(out.contains(block), "{out}");
        assert!(
            out.starts_with(&format!(
                "{TIMESCALE}\nmodule M (\n    input wire c,\n    input wire r_n,"
            )),
            "{out}"
        );
    }

    #[test]
    fn only_an_async_reset_waives_syncasyncnet() {
        let out = verilog(
            "domain D { clock: c, reset: r sync high }
            module M(a: in bool @D) -> (y: out bool @D) @D { y = a; assert a; }",
        );
        assert!(
            out.contains("    always @(posedge c) begin\n        if (!(r)) begin"),
            "{out}"
        );
        assert!(!out.contains("SYNCASYNCNET"), "{out}");

        // An async reset nothing is clocked by is in no sensitivity list.
        let unused = verilog(
            "domain D { clock: c, reset: r async high }
            module M(a: in bool @D) -> (y: out bool @D) @D { y = a; assert a; }",
        );
        assert!(!unused.contains("SYNCASYNCNET"), "{unused}");

        // An extern module that takes it may have it in one.
        let external = verilog(
            "domain D { clock: c, reset: r async high }
            extern module Ip(clk: in clock @D, rst: in reset @D) -> ();
            module M(a: in bool @D) -> (y: out bool @D) @D { let ip = Ip(); y = a; assert a; }",
        );
        assert!(external.contains("lint_off SYNCASYNCNET"), "{external}");
        let sync = verilog(
            "domain D { clock: c, reset: r sync high }
            extern module Ip(clk: in clock @D, rst: in reset @D) -> ();
            module M(a: in bool @D) -> (y: out bool @D) @D { let ip = Ip(); y = a; assert a; }",
        );
        assert!(!sync.contains("SYNCASYNCNET"), "{sync}");
    }

    #[test]
    fn an_async_reset_waives_syncasyncnet_in_every_module() {
        let out = verilog(
            "module Src() -> (q: out bool) { reg r: [bool; 2] = [false, false]; r.next = [!r[1], r[0]]; q = r[1]; }
            #[top]
            #[crossing]
            module T(d: in bool) -> (y: out bool) {
                let s = Src();
                #[reset(s)]
                reg x: bool = false;
                x.next = d;
                y = x;
            }",
        );
        for module in out.split_inclusive("endmodule\n") {
            let body = module.split_once(");\n").expect("a port list").1;
            assert!(
                body.starts_with("    /* verilator lint_off SYNCASYNCNET */\n"),
                "{module}"
            );
            assert!(
                body.ends_with("    /* verilator lint_on SYNCASYNCNET */\nendmodule\n"),
                "{module}"
            );
        }
        assert_eq!(out.matches("lint_off SYNCASYNCNET").count(), 2, "{out}");
    }

    #[test]
    fn an_own_reset_has_its_own_async_block() {
        let out = verilog(
            "module M(go: in bool, d: in u<4>) -> (y: out u<4>, z: out u<4>, w: out u<4>) {
                #[reset(go)]
                reg a: u<4> = 3;
                a.next = d;
                #[reset(go)]
                reg b: u<4> = 5;
                b.next = d;
                reg c: u<4> = 1;
                c.next = d;
                y = a ^ b;
                z = c;
                #[reset(false)]
                reg e: u<4> = 9;
                e.next = d;
                w = e;
            }",
        );
        assert!(
            out.contains(
                "    always @(posedge clk or posedge go) begin
        if (go) begin
            a <= 4'd3;
            b <= 4'd5;
        end else begin
            a <= d;
            b <= d;
        end
    end"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd1;
        end else begin
            c <= d;
        end
    end"
            ),
            "{out}"
        );
        // Never reset, and still starting at its reset value.
        assert!(out.contains("initial e = 4'd9;"), "{out}");
        assert!(
            out.contains("    always @(posedge clk) begin\n        e <= d;\n    end"),
            "{out}"
        );
    }

    #[test]
    fn an_escaped_own_reset_keeps_its_terminating_space() {
        let out = verilog(
            "module M(event: in bool, d: in u<4>) -> (y: out u<4>) {
                #[reset(event)]
                reg a: u<4> = 3;
                a.next = d;
                y = a;
            }",
        );
        assert!(
            out.contains(
                "    always @(posedge clk or posedge \\event ) begin\n        if (\\event ) begin"
            ),
            "{out}"
        );
    }

    #[test]
    fn a_register_always_in_reset_loads_its_reset_value() {
        let out = verilog(
            "module M(d: in u<4>) -> (y: out u<4>) {
                #[reset(true)]
                reg a: u<4> = 3;
                a.next = d;
                y = a;
            }",
        );
        assert!(out.contains("initial a = 4'd3;"), "{out}");
        assert!(
            out.contains("    always @(posedge clk) begin\n        a <= 4'd3;\n    end"),
            "{out}"
        );
        assert!(!out.contains("posedge 1"), "{out}");
    }

    #[test]
    fn a_reset_output_drives_the_reset_wire() {
        let out = verilog(
            "domain D { clock: dclk, reset: drst_n sync low }
            module Gen(go: in bool @D) -> (r: out reset @D) {
                reg seen: bool @D = true;
                seen.next = go;
                r = seen;
            }
            #[top]
            module T(go: in bool @D) -> (y: out u<4> @D) {
                let g = Gen(go);
                reg c: u<4> @D = 0;
                c.next = c +% 1;
                y = c;
            }",
        );
        // The output holds the level of the active-low reset.
        let driver = out
            .split_once("assign r = ")
            .and_then(|(_, rest)| rest.split_once(';'))
            .expect("`r` is assigned")
            .0;
        assert_eq!(driver, "~seen", "{out}");
        assert!(out.contains("    wire drst_n;\n"), "{out}");
        assert!(out.contains(".r(drst_n)"), "{out}");
        assert!(
            out.starts_with(&format!(
                "{TIMESCALE}\nmodule Gen (\n    input wire dclk,\n    input wire drst_n,"
            )),
            "{out}"
        );
        let top = &out[out.find("module T (").expect("the top module")..];
        assert!(!top.contains("input wire drst_n"), "{top}");
    }

    #[test]
    fn a_domain_without_reset_checks_assertions_at_every_edge() {
        let out = verilog(
            "domain D { clock: c }
            module M(a: in bool @D) -> (y: out bool @D) @D { y = a; assert a; }",
        );
        assert!(
            out.contains(
                "    always @(posedge c) begin\n        if (!a) $error(\"assert failed\");\n    end"
            ),
            "{out}"
        );
    }

    #[test]
    fn messages_print_as_written() {
        assert_eq!(string_literal("50% \"done\""), r#""50%% \"done\"""#);
        assert_eq!(
            string_literal("`a`\\\n\u{e9}"),
            r#""\140a\140\\\n\303\251""#
        );
    }

    #[test]
    fn escaped_names_in_assertions_keep_their_terminating_space() {
        let out = verilog(
            "module M(a: in u<4>) -> (y: out u<4>) {
                let logic = a != 3;
                let bit = a != 4;
                y = a;
                comb {
                    if logic {
                        assert logic;
                        cover bit;
                    }
                }
            }",
        );
        assert!(
            out.contains("if (\\logic  && !\\logic ) $error(\"assert failed\");"),
            "{out}"
        );
        assert!(
            out.contains("if (\\logic  && \\bit  && !_cover0) begin"),
            "{out}"
        );
    }

    #[test]
    fn extern_instances_use_their_external_names_and_parameters() {
        let out = verilog(
            r#"domain Pix { clock: clk_pix, reset: rst_pix sync high, period_ps: 40_000 }
            domain Fb { clock: clk_fb, period_ps: 10_000 }
            domain Spare { clock: clk_spare, period_ps: 5_000 }
            const OFF: s<4> = -3;

            #[name("PLLE2_BASE"), params(MULT = 10, BIG = 1 << 40, OFF = OFF, MODE = "x\"y")]
            extern module Pll(
                #[name("CLKIN1")] clk_in: in clock @Sys,
                #[name("CLKFBIN")] fb_in: in clock @Fb,
            ) -> (
                #[name("CLKOUT0")] clk_out: out clock @Pix,
                #[name("CLKOUT1")] spare: out clock @Spare,
                #[name("CLKFBOUT")] fb_out: out clock @Fb,
                #[name("LOCKED")] locked: out bool,
            );

            extern module Pad(i: in bool, io: inout bool) -> ();

            #[top]
            module Top(a: in bool, pad: inout bool) -> (count: out u<4> @Pix) {
                let pll = Pll();
                Pad(a, pad);
                reg c: u<4> @Pix = 0;
                c.next = c +% 1;
                count = c;
            }"#,
        );
        // Only `Top` is emitted. Its ports are `Sys`'s clock for the PLL, the
        // reset of `Pix`, and `inout` ports after the outputs.
        assert_eq!(out.matches("endmodule").count(), 1, "{out}");
        assert!(
            out.contains(
                "module Top (\n    input wire clk,\n    input wire rst_pix,\n    input wire a,\n    output wire [3:0] count,\n    inout wire pad\n);"
            ),
            "{out}"
        );
        // The clocks it sources and needs are wires, and the spare output is unconnected.
        assert!(
            out.contains("    wire clk_pix;\n    wire clk_fb;\n"),
            "{out}"
        );
        assert!(
            out.contains(
                r#"    /* verilator lint_off PINCONNECTEMPTY */
    PLLE2_BASE #(.MULT(10), .BIG(41'd1099511627776), .OFF(-4'sd3), .MODE("x\"y")) pll (.CLKIN1(clk), .CLKFBIN(clk_fb), .CLKOUT0(clk_pix), .CLKOUT1(), .CLKFBOUT(clk_fb), .LOCKED());
    /* verilator lint_on PINCONNECTEMPTY */"#
            ),
            "{out}"
        );
        assert!(out.contains(", .io(pad));"), "{out}");
    }

    #[test]
    fn parameters_print_as_verilog_literals() {
        let int = |value: i64| param_literal(&Param::Int(value.into()));
        assert_eq!(int(i64::from(i32::MAX)), "2147483647");
        assert_eq!(int(i64::from(i32::MIN)), "-2147483648");
        assert_eq!(int(1 << 31), "32'd2147483648");
        assert_eq!(int(-(1 << 31) - 1), "-33'sd2147483649");
        assert_eq!(param_literal(&Param::Bool(false)), "1'b0");
        assert_eq!(param_literal(&Param::Str("a\\%\n".into())), r#""a\\%\n""#);
        let constant = |value: u64, width: u32, signed: bool| {
            param_literal(&Param::Constant {
                bits: Bits::from_u64(value, width),
                signed,
            })
        };
        assert_eq!(constant(200, 8, false), "8'd200");
        assert_eq!(constant(5, 8, true), "8'sd5");
        assert_eq!(constant(0x80, 8, true), "-8'sd128");
    }

    #[test]
    fn escaped_names_in_clock_and_inout_connections_keep_their_terminating_space() {
        let out = verilog(
            "domain D { clock: int, period_ps: 10_000 }
            extern module Ip(c: in clock @D, io: inout bool) -> ();
            extern module Osc() -> (o: out clock @D);
            module Use() -> (y: out bool @D) {
                reg r: bool @D = false;
                r.next = !r;
                y = r;
            }
            #[top]
            module Top(logic: inout bool) -> (y: out bool @D) {
                let osc = Osc();
                Ip(logic);
                y = Use();
            }",
        );
        assert!(out.contains("wire \\int ;"), "{out}");
        assert!(out.contains("(.o(\\int ));"), "{out}");
        assert!(out.contains("(.c(\\int ), .io(\\logic ));"), "{out}");
        assert!(out.contains("(.\\int (\\int ), .y("), "{out}");
    }

    #[test]
    fn constants_print_where_they_are_read() {
        let out = verilog(
            "module M(en: in bool) -> (count: out u<8>) {
                reg c: u<8> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }",
        );
        assert!(out.contains(" = c + 8'd1;"), "{out}");
        assert!(!out.contains(" = 8'd1;"), "{out}");
    }

    #[test]
    fn a_selected_constant_keeps_its_wire() {
        let out = verilog(
            "struct Cfg { step: u<8>, limit: u<8> }
            const CFG: Cfg = Cfg { step: 3, limit: 12 };
            module M(x: in u<8>) -> (y: out u<8>) { y = x +% CFG.step; }",
        );
        let declaration = out
            .lines()
            .find(|line| line.ends_with(" = 16'h30c;"))
            .unwrap_or_else(|| panic!("{out}"));
        let base = declaration
            .trim()
            .strip_prefix("wire [15:0] ")
            .and_then(|rest| rest.strip_suffix(" = 16'h30c;"))
            .unwrap_or_else(|| panic!("{out}"));
        assert!(out.contains(&format!(" = {base}[15:8];")), "{out}");
        assert!(!out.contains("16'h30c["), "{out}");
    }

    #[test]
    fn aliases_are_not_declared() {
        let out = verilog(
            "module Pass(x: in u<4>) -> (y: out u<4>) { y = x; }
            #[top]
            module Top(a: in u<4>) -> (y: out u<4>) { y = Pass(a); }",
        );
        assert!(out.contains("    assign y = x;\n"), "{out}");
        assert!(out.contains(" (.x(a), .y(_t"), "{out}");
        assert!(!out.contains(" = a;"), "{out}");
        assert!(!out.contains(" = x;\n    assign"), "{out}");
    }

    #[test]
    fn named_wires_take_the_operator_of_their_temporary() {
        let out = verilog(
            "module M(a: in u<4>, b: in u<4>) -> (y: out u<4>) {
                reg r: u<4> = 0;
                let sum = a +% b;
                let held = r;
                r.next = sum;
                y = held;
            }",
        );
        assert!(out.contains("    wire [3:0] sum = a + b;\n"), "{out}");
        assert!(out.contains("    wire [3:0] held = r;\n"), "{out}");
        assert!(out.contains("r <= sum;"), "{out}");
        assert!(out.contains("assign y = held;"), "{out}");
    }

    #[test]
    fn an_output_takes_the_operator_of_a_temporary_only_it_reads() {
        let out = verilog(
            "module M(a: in u<4>, b: in u<4>, s: in s<4>) -> (y: out u<4>, z: out s<4>) {
                y = a +% b;
                z = s +% s;
            }",
        );
        assert!(out.contains("    assign y = a + b;\n"), "{out}");
        assert!(out.contains("    wire [3:0] _t6 = _t2 + _t2;\n"), "{out}");
        assert!(out.contains("    assign z = $signed(_t6);\n"), "{out}");
    }

    #[test]
    fn identical_expressions_print_as_one_wire() {
        let out = verilog(
            "module M(a: in u<4>) -> (y: out u<4>, z: out u<4>) {
                reg r: u<4> = 0;
                r.next = a +% 1;
                y = a +% 1;
                z = r;
            }",
        );
        assert_eq!(out.matches(" = a + 4'd1;").count(), 1, "{out}");
        let line = out
            .lines()
            .find(|line| line.ends_with(" = a + 4'd1;"))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().strip_prefix("wire [3:0] ").unwrap();
        let wire = wire.strip_suffix(" = a + 4'd1;").unwrap();
        // Two readers, so the output names the wire.
        assert!(out.contains(&format!("r <= {wire};")), "{out}");
        assert!(out.contains(&format!("assign y = {wire};")), "{out}");
    }

    #[test]
    fn a_later_equal_expression_names_the_wire_that_took_it() {
        let out = verilog(
            "module M(a: in u<4>, b: in u<4>) -> (y: out u<4>, z: out u<4>) {
                reg r: u<4> = 0;
                let sum = a +% b;
                r.next = sum;
                y = a +% b;
                z = r;
            }",
        );
        assert!(out.contains("    wire [3:0] sum = a + b;\n"), "{out}");
        assert_eq!(out.matches("a + b").count(), 1, "{out}");
        assert!(out.contains("assign y = sum;"), "{out}");
    }

    #[test]
    fn unread_signals_are_not_emitted_whatever_their_name() {
        // The first assignment to `y` leaves `a + b` unread.
        let out = verilog(
            "module M(a: in u<4>, b: in u<4>) -> (y: out u<4>) {
                let debug = a ^ b;
                #[name(\"probe\")]
                let pinned = a & b;
                comb {
                    y = a +% b;
                    y = a -% b;
                }
            }",
        );
        assert!(!out.contains("a + b"), "{out}");
        assert!(!out.contains("debug"), "{out}");
        assert!(!out.contains("probe"), "{out}");
        assert!(!out.contains("lint_off"), "{out}");
        assert!(out.contains("assign y = a - b;"), "{out}");
    }

    #[test]
    fn an_unread_ordering_waives_nothing() {
        let out = verilog(
            "module M(a: in u<4>, b: in u<4>) -> (y: out bool) {
                comb {
                    y = a < b;
                    y = a == b;
                }
            }",
        );
        assert!(!out.contains("CMPCONST"), "{out}");
        assert!(!out.contains("UNSIGNED"), "{out}");
    }

    #[test]
    fn literals_are_bits_decimal_or_hex() {
        let out = verilog(
            "module M(a: in u<8>, b: in bool) -> (y: out u<8>, z: out u<8>, w: out bool) {
                reg r: u<8> = 0x9e;
                r.next = a;
                y = a ^ 200;
                z = r +% 9;
                w = b == true;
            }",
        );
        assert!(out.contains("assign y = a ^ 8'hc8;"), "{out}");
        assert!(out.contains("assign z = r + 8'd9;"), "{out}");
        assert!(out.contains("assign w = b == 1'b1;"), "{out}");
        assert!(out.contains("initial r = 8'h9e;"), "{out}");
        assert!(out.contains("r <= 8'h9e;"), "{out}");
    }

    #[test]
    fn a_constant_shift_amount_is_a_plain_number() {
        let out = verilog(
            "fn shl(x: u<64>, n: u<64>) -> u<64> { x << n }
            module M(x: in u<128>, s: in s<8>, w: in u<64>) -> (y: out u<128>, z: out s<8>, v: out u<64>) {
                y = x << 23;
                z = s >> 1;
                v = shl(w, 0x80000000);
            }",
        );
        assert!(out.contains("assign y = x << 23;"), "{out}");
        assert!(out.contains(" = $unsigned($signed(_t"), "{out}");
        assert!(out.contains(") >>> 1);"), "{out}");
        // An unsized number has 32 bits, so a larger amount stays sized.
        assert!(out.contains("assign v = w << 64'h80000000;"), "{out}");
    }

    #[test]
    fn an_unread_sync_read_is_not_emitted_with_its_address_register() {
        // The first assignment to `y` leaves the read unread.
        let out = verilog(
            "module M(we: in bool, a: in u<2>, d: in u<4>) -> (y: out u<4>) {
                #[read_during_write(new)]
                mem ram: [u<4>; 4];
                comb {
                    if we { ram.write(a, d); }
                    y = ram.read(a);
                    y = d;
                }
            }",
        );
        assert!(!out.contains("reg [1:0]"), "{out}");
        // Nothing else reads the memory, so it goes too, and so do its
        // write port and the clock.
        assert!(!out.contains("ram"), "{out}");
        assert!(waived(&out, "input wire we,"), "{out}");
        assert!(waived(&out, "input wire clk,"), "{out}");
        assert!(out.contains("assign y = d;"), "{out}");
    }

    #[test]
    fn an_unread_register_is_not_emitted_with_what_only_it_reads() {
        let out = verilog(
            "module M(a: in u<8>, b: in u<8>) -> (y: out u<8>, z: out u<8>) {
                reg spare: u<8> = 0;
                spare.next = a +% b;
                reg kept: u<8> = 0;
                kept.next = a ^ b;
                y = a;
                z = kept;
            }",
        );
        assert!(!out.contains("a + b"), "{out}");
        assert!(!out.contains("spare"), "{out}");
        assert!(out.contains("    reg [7:0] kept;\n"), "{out}");
        assert!(out.contains(" = a ^ b;"), "{out}");
    }

    #[test]
    fn an_unread_named_wire_leaves_its_temporary_to_the_next() {
        let out = verilog(
            "module M(a: in u<4>, b: in u<4>) -> (y: out u<4>) {
                reg r: u<4> = 0;
                let first = a +% b;
                let second = a +% b;
                r.next = second;
                y = r;
            }",
        );
        assert!(!out.contains("first"), "{out}");
        assert!(out.contains("    wire [3:0] second = a + b;\n"), "{out}");
        assert!(out.contains("r <= second;"), "{out}");
    }

    #[test]
    fn a_clock_nothing_emitted_reads_is_waived() {
        let out = verilog(
            "module M(a: in u<8>) -> (y: out u<8>) {
                reg spare: u<8> = 0;
                spare.next = a;
                y = a;
            }",
        );
        assert!(!out.contains("always"), "{out}");
        assert!(waived(&out, "input wire clk,"), "{out}");
        assert!(waived(&out, "input wire rst,"), "{out}");
    }
}
