use std::collections::HashMap;

use num_bigint::Sign;

use crate::ast::{self, DomainFieldKind, ExprKind};
use crate::ir::{
    Clocking, Domain, DomainId, Edge, Init, Instance, InstanceId, Memory, NodeId, NodeKind, Output,
    Port, Reset, ResetKind, ResetPolarity, ShiftKind, Signal, Source, memory_uses,
};
use crate::lexer::Symbol;
use crate::source::{Span, Spanned};

use super::comptime::{Names, require};
use super::error::{
    ClockClash, DomainClash, ElabError, ElabErrorKind, ElabResult, error, unsupported,
};
use super::extern_module::clocking_name;
use super::generics::Open;
use super::types::{Ty, lower_type};
use super::value::Comptime;
use super::{Lowerer, Value, check_reserved_word};

/// The default domain `std::Sys`. It is always the first domain.
pub(super) const SYS: DomainId = DomainId(0);

/// The key of the default domain.
pub(super) const SYS_KEY: &str = "std::Sys";

/// What unification knows about a value's domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Term {
    /// No domain: a constant, or a value built only from constants.
    None,
    Domain(DomainId),
    /// A domain parameter of an instance, still to infer.
    Var(Var),
}

impl Term {
    /// The domain of a port of a module whose parameters are all bound.
    pub(super) fn known(self) -> DomainId {
        match self {
            Term::Domain(id) => id,
            Term::None | Term::Var(_) => unreachable!("every domain parameter is bound"),
        }
    }
}

/// An inference variable, numbered in the order instances create them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Var(pub(super) u32);

/// The domain of an instance that an inference variable stands for.
#[derive(Debug, Clone)]
pub(super) struct Variable {
    pub(super) open: Open,
    /// The module's source name.
    pub(super) module: Symbol,
    /// The instance's callee.
    pub(super) site: Span,
}

/// Union-find over inference variables. Each root is bound to at most one domain.
struct Unifier {
    parents: Vec<usize>,
    /// Each root's domain, and the span of the constraint that bound it.
    bindings: Vec<Option<(DomainId, Span)>>,
}

impl Unifier {
    fn new(count: usize) -> Self {
        Self {
            parents: (0..count).collect(),
            bindings: vec![None; count],
        }
    }

    fn root(&mut self, var: Var) -> usize {
        let mut root = var.0 as usize;
        while self.parents[root] != root {
            root = self.parents[root];
        }

        let mut current = var.0 as usize;
        while current != root {
            current = std::mem::replace(&mut self.parents[current], root);
        }
        root
    }

    /// The domain and binding span of the variable in `term`, once bound.
    fn binding(&mut self, term: Term) -> Option<(DomainId, Span)> {
        let Term::Var(var) = term else {
            return None;
        };
        let root = self.root(var);
        self.bindings[root]
    }

    /// The domain `term` stands for, if it is known yet.
    fn resolve(&mut self, term: Term) -> Option<DomainId> {
        match term {
            Term::None => None,
            Term::Domain(id) => Some(id),
            Term::Var(_) => self.binding(term).map(|(id, _)| id),
        }
    }

    /// Makes `a` and `b` one domain, `span` being the constraint. On a
    /// conflict, returns the two domains, `a`'s first.
    fn unify(&mut self, a: Term, b: Term, span: Span) -> Result<(), (DomainId, DomainId)> {
        match (a, b) {
            (Term::None, _) | (_, Term::None) => Ok(()),
            (Term::Domain(x), Term::Domain(y)) if x == y => Ok(()),
            (Term::Domain(x), Term::Domain(y)) => Err((x, y)),
            (Term::Var(var), Term::Domain(domain)) => self
                .bind(var, domain, span)
                .map_err(|bound| (bound, domain)),
            (Term::Domain(domain), Term::Var(var)) => self
                .bind(var, domain, span)
                .map_err(|bound| (domain, bound)),
            (Term::Var(a), Term::Var(b)) => {
                let (a, b) = (self.root(a), self.root(b));
                if a == b {
                    return Ok(());
                }
                match (self.bindings[a], self.bindings[b]) {
                    (Some((x, _)), Some((y, _))) if x != y => Err((x, y)),
                    (Some(_), _) => {
                        self.parents[b] = a;
                        Ok(())
                    }
                    (None, _) => {
                        self.parents[a] = b;
                        Ok(())
                    }
                }
            }
        }
    }

    /// Binds `var` to `domain`. If it is bound to another, returns that one.
    fn bind(&mut self, var: Var, domain: DomainId, span: Span) -> Result<(), DomainId> {
        let root = self.root(var);
        match self.bindings[root] {
            None => {
                self.bindings[root] = Some((domain, span));
                Ok(())
            }
            Some((bound, _)) if bound == domain => Ok(()),
            Some((bound, _)) => Err(bound),
        }
    }
}

/// The clock period of a domain that doesn't set `period_ps`.
const DEFAULT_PERIOD_PS: u64 = 10_000;

/// The program's domains, `std::Sys` first, by item key.
#[derive(Default)]
pub(super) struct Domains {
    pub(super) list: Vec<Domain>,
    ids: HashMap<Symbol, DomainId>,
    /// Where each domain is defined.
    spans: Vec<Span>,
}

impl Domains {
    pub(super) fn get(&self, id: DomainId) -> &Domain {
        &self.list[id.0 as usize]
    }

    /// The domain item `key`.
    pub(super) fn find(&self, key: &Symbol) -> Option<DomainId> {
        self.ids.get(key).copied()
    }

    /// Sets the period of the domain item `key`.
    pub(super) fn set_period(&mut self, key: &Symbol, period_ps: u64) {
        let id = self.ids[key];
        self.list[id.0 as usize].period_ps = period_ps;
    }

