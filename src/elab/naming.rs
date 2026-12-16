//! `#[name]` on module-body statements: pinned names and their collisions.

use std::collections::{HashMap, HashSet};

use crate::ast;
use crate::ir::{Attribute, Clocking, Instance, Module, Signal, loop_suffix};
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::ScopeId;
use super::domain::Domains;
use super::error::{ElabErrorKind, ElabResult, Unemitted, error};
use super::extern_module::{NAME_ARGUMENTS, find};
use super::verilog_attribute;
use super::{Lowerer, duplicate, invalid_attribute_arguments};

/// A name `#[name]` pins.
#[derive(Debug, Clone)]
pub(super) struct Pinned {
    pub(super) name: Symbol,
    /// The attribute's argument.
    pub(super) span: Span,
    /// The declared name it replaces.
    pub(super) declared: Span,
}

/// The pins of the module being lowered.
#[derive(Default)]
pub(super) struct Pins {
    /// Pins read from statements and not yet given to what they declare,
    /// by scope and declared name.
    requested: HashMap<(ScopeId, Symbol), Pinned>,
    /// Pins given to a node or memory, or to the instance at the index.
    given: Vec<(Pinned, Option<usize>)>,
    /// Verilog attributes read from statements and not yet given to what
    /// they declare, by scope and declared name.
    attributes: HashMap<(ScopeId, Symbol), Vec<Attribute>>,
}

impl Lowerer<'_, '_> {
    /// Reads the `#[name]` among `attributes` of a statement that declares
    /// `declared` in the current scope. The caller has checked the others.
    pub(super) fn request_pin(
        &mut self,
        attributes: &[ast::Attribute],
        declared: &ast::Ident,
    ) -> ElabResult<()> {
        let Some(attribute) = find(attributes, "name") else {
            return Ok(());
        };
        let (name, span) = self.external_name(attribute)?;
        let pinned = Pinned {
            name,
            span,
            declared: declared.span,
        };
        let key = (self.current, declared.value.clone());
        self.pins.requested.insert(key, pinned);
        Ok(())
    }

    /// Reads the `#[verilog]` among `attributes` of a statement that
    /// declares each of `declared` in the current scope, which binds them
    /// with `pattern`.
    pub(super) fn request_attributes(
        &mut self,
        attributes: &[ast::Attribute],
        declared: &[&ast::Ident],
        pattern: Span,
    ) -> ElabResult<()> {
        let read = verilog_attribute::read(attributes, self.names())?;
        if read.is_empty() {
            return Ok(());
        }
        if declared.is_empty() {
            let at = find(attributes, "verilog")
                .expect("attributes were read")
                .span;
            let kind = ElabErrorKind::UnemittedAttribute(Unemitted::Let);
            return Err(error(kind, at).with_label(pattern, "this pattern binds no name"));
        }
        for name in declared {
            let key = (self.current, name.value.clone());
            self.pins.attributes.insert(key, read.clone());
        }
        Ok(())
    }

    /// The Verilog attributes requested for `declared` in the current
    /// scope, which are given to what it declares.
    pub(super) fn take_attributes(&mut self, declared: &Symbol) -> Vec<Attribute> {
        let key = (self.current, declared.clone());
        self.pins.attributes.remove(&key).unwrap_or_default()
    }

    /// `InvalidAttributeArguments` for `#[name]` on a destructuring `let`.
    pub(super) fn reject_destructured_pin(
        attributes: &[ast::Attribute],
        pattern: &ast::Pattern,
    ) -> ElabResult<()> {
        match find(attributes, "name") {
            Some(attribute) => Err(invalid_attribute_arguments(attribute, NAME_ARGUMENTS)
                .with_label(pattern.span, "this `let` declares several signals")),
            None => Ok(()),
        }
    }

    /// The name pinned for `declared` in the current scope, if any. It is
    /// recorded as given, to the instance at `instance` if that is set.
    pub(super) fn take_pin(
        &mut self,
        declared: &Symbol,
        instance: Option<usize>,
    ) -> Option<Symbol> {
        let key = (self.current, declared.clone());
        let pinned = self.pins.requested.remove(&key)?;
        let name = pinned.name.clone();
        self.pins.given.push((pinned, instance));
        Some(name)
    }

