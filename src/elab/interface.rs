//! Interfaces: interface items, flattening interface ports, and the
//! interface values of a module body: field reads and drivers, and `<>`.

use std::collections::HashMap;

use crate::ast::{self, Direction, ExprKind, GenericParamKind, TypeKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::aggregate::Naming;
use super::comb::Target;
use super::comptime::Names;
use super::domain::Term;
use super::error::{DirectionProblem, ElabErrorKind, ElabResult, GenericProblem, error};
use super::generics::{argument_name, argument_span, wrong_kind};
use super::types::{DomainRef, Interface, InterfaceField, Ty, lower_port_type};
use super::value::Comptime;
use super::{Lowerer, SignaturePort, Value, check_reserved_word, duplicate};

/// How a declared port maps to the flattened ports of its module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Shape {
    /// A flattened port: an input of the module, else an output, by index.
    Leaf { input: bool, index: usize },
    /// An interface, of the type the module sees, with its fields in order.
    Interface {
        ty: Ty,
        fields: Vec<(Symbol, Shape)>,
    },
    /// An extern module's `clock` or `reset` port, by index among them.
    Clock { index: usize },
    /// An `inout` port, by index among them.
    Inout { index: usize },
}

impl Shape {
    /// The flattened ports of this shape, in order.
    pub(super) fn leaves(&self, leaves: &mut Vec<(bool, usize)>) {
        match self {
            Shape::Leaf { input, index } => leaves.push((*input, *index)),
            Shape::Interface { fields, .. } => {
                for (_, field) in fields {
                    field.leaves(leaves);
                }
            }
            Shape::Clock { .. } | Shape::Inout { .. } => {}
        }
    }
}

/// A port as declared: an input or an output, and its flattened ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DeclaredPort {
    pub(super) name: Symbol,
    pub(super) input: bool,
    pub(super) shape: Shape,
}

/// An interface value as the module being lowered sees it.
#[derive(Debug, Clone)]
pub(super) struct InterfaceValue {
    pub(super) ty: Ty,
    /// As messages name it: `s`, `fifo.pop`, `s.req`.
    pub(super) name: Symbol,
    pub(super) fields: Vec<(Symbol, Member)>,
}

/// A field of an interface value.
#[derive(Debug, Clone)]
pub(super) enum Member {
    /// A field the module reads.
    Read(Value),
    /// A field the module drives: an output, or an input of an instance.
    Driven(Target),
    Interface(InterfaceValue),
}

/// The interface instance `item` with its arguments in `names.params`,
/// named `name` in messages.
pub(super) fn lower_interface(
    item: &ast::InterfaceItem,
    naming: Naming,
    names: Names,
) -> ElabResult<Ty> {
    let domain_params: Vec<&Symbol> = item
        .generics
        .iter()
        .filter(|generic| matches!(generic.kind, GenericParamKind::Domain { .. }))
        .map(|generic| &generic.name().value)
        .collect();
    let domain = |written: &ast::Ident| match domain_params
        .iter()
        .position(|param| **param == written.value)
    {
        Some(index) => Ok(DomainRef::Param(index)),
        None => names.domain(written).map(DomainRef::Domain),
    };

    let mut fields = Vec::new();
    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    for port in &item.ports {
        check_reserved_word(&port.name)?;
        if let Some(first) = seen.insert(&port.name.value, port.name.span) {
            return Err(duplicate(&port.name.value, first, port.name.span));
        }
        let flipped = match &port.direction {
            None => false,
            Some(direction) => match direction.value {
                Direction::Out => false,
                Direction::In => true,
                Direction::Inout => {
                    let field = DirectionProblem::Field(port.name.value.clone());
                    let kind = ElabErrorKind::InvalidDirection(field);
                    return Err(error(kind, direction.span));
                }
            },
        };
        let (ty, field_domain) = match &port.ty.kind {
            TypeKind::Domain {
                ty,
                domain: written,
            } => (ty.as_ref(), Some(domain(written)?)),
            _ => (&port.ty, None),
        };
        let (ty, domains) = port_type(ty, names, &domain)?;
        fields.push(InterfaceField {
            name: port.name.value.clone(),
            flipped,
            ty,
            domain: field_domain,
            domains,
        });
    }

    if fields.is_empty() {
        return Err(error(
            ElabErrorKind::NotPackable(item.name.value.clone()),
            item.name.span,
        ));
    }
    Ok(Ty::new_interface(Interface {
        name: naming.name,
        qualified: naming.qualified,
        origin: naming.origin,
        domain_params: domain_params.len(),
        fields,
    }))
}

