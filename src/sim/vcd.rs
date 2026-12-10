//! VCD traces of a simulation.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::ir::{
    Clocking, Design, Domain, DomainId, Edge, MemoryId, NodeId, NodeKind, Placement, Signal,
};
use crate::verilog::{SignalNames, signal_names};

use super::Value;

/// A trace being written: each traced value with its last written value.
pub(crate) struct Tracer {
    out: BufWriter<File>,
    signals: Vec<Traced>,
    clocks: Vec<ClockTrace>,
    resets: Vec<ResetTrace>,
    /// The start time while the initial dump is not written yet.
    start: Option<u64>,
    /// The time of the last timestamp written.
    written: Option<u64>,
    /// The first write that failed.
    error: Option<io::Error>,
}

/// A value the trace holds: a node of the flattened module, or a word of
/// one of its memories.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Probe {
    Node(NodeId),
    Word(MemoryId, u32),
}

/// A traced value and its identifier code.
struct Traced {
    probe: Probe,
    code: String,
    last: Option<Value>,
}

/// A domain's clock: its level, and the time it falls to its inactive level.
struct ClockTrace {
    domain: DomainId,
    code: String,
    active: bool,
    half_period: u64,
    level: Option<bool>,
    falls: Option<u64>,
}

/// A domain's reset and the level last written, `None` for poison.
struct ResetTrace {
    domain: DomainId,
    code: String,
    level: Option<Option<bool>>,
}

/// One scope's declarations, before codes are given.
struct Scope {
    name: String,
    vars: Vec<Var>,
    children: Vec<usize>,
}

/// A declared variable: what it traces, its name, width and whether it
/// holds state, as a register or a memory word does.
struct Var {
    traced: Source,
    name: String,
    width: u32,
    register: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Source {
    Value(Probe),
    Clock(DomainId),
    Reset(DomainId),
}

impl Tracer {
    /// Creates the trace file at `path` and writes its declarations: one
    /// scope per placement of a module instance in the flattened `design`.
    pub(crate) fn create(
        path: &Path,
        design: &Design,
        placements: &[Placement],
    ) -> io::Result<Self> {
        let names = signal_names(design);
        let mut scopes: Vec<Scope> = placements
            .iter()
            .map(|placement| scope(design, placement, placements, &names))
            .collect();
        for (index, placement) in placements.iter().enumerate() {
            if let Some((parent, _)) = placement.parent {
                scopes[parent].children.push(index);
            }
        }

        let mut tracer = Self {
            out: BufWriter::new(File::create(path)?),
            signals: Vec::new(),
            clocks: Vec::new(),
            resets: Vec::new(),
            start: None,
            written: None,
            error: None,
        };

        let mut header = String::new();
        writeln!(header, "$version wire $end").unwrap();
        writeln!(header, "$timescale 1ps $end").unwrap();
        let mut codes: HashMap<Source, String> = HashMap::new();
        tracer.declare(&scopes, 0, &mut codes, &mut header, design);
        writeln!(header, "$enddefinitions $end").unwrap();
        tracer.out.write_all(header.as_bytes())?;
        Ok(tracer)
    }

    /// Writes the declarations of scope `index` and those nested in it,
    /// giving each traced value a code the first time it is declared.
    fn declare(
        &mut self,
        scopes: &[Scope],
        index: usize,
        codes: &mut HashMap<Source, String>,
        out: &mut String,
        design: &Design,
    ) {
        let scope = &scopes[index];
        writeln!(out, "$scope module {} $end", scope.name).unwrap();
        for var in &scope.vars {
            let code = match codes.get(&var.traced) {
                Some(code) => code.clone(),
                None => {
                    let code = identifier_code(codes.len());
                    codes.insert(var.traced, code.clone());
                    self.trace(var.traced, code.clone(), design);
                    code
                }
            };
            let kind = if var.register { "reg" } else { "wire" };
            let range = match var.width {
                1 => String::new(),
                width => format!(" [{}:0]", width - 1),
            };
            let (name, width) = (&var.name, var.width);
            writeln!(out, "$var {kind} {width} {code} {name}{range} $end").unwrap();
        }
        for &child in &scope.children {
            self.declare(scopes, child, codes, out, design);
        }
        writeln!(out, "$upscope $end").unwrap();
    }