    /// Where domain `id` is defined.
    pub(super) fn span(&self, id: DomainId) -> Span {
        self.spans[id.0 as usize]
    }

    /// Declares the domain item `key`. The first one declared is `std::Sys`.
    /// A domain whose settings have an error is still declared, with a clock
    /// named after it and the default settings, so reading it is no error.
    pub(super) fn declare(&mut self, key: &Symbol, item: &ast::DomainItem) -> ElabResult<()> {
        let id = DomainId(self.list.len() as u32);
        debug_assert_eq!(id == SYS, key.as_str() == SYS_KEY);
        let lowered = lower_domain(item);
        let domain = lowered.clone().unwrap_or_else(|_| Domain {
            name: item.name.value.clone(),
            clock: item.name.value.clone(),
            reset: None,
            edge: Edge::Rising,
            init: Init::Defined,
            period_ps: DEFAULT_PERIOD_PS,
        });
        self.list.push(domain);
        self.ids.insert(key.clone(), id);
        self.spans.push(item.name.span);
        lowered.map(|_| ())
    }
}

/// A `domain` item, with every setting checked.
fn lower_domain(item: &ast::DomainItem) -> ElabResult<Domain> {
    let mut seen: HashMap<&str, Span> = HashMap::new();
    let mut clock: Option<&ast::Ident> = None;
    let mut reset: Option<(Reset, Span)> = None;
    let mut edge = Edge::Rising;
    let mut init = Init::Defined;
    let period_ps = DEFAULT_PERIOD_PS;

    for field in &item.fields {
        let setting = match &field.kind {
            DomainFieldKind::Clock { .. } => "clock",
            DomainFieldKind::Reset { .. } => "reset",
            DomainFieldKind::Property { name, .. } => match name.value.as_str() {
                setting @ ("edge" | "init" | "period_ps") => setting,
                _ => {
                    return Err(error(
                        ElabErrorKind::UnknownName(name.value.clone()),
                        name.span,
                    ));
                }
            },
        };

        if let Some(first) = seen.insert(setting, field.span) {
            return Err(error(
                ElabErrorKind::DuplicateName(Symbol::from(setting)),
                field.span,
            )
            .with_label(first, "first set here"));
        }

        if let DomainFieldKind::Clock { signal } | DomainFieldKind::Reset { signal, .. } =
            &field.kind
        {
            check_reserved_word(signal)?;
        }
        match &field.kind {
            DomainFieldKind::Clock { signal } => clock = Some(signal),
            DomainFieldKind::Reset {
                signal,
                kind,
                polarity,
            } => {
                reset =
                    lower_reset(field, signal, kind, polarity)?.map(|reset| (reset, signal.span));
            }
            DomainFieldKind::Property { name, value } => match name.value.as_str() {
                "edge" => {
                    edge = match setting_value(value) {
                        Some("rising") => Edge::Rising,
                        Some("falling") => Edge::Falling,
                        _ => return Err(invalid(name, "`rising` or `falling`", value.span)),
                    };
                }
                "init" => {
                    init = match setting_value(value) {
                        Some("defined") => Init::Defined,
                        Some("unknown") => Init::Unknown,
                        _ => return Err(invalid(name, "`defined` or `unknown`", value.span)),
                    };
                }
                // Set by `set_period` once constants can be evaluated.
                "period_ps" => (),
                _ => unreachable!("unknown settings are rejected above"),
            },
        }
    }

    let Some(clock) = clock else {
        return Err(error(
            ElabErrorKind::InvalidDomainSetting {
                setting: Symbol::from("clock"),
                expected: "set",
            },
            item.name.span,
        ));
    };
    if let Some((reset, span)) = &reset
        && reset.name == clock.value
    {
        return Err(
            error(ElabErrorKind::DuplicateName(reset.name.clone()), *span)
                .with_label(clock.span, "the clock port"),
        );
    }

    Ok(Domain {
        name: item.name.value.clone(),
        clock: clock.value.clone(),
        reset: reset.map(|(reset, _)| reset),
        edge,
        init,
        period_ps,
    })
}

/// `reset: none`, or `reset: port` with both a kind and a polarity.
fn lower_reset(
    field: &ast::DomainField,
    signal: &ast::Ident,
    kind: &Option<Spanned<ast::ResetKind>>,
    polarity: &Option<Spanned<ast::ResetPolarity>>,
) -> ElabResult<Option<Reset>> {
    let kind = kind.as_ref().map(|kind| kind.value);
    let polarity = polarity.as_ref().map(|polarity| polarity.value);

    match (signal.value.as_str(), kind, polarity) {
        ("none", None, None) => Ok(None),
        (name, Some(kind), Some(polarity)) if name != "none" => Ok(Some(Reset {
            name: signal.value.clone(),
            kind: match kind {
                ast::ResetKind::Sync => ResetKind::Sync,
                ast::ResetKind::Async => ResetKind::Async,
            },
            polarity: match polarity {
                ast::ResetPolarity::High => ResetPolarity::High,
                ast::ResetPolarity::Low => ResetPolarity::Low,
            },
        })),
        _ => Err(error(
            ElabErrorKind::InvalidDomainSetting {
                setting: Symbol::from("reset"),
                expected: "`none`, or a port name with `sync` or `async` and `high` or `low`",
            },
            field.span,
        )),
    }
}

/// The name a setting is set to, such as `rising` in `edge: rising`.
/// The `period_ps` a domain item sets, if it sets one: a comptime `uint`
/// greater than 0.
pub(super) fn period(item: &ast::DomainItem, names: Names) -> ElabResult<Option<u64>> {
    let Some((name, value)) = item.fields.iter().find_map(|field| match &field.kind {
        DomainFieldKind::Property { name, value } if name.value.as_str() == "period_ps" => {
            Some((name, value))
        }
        _ => None,
    }) else {
        return Ok(None);
    };
    match require(value, names)? {
        Comptime::Int(period) if period.sign() == Sign::Plus => u64::try_from(&period)
            .map(Some)
            .map_err(|_| unsupported("periods of 2^64 ps or more", value.span)),
        _ => Err(invalid(name, "a `uint` greater than 0", value.span)),
    }
}