/// The hardware type or interface `ty` names and, for an interface, its
/// domain arguments in parameter order, each resolved by `domain`.
pub(super) fn port_type<D>(
    ty: &ast::Type,
    names: Names,
    domain: &dyn Fn(&ast::Ident) -> ElabResult<D>,
) -> ElabResult<(Ty, Vec<D>)> {
    let lowered = lower_port_type(ty, names)?;
    let Some((definition, _)) = lowered.as_interface() else {
        return Ok((lowered, Vec::new()));
    };
    if definition.domain_params == 0 {
        return Ok((lowered, Vec::new()));
    }

    let mut written = ty;
    while let TypeKind::Flip(inner) = &written.kind {
        written = inner;
    }
    let generics = match &written.kind {
        TypeKind::Path { path, arguments } => {
            let parameter = path
                .as_single()
                .is_some_and(|name| names.params.contains(&name.value));
            (!parameter)
                .then(|| names.interface_generics(path))
                .flatten()
                .map(|generics| (generics, arguments))
        }
        _ => None,
    };
    let Some((generics, arguments)) = generics else {
        unreachable!("a type argument is never an interface with domain parameters");
    };

    let mut domains = Vec::new();
    for (index, generic) in generics.iter().enumerate() {
        let GenericParamKind::Domain { name } = &generic.kind else {
            continue;
        };
        let Some(argument) = arguments.get(index) else {
            let missing = GenericProblem::Missing(name.value.clone());
            return Err(error(
                ElabErrorKind::InvalidGenericArgument(missing),
                written.span,
            ));
        };
        let Some(argument_domain) = argument_name(argument) else {
            return Err(wrong_kind(&name.value, "a domain", argument_span(argument)));
        };
        domains.push(domain(argument_domain)?);
    }
    Ok((lowered, domains))
}

/// What `#[name]` takes on a port.
pub(super) const PORT_NAME_ARGUMENTS: &str =
    "a name, a `str`, then `field = name` for fields of an interface port";

/// The names `#[name]` gives a port: its own, and its fields'.
#[derive(Default)]
pub(super) struct PortNames {
    /// The name that replaces the port's own, and where it is given.
    pub(super) own: Option<(Symbol, Span)>,
    /// For each renamed field of an interface port, its name.
    pub(super) fields: HashMap<Symbol, Symbol>,
}

impl PortNames {
    /// The names `#[name]` among `attributes` gives a port of type `ty`,
    /// interface or not.
    pub(super) fn read(attributes: &[ast::Attribute], ty: Ty, names: Names) -> ElabResult<Self> {
        let Some(attribute) = super::extern_module::find(attributes, "name") else {
            return Ok(Self::default());
        };
        let invalid = || super::invalid_attribute_arguments(attribute, PORT_NAME_ARGUMENTS);
        let arguments = match attribute.arguments.as_deref() {
            Some(arguments) if !arguments.is_empty() => arguments,
            _ => return Err(invalid()),
        };
        let identifier = |expr: &ast::Expr| match super::comptime::require(expr, names)? {
            Comptime::Str(name) if crate::verilog::is_identifier(name.as_str()) => Ok(name),
            _ => Err(invalid()),
        };

        let mut renamed = Self::default();
        let mut seen: HashMap<&Symbol, Span> = HashMap::new();
        for (index, argument) in arguments.iter().enumerate() {
            let Some(field) = &argument.name else {
                if index > 0 {
                    return Err(invalid());
                }
                renamed.own = Some((identifier(&argument.value)?, argument.value.span));
                continue;
            };
            let Some((definition, _)) = ty.as_interface() else {
                return Err(invalid());
            };
            if !definition
                .fields
                .iter()
                .any(|known| known.name == field.value)
            {
                return Err(error(
                    ElabErrorKind::UnknownName(field.value.clone()),
                    field.span,
                ));
            }
            if let Some(first) = seen.insert(&field.value, field.span) {
                return Err(duplicate(&field.value, first, field.span));
            }
            let name = identifier(&argument.value)?;
            renamed.fields.insert(field.value.clone(), name);
        }
        Ok(renamed)
    }
}