    /// Starts tracing `source` under `code`.
    fn trace(&mut self, source: Source, code: String, design: &Design) {
        match source {
            Source::Value(probe) => self.signals.push(Traced {
                probe,
                code,
                last: None,
            }),
            Source::Clock(domain) => {
                let settings = design.domain(domain);
                self.clocks.push(ClockTrace {
                    domain,
                    code,
                    active: settings.edge == Edge::Rising,
                    half_period: settings.period_ps / 2,
                    level: None,
                    falls: None,
                });
            }
            Source::Reset(domain) => self.resets.push(ResetTrace {
                domain,
                code,
                level: None,
            }),
        }
    }

    /// Writes every value that changed since the last sample, at `time`.
    /// `value` gives a traced value now and `reset` the level of a domain's
    /// reset, `None` where it is poison. The first sample starts the trace,
    /// whose initial dump is written once time moves on.
    pub(crate) fn sample(
        &mut self,
        time: u64,
        value: impl Fn(Probe) -> Value,
        reset: impl Fn(DomainId) -> Option<bool>,
    ) {
        if self.written.is_none() && self.start.is_none() {
            self.start = Some(time);
        }
        self.dump_before(time);
        let dumping = self.start.is_some();
        if !dumping {
            self.fall_until(time);
        }

        let mut lines = Vec::new();
        for signal in &mut self.signals {
            let now = value(signal.probe);
            if signal.last.as_ref() != Some(&now) {
                lines.push(vector(&now, &signal.code));
                signal.last = Some(now);
            }
        }
        for trace in &mut self.resets {
            let level = reset(trace.domain);
            if trace.level != Some(level) {
                lines.push(scalar(level, &trace.code));
                trace.level = Some(level);
            }
        }
        if !dumping {
            self.stamp(time);
            lines.into_iter().for_each(|line| self.line(line));
        }
    }

    /// Writes the active edges of `domains` at `time`.
    pub(crate) fn edges(&mut self, time: u64, domains: &[DomainId]) {
        self.dump_before(time);
        let dumping = self.start.is_some();
        if !dumping {
            self.fall_until(time);
        }
        let mut lines = Vec::new();
        for clock in self
            .clocks
            .iter_mut()
            .filter(|clock| domains.contains(&clock.domain))
        {
            if clock.level != Some(clock.active) {
                lines.push(bit(clock.active, &clock.code));
                clock.level = Some(clock.active);
            }
            clock.falls = (clock.half_period > 0).then(|| time + clock.half_period);
        }
        if !dumping {
            self.stamp(time);
            lines.into_iter().for_each(|line| self.line(line));
        }
    }

    /// Writes the initial dump if `time` is after the start time.
    fn dump_before(&mut self, time: u64) {
        if self.start.is_some_and(|start| start < time) {
            self.dump();
        }
    }

    /// Writes the initial dump: every value at the start time, and a clock
    /// without an edge then at its inactive level.
    fn dump(&mut self) {
        let Some(start) = self.start.take() else {
            return;
        };
        self.stamp(start);
        let mut lines = vec!["$dumpvars".to_string()];
        for clock in &mut self.clocks {
            let level = *clock.level.get_or_insert(!clock.active);
            lines.push(bit(level, &clock.code));
        }
        for signal in &self.signals {
            let last = signal
                .last
                .as_ref()
                .expect("the first sample sets every value");
            lines.push(vector(last, &signal.code));
        }
        for reset in &self.resets {
            let level = reset.level.expect("the first sample sets every reset");
            lines.push(scalar(level, &reset.code));
        }
        lines.push("$end".to_string());
        lines.into_iter().for_each(|line| self.line(line));
    }