fn setting_value(value: &ast::Expr) -> Option<&str> {
    match &value.kind {
        ExprKind::Path(path) => path.as_single().map(|name| name.value.as_str()),
        _ => None,
    }
}

fn invalid(setting: &ast::Ident, expected: &'static str, span: Span) -> ElabError {
    error(
        ElabErrorKind::InvalidDomainSetting {
            setting: setting.value.clone(),
            expected,
        },
        span,
    )
}

/// A `let` annotated `T @ D`, whose wire is in `D`.
pub(super) struct Pin {
    domain: DomainId,
    name: Symbol,
    declared: Span,
    /// Where its value is given, or `None` for a value-less `let`, whose
    /// first driver gives it.
    at: Option<Span>,
}

impl Pin {
    pub(super) fn new(domain: DomainId, name: &ast::Ident, at: Option<Span>) -> Self {
        Self {
            domain,
            name: name.value.clone(),
            declared: name.span,
            at,
        }
    }
}

/// What `Lowerer::clockings` finds.
pub(super) struct Clockings {
    /// The clocks and resets the module needs, ascending.
    pub needs: Vec<Clocking>,
    /// Those its extern instances source.
    pub sources: Vec<Source>,
    /// Those sourced here or inside its instances, ascending.
    pub sourced: Vec<Clocking>,
    /// Those it needs that an instance sources inside it, each with that
    /// instance. Only a test module has them.
    pub inherited: Vec<(Clocking, InstanceId)>,
}

/// What unifying a module's domains finds.
pub(super) struct Unified {
    /// Each inference variable's domain.
    pub(super) variables: Vec<DomainId>,
    /// Whether nothing but the module's default domain determined each variable.
    pub(super) defaulted: Vec<bool>,
    /// Each node's domain.
    pub(super) nodes: Vec<Option<DomainId>>,
}

impl Lowerer<'_, '_> {
    /// The type of a `let`, and the domain `@ D` pins it to.
    pub(super) fn let_type(&self, ty: &ast::Type) -> ElabResult<(Ty, Option<DomainId>)> {
        match &ty.kind {
            ast::TypeKind::Domain { .. } => {
                let (ty, domain) = self.domain_type(ty)?;
                Ok((ty, Some(domain)))
            }
            _ => Ok((lower_type(ty, self.names())?, None)),
        }
    }

    /// A wire carrying `value` in `domain`, for a local `let` named `name`
    /// annotated `T @ D` whose value is given at `at`.
    pub(super) fn pinned_wire(
        &mut self,
        value: Value,
        domain: DomainId,
        name: &ast::Ident,
        at: Span,
    ) -> Value {
        let wire = self.push_value(NodeKind::Wire { driver: value.node }, value.ty, name.span);
        self.domain_pins
            .insert(wire.node, Pin::new(domain, name, Some(at)));
        wire
    }

    /// `T @ D` as `T` and `D`, with the module's default domain if there is no `@`.
    pub(super) fn domain_type(&self, ty: &ast::Type) -> ElabResult<(Ty, DomainId)> {
        self.domain_type_with(ty, |ty| lower_type(ty, self.names()))
    }

    /// `T @ D` as `T`, lowered by `lower`, and `D`, with the module's default
    /// domain if there is no `@`.
    pub(super) fn domain_type_with(
        &self,
        ty: &ast::Type,
        lower: impl FnOnce(&ast::Type) -> ElabResult<Ty>,
    ) -> ElabResult<(Ty, DomainId)> {
        match &ty.kind {
            ast::TypeKind::Domain { ty, domain } => Ok((
                lower(ty)?,
                Names {
                    params: &self.params,
                    ..self.names()
                }
                .domain(domain)?,
            )),
            _ => Ok((lower(ty)?, self.default_domain())),
        }
    }

    /// The first register, clocked memory and assertion in each domain this
    /// module uses, in that order. With `resets`, only the uses that read
    /// the domain's reset: registers with a reset value and no own reset,
    /// reads of the reset as a value, and assertions.
    fn domain_uses(&self, resets: bool) -> Vec<(DomainId, Span)> {
        let registers = self.nodes.iter().filter_map(|node| match node.kind {
            NodeKind::Reg {
                init: Some(_),
                reset: None,
                domain,
                ..
            } => Some((domain, node.span)),
            NodeKind::Reg { domain, .. } if !resets => Some((domain, node.span)),
            NodeKind::Reset(domain) if resets => Some((domain, node.span)),
            _ => None,
        });
        let memories: Vec<&Memory> = self.memories.iter().map(|slot| &slot.memory).collect();
        let memories = match resets {
            true => Vec::new(),
            false => memory_uses(&self.nodes, &memories),
        };
        let assertions = self
            .assertions
            .iter()
            .map(|assertion| (assertion.domain, assertion.span));

        let mut uses: Vec<(DomainId, Span)> = Vec::new();
        for (domain, span) in registers.chain(memories).chain(assertions) {
            if !uses.iter().any(|&(used, _)| used == domain) {
                uses.push((domain, span));
            }
        }
        uses
    }