/// Where `port`'s flattened names are given: its `#[name]`'s first
/// argument if that is a name, else its own name.
pub(super) fn port_name_span(port: &ast::Port) -> Span {
    let argument = super::extern_module::find(&port.attributes, "name")
        .and_then(|attribute| attribute.arguments.as_deref())
        .and_then(|arguments| arguments.first())
        .filter(|argument| argument.name.is_none());
    argument.map_or(port.name.span, |argument| argument.value.span)
}

/// The ports one port flattens to.
pub(super) struct Flattened<'p> {
    pub(super) inputs: &'p mut Vec<SignaturePort>,
    pub(super) outputs: &'p mut Vec<SignaturePort>,
}

impl Flattened<'_> {
    /// Flattens interface `view`, the type the module sees, of port
    /// `name` (`written` in messages) in domain `domain`, whose domain
    /// parameters stand for `domains`. A field in `renamed` takes its name
    /// there in the flattened names.
    pub(super) fn interface(
        &mut self,
        view: Ty,
        name: &str,
        written: &str,
        domain: Term,
        domains: &[Term],
        renamed: &HashMap<Symbol, Symbol>,
    ) -> Shape {
        let (definition, flipped) = view.as_interface().expect("an interface type");
        let resolve = |domain: DomainRef| match domain {
            DomainRef::Domain(id) => Term::Domain(id),
            DomainRef::Param(index) => domains[index],
        };

        let mut fields = Vec::new();
        for field in &definition.fields {
            let part = renamed.get(&field.name).unwrap_or(&field.name);
            let name = format!("{name}_{part}");
            let written = format!("{written}.{}", field.name);
            let domain = field.domain.map(resolve).unwrap_or(domain);
            // The module drives a field whose direction, after every flip, is `out`.
            let reversed = flipped != field.flipped;
            let shape = match field.ty.is_interface() {
                true => {
                    let nested = match reversed {
                        true => field.ty.flip(),
                        false => field.ty,
                    };
                    let domains: Vec<Term> = field.domains.iter().map(|&d| resolve(d)).collect();
                    self.interface(nested, &name, &written, domain, &domains, &HashMap::new())
                }
                false => self.leaf(!reversed, &name, &written, field.ty, domain),
            };
            fields.push((field.name.clone(), shape));
        }
        Shape::Interface { ty: view, fields }
    }

    /// A flattened port of type `ty`: an output if `output`, else an input.
    pub(super) fn leaf(
        &mut self,
        output: bool,
        name: &str,
        written: &str,
        ty: Ty,
        domain: Term,
    ) -> Shape {
        let ports = match output {
            true => &mut *self.outputs,
            false => &mut *self.inputs,
        };
        ports.push(SignaturePort {
            name: Symbol::from(name),
            written: Symbol::from(written),
            ty,
            domain,
            reset: false,
        });
        Shape::Leaf {
            input: !output,
            index: ports.len() - 1,
        }
    }
}