    /// Ends the trace at `time` and flushes it. Returns the first error
    /// writing it.
    pub(crate) fn finish(mut self, time: u64) -> io::Result<()> {
        self.dump();
        self.fall_until(time);
        self.stamp(time);
        if let Err(error) = self.out.flush() {
            self.error.get_or_insert(error);
        }
        match self.error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Writes each clock that falls to its inactive level at or before `time`, in time order.
    fn fall_until(&mut self, time: u64) {
        loop {
            let next = self
                .clocks
                .iter()
                .filter_map(|clock| clock.falls)
                .filter(|&at| at <= time)
                .min();
            let Some(at) = next else {
                return;
            };
            self.stamp(at);
            let mut lines = Vec::new();
            for clock in self
                .clocks
                .iter_mut()
                .filter(|clock| clock.falls == Some(at))
            {
                clock.falls = None;
                if clock.level != Some(!clock.active) {
                    lines.push(bit(!clock.active, &clock.code));
                    clock.level = Some(!clock.active);
                }
            }
            lines.into_iter().for_each(|line| self.line(line));
        }
    }

    /// Writes the timestamp `time` unless it is the last one written.
    fn stamp(&mut self, time: u64) {
        if self.written != Some(time) {
            self.written = Some(time);
            self.line(format!("#{time}"));
        }
    }

    fn line(&mut self, line: String) {
        if self.error.is_some() {
            return;
        }
        if let Err(error) = writeln!(self.out, "{line}") {
            self.error = Some(error);
        }
    }
}

/// The declarations of the scope of `placement`, one of `placements`.
fn scope(
    design: &Design,
    placement: &Placement,
    placements: &[Placement],
    names: &[Option<SignalNames>],
) -> Scope {
    let module = design.module(placement.module);
    let signals = names[placement.module.0 as usize]
        .as_ref()
        .expect("a placed module is emitted");
    let name = match placement.parent {
        None => plain(module.name.as_str()).to_string(),
        Some((parent, instance)) => {
            let instantiating = placements[parent].module;
            let names = names[instantiating.0 as usize]
                .as_ref()
                .expect("a placed module is emitted");
            plain(&names.instances[instance.0 as usize]).to_string()
        }
    };

    let at = |node: NodeId| Source::Value(Probe::Node(NodeId(placement.base + node.0)));
    let mut vars = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |vars: &mut Vec<Var>, traced, name: &str, width, register| {
        if seen.insert(name.to_string()) {
            vars.push(Var {
                traced,
                name: name.to_string(),
                width,
                register,
            });
        }
    };

    for clocking in module.clock_ports() {
        let (traced, name) = clock_var(design.domain(clocking.domain), clocking);
        add(&mut vars, traced, name, 1, false);
    }
    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Input(port) = node.kind {
            let input = &module.inputs[port];
            let traced = at(NodeId(index as u32));
            add(&mut vars, traced, input.name.as_str(), input.width, false);
        }
    }
    for output in &module.outputs {
        let traced = at(output.node());
        add(&mut vars, traced, output.name.as_str(), output.width, false);
    }
    for (index, node) in module.nodes.iter().enumerate() {
        if node.name.is_none() {
            continue;
        }
        let traced = at(NodeId(index as u32));
        let register = matches!(node.kind, NodeKind::Reg { .. });
        add(
            &mut vars,
            traced,
            plain(&signals.nodes[index]),
            node.width,
            register,
        );
    }
    for &tag in &signals.tags {
        let traced = at(tag);
        let width = module.node(tag).width;
        add(
            &mut vars,
            traced,
            plain(&signals.nodes[tag.0 as usize]),
            width,
            false,
        );
    }
    for (index, memory) in module.memories.iter().enumerate() {
        if !memory.traced {
            continue;
        }
        let id = MemoryId(placement.memories + index as u32);
        let name = plain(&signals.memories[index]);
        for word in 0..memory.depth {
            let traced = Source::Value(Probe::Word(id, word));
            add(
                &mut vars,
                traced,
                &format!("{name}[{word}]"),
                memory.width,
                true,
            );
        }
    }