    /// The clocks and resets this module needs, sources and inherits. An
    /// instance sources here what its extern module's `clock` and `reset`
    /// outputs drive, and the resets its module's `reset` outputs drive.
    /// Each clock and reset has one source: a second one is
    /// `MultipleClockSources`. So is a port for one that an instance
    /// sources inside it, except in a test module, which inherits it. The
    /// names of those it needs and sources here must not clash with a data
    /// port in `ports` or with each other.
    pub(super) fn clockings(
        &self,
        instances: &[Instance],
        ports: &[(Symbol, Span)],
    ) -> ElabResult<Clockings> {
        let modules = &self.elaborator.modules;
        let domains = &self.elaborator.domains;

        // Each clock and reset needed, with what needs it first.
        let mut needs: Vec<(Clocking, Span)> = Vec::new();
        let mut need = |clocking: Clocking, span: Span| {
            if !needs.iter().any(|&(needed, _)| needed == clocking) {
                needs.push((clocking, span));
            }
        };
        for (domain, span) in self.domain_uses(false) {
            need(Clocking::new(domain, Signal::Clock), span);
        }
        for (domain, span) in self.domain_uses(true) {
            if domains.get(domain).reset.is_some() {
                need(Clocking::new(domain, Signal::Reset), span);
            }
        }
        for instance in instances {
            for clocking in modules[instance.module.0 as usize].clock_ports() {
                need(clocking, instance.span);
            }
        }

        // Each clock and reset sourced here or inside an instance, with the
        // instance, and whether it is sourced here.
        let mut sources = Vec::new();
        let mut sourced: Vec<(Clocking, Span, bool, usize)> = Vec::new();
        for (index, instance) in instances.iter().enumerate() {
            let module = &modules[instance.module.0 as usize];
            let here: Vec<(Clocking, bool)> = match module.as_extern() {
                Some(definition) => {
                    let outputs = definition.clocks.iter().enumerate();
                    for (port, clock) in outputs.filter(|(_, clock)| clock.output) {
                        sources.push(Source {
                            clocking: clock.clocking,
                            instance: InstanceId(index as u32),
                            port,
                        });
                    }
                    let outputs = definition.clocks.iter().filter(|clock| clock.output);
                    outputs.map(|clock| (clock.clocking, true)).collect()
                }
                None => {
                    let inside = self.elaborator.sourced[instance.module.0 as usize].iter();
                    let resets = module.outputs.iter().filter(|output| output.reset);
                    inside
                        .map(|&clocking| (clocking, false))
                        .chain(
                            resets
                                .map(|output| (Clocking::new(output.domain, Signal::Reset), true)),
                        )
                        .collect()
                }
            };
            for (clocking, direct) in here {
                if let Some(&(_, first, ..)) = sourced.iter().find(|(other, ..)| *other == clocking)
                {
                    let what = clocking_name(domains, clocking);
                    return Err(error(
                        ElabErrorKind::MultipleClockSources(ClockClash::Sources(what)),
                        instance.span,
                    )
                    .with_label(first, "first sourced here"));
                }
                sourced.push((clocking, instance.span, direct, index));
            }
        }

        // What an instance sources inside it is available here only in a
        // test, each with the instance that sources it.
        let mut inherited = Vec::new();
        for &(clocking, span) in &needs {
            if let Some(&(_, at, _, index)) = sourced
                .iter()
                .find(|&&(other, _, direct, _)| other == clocking && !direct)
            {
                if self.test {
                    inherited.push((clocking, InstanceId(index as u32)));
                    continue;
                }
                let what = clocking_name(domains, clocking);
                return Err(error(
                    ElabErrorKind::MultipleClockSources(ClockClash::Port(what)),
                    span,
                )
                .with_label(at, "sourced inside this instance"));
            }
        }

        let direct = sourced
            .iter()
            .filter(|&&(_, _, direct, _)| direct)
            .map(|&(clocking, span, ..)| (clocking, span));
        let mut claimed: HashMap<&Symbol, (Clocking, Span)> = HashMap::new();
        for (clocking, span) in needs.iter().copied().chain(direct) {
            let domain = domains.get(clocking.domain);
            let name = match clocking.signal {
                Signal::Clock => &domain.clock,
                Signal::Reset => &domain.reset.as_ref().expect("a domain with a reset").name,
            };
            let what = clocking_name(domains, clocking);
            if let Some((_, port)) = ports.iter().find(|(port, _)| port == name) {
                return Err(error(ElabErrorKind::DuplicateName(name.clone()), *port)
                    .with_label(span, format!("this uses {what}, which is named `{name}`")));
            }
            if let Some((other, at)) = claimed.insert(name, (clocking, span))
                && other.domain != clocking.domain
            {
                let other = clocking_name(domains, other);
                return Err(error(ElabErrorKind::DuplicateName(name.clone()), span)
                    .with_label(at, format!("{other} is also named `{name}`")));
            }
        }

        let mut needs: Vec<Clocking> = needs.into_iter().map(|(clocking, _)| clocking).collect();
        needs.sort_unstable();
        let mut sourced: Vec<Clocking> =
            sourced.into_iter().map(|(clocking, ..)| clocking).collect();
        sourced.sort_unstable();
        Ok(Clockings {
            needs,
            sources,
            sourced,
            inherited,
        })
    }

