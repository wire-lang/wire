//! `wire formal`: bounded model checking of a design with one domain, by
//! the model checker Pono.

mod btor2;
mod eval;
mod model;
mod system;
#[cfg(test)]
mod tests;
mod witness;

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use crate::bits::Bits;
use crate::diagnostics::Diagnostic;
use crate::ir::{
    AssertionKind, Design, DomainId, Memory, Module, NodeId, NodeKind, Placement, ResetPolarity,
    memory_uses,
};
use crate::sim::vcd::{Probe, Tracer};
use crate::sim::{Observation, SimError, Value, reported, shown};
use crate::source::Span;
use crate::testing::{missing_model, never_hit, sim_diagnostic};

use btor2::Layout;
use eval::Replay;
use model::{Failure, Model};
use system::TermId;
use witness::{Answer, Witness};

pub struct Settings<'p> {
    /// The steps checked after the reset cycles, at least 1.
    pub depth: u64,
    /// Where the model is written.
    pub btor2: &'p Path,
    /// Where a counterexample's trace is written, if anywhere.
    pub vcd: Option<&'p Path>,
}

/// A line of the report.
pub enum Line {
    Text(String),
    Diagnostic(Diagnostic),
    /// Text that follows the location of the span.
    At(Span, String),
    /// The last line, `formal result: ok. <summary>` or
    /// `formal result: FAILED. <summary>`.
    Result {
        passed: bool,
        summary: String,
    },
}

pub struct Report {
    pub lines: Vec<Line>,
    pub passed: bool,
}

/// Checks `design` as `settings` say. Writes its model, runs Pono on it,
/// and replays each run Pono finds before reporting it.
pub fn check(design: &Design, settings: &Settings) -> Result<Report, Diagnostic> {
    let design = design
        .simulation()
        .map_err(|missing| missing_model(&missing))?;
    let (module, placements) = design.flatten();
    let domain = match used_domains(&module)[..] {
        [] => {
            return Ok(Report {
                lines: vec![Line::Result {
                    passed: true,
                    summary: "nothing to check".to_string(),
                }],
                passed: true,
            });
        }
        [(domain, _)] => domain,
        [first, second, ..] => return Err(multiple_domains(&design, first, second)),
    };

    let model = model::build(&design, &module, domain);
    let path = settings.btor2;
    let (text, layout) = btor2::write(&model.system);
    fs::write(path, text).map_err(|error| cannot_write(path, error))?;

    let check = Check {
        design: &design,
        module: &module,
        model: &model,
        domain,
        path,
        layout,
    };
    // The steps are numbered from 0.
    let bound = design.reset_cycles.saturating_add(settings.depth) - 1;
    match check.pono(Model::SAFETY, bound)? {
        Answer::Reached(witness) => check.counterexample(&witness, &placements, settings.vcd),
        Answer::Unreached => check.covers(bound, settings.depth),
    }
}

/// The domains that registers, memories and hardware assertions of `module`
/// use, ascending, each with the span of one user: a register if it has
/// one, else a memory or a sync read, else an assertion. Memories use
/// domains as `memory_uses` says.
fn used_domains(module: &Module) -> Vec<(DomainId, Span)> {
    let registers = module.nodes.iter().filter_map(|node| match node.kind {
        NodeKind::Reg { domain, .. } => Some((domain, node.span)),
        _ => None,
    });
    let memories: Vec<&Memory> = module.memories.iter().collect();
    let memories = memory_uses(&module.nodes, &memories);
    let assertions = module
        .assertions
        .iter()
        .map(|assertion| (assertion.domain, assertion.span));

    let mut uses: Vec<(DomainId, Span)> = Vec::new();
    for (domain, span) in registers.chain(memories).chain(assertions) {
        if !uses.iter().any(|&(used, _)| used == domain) {
            uses.push((domain, span));
        }
    }
    uses.sort_by_key(|&(domain, _)| domain);
    uses
}