    /// The pin of bundle `declared` in the current scope, if any, which
    /// gives the prefix of its signals' names. Each signal is given its
    /// own name by `give_pin`.
    pub(super) fn take_bundle_pin(&mut self, declared: &Symbol) -> Option<Pinned> {
        let key = (self.current, declared.clone());
        self.pins.requested.remove(&key)
    }

    /// Records `name`, made from `pinned`, as a pinned name of a signal.
    pub(super) fn give_pin(&mut self, pinned: &Pinned, name: Symbol) {
        let given = Pinned {
            name,
            ..pinned.clone()
        };
        self.pins.given.push((given, None));
    }

    /// `DuplicateName` for a pinned name equal to another, to a flattened
    /// port in `ports`, to a clock or reset in `clockings`, or, for an
    /// instance, to a name declared inside its module.
    pub(super) fn check_pins(
        &self,
        ports: &[(Symbol, Span)],
        clockings: &[Clocking],
        instances: &[Instance],
    ) -> ElabResult<()> {
        let domains = &self.elaborator.domains;
        let duplicate_of =
            |name: &Symbol, at: Span| error(ElabErrorKind::DuplicateName(name.clone()), at);

        let mut seen: HashMap<&Symbol, &Pinned> = HashMap::new();
        for (pinned, instance) in &self.pins.given {
            let name = &pinned.name;
            if let Some(first) = seen.insert(name, pinned) {
                if first.span == pinned.span {
                    return Err(duplicate_of(name, pinned.span).with_label(
                        pinned.declared,
                        "declared once in each iteration of the enclosing `for`",
                    ));
                }
                return Err(duplicate(name, first.span, pinned.span));
            }

            if let Some((_, at)) = ports.iter().find(|(port, _)| port == name) {
                return Err(duplicate_of(name, pinned.span)
                    .with_label(*at, format!("a port is named `{name}`")));
            }

            if let Some(&clocking) = clockings
                .iter()
                .find(|&&clocking| clocking_name(domains, clocking) == name)
            {
                let what = match clocking.signal {
                    Signal::Clock => "clock",
                    Signal::Reset => "reset",
                };
                let domain = &domains.get(clocking.domain).name;
                return Err(duplicate_of(name, pinned.span).with_label(
                    domains.span(clocking.domain),
                    format!("the {what} of domain `{domain}` is named `{name}`"),
                ));
            }

            if let Some(index) = *instance {
                let instance = &instances[index];
                let module = &self.elaborator.modules[instance.module.0 as usize];
                if declared_names(module, domains).contains(name.as_str()) {
                    return Err(duplicate_of(name, pinned.span).with_label(
                        instance.span,
                        format!("the instance's module declares `{name}`"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The name of a domain's clock or reset.
pub(super) fn clocking_name(domains: &Domains, clocking: Clocking) -> &Symbol {
    let domain = domains.get(clocking.domain);
    match clocking.signal {
        Signal::Clock => &domain.clock,
        Signal::Reset => &domain.reset.as_ref().expect("a domain with a reset").name,
    }
}

/// The names `module` declares: its ports, the clocks and resets it has
/// ports or wires for, and its named signals, memories and instances, each
/// with the suffix of its loops unless it is pinned.
fn declared_names(module: &Module, domains: &Domains) -> HashSet<String> {
    let ports = module
        .inputs
        .iter()
        .map(|port| port.name.to_string())
        .chain(module.outputs.iter().map(|output| output.name.to_string()))
        .chain(module.inouts.iter().map(|inout| inout.name.to_string()));

    let mut names: HashSet<String> = ports.collect();
    if let Some(definition) = module.as_extern() {
        names.extend(definition.clocks.iter().map(|clock| clock.name.to_string()));
        return names;
    }

    let clockings = module.needs.iter().copied();
    names.extend(clockings.map(|clocking| clocking_name(domains, clocking).to_string()));

    let suffixed = |name: &Symbol, pinned: bool, iteration: &[num_bigint::BigInt]| match pinned {
        true => name.to_string(),
        false => format!("{name}{}", loop_suffix(iteration)),
    };
    for node in &module.nodes {
        if let Some(name) = &node.name {
            names.insert(suffixed(name, node.pinned, &node.iteration));
        }
    }
    for memory in &module.memories {
        names.insert(suffixed(&memory.name, memory.pinned, &memory.iteration));
    }
    for instance in &module.instances {
        if let Some(name) = &instance.name {
            names.insert(suffixed(name, instance.pinned, &instance.iteration));
        }
    }
    names
}