    /// Unifies the domain of every node, in node order. Ports, registers
    /// and instance outputs are in their declared domain, constants in none,
    /// and every other node in the domain its operands share. A register's
    /// `.next`, an output and an instance input must then be in the domain
    /// they are declared in, except that in a `#[crossing]` module a
    /// register's `.next` may come from any domain. `output_names[i]` is
    /// how messages name output `i`, `assignments[i]` where it is assigned,
    /// and `elements[i]` its element wires with their assignments if it is
    /// driven element by element.
    pub(super) fn unify_domains(
        &self,
        inputs: &[Port],
        outputs: &[Output],
        output_names: &[Symbol],
        assignments: &[Span],
        elements: &[Vec<(NodeId, Span)>],
    ) -> ElabResult<Unified> {
        // In a `#[crossing]` module each read has a variable of its own,
        // which meets its address's domain once every node is visited. A
        // read's address can depend on the read.
        let reads: HashMap<usize, Var> = match self.crossing {
            true => (self.nodes.iter().enumerate())
                .filter(|(_, node)| matches!(node.kind, NodeKind::MemRead { .. }))
                .enumerate()
                .map(|(read, (index, _))| (index, Var((self.variables.len() + read) as u32)))
                .collect(),
            false => HashMap::new(),
        };
        let mut unifier = Unifier::new(self.variables.len() + reads.len());
        let mut terms = vec![None; self.nodes.len()];
        let mut visiting = vec![false; self.nodes.len()];
        let choices = match self.crossing {
            true => self.choices(outputs),
            false => HashMap::new(),
        };
        let visit = Visit {
            inputs,
            choices: &choices,
            reads: &reads,
        };

        // Elements meet their output's domain first, so a mismatch is reported at the element's assignment.
        for ((output, name), elements) in outputs.iter().zip(output_names).zip(elements) {
            let port = self.nodes[output.node().0 as usize].span;
            for &(wire, at) in elements {
                let value = self.visit(wire, &visit, &mut terms, &mut visiting, &mut unifier)?;
                let declared = Term::Domain(output.domain);
                let subject = (port, |_: &mut Unifier| format!("`{name}`"));
                self.drive(&mut unifier, value, declared, at, subject)?;
            }
        }

        for root in 0..self.nodes.len() {
            let root = NodeId(root as u32);
            self.visit(root, &visit, &mut terms, &mut visiting, &mut unifier)?;
        }
        let term = |id: NodeId| terms[id.0 as usize].expect("every node is visited");

        // A read in a `#[crossing]` module is in its address's domain, or in
        // its memory's where the address has none.
        let mut crossing_reads: Vec<(usize, Var)> = reads.into_iter().collect();
        crossing_reads.sort_unstable_by_key(|&(index, _)| index);
        for &(index, var) in &crossing_reads {
            let NodeKind::MemRead {
                memory, address, ..
            } = self.nodes[index].kind
            else {
                unreachable!("a read");
            };
            let own = Term::Domain(self.memories[memory.0 as usize].memory.domain);
            let address_term = match term(address) {
                Term::None => own,
                address => address,
            };
            self.meet_address(&mut unifier, index, var, address, address_term)?;
        }

        // A memory's write ports are in its domain, and so are its reads
        // outside a `#[crossing]` module. A mismatch is reported at the call.
        let reads = self.nodes.iter().filter_map(|node| match node.kind {
            NodeKind::MemRead {
                memory, address, ..
            } if !self.crossing => Some((memory.0 as usize, address, node.span)),
            _ => None,
        });
        let writes = self.memories.iter().enumerate().flat_map(|(memory, slot)| {
            slot.memory.writes.iter().flat_map(move |port| {
                [port.address, port.data, port.enable].map(|node| (memory, node, port.span))
            })
        });
        for (memory, operand, at) in reads.chain(writes) {
            let slot = &self.memories[memory];
            let memory = &slot.memory;
            let declared = Term::Domain(memory.domain);
            let subject = (memory.span, |_: &mut Unifier| format!("`{}`", slot.name));
            self.drive(&mut unifier, term(operand), declared, at, subject)?;
        }

        for (index, node) in self.nodes.iter().enumerate() {
            if let NodeKind::Reg { domain, next, .. } = node.kind
                && !self.crossing
                && let Some(&at) = self.assigned_next.get(&NodeId(index as u32))
            {
                // A pipeline's stage register may have no name.
                let name = match &node.name {
                    Some(name) => format!("`{name}`"),
                    None => "this stage register".to_owned(),
                };
                let declared = Term::Domain(domain);
                let subject = (node.span, |_: &mut Unifier| name);
                self.drive(&mut unifier, term(next), declared, at, subject)?;
            }
        }

        // A register's own reset is in its domain, except in a `#[crossing]` module.
        for (index, node) in self.nodes.iter().enumerate().filter(|_| !self.crossing) {
            if let NodeKind::Reg {
                domain,
                reset: Some(reset),
                ..
            } = node.kind
            {
                let name = match &node.name {
                    Some(name) => format!("`{name}`"),
                    None => "this register".to_owned(),
                };
                let declared = Term::Domain(domain);
                let subject = (node.span, |_: &mut Unifier| name);
                let at = match self.reset_arguments.get(&NodeId(index as u32)) {
                    Some(&argument) => argument,
                    None => self.nodes[reset.0 as usize].span,
                };
                self.drive(&mut unifier, term(reset), declared, at, subject)?;
            }
        }

        // An assertion's condition and the conditions it runs under share a domain.
        for assertion in &self.assertions {
            let nodes = std::iter::once(assertion.condition)
                .chain(assertion.path.iter().map(|&(node, _)| node));
            let mut first: Option<(NodeId, Term)> = None;
            for node in nodes {
                let shared = term(node);
                if shared == Term::None {
                    continue;
                }
                let Some((other, term)) = first else {
                    first = Some((node, shared));
                    continue;
                };
                if let Err((left, right)) = unifier.unify(term, shared, assertion.span) {
                    let clash =
                        DomainClash::Operands(self.domain_name(left), self.domain_name(right));
                    let mismatch = error(ElabErrorKind::DomainMismatch(clash), assertion.span)
                        .with_label(
                            self.nodes[other.0 as usize].span,
                            format!("in domain `{}`", self.domain_name(left)),
                        )
                        .with_label(
                            self.nodes[node.0 as usize].span,
                            format!("in domain `{}`", self.domain_name(right)),
                        );
                    return Err(self.with_inferences(mismatch, &mut unifier, [term, shared]));
                }
            }
        }

        for ((output, name), &at) in outputs.iter().zip(output_names).zip(assignments) {
            let port = self.nodes[output.node().0 as usize].span;
            let declared = Term::Domain(output.domain);
            let subject = (port, |_: &mut Unifier| format!("`{name}`"));
            self.drive(&mut unifier, term(output.node()), declared, at, subject)?;
        }

        for (index, instance) in self.instances.iter().enumerate() {
            for (port, &wire) in instance.signature.inputs.iter().zip(&instance.inputs) {
                let subject = (instance.span, |unifier: &mut Unifier| {
                    format!(
                        "`{}.{}`",
                        self.instance_written(index, unifier),
                        port.written
                    )
                });
                let at = self.nodes[wire.0 as usize].span;
                self.drive(&mut unifier, term(wire), port.domain, at, subject)?;
            }
        }

        // A read whose address depends only on the read and on constants is
        // in its memory's domain.
        for &(index, var) in &crossing_reads {
            let NodeKind::MemRead {
                memory, address, ..
            } = self.nodes[index].kind
            else {
                unreachable!("a read");
            };
            if unifier.resolve(Term::Var(var)).is_none() {
                let own = Term::Domain(self.memories[memory.0 as usize].memory.domain);
                self.meet_address(&mut unifier, index, var, address, own)?;
            }
        }

        // A domain parameter that nothing determines is the module's default domain.
        // A domain parameter takes it here. A default domain takes it if its
        // instance does, which is known once the instance is elaborated.
        let own = Term::Domain(self.domain);
        let mut defaulted = Vec::with_capacity(self.variables.len());
        let variables = self
            .variables
            .iter()
            .enumerate()
            .map(|(index, variable)| {
                let var = Term::Var(Var(index as u32));
                let open = unifier.resolve(var).is_none();
                if open {
                    let bound = unifier.unify(var, own, variable.site);
                    bound.expect("an unbound variable takes any domain");
                    if matches!(variable.open, Open::Param(_)) {
                        self.takes_default.set(true);
                    }
                }
                defaulted.push(open);
                unifier.resolve(var).expect("the variable is bound")
            })
            .collect();
        let nodes = terms
            .iter()
            .map(|term| unifier.resolve(term.expect("every node is visited")))
            .collect();
        Ok(Unified {
            variables,
            defaulted,
            nodes,
        })
    }