/// `FormalMultipleDomains`, at the user of `second` with a label at the user of `first`.
fn multiple_domains(
    design: &Design,
    (first, first_user): (DomainId, Span),
    (second, second_user): (DomainId, Span),
) -> Diagnostic {
    let name = |domain: DomainId| design.domain(domain).name.clone();
    let message = format!(
        "`wire formal` checks a design with one domain, but this one uses `{}` and `{}`",
        name(first),
        name(second)
    );
    let mut diagnostic = Diagnostic::new("FormalMultipleDomains", message, second_user);
    let label = format!("`{}` is used here", name(first));
    diagnostic.labels.push((first_user, label));
    diagnostic
}

fn cannot_write(path: &Path, error: io::Error) -> Diagnostic {
    Diagnostic::plain(format!("cannot write `{}`: {error}", path.display()))
}

/// A model and what it was built from.
struct Check<'c> {
    design: &'c Design,
    module: &'c Module,
    model: &'c Model,
    domain: DomainId,
    /// Where the model is written.
    path: &'c Path,
    layout: Layout,
}

impl Check<'_> {
    /// Pono's answer for bad-state property `property` of the model, from
    /// bounded model checking of steps 0 to `bound`.
    fn pono(&self, property: usize, bound: u64) -> Result<Answer, Diagnostic> {
        let output = Command::new("pono")
            .args(["-e", "bmc", "-k"])
            .arg(bound.to_string())
            .arg("-p")
            .arg(property.to_string())
            .arg("--witness")
            .arg(self.path)
            .output();
        let output = match output {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Diagnostic::plain(
                    "`wire formal` runs the model checker `pono`, which is not on the path",
                ));
            }
            Err(error) => return Err(Diagnostic::plain(format!("cannot run `pono`: {error}"))),
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        witness::parse(&stdout, &self.layout).map_err(|problem| {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let said = format!("{stdout}{stderr}");
            Diagnostic::plain(format!(
                "`pono` gave {problem} for `{}`:\n{}",
                self.path.display(),
                said.trim_end()
            ))
        })
    }

    /// The time of the edge at `step`.
    fn time(&self, step: usize) -> u64 {
        step as u64 * self.design.domain(self.domain).period_ps
    }

    fn domain_name(&self) -> String {
        self.design.domain(self.domain).name.to_string()
    }

    /// The error for a run that Pono reports and the model does not replay.
    fn unreplayed(&self) -> Diagnostic {
        Diagnostic::plain(format!(
            "`pono` reported a run that the model in `{}` does not replay",
            self.path.display()
        ))
    }

    /// Fails unless every constraint holds at the replay's step.
    fn constrained(&self, replay: &Replay) -> Result<(), Diagnostic> {
        let constraints = &self.model.system.constraints;
        match constraints.iter().all(|&term| replay.holds(term)) {
            true => Ok(()),
            false => Err(self.unreplayed()),
        }
    }

    /// The failures at the replay's step, in the order the simulator checks them.
    fn failures<'r>(&'r self, replay: &'r Replay) -> impl Iterator<Item = Failure> + 'r {
        self.model
            .failures
            .iter()
            .filter(|&&(_, term)| replay.holds(term))
            .map(|&(failure, _)| failure)
    }

    /// The counterexample `witness` gives: its inputs at each step, then
    /// the failures at its last. With `vcd`, writes its trace there.
    fn counterexample(
        &self,
        witness: &Witness,
        placements: &[Placement],
        vcd: Option<&Path>,
    ) -> Result<Report, Diagnostic> {
        let last = witness
            .steps()
            .checked_sub(1)
            .ok_or_else(|| self.unreplayed())?;
        let mut trace = match vcd {
            Some(path) => Some(
                Tracer::create(path, self.design, placements)
                    .map_err(|error| cannot_write(path, error))?,
            ),
            None => None,
        };

        let mut lines = Vec::new();
        let mut replay = Replay::start(&self.model.system, witness);
        loop {
            let step = replay.step();
            self.constrained(&replay)?;
            lines.push(Line::Text(self.inputs(&replay)));
            if let Some(trace) = &mut trace {
                // The values after an edge are traced at its time.
                let time = self.time(step.saturating_sub(1));
                if step > 0 {
                    trace.edges(time, &[self.domain]);
                }
                let values = self.traced(&replay);
                let levels = self.reset_levels(&replay, &values);
                trace.sample(
                    time,
                    |probe| match probe {
                        Probe::Node(node) => values[node.0 as usize].clone(),
                        Probe::Word(memory, index) => {
                            let memory = memory.0 as usize;
                            let word = self.model.word(&replay, memory, u64::from(index));
                            Value::defined(word.clone())
                        }
                    },
                    |domain| levels[domain.0 as usize],
                );
            }
            if step == last {
                break;
            }
            if self.failures(&replay).next().is_some() {
                return Err(self.unreplayed());
            }
            replay.advance();
        }

        let failures: Vec<Failure> = self.failures(&replay).collect();
        if failures.is_empty() {
            return Err(self.unreplayed());
        }
        if let (Some(trace), Some(path)) = (trace, vcd) {
            trace
                .finish(self.time(last))
                .map_err(|error| cannot_write(path, error))?;
        }
        for failure in failures {
            lines.push(Line::Diagnostic(self.diagnostic(failure, last)));
        }
        lines.push(Line::Result {
            passed: false,
            summary: format!("counterexample in cycle {last}"),
        });
        Ok(Report {
            lines,
            passed: false,
        })
    }

    /// The inputs at the replay's step: `<time> ps [<domain>]: <input>=<value> ...`,
    /// the reset first, at its level.
    fn inputs(&self, replay: &Replay) -> String {
        let domain = self.design.domain(self.domain);
        let mut line = format!("{:>9} ps [{}]:", self.time(replay.step()), domain.name);
        if let (Some(reset), Some(term)) = (&domain.reset, self.model.reset) {
            let level = replay.holds(term) == (reset.polarity == ResetPolarity::High);
            line += &format!(" {}={}", reset.name, u8::from(level));
        }
        for (port, &term) in self.module.inputs.iter().zip(&self.model.ports) {
            let value = Value::defined(replay.bits(term).clone());
            line += &format!(" {}={}", port.name, shown(&value, port.signed));
        }
        line
    }

    /// The level of each domain's reset at the replay's step, by id, `None`
    /// where it is poison or the trace has none. `values` are the traced
    /// values of the step.
    fn reset_levels(&self, replay: &Replay, values: &[Value]) -> Vec<Option<bool>> {
        let mut levels = vec![None; self.design.domains.len()];
        let Some(reset) = &self.design.domain(self.domain).reset else {
            return levels;
        };
        levels[self.domain.0 as usize] = match self.module.driver(self.domain) {
            Some(driver) => {
                let value = &values[driver.0 as usize];
                value.is_defined().then(|| value.bits.bit(0))
            }
            None => self
                .model
                .reset
                .map(|term| replay.holds(term) == (reset.polarity == ResetPolarity::High)),
        };
        levels
    }

    /// Each node's value at the replay's step, as the trace shows it. A bit
    /// that wiring passes on from a `Poison` node is poison.
    fn traced(&self, replay: &Replay) -> Vec<Value> {
        let mut values: Vec<Option<Value>> = vec![None; self.module.nodes.len()];
        for &node in &self.module.order {
            let index = node.0 as usize;
            let value = match self.model.values[index] {
                Some(term) => Value::defined(replay.bits(term).clone()),
                None => {
                    let get =
                        |id: NodeId| values[id.0 as usize].as_ref().expect("operands come first");
                    let definition = self.module.node(node);
                    let width = definition.width;
                    match definition.kind {
                        NodeKind::Poison => Value::poison(width),
                        NodeKind::Wire { driver } => get(driver).clone(),
                        NodeKind::Slice { value, lo } => {
                            let value = get(value);
                            Value {
                                bits: value.bits.slice(lo, width),
                                poison: value.poison.slice(lo, width),
                            }
                        }
                        NodeKind::Concat { high, low } => {
                            let (high, low) = (get(high), get(low));
                            Value {
                                bits: Bits::concat(&high.bits, &low.bits),
                                poison: Bits::concat(&high.poison, &low.poison),
                            }
                        }
                        NodeKind::Repeat(value) => {
                            let value = get(value);
                            let count = width / value.bits.width();
                            Value {
                                bits: value.bits.repeat(count),
                                poison: value.poison.repeat(count),
                            }
                        }
                        NodeKind::Reverse(value) => {
                            let value = get(value);
                            Value {
                                bits: value.bits.reverse(),
                                poison: value.poison.reverse(),
                            }
                        }
                        NodeKind::Extend { value, signed } => {
                            let value = get(value);
                            Value {
                                bits: value.bits.extend(width, signed),
                                poison: value.poison.extend(width, signed),
                            }
                        }
                        kind => unreachable!("{kind:?} has a value"),
                    }
                }
            };
            values[index] = Some(value);
        }
        values
            .into_iter()
            .map(|value| value.expect("every node is scheduled"))
            .collect()
    }

    /// The diagnostic of `failure` at `step`.
    fn diagnostic(&self, failure: Failure, step: usize) -> Diagnostic {
        let (time, domain, cycle) = (self.time(step), self.domain_name(), step as u64);
        let poison = |what: Observation, span: Span| SimError::PoisonObserved {
            what,
            span,
            time,
            domain: domain.clone(),
            cycle,
        };
        let write = |memory: usize, port: usize| self.module.memories[memory].writes[port].span;
        let error = match failure {
            Failure::WriteEnable { memory, port } => {
                poison(Observation::WriteEnable, write(memory, port))
            }
            Failure::WriteAddress { memory, port } => {
                poison(Observation::WriteAddress, write(memory, port))
            }
            Failure::Poisoned(index, poison) => {
                let assertion = &self.module.assertions[index];
                SimError::PoisonedAssertion {
                    kind: assertion.kind,
                    poison,
                    message: assertion.message.clone(),
                    span: assertion.span,
                    instances: assertion.instances.clone(),
                    time,
                    domain: domain.clone(),
                    cycle,
                }
            }
            Failure::Assert(index) => {
                let assertion = &self.module.assertions[index];
                SimError::AssertionFailed {
                    kind: assertion.kind,
                    message: assertion.message.clone(),
                    span: assertion.span,
                    instances: assertion.instances.clone(),
                    time,
                    domain: domain.clone(),
                    cycle,
                }
            }
        };
        sim_diagnostic(&error)
    }

    /// Asks Pono for a run that hits each cover in steps 0 to `bound`, and
    /// reports which are hit. `depth` is the steps checked after reset.
    fn covers(&self, bound: u64, depth: u64) -> Result<Report, Diagnostic> {
        let mut lines = Vec::new();
        let mut hit = 0;
        for (entry, &(index, term)) in self.model.covers.iter().enumerate() {
            let cover = &self.module.assertions[index];
            match self.pono(Model::cover_property(entry), bound)? {
                Answer::Reached(witness) => {
                    let step = self.reaches(&witness, term)?;
                    let when = format!(
                        "at {} ps, in cycle {step} of `{}`",
                        self.time(step),
                        self.domain_name()
                    );
                    let message = cover.message.as_deref();
                    let text = reported(
                        AssertionKind::Cover,
                        "hit",
                        message,
                        &cover.instances,
                        &when,
                    );
                    lines.push(Line::At(cover.span, text));
                    hit += 1;
                }
                Answer::Unreached => lines.push(Line::Diagnostic(never_hit(cover))),
            }
        }

        let total = self.model.covers.len();
        let summary = format!("no failure within {depth} cycles");
        let summary = match total {
            0 => summary,
            _ => format!("{summary}; {hit} of {total} covers hit"),
        };
        lines.push(Line::Result {
            passed: hit == total,
            summary,
        });
        Ok(Report {
            lines,
            passed: hit == total,
        })
    }

    /// Replays `witness` and returns its last step, at which `term` holds.
    fn reaches(&self, witness: &Witness, term: TermId) -> Result<usize, Diagnostic> {
        let last = witness
            .steps()
            .checked_sub(1)
            .ok_or_else(|| self.unreplayed())?;
        let mut replay = Replay::start(&self.model.system, witness);
        loop {
            self.constrained(&replay)?;
            if replay.step() == last {
                break;
            }
            replay.advance();
        }
        match replay.holds(term) {
            true => Ok(last),
            false => Err(self.unreplayed()),
        }
    }
}