    Scope {
        name,
        vars,
        children: Vec::new(),
    }
}

/// What a clock or reset port traces, and its name.
fn clock_var(domain: &Domain, clocking: Clocking) -> (Source, &str) {
    match clocking.signal {
        Signal::Clock => (Source::Clock(clocking.domain), domain.clock.as_str()),
        Signal::Reset => {
            let reset = domain.reset.as_ref().expect("a domain with a reset");
            (Source::Reset(clocking.domain), reset.name.as_str())
        }
    }
}

/// A Verilog identifier without the escape: `\wire ` is `wire`.
fn plain(name: &str) -> &str {
    name.strip_prefix('\\').map_or(name, str::trim_end)
}

/// The identifier code of the `index`th traced value: printable ASCII
/// characters in base 94.
fn identifier_code(mut index: usize) -> String {
    let mut code = String::new();
    loop {
        code.push(char::from(b'!' + (index % 94) as u8));
        index /= 94;
        if index == 0 {
            return code;
        }
        index -= 1;
    }
}

fn bit(level: bool, code: &str) -> String {
    format!("{}{code}", u8::from(level))
}

/// A scalar value change, `x` for `None`.
fn scalar(level: Option<bool>, code: &str) -> String {
    match level {
        Some(level) => bit(level, code),
        None => format!("x{code}"),
    }
}

/// A value change: a scalar for one bit, else a vector, with `x` for each poisoned bit.
fn vector(value: &Value, code: &str) -> String {
    let digit = |index: u32| match (value.poison.bit(index), value.bits.bit(index)) {
        (true, _) => 'x',
        (false, true) => '1',
        (false, false) => '0',
    };
    match value.width() {
        1 => format!("{}{code}", digit(0)),
        width => {
            let digits: String = (0..width).rev().map(digit).collect();
            format!("b{digits} {code}")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::bits::Bits;
    use crate::compile::compile;
    use crate::sim::Simulator;
    use crate::source::SourceId;
    use crate::testbench::scratch_directory;

    use super::identifier_code;

    /// Simulates `source`, tracing from time 0, with `run` driving the
    /// simulator, and returns the trace.
    fn trace(source: &str, run: impl FnOnce(&mut Simulator)) -> String {
        let design = compile(SourceId::new(0), source).unwrap();
        let design = design.simulation().unwrap();
        let directory = scratch_directory();
        let path = directory.join("trace.vcd");
        let mut simulator = Simulator::new(&design);
        simulator.vcd(&design, &path).unwrap();
        run(&mut simulator);
        simulator.close_vcd().unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_dir_all(&directory);
        text
    }

    /// The part of `text` after `$enddefinitions $end`.
    fn changes(text: &str) -> &str {
        text.split_once("$enddefinitions $end\n").unwrap().1
    }

    #[test]
    fn a_counter_traces_its_ports_registers_and_clock() {
        let text = trace(
            "domain Fast { clock: clk, reset: rst sync high, period_ps: 10 }
            module Top(en: in bool) -> (count: out u<2>) @Fast {
                reg c: u<2> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }",
            |simulator| {
                simulator.set("en", Bits::from_bool(true)).unwrap();
                let domain = simulator.next_edge().unwrap().1[0];
                simulator.step(domain).unwrap();
                simulator.step(domain).unwrap();
                simulator.run_for(7).unwrap();
            },
        );
        assert_eq!(
            text,
            "$version wire $end
$timescale 1ps $end
$scope module Top $end
$var wire 1 ! clk $end
$var wire 1 \" rst $end
$var wire 1 # en $end
$var wire 2 $ count [1:0] $end
$var reg 2 % c [1:0] $end
$upscope $end
$enddefinitions $end
#0
$dumpvars
1!
1#
b01 $
b01 %
0\"
$end
#5
0!
#10
1!
b10 $
b10 %
#15
0!
#17
"
        );
    }

    #[test]
    fn instances_are_nested_scopes_named_as_in_verilog() {
        let text = trace(
            "module Leaf(x: in u<4>) -> (y: out u<4>) {
                reg r: u<4> = 0;
                r.next = x;
                y = r;
            }
            #[top]
            module Top(a: in u<4>) -> (b: out u<4>) {
                for i in 0..2 {
                    let leaf = Leaf(a);
                }
                #[name(\"keep\")] let inner = Leaf(a);
                let wire = inner;
                b = wire;
            }",
            |_| {},
        );
        let scopes: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("$scope") || line.starts_with("$upscope"))
            .collect();
        assert_eq!(
            scopes,
            [
                "$scope module Top $end",
                "$scope module leaf_0 $end",
                "$upscope $end",
                "$scope module leaf_1 $end",
                "$upscope $end",
                "$scope module keep $end",
                "$upscope $end",
                "$upscope $end",
            ]
        );
        // An escaped name is traced without its escape.
        assert!(text.contains(" wire [3:0] $end"), "{text}");
    }

    #[test]
    fn unnamed_instances_and_models_are_scopes_named_as_in_verilog() {
        // The extern instance without outputs is left out of the simulation.
        let text = trace(
            "module Leaf(x: in u<4>) -> (y: out u<4>) {
                reg r: u<4> = 0;
                r.next = x;
                y = r;
            }
            module Model(a: in u<4>) -> (y: out u<4>) { y = a; }
            extern module Probe(a: in u<4>) -> ();
            #[sim(Model)]
            extern module Ip(a: in u<4>) -> (y: out u<4>);
            #[top]
            module Top(a: in u<4>) -> (b: out u<4>, c: out u<4>) {
                let probe = Probe(a);
                b = Leaf(a);
                c = Ip(a);
            }",
            |_| {},
        );
        let scopes: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("$scope"))
            .collect();
        assert_eq!(
            scopes,
            [
                "$scope module Top $end",
                "$scope module Leaf_0 $end",
                "$scope module Ip_0 $end",
            ]
        );
    }

    #[test]
    fn a_model_keeps_its_names_when_its_extern_instance_shares_one() {
        let text = trace(
            "module Model(a: in u<4>) -> (y: out u<4>) {
                let m = a +% 1;
                y = m;
            }
            #[sim(Model)]
            extern module Ip(a: in u<4>) -> (y: out u<4>);
            #[top]
            module Top(a: in u<4>) -> (b: out u<4>, c: out u<4>) {
                let m = Ip(a);
                b = m;
                let direct = Model(a);
                c = direct;
            }",
            |_| {},
        );
        assert!(!text.contains("m_1"), "{text}");
        let named = text
            .lines()
            .filter(|line| line.starts_with("$var") && line.contains(" m [3:0] "))
            .count();
        assert_eq!(named, 2, "{text}");
    }

    #[test]
    fn the_tag_of_a_named_value_is_traced_under_its_verilog_name() {
        let text = trace(
            "enum State { Idle, Run(u<4>) }
            module Top(go: in bool) -> (busy: out bool) {
                reg state: State = State::Idle;
                state.next = match state { State::Idle => if go { State::Run(2) } else { state }, State::Run(_) => State::Idle };
                busy = match state { State::Run(_) => true, _ => false };
            }",
            |_| {},
        );
        assert!(text.contains(" state_tag $end"), "{text}");
        assert!(!text.contains("_is_"), "{text}");
    }

    #[test]
    fn poison_is_x_and_inputs_change_when_set() {
        let text = trace(
            "domain Slow { clock: clk, period_ps: 100 }
            module Top(a: in u<2>) -> (b: out u<2>, p: out bool, q: out u<2>) @Slow {
                reg r: u<2> = 0;
                reg never: u<2>;
                r.next = a;
                never.next = never;
                b = r;
                p = a == 1;
                q = never;
            }",
            |simulator| {
                simulator.run_for(30).unwrap();
                simulator.set("a", Bits::from_u64(1, 2)).unwrap();
                simulator.run_for(30).unwrap();
            },
        );
        let changes = changes(&text);
        assert!(changes.contains("bxx %"), "{changes}");
        // The edge at 0 loads `a`, then `a` changes at 30, where it is set.
        assert!(
            changes.ends_with("#30\nb01 \"\n1$\n#50\n0!\n#60\n"),
            "{changes}"
        );
    }

    #[test]
    fn falling_edge_clocks_and_low_resets_show_their_levels() {
        let text = trace(
            "domain Neg { clock: clk_n, reset: rst_n async low, edge: falling, period_ps: 4 }
            module Top() -> (q: out bool) @Neg {
                reg r: bool = false;
                r.next = !r;
                q = r;
            }",
            |simulator| {
                let domain = simulator.next_edge().unwrap().1[0];
                simulator.reset(domain, 2).unwrap();
            },
        );
        // The clock is active low, so it is low after the edge at 0. The
        // reset port is low while asserted, from 0 to the second edge, at 4.
        assert_eq!(
            changes(&text),
            "#0\n$dumpvars\n0!\n0#\n0$\n0\"\n$end\n#2\n1!\n#4\n0!\n1\"\n"
        );
    }

    #[test]
    fn memory_words_are_registers_that_change_when_written() {
        let text = trace(
            "domain Fast { clock: clk, period_ps: 10 }
            module Top(we: in bool, wa: in u<1>, wd: in u<4>) -> (q: out u<4>) @Fast {
                #[read(async)] mem ram: [u<4>; 2];
                comb { if we { ram.write(wa, wd); } }
                q = ram.read(wa);
            }",
            |simulator| {
                simulator.set("we", Bits::from_bool(true)).unwrap();
                simulator.set("wa", Bits::from_u64(1, 1)).unwrap();
                simulator.set("wd", Bits::from_u64(5, 4)).unwrap();
                let domain = simulator.next_edge().unwrap().1[0];
                simulator.step(domain).unwrap();
                simulator.set("wd", Bits::from_u64(6, 4)).unwrap();
                simulator.step(domain).unwrap();
            },
        );
        // Word 0 is never written, so it stays poison.
        assert_eq!(
            text,
            "$version wire $end
$timescale 1ps $end
$scope module Top $end
$var wire 1 ! clk $end
$var wire 1 \" we $end
$var wire 1 # wa $end
$var wire 4 $ wd [3:0] $end
$var wire 4 % q [3:0] $end
$var reg 4 & ram[0] [3:0] $end
$var reg 4 ' ram[1] [3:0] $end
$upscope $end
$enddefinitions $end
#0
$dumpvars
1!
1\"
1#
b0110 $
b0101 %
bxxxx &
b0101 '
$end
#5
0!
#10
1!
b0110 %
b0110 '
"
        );
    }

    #[test]
    fn memories_are_traced_per_instance_after_the_other_signals() {
        let text = trace(
            "struct Pair { a: u<2>, b: bool }
            module Leaf(x: in u<2>) -> (y: out u<2>) {
                #[read(async)] mem store: [u<2>; 2];
                store.write(0, x);
                y = store.read(0);
            }
            #[top]
            module Top(a: in u<2>) -> (b: out u<2>, c: out u<2>, busy: out bool) {
                reg r: bool = false;
                r.next = !r;
                busy = r;
                b = Leaf(a);
                c = Leaf(a +% 1);
                #[name(\"pairs\")] mem p: [Pair; 2] = [Pair { a: 1, b: true }, Pair { a: 2, b: false }];
                mem unread: [u<3>; 1];
                unread.write(0, 1);
                mem deep: [bool; 33];
                #[trace] mem deeper: [bool; 33];
                #[trace(false)] mem hidden: [bool; 1];
            }",
            |simulator| {
                let domain = simulator.next_edge().unwrap().1[0];
                simulator.set("a", Bits::from_u64(2, 2)).unwrap();
                simulator.step(domain).unwrap();
            },
        );
        let vars: Vec<&str> = text
            .lines()
            .filter(|line| {
                line.starts_with("$scope") || line.contains("[0]") || line.contains(" r $end")
            })
            .collect();
        assert_eq!(
            vars,
            [
                "$scope module Top $end",
                "$var reg 1 ' r $end",
                "$var reg 3 ( pairs[0] [2:0] $end",
                "$var reg 3 * unread[0] [2:0] $end",
                "$var reg 1 + deeper[0] $end",
                "$scope module Leaf_0 $end",
                "$var reg 2 N store[0] [1:0] $end",
                "$scope module Leaf_1 $end",
                "$var reg 2 R store[0] [1:0] $end",
            ],
            "{text}"
        );
        assert!(text.contains(" deeper[32] $end"), "{text}");
        assert!(
            !text.contains(" deep[") && !text.contains("hidden"),
            "{text}"
        );
        // Each instance's word holds what that instance writes.
        assert!(
            text.contains("\nb10 N\n") && text.contains("\nb11 R\n"),
            "{text}"
        );
        assert!(
            text.contains("\nb011 (\n") && text.contains("\nb001 *\n"),
            "{text}"
        );
    }

    #[test]
    fn memories_keep_their_verilog_names_without_the_escape() {
        let text = trace(
            "module Top(d: in u<8>) -> (q: out u<8>) {
                #[read(async)] mem table: [u<8>; 1];
                table.write(0, d);
                q = table.read(0);
                for i in 0..2 {
                    mem m: [u<8>; 1];
                    m.write(0, d);
                }
            }",
            |_| {},
        );
        for name in ["table[0]", "m_0[0]", "m_1[0]"] {
            assert!(text.contains(&format!(" {name} [7:0] $end")), "{text}");
        }
    }

    #[test]
    fn identifier_codes_are_printable_and_distinct() {
        assert_eq!(identifier_code(0), "!");
        assert_eq!(identifier_code(93), "~");
        assert_eq!(identifier_code(94), "!!");
        let codes: std::collections::HashSet<String> = (0..20_000).map(identifier_code).collect();
        assert_eq!(codes.len(), 20_000);
        assert!(
            codes
                .iter()
                .flat_map(|code| code.chars())
                .all(|c| ('!'..='~').contains(&c))
        );
    }
}