    /// The term of `root`, computed after its operands'. A loop counts as no domain, and scheduling reports it.
    fn visit(
        &self,
        root: NodeId,
        visit: &Visit,
        terms: &mut [Option<Term>],
        visiting: &mut [bool],
        unifier: &mut Unifier,
    ) -> ElabResult<Term> {
        let mut stack = vec![root.0 as usize];
        while let Some(&index) = stack.last() {
            if terms[index].is_some() {
                stack.pop();
                continue;
            }

            if !visiting[index] {
                visiting[index] = true;
                let operands = self.nodes[index].kind.operands();
                stack.extend(
                    operands
                        .map(|operand| operand.0 as usize)
                        .filter(|&operand| terms[operand].is_none() && !visiting[operand]),
                );
                continue;
            }

            stack.pop();
            terms[index] = Some(self.node_term(index, visit, terms, unifier)?);
        }
        Ok(terms[root.0 as usize].expect("a visited node has a term"))
    }

    /// The term of node `index`, whose operands' terms are known.
    fn node_term(
        &self,
        index: usize,
        visit: &Visit,
        terms: &[Option<Term>],
        unifier: &mut Unifier,
    ) -> ElabResult<Term> {
        let node = &self.nodes[index];
        if let Some(&domain) = visit.choices.get(&index) {
            return self.choice_term(index, domain, terms, unifier);
        }
        let kind = match node.kind {
            NodeKind::Input(port) => return Ok(Term::Domain(visit.inputs[port].domain)),
            NodeKind::Reg { domain, .. } | NodeKind::Reset(domain) => {
                return Ok(Term::Domain(domain));
            }
            NodeKind::MemRead { memory, .. } => {
                return Ok(match visit.reads.get(&index) {
                    Some(&var) => Term::Var(var),
                    None => Term::Domain(self.memories[memory.0 as usize].memory.domain),
                });
            }
            NodeKind::InstanceOutput { instance, port } => {
                return Ok(self.instances[instance.0 as usize].signature.outputs[port].domain);
            }
            kind => kind,
        };

        let mut first: Option<(NodeId, Term)> = None;
        for operand in kind.operands() {
            let term = terms[operand.0 as usize].unwrap_or(Term::None);
            if term == Term::None {
                continue;
            }
            let Some((other, shared)) = first else {
                first = Some((operand, term));
                continue;
            };

            if let Err((left, right)) = unifier.unify(shared, term, node.span) {
                // A `#[crossing]` module may call the function.
                if self.uncalled && is_choice(kind) {
                    return Ok(Term::None);
                }
                let clash = DomainClash::Operands(self.domain_name(left), self.domain_name(right));
                let mismatch = error(ElabErrorKind::DomainMismatch(clash), node.span)
                    .with_label(
                        self.nodes[other.0 as usize].span,
                        format!("in domain `{}`", self.domain_name(left)),
                    )
                    .with_label(
                        self.nodes[operand.0 as usize].span,
                        format!("in domain `{}`", self.domain_name(right)),
                    );
                return Err(self.with_inferences(mismatch, unifier, [shared, term]));
            }
        }
        let term = first.map_or(Term::None, |(_, term)| term);

        let Some(pin) = self.domain_pins.get(&NodeId(index as u32)) else {
            return Ok(term);
        };
        let at = pin.at.unwrap_or_else(|| {
            let slot = self
                .let_slots
                .iter()
                .find(|slot| slot.wire.node.0 as usize == index);
            slot.and_then(|slot| slot.drivers.first())
                .unwrap_or(pin.declared)
        });
        let subject = (pin.declared, |_: &mut Unifier| format!("`{}`", pin.name));
        self.drive(unifier, term, Term::Domain(pin.domain), at, subject)?;
        Ok(Term::Domain(pin.domain))
    }