impl<'a> Lowerer<'a, '_> {
    /// The interface value `expr` is, or `None` if it is none. With
    /// `instantiate`, a module call is instantiated to read its interface
    /// output, so the caller must use the result.
    pub(super) fn resolve_interface(
        &mut self,
        expr: &ast::Expr,
        instantiate: bool,
    ) -> ElabResult<Option<InterfaceValue>> {
        let mut inferred = self.inferred_interfaces.iter().rev();
        if let Some((_, value)) = inferred.find(|(part, _)| std::ptr::eq(*part, expr)) {
            return Ok(Some(value.clone()));
        }
        match &expr.kind {
            ExprKind::Parenthesized(inner) => self.resolve_interface(inner, instantiate),
            ExprKind::Path(path) => {
                let Some(name) = path.as_single() else {
                    return Ok(None);
                };
                if self.shadowed(name) {
                    return Ok(None);
                }
                let binding = self.binding(&name.value);
                if let Some(super::Binding::Interface(index)) = binding {
                    return Ok(Some(self.interfaces[index].clone()));
                }
                match self.instance_binding(binding)? {
                    Some(instance) => Ok(self.single_interface_output(instance)),
                    None => Ok(None),
                }
            }
            ExprKind::Call { arguments, .. } if instantiate => match self.module_callee(expr) {
                Some(callee) => {
                    self.check_instantiation(expr.span)?;
                    let instance = self.instantiate_call(callee, arguments, expr.span, None)?;
                    Ok(self.single_interface_output(instance))
                }
                None => Ok(None),
            },
            ExprKind::Field { value, field } => {
                let instance = match &value.kind {
                    ExprKind::Path(path) if self.is_instance(value) => {
                        let name = path.as_single().expect("an instance is a single name");
                        self.instance_binding(self.binding(&name.value))?
                    }
                    ExprKind::Call { arguments, .. } if instantiate => {
                        match self.module_callee(value) {
                            Some(callee) => {
                                self.check_instantiation(value.span)?;
                                Some(self.instantiate_call(callee, arguments, value.span, None)?)
                            }
                            None => None,
                        }
                    }
                    _ => None,
                };
                if let Some(instance) = instance {
                    let ast::FieldName::Named(port) = &field.value else {
                        return Ok(None);
                    };
                    return Ok(self.instance_interface(instance, port));
                }
                match self.interface_member(expr, instantiate)? {
                    Some((Member::Interface(value), _)) => Ok(Some(value)),
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    /// Whether `expr` reads an output declared with an interface type from
    /// a module call: the call's single output, or a named one, `Gen().dst`.
    pub(super) fn returns_interface(&self, expr: &ast::Expr) -> bool {
        let (call, port) = match &expr.kind {
            ExprKind::Parenthesized(inner) => return self.returns_interface(inner),
            ExprKind::Field { value, field } => match &field.value {
                ast::FieldName::Named(port) => (value.as_ref(), Some(port)),
                _ => return false,
            },
            _ => (expr, None),
        };
        let Some(callee) = self.module_callee(call) else {
            return false;
        };
        let item = self.elaborator.items[callee.key];
        let outputs = super::item_outputs(item);
        let output = match port {
            Some(port) => outputs.iter().find(|output| output.name.value == *port),
            None => match outputs.as_slice() {
                [output] => Some(output),
                _ => None,
            },
        };
        output.is_some_and(|output| self.declares_interface(&output.ty, callee.key))
    }

    /// Whether `ty`, written in the file of item `key`, is an interface
    /// type, flipped or not.
    pub(super) fn declares_interface(&self, ty: &ast::Type, key: &Symbol) -> bool {
        match &ty.kind {
            TypeKind::Flip(_) => true,
            TypeKind::Domain { ty, .. } => self.declares_interface(ty, key),
            TypeKind::Path { path, .. } => self
                .names()
                .in_file_of(key)
                .interface_generics(path)
                .is_some(),
            _ => false,
        }
    }

    /// Whether `name` is a local, which hides the module's names.
    fn shadowed(&self, name: &ast::Ident) -> bool {
        if self.isolated() {
            return true;
        }
        let comb = self
            .comb
            .as_ref()
            .is_some_and(|comb| comb.local(&name.value).is_some());
        comb || self.locals.iter().any(|(local, _)| *local == name.value)
    }

    /// The field `expr` reads of an interface value, and its name in
    /// messages: `s.valid`. `None` if `expr` is no field of an interface.
    pub(super) fn interface_member(
        &mut self,
        expr: &ast::Expr,
        instantiate: bool,
    ) -> ElabResult<Option<(Member, Symbol)>> {
        let ExprKind::Field { value, field } = &expr.kind else {
            return Ok(None);
        };
        if self.is_instance(value) {
            return Ok(None);
        }
        let Some(base) = self.resolve_interface(value, instantiate)? else {
            return Ok(None);
        };
        let name = match &field.value {
            ast::FieldName::Named(name) => name.clone(),
            ast::FieldName::Index(index) => Symbol::from(index.to_string().as_str()),
        };
        match base.fields.iter().find(|(field, _)| *field == name) {
            Some((_, member)) => {
                let written = Symbol::from(format!("{}.{name}", base.name).as_str());
                Ok(Some((member.clone(), written)))
            }
            None => Err(error(ElabErrorKind::UnknownName(name), field.span)),
        }
    }

    /// The outermost interface field `target` assigns, or part of: `s.data`
    /// in `s.data[0]`. Returns the field, its name and its expression.
    pub(super) fn member_root<'e>(
        &mut self,
        target: &'e ast::Expr,
    ) -> ElabResult<Option<(Member, Symbol, &'e ast::Expr)>> {
        let mut current = target;
        loop {
            if let Some((member, name)) = self.interface_member(current, false)? {
                return Ok(Some((member, name, current)));
            }
            current = match &current.kind {
                ExprKind::Index { value, .. }
                | ExprKind::Slice { value, .. }
                | ExprKind::Field { value, .. } => value,
                _ => return Ok(None),
            };
        }
    }

    /// The value of field `member`, named `name`, read at `span`.
    pub(super) fn read_member(
        &mut self,
        member: Member,
        name: Symbol,
        span: Span,
    ) -> ElabResult<Value> {
        match member {
            Member::Read(value) => Ok(value),
            Member::Driven(target) => {
                if let Some(value) = self.read_comb_target(target, &name, span)? {
                    return Ok(value);
                }
                Ok(self.signal(target).wire)
            }
            Member::Interface(value) => Err(not_a_value(value.ty, span)),
        }
    }

    /// Drives field `member`, named `name`, with the value `lower` makes
    /// for its type, as the assignment at `span`.
    pub(super) fn assign_member(
        &mut self,
        member: Member,
        name: Symbol,
        span: Span,
        lower: impl FnOnce(&mut Self, Ty) -> ElabResult<Value>,
    ) -> ElabResult<()> {
        let Member::Driven(target) = member else {
            return Err(error(ElabErrorKind::NotAssignable(name), span));
        };
        self.claim_driver(target, &ast::Ident { value: name, span }, span)?;
        let wire = self.signal(target).wire;
        let driver = lower(self, wire.ty)?;
        let node = &mut self.nodes[wire.node.0 as usize];
        node.kind = super::NodeKind::Wire {
            driver: driver.node,
        };
        // An instance input points at its driver, as an argument does.
        if let Target::Let(_) = target {
            node.span = span;
        }
        Ok(())
    }

    /// `left <> right`.
    pub(super) fn lower_connect(
        &mut self,
        left: &ast::Expr,
        right: &ast::Expr,
        span: Span,
    ) -> ElabResult<()> {
        let left = self.interface_operand(left)?;
        let right_value = self.interface_operand(right)?;
        if right_value.ty != left.ty.flip() {
            return Err(error(
                ElabErrorKind::TypeMismatch {
                    expected: left.ty.flip(),
                    actual: right_value.ty,
                },
                right.span,
            ));
        }
        self.connect_interfaces(&left, &right_value, span)
    }

    /// The interface value `expr` is, else `NotAnInterface`, or `UnknownName` for a name nothing defines.
    pub(super) fn interface_operand(&mut self, expr: &ast::Expr) -> ElabResult<InterfaceValue> {
        if let Some(value) = self.resolve_interface(expr, true)? {
            return Ok(value);
        }
        if let ExprKind::Path(path) = &expr.kind
            && let Some(name) = path.as_single()
            && !self.shadowed(name)
            && self.binding(&name.value).is_none()
            && !self.names().is_comptime(&name.value)
            && !self.names().is_function(&name.value)
        {
            return Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                name.span,
            ));
        }
        Err(error(ElabErrorKind::NotAnInterface, expr.span))
    }

    /// Connects `a` and `b`, one the flip of the other: each field the
    /// module reads on one side drives the matching field on the other.
    pub(super) fn connect_interfaces(
        &mut self,
        a: &InterfaceValue,
        b: &InterfaceValue,
        span: Span,
    ) -> ElabResult<()> {
        for ((name, left), (_, right)) in a.fields.iter().zip(&b.fields) {
            match (left, right) {
                (Member::Interface(left), Member::Interface(right)) => {
                    self.connect_interfaces(left, right, span)?;
                }
                (Member::Driven(target), Member::Read(value)) => {
                    let written = Symbol::from(format!("{}.{name}", a.name).as_str());
                    self.drive_member(*target, written, *value, span)?;
                }
                (Member::Read(value), Member::Driven(target)) => {
                    let written = Symbol::from(format!("{}.{name}", b.name).as_str());
                    self.drive_member(*target, written, *value, span)?;
                }
                _ => {
                    unreachable!("an interface and its flip pair each driven field with a read one")
                }
            }
        }
        Ok(())
    }

    fn drive_member(
        &mut self,
        target: Target,
        name: Symbol,
        value: Value,
        span: Span,
    ) -> ElabResult<()> {
        self.assign_member(Member::Driven(target), name, span, |_, _| Ok(value))
    }

    /// An interface value for `shape`, named `name`: `Read` for the
    /// flattened ports `read` gives a value, `Driven` for the others,
    /// whose targets `driven` gives. With `flip`, its type is the flip of
    /// the shape's, as an instance's port is seen from outside.
    pub(super) fn interface_value(
        shape: &Shape,
        name: &str,
        flip: bool,
        read: &mut dyn FnMut(bool, usize) -> Option<Value>,
        driven: &mut dyn FnMut(bool, usize, &str) -> Target,
    ) -> InterfaceValue {
        let Shape::Interface { ty, fields } = shape else {
            unreachable!("an interface port has an interface shape");
        };
        let fields = fields
            .iter()
            .map(|(field, shape)| {
                let written = format!("{name}.{field}");
                let member = match shape {
                    Shape::Leaf { input, index } => match read(*input, *index) {
                        Some(value) => Member::Read(value),
                        None => Member::Driven(driven(*input, *index, &written)),
                    },
                    Shape::Interface { .. } => Member::Interface(Self::interface_value(
                        shape, &written, flip, read, driven,
                    )),
                    Shape::Clock { .. } | Shape::Inout { .. } => {
                        unreachable!("interface fields are hardware values or interfaces")
                    }
                };
                (field.clone(), member)
            })
            .collect();
        InterfaceValue {
            ty: if flip { ty.flip() } else { *ty },
            name: Symbol::from(name),
            fields,
        }
    }
}

/// `NotPackable` for an interface of type `ty` used as a value at `span`.
pub(super) fn not_a_value(ty: Ty, span: Span) -> super::ElabError {
    let written = Symbol::from(ty.to_string().as_str());
    error(ElabErrorKind::NotPackable(written), span)
}