    /// The term of node `index`, a choice feeding the `.next` of a register
    /// in `domain` in a `#[crossing]` module. Its condition or index is in
    /// `domain`, and the values it chooses among may be in any domain.
    fn choice_term(
        &self,
        index: usize,
        domain: DomainId,
        terms: &[Option<Term>],
        unifier: &mut Unifier,
    ) -> ElabResult<Term> {
        let node = &self.nodes[index];
        let control = match node.kind {
            NodeKind::Mux { select, .. } => Some(select),
            NodeKind::Shift { amount, .. } => Some(amount),
            _ => None,
        };
        if let Some(control) = control {
            let term = terms[control.0 as usize].unwrap_or(Term::None);
            if let Err((left, right)) = unifier.unify(Term::Domain(domain), term, node.span) {
                let clash = DomainClash::Operands(self.domain_name(left), self.domain_name(right));
                let mismatch = error(ElabErrorKind::DomainMismatch(clash), node.span)
                    .with_label(
                        self.nodes[control.0 as usize].span,
                        format!("this chooses in domain `{}`", self.domain_name(right)),
                    )
                    .with_label(
                        self.choice_register(index),
                        format!("the register is in domain `{}`", self.domain_name(left)),
                    );
                return Err(self.with_inferences(mismatch, unifier, [Term::Domain(domain), term]));
            }
        }
        Ok(Term::Domain(domain))
    }

    /// The span of a register whose `.next` choice `index` feeds.
    fn choice_register(&self, index: usize) -> Span {
        let mut stack = vec![index];
        let mut seen = vec![false; self.nodes.len()];
        let mut users: HashMap<usize, Vec<usize>> = HashMap::new();
        for (user, node) in self.nodes.iter().enumerate() {
            if let NodeKind::Reg { next, .. } = node.kind {
                users.entry(next.0 as usize).or_default().push(user);
            }
            for operand in choice_data(node.kind) {
                users.entry(operand.0 as usize).or_default().push(user);
            }
        }
        while let Some(at) = stack.pop() {
            if std::mem::replace(&mut seen[at], true) {
                continue;
            }
            for &user in users.get(&at).into_iter().flatten() {
                if matches!(self.nodes[user].kind, NodeKind::Reg { .. }) {
                    return self.nodes[user].span;
                }
                stack.push(user);
            }
        }
        self.nodes[index].span
    }

    /// The choices of a `#[crossing]` module, each with the domain of the
    /// register whose `.next` it feeds: the `Mux`, `ShrU`, `Slice` and
    /// `Wire` nodes reached from a register's assigned `.next` through
    /// their data operands, other than the wires of `let`s declared in a
    /// domain, and used only as data of other choices or as the `.next` of
    /// registers in that domain. `outputs` are the module's.
    fn choices(&self, outputs: &[Output]) -> HashMap<usize, DomainId> {
        let count = self.nodes.len();
        let mut choices: HashMap<usize, DomainId> = HashMap::new();
        // Nodes that more than one register domain reaches are no choices.
        let mut shared = vec![false; count];
        for (index, node) in self.nodes.iter().enumerate() {
            let NodeKind::Reg { domain, next, .. } = node.kind else {
                continue;
            };
            if !self.assigned_next.contains_key(&NodeId(index as u32)) {
                continue;
            }
            let mut stack = vec![next.0 as usize];
            while let Some(at) = stack.pop() {
                // A `let` declared in a domain is in that domain, so it is no choice.
                if !is_choice(self.nodes[at].kind)
                    || self.domain_pins.contains_key(&NodeId(at as u32))
                {
                    continue;
                }
                match choices.get(&at) {
                    Some(&other) if other != domain => shared[at] = true,
                    Some(_) => {}
                    None => {
                        choices.insert(at, domain);
                        stack.extend(choice_data(self.nodes[at].kind).map(|data| data.0 as usize));
                    }
                }
            }
        }

        // Every use that is neither data of a choice in the same domain nor
        // the `.next` of a register in that domain.
        let mut other_use = shared;
        let mut mark = |node: NodeId| other_use[node.0 as usize] = true;
        for (index, node) in self.nodes.iter().enumerate() {
            let data: Vec<NodeId> = match choices.get(&index) {
                Some(_) => choice_data(node.kind).collect(),
                None => Vec::new(),
            };
            for operand in node.kind.operands() {
                let same = choices.get(&(operand.0 as usize)) == choices.get(&index);
                if !(data.contains(&operand) && same) {
                    mark(operand);
                }
            }
            match node.kind {
                NodeKind::Reg { domain, next, .. } => {
                    if choices
                        .get(&(next.0 as usize))
                        .is_some_and(|&at| at != domain)
                    {
                        mark(next);
                    }
                }
                NodeKind::MemRead { address, .. } => mark(address),
                _ => {}
            }
        }
        for output in outputs {
            mark(output.node());
        }
        for instance in &self.instances {
            instance.inputs.iter().copied().for_each(&mut mark);
        }
        for slot in &self.memories {
            for port in &slot.memory.writes {
                [port.address, port.data, port.enable]
                    .into_iter()
                    .for_each(&mut mark);
            }
        }
        for assertion in &self.assertions {
            mark(assertion.condition);
            assertion.path.iter().for_each(|&(node, _)| mark(node));
        }
        for decision in &self.decisions {
            mark(decision.node);
            decision.path.iter().for_each(|&(node, _)| mark(node));
        }

        // A choice used elsewhere is an ordinary node, and so are the choices it reads.
        let mut stack: Vec<usize> = (0..count)
            .filter(|&index| other_use[index] && choices.contains_key(&index))
            .collect();
        while let Some(index) = stack.pop() {
            if choices.remove(&index).is_none() {
                continue;
            }
            stack.extend(
                choice_data(self.nodes[index].kind)
                    .map(|data| data.0 as usize)
                    .filter(|data| choices.contains_key(data)),
            );
        }
        choices
    }

    /// `ctr` for a named instance, else its module with the domain
    /// arguments `unifier` knows so far. A label that uses it gives the domain.
    fn instance_written(&self, index: usize, unifier: &mut Unifier) -> Symbol {
        let instance = &self.instances[index];
        if let Some(name) = &instance.name {
            return name.clone();
        }
        let Some(pending) = self.pending.iter().find(|pending| pending.index == index) else {
            return instance.module_name.clone();
        };

        let mut params = pending.params.clone();
        for (param, var) in &pending.variables {
            if let Some(domain) = unifier.resolve(Term::Var(*var)) {
                params.infer(param, domain);
            }
        }

        let params = params.without_default();
        params.written(&pending.item.signature.name.value, &self.elaborator.domains)
    }

    /// Unifies `value` with the `declared` domain of `subject`, which it
    /// drives at `at`. `subject` gives the signal as a label names it, such as `` `y` ``.
    fn drive(
        &self,
        unifier: &mut Unifier,
        value: Term,
        declared: Term,
        at: Span,
        (span, subject): (Span, impl FnOnce(&mut Unifier) -> String),
    ) -> ElabResult<()> {
        let Err((expected, actual)) = unifier.unify(declared, value, at) else {
            return Ok(());
        };
        let subject = subject(unifier);
        let label = format!("{subject} is in domain `{}`", self.domain_name(expected));
        let mismatch = self
            .domain_mismatch(expected, actual, at)
            .with_label(span, label);
        Err(self.with_inferences(mismatch, unifier, [declared, value]))
    }

    /// Labels where each variable among `terms` was inferred.
    fn with_inferences(
        &self,
        mut failure: ElabError,
        unifier: &mut Unifier,
        terms: [Term; 2],
    ) -> ElabError {
        for term in terms {
            if let Term::Var(var) = term
                && let Some(variable) = self.variables.get(var.0 as usize)
                && let Some((domain, span)) = unifier.binding(term)
            {
                let subject = match &variable.open {
                    Open::Param(param) => format!("`{param}`"),
                    Open::Default => "the domain".to_owned(),
                };
                let module = &variable.module;
                let domain = self.domain_name(domain);
                failure = failure.with_label(
                    span,
                    format!("{subject} of `{module}` inferred as `{domain}` here"),
                );
            }
        }
        failure
    }

    /// A value in `actual` drives something declared in `expected`.
    fn domain_mismatch(&self, expected: DomainId, actual: DomainId, span: Span) -> ElabError {
        let clash = DomainClash::Driver {
            expected: self.domain_name(expected),
            actual: self.domain_name(actual),
        };

        error(ElabErrorKind::DomainMismatch(clash), span)
    }

    /// Unifies read `index`'s variable `var` with `domain`, its address's
    /// domain or its memory's. A conflict is `DomainMismatch` at the read,
    /// with labels at the address and where the read's domain was bound.
    fn meet_address(
        &self,
        unifier: &mut Unifier,
        index: usize,
        var: Var,
        address: NodeId,
        domain: Term,
    ) -> ElabResult<()> {
        let span = self.nodes[index].span;
        let bound = unifier.binding(Term::Var(var));
        let Err((used, addressed)) = unifier.unify(Term::Var(var), domain, span) else {
            return Ok(());
        };
        let clash = DomainClash::Operands(self.domain_name(used), self.domain_name(addressed));
        let mut mismatch = error(ElabErrorKind::DomainMismatch(clash), span).with_label(
            self.nodes[address.0 as usize].span,
            format!("the address is in domain `{}`", self.domain_name(addressed)),
        );
        if let Some((_, at)) = bound {
            mismatch = mismatch.with_label(
                at,
                format!(
                    "the read is used in domain `{}` here",
                    self.domain_name(used)
                ),
            );
        }
        Err(mismatch)
    }

    fn domain_name(&self, id: DomainId) -> Symbol {
        self.elaborator.domains.get(id).name.clone()
    }
}

/// What visiting a node needs to know besides the nodes.
struct Visit<'v> {
    inputs: &'v [Port],
    /// The choices of a `#[crossing]` module, each with its register's domain.
    choices: &'v HashMap<usize, DomainId>,
    /// The reads of a `#[crossing]` module, each with its variable.
    reads: &'v HashMap<usize, Var>,
}

/// Whether a node of `kind` can be part of a choice in a `#[crossing]` module.
fn is_choice(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Mux { .. }
            | NodeKind::Shift {
                kind: ShiftKind::RightLogical,
                ..
            }
            | NodeKind::Slice { .. }
            | NodeKind::Wire { .. }
    )
}

/// The operands a choice chooses among.
fn choice_data(kind: NodeKind) -> impl Iterator<Item = NodeId> {
    let data = match kind {
        NodeKind::Mux {
            then, otherwise, ..
        } => [Some(then), Some(otherwise)],
        NodeKind::Shift {
            kind: ShiftKind::RightLogical,
            value,
            ..
        }
        | NodeKind::Slice { value, .. } => [Some(value), None],
        NodeKind::Wire { driver } => [Some(driver), None],
        _ => [None, None],
    };
    data.into_iter().flatten()
}
