//! Compile-time values and comptime types: strings, tuples, arrays,
//! function values and constants of hardware types next to integers and
//! `bool`s, their conversion to hardware constants, and the operations
//! the evaluator applies to them.

use std::fmt;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, FieldName, TypeKind};
use crate::bits::Bits;
use crate::ir::Contents;
use crate::lexer::Symbol;
use crate::source::Span;

use super::array::array_length;
use super::comptime::Names;
use super::domain::Domains;
use super::error::{ComptimeMismatch, ElabError, ElabErrorKind, ElabResult, count_of, error};
use super::function::resolve_function;
use super::generics::Bound;
use super::types::{Ty, array_type, lower_type, tuple_type};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Comptime {
    Int(BigInt),
    Bool(bool),
    Str(Symbol),
    Tuple(Vec<Comptime>),
    Array(Vec<Comptime>),
    Function(Box<Function>),
    /// A constant of a hardware type. Where a constant is read, one of an
    /// integer type or `bool` is an `Int` or `Bool` instead, so this has an
    /// array, tuple, struct or enum type. Generic arguments and locals keep
    /// every constant of a hardware type in this form, which carries its type.
    Constant {
        ty: Ty,
        bits: Bits,
    },
}

/// A function used as a value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Function {
    /// The function item's key.
    pub(super) key: Symbol,
    /// Its generic arguments in parameter order, `None` where still open.
    pub(super) arguments: Vec<Option<Bound>>,
}

impl Function {
    /// The function's name as written in its item.
    pub(super) fn name(&self) -> &str {
        crate::resolve::bare(&self.key)
    }

    /// `next`, `next::<u<8>>`, or `next::<_>` with an open argument.
    pub(super) fn written(&self, domains: &Domains) -> String {
        if self.arguments.is_empty() {
            return self.name().to_string();
        }
        let arguments: Vec<String> = self
            .arguments
            .iter()
            .map(|argument| match argument {
                Some(bound) => bound.written(domains),
                None => "_".to_owned(),
            })
            .collect();
        format!("{}::<{}>", self.name(), arguments.join(", "))
    }
}

/// A comptime type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ConstType {
    Uint,
    Int,
    Bool,
    Str,
    Tuple(Vec<ConstType>),
    Array(Box<ConstType>, u32),
    Function(Signature),
}

/// A function type: its parameters' types and its return type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Signature {
    pub(super) params: Vec<Declared>,
    pub(super) returns: Option<Box<Declared>>,
}

/// A type something is declared with: a comptime or a hardware type. A
/// comptime type made only of `bool`s equals the hardware type of the same
/// shape, so `bool` written and `bool` bound to a type parameter are one type.
#[derive(Debug, Clone)]
pub(super) enum Declared {
    Comptime(ConstType),
    Hardware(Ty),
}

impl PartialEq for Declared {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Comptime(left), Self::Comptime(right)) => left == right,
            (Self::Hardware(left), Self::Hardware(right)) => left == right,
            (Self::Comptime(comptime), Self::Hardware(hardware))
            | (Self::Hardware(hardware), Self::Comptime(comptime)) => {
                comptime.as_hardware() == Some(*hardware)
            }
        }
    }
}

impl Eq for Declared {}

impl ConstType {
    /// The hardware type of the same shape, for a type made only of `bool`s.
    pub(super) fn as_hardware(&self) -> Option<Ty> {
        match self {
            Self::Bool => Some(Ty::Bool),
            Self::Tuple(elements) => {
                let elements = elements
                    .iter()
                    .map(Self::as_hardware)
                    .collect::<Option<_>>()?;
                Some(Ty::tuple(elements))
            }
            Self::Array(element, length) if *length > 0 => {
                Some(Ty::array(element.as_hardware()?, *length))
            }
            _ => None,
        }
    }
}

impl fmt::Display for ConstType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uint => f.write_str("uint"),
            Self::Int => f.write_str("int"),
            Self::Bool => f.write_str("bool"),
            Self::Str => f.write_str("str"),
            Self::Tuple(elements) => {
                f.write_str("(")?;
                for (index, element) in elements.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{element}")?;
                }
                if elements.len() == 1 {
                    f.write_str(",")?;
                }
                f.write_str(")")
            }
            Self::Array(element, length) => write!(f, "[{element}; {length}]"),
            Self::Function(signature) => write!(f, "{signature}"),
        }
    }
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("fn(")?;
        for (index, param) in self.params.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{param}")?;
        }
        f.write_str(")")?;
        if let Some(returns) = &self.returns {
            write!(f, " -> {returns}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Declared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Comptime(ty) => write!(f, "{ty}"),
            Self::Hardware(ty) => write!(f, "{ty}"),
        }
    }
}

impl ConstType {
    /// The type with an article, as messages expect it: "a `uint`", "an `int`".
    pub(super) fn expected(&self) -> Symbol {
        let article = if *self == Self::Int { "an" } else { "a" };
        Symbol::from(format!("{article} `{self}`").as_str())
    }
}

/// Whether `ty` is written as a comptime type: `uint`, `int`, `bool`,
/// `str`, a function type, or a tuple or array of comptime types.
pub(super) fn is_comptime_type(ty: &ast::Type) -> bool {
    match &ty.kind {
        TypeKind::Path { path, arguments } => {
            arguments.is_empty()
                && path.as_single().is_some_and(|name| {
                    matches!(name.value.as_str(), "uint" | "int" | "bool" | "str")
                })
        }
        TypeKind::Function { .. } => true,
        TypeKind::Tuple(elements) => !elements.is_empty() && elements.iter().all(is_comptime_type),
        TypeKind::Array { element, .. } => is_comptime_type(element),
        _ => false,
    }
}

/// The type `ty` names: a comptime type if it is written as one, else a hardware type.
pub(super) fn declared_type(ty: &ast::Type, names: Names) -> ElabResult<Declared> {
    match is_comptime_type(ty) {
        true => const_type(ty, names).map(Declared::Comptime),
        false => lower_type(ty, names).map(Declared::Hardware),
    }
}

/// The comptime type `ty`, which is written as one.
fn const_type(ty: &ast::Type, names: Names) -> ElabResult<ConstType> {
    Ok(match &ty.kind {
        TypeKind::Path { path, .. } => match path.as_single().map(|name| name.value.as_str()) {
            Some("uint") => ConstType::Uint,
            Some("int") => ConstType::Int,
            Some("bool") => ConstType::Bool,
            _ => ConstType::Str,
        },
        TypeKind::Tuple(elements) => ConstType::Tuple(
            elements
                .iter()
                .map(|element| const_type(element, names))
                .collect::<ElabResult<_>>()?,
        ),
        TypeKind::Array { element, length } => ConstType::Array(
            Box::new(const_type(element, names)?),
            array_length(length, names)?,
        ),
        TypeKind::Function { params, returns } => ConstType::Function(Signature {
            params: params
                .iter()
                .map(|param| declared_type(param, names))
                .collect::<ElabResult<_>>()?,
            returns: match returns {
                Some(returns) => Some(Box::new(declared_type(returns, names)?)),
                None => None,
            },
        }),
        _ => unreachable!("only a comptime type is lowered here"),
    })
}

/// What `value` is, as a message names something of the wrong type.
pub(super) fn describe(value: &Comptime) -> Symbol {
    let text = match value {
        Comptime::Int(value) => format!("`{value}`"),
        Comptime::Bool(value) => format!("`{value}`"),
        Comptime::Str(_) => "a string".to_owned(),
        Comptime::Tuple(elements) => format!("a tuple of {}", count_of(elements.len(), "element")),
        Comptime::Array(elements) => {
            format!("an array of {}", count_of(elements.len(), "element"))
        }
        Comptime::Function(function) => format!("function `{}`", function.name()),
        Comptime::Constant { ty, .. } => format!("a `{ty}`"),
    };
    Symbol::from(text.as_str())
}

/// `ComptimeTypeMismatch` for `found` at `span`, where `expected` is required.
pub(super) fn mismatch(
    name: Option<&Symbol>,
    expected: Symbol,
    found: Symbol,
    span: Span,
) -> ElabError {
    let kind = ElabErrorKind::ComptimeTypeMismatch(Box::new(ComptimeMismatch {
        name: name.cloned(),
        expected,
        found,
    }));
    error(kind, span)
}

/// `value` converted to `declared`, the type `name` is declared with.
pub(super) fn convert(
    value: Comptime,
    declared: &Declared,
    name: Option<&Symbol>,
    span: Span,
    names: Names,
) -> ElabResult<Comptime> {
    match declared {
        Declared::Comptime(ty) => admit(value, ty, name, span, names),
        Declared::Hardware(ty) => to_constant(&value, *ty, span),
    }
}

/// `value` checked against comptime type `ty`, the type `name` is declared
/// with. A function value binds its open generic arguments from `ty`.
pub(super) fn admit(
    value: Comptime,
    ty: &ConstType,
    name: Option<&Symbol>,
    span: Span,
    names: Names,
) -> ElabResult<Comptime> {
    match admitted(value, ty, span, names)? {
        Ok(value) => Ok(value),
        Err((expected, found)) => Err(mismatch(name, expected, found, span)),
    }
}

/// `value` as a value of `ty`, or the type expected and what was found
/// instead, for the innermost part that doesn't fit.
fn admitted(
    value: Comptime,
    ty: &ConstType,
    span: Span,
    names: Names,
) -> ElabResult<Result<Comptime, (Symbol, Symbol)>> {
    let value = normalized(value);
    let is_struct = matches!(
        value,
        Comptime::Constant {
            ty: Ty::Struct { .. },
            ..
        }
    );
    Ok(match (ty, value) {
        (ConstType::Uint, Comptime::Int(int)) if int.sign() != Sign::Minus => {
            Ok(Comptime::Int(int))
        }
        (ConstType::Int, value @ Comptime::Int(_))
        | (ConstType::Bool, value @ Comptime::Bool(_))
        | (ConstType::Str, value @ Comptime::Str(_)) => Ok(value),
        (ConstType::Tuple(types), value)
            if !is_struct && parts(&value).is_some_and(|parts| parts.len() == types.len()) =>
        {
            let mut values = Vec::new();
            for (ty, (_, part)) in types.iter().zip(parts(&value).expect("a tuple")) {
                match admitted(part, ty, span, names)? {
                    Ok(part) => values.push(part),
                    Err(failure) => return Ok(Err(failure)),
                }
            }
            Ok(Comptime::Tuple(values))
        }
        (ConstType::Array(element, length), value)
            if elements(&value).is_some_and(|elements| elements.len() == *length as usize) =>
        {
            let mut values = Vec::new();
            for part in elements(&value).expect("an array") {
                match admitted(part, element, span, names)? {
                    Ok(part) => values.push(part),
                    Err(failure) => return Ok(Err(failure)),
                }
            }
            Ok(Comptime::Array(values))
        }
        (ConstType::Function(signature), Comptime::Function(function)) => {
            // A function of another shape fails before inference could.
            let item = names
                .functions
                .get(&function.key)
                .expect("a function value names a function");
            let count = item.parameters.len();
            let shape = match (count == signature.params.len(), &item.return_type) {
                (false, _) => Some(count_of(count, "parameter")),
                (true, Some(_)) if signature.returns.is_none() => Some("a return value".to_owned()),
                (true, None) if signature.returns.is_some() => Some("no return value".to_owned()),
                _ => None,
            };
            if let Some(shape) = shape {
                let found = format!("function `{}` with {shape}", function.name());
                return Ok(Err((ty.expected(), Symbol::from(found.as_str()))));
            }
            // A `const` parameter of a hardware type has no function type.
            if let Some(param) = item
                .parameters
                .iter()
                .find(|param| param.is_const && !is_comptime_type(&param.ty))
            {
                let found = format!(
                    "function `{}`, whose parameter `{}` is `const`",
                    function.name(),
                    param.name.value
                );
                return Ok(Err((ty.expected(), Symbol::from(found.as_str()))));
            }
            let (resolved, actual) = resolve_function(&function, Some(signature), span, names)?;
            match actual == *signature {
                true => Ok(Comptime::Function(Box::new(resolved))),
                false => {
                    let found = format!("function `{}` of type `{actual}`", function.name());
                    Err((ty.expected(), Symbol::from(found.as_str())))
                }
            }
        }
        (_, value) => Err((ty.expected(), describe(&value))),
    })
}

/// The bits of `value` converted to hardware type `ty`.
pub(super) fn to_bits(value: &Comptime, ty: Ty, span: Span) -> ElabResult<Bits> {
    match (value, ty) {
        (Comptime::Bool(value), Ty::Bool) => Ok(Bits::from_bool(*value)),
        (Comptime::Bool(_), _) => Err(error(
            ElabErrorKind::TypeMismatch {
                expected: ty,
                actual: Ty::Bool,
            },
            span,
        )),
        (Comptime::Int(_), Ty::Bool) => Err(error(ElabErrorKind::IntegerAsBool, span)),
        (Comptime::Int(_), Ty::Array { .. }) => {
            Err(error(ElabErrorKind::IntegerAsAggregate(ty), span)
                .with_label(span, "write `[value; N]` for an array of copies"))
        }
        (Comptime::Int(_), Ty::Tuple { .. } | Ty::Struct { .. } | Ty::Enum { .. }) => {
            Err(error(ElabErrorKind::IntegerAsAggregate(ty), span))
        }
        (Comptime::Int(value), _) if ty.fits(value) => Ok(Bits::from_bigint(value, ty.width())),
        (Comptime::Int(_), _) => Err(error(ElabErrorKind::ValueOutOfRange { ty }, span)),
        (Comptime::Constant { ty: actual, bits }, _) => match *actual == ty {
            true => Ok(bits.clone()),
            false => Err(error(
                ElabErrorKind::TypeMismatch {
                    expected: ty,
                    actual: *actual,
                },
                span,
            )),
        },
        (Comptime::Tuple(elements), Ty::Tuple { .. })
            if ty
                .parts()
                .is_some_and(|parts| parts.len() == elements.len()) =>
        {
            let parts = ty.parts().expect("a tuple has parts");
            let mut bits: Option<Bits> = None;
            for (element, part) in elements.iter().zip(parts) {
                let piece = to_bits(element, part.ty, span)?;
                bits = Some(match bits {
                    Some(high) => Bits::concat(&high, &piece),
                    None => piece,
                });
            }
            Ok(bits.expect("a tuple has parts"))
        }
        (Comptime::Array(elements), Ty::Array { .. }) => {
            let array = ty.as_array().expect("an array type");
            if elements.len() != array.length as usize {
                let actual = Ty::array(array.element, elements.len() as u32);
                return Err(error(
                    ElabErrorKind::TypeMismatch {
                        expected: ty,
                        actual,
                    },
                    span,
                ));
            }
            let mut words = Contents::zeros(array.element.width(), array.length);
            for (index, element) in elements.iter().enumerate() {
                words.set(index as u32, &to_bits(element, array.element, span)?);
            }
            Ok(words.into_bits())
        }
        (Comptime::Str(_), _) => Err(error(ElabErrorKind::NotPackable(Symbol::from("str")), span)),
        (Comptime::Function(function), _) => Err(error(
            ElabErrorKind::NotPackable(Symbol::from(format!("fn {}", function.name()).as_str())),
            span,
        )),
        (Comptime::Tuple(_) | Comptime::Array(_), _) => Err(mismatch(
            None,
            Symbol::from(format!("a `{ty}`").as_str()),
            describe(value),
            span,
        )),
    }
}

/// `value` as a constant of hardware type `ty`.
pub(super) fn to_constant(value: &Comptime, ty: Ty, span: Span) -> ElabResult<Comptime> {
    Ok(Comptime::Constant {
        ty,
        bits: to_bits(value, ty, span)?,
    })
}

/// The value `bits` of `ty` holds, as it is read: an integer or `bool`
/// for those types, else a `Constant`.
pub(super) fn from_bits(ty: Ty, bits: Bits) -> Comptime {
    match ty {
        Ty::Bool => Comptime::Bool(bits.bit(0)),
        Ty::U(_) | Ty::Index(_) => Comptime::Int(bits.to_bigint(false)),
        Ty::S(_) => Comptime::Int(bits.to_bigint(true)),
        _ => Comptime::Constant { ty, bits },
    }
}

/// `value`, a constant of type `ty` as it is read, in the form that keeps
/// its type: an integer of a hardware type becomes a `Constant`.
pub(super) fn held(value: Comptime, ty: Option<Ty>) -> Comptime {
    match (value, ty) {
        (Comptime::Int(value), Some(ty)) => Comptime::Constant {
            ty,
            bits: Bits::from_bigint(&value, ty.width()),
        },
        (value, _) => value,
    }
}

/// The part of a value that holds no value of its type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Invalid {
    /// An enum whose tag is no variant's.
    Tag(Ty),
    /// An `Index<N>` that holds N or more.
    Index { bound: u32, value: BigInt },
}

/// `bits` as a value of `ty`, with enum padding cleared, or the part that
/// holds no value of its type.
pub(super) fn valid_bits(ty: Ty, bits: &Bits) -> Result<Bits, Invalid> {
    let mut valid = bits.clone();
    match ty {
        Ty::Index(bound) => {
            let value = bits.to_bigint(false);
            if value >= BigInt::from(bound) {
                return Err(Invalid::Index { bound, value });
            }
        }
        Ty::Enum { .. } => {
            let definition = ty.as_enum().expect("an enum type");
            let tag = bits.slice(ty.width() - definition.tag_width, definition.tag_width);
            let Some(index) = definition
                .variants
                .iter()
                .position(|variant| variant.tag == tag)
            else {
                return Err(Invalid::Tag(ty));
            };
            let parts = definition.parts(index);
            for part in &parts {
                let piece = bits.slice(part.lo, part.ty.width());
                valid.set_slice(part.lo, &valid_bits(part.ty, &piece)?);
            }
            let padding = parts
                .last()
                .map_or(definition.payload_width(), |part| part.lo);
            if padding > 0 {
                valid.set_slice(0, &Bits::zero(padding));
            }
        }
        Ty::Array { .. } => {
            let array = ty.as_array().expect("an array type");
            let width = array.element.width();
            for index in 0..array.length {
                let piece = bits.slice(index * width, width);
                valid.set_slice(index * width, &valid_bits(array.element, &piece)?);
            }
        }
        Ty::Tuple { .. } | Ty::Struct { .. } => {
            for part in ty.parts().expect("a tuple or struct has parts") {
                let piece = bits.slice(part.lo, part.ty.width());
                valid.set_slice(part.lo, &valid_bits(part.ty, &piece)?);
            }
        }
        _ => {}
    }
    Ok(valid)
}

/// `value` as it is read: a `Constant` of an integer type or `bool` is its value.
pub(super) fn normalized(value: Comptime) -> Comptime {
    match value {
        Comptime::Constant { ty, bits } => from_bits(ty, bits),
        value => value,
    }
}

/// The hardware type `value` converts to without an expected type, if it
/// determines one. An integer doesn't.
pub(super) fn natural_type(value: &Comptime, span: Span) -> ElabResult<Option<Ty>> {
    Ok(match value {
        Comptime::Int(_) => None,
        Comptime::Bool(_) => Some(Ty::Bool),
        Comptime::Constant { ty, .. } => Some(*ty),
        Comptime::Tuple(elements) => {
            let mut types = Vec::new();
            for element in elements {
                let Some(ty) = natural_type(element, span)? else {
                    return Ok(None);
                };
                types.push(ty);
            }
            match types.is_empty() {
                true => None,
                false => Some(tuple_type(types, span)?),
            }
        }
        Comptime::Array(elements) => {
            let Some((first, rest)) = elements.split_first() else {
                return Ok(None);
            };
            let Some(element) = natural_type(first, span)? else {
                return Ok(None);
            };
            for other in rest {
                if natural_type(other, span)? != Some(element) {
                    return Ok(None);
                }
            }
            Some(array_type(element, elements.len() as u32, span)?)
        }
        Comptime::Str(_) | Comptime::Function(_) => {
            // `to_bits` reports these.
            to_bits(value, Ty::Bool, span)?;
            unreachable!("a string or function never converts")
        }
    })
}

/// The values of the parts of a tuple or struct constant, first part first.
fn parts_of(ty: Ty, bits: &Bits) -> Vec<(Option<Symbol>, Comptime)> {
    ty.parts()
        .expect("a tuple or struct")
        .into_iter()
        .map(|part| {
            let value = from_bits(part.ty, bits.slice(part.lo, part.ty.width()));
            (part.name, value)
        })
        .collect()
}

/// The elements of an array constant, element 0 first.
fn elements_of(ty: Ty, bits: &Bits) -> Vec<Comptime> {
    let array = ty.as_array().expect("an array type");
    let width = array.element.width();
    (0..array.length)
        .map(|index| from_bits(array.element, bits.slice(index * width, width)))
        .collect()
}

/// The variant an enum constant holds, and its payload's values.
pub(super) fn variant_of(ty: Ty, bits: &Bits) -> (usize, Vec<Comptime>) {
    let definition = ty.as_enum().expect("an enum type");
    let tag = bits.slice(ty.width() - definition.tag_width, definition.tag_width);
    let index = definition
        .variants
        .iter()
        .position(|variant| variant.tag == tag)
        .expect("a constant holds a valid tag");
    let payload = definition
        .parts(index)
        .into_iter()
        .map(|part| from_bits(part.ty, bits.slice(part.lo, part.ty.width())))
        .collect();
    (index, payload)
}

/// The parts of `value` that a pattern matches, if it is a tuple or a
/// constant of a tuple or struct type: the part names, then the values.
pub(super) fn parts(value: &Comptime) -> Option<Vec<(Option<Symbol>, Comptime)>> {
    match value {
        Comptime::Tuple(elements) => Some(
            elements
                .iter()
                .map(|element| (None, element.clone()))
                .collect(),
        ),
        Comptime::Constant {
            ty: ty @ (Ty::Tuple { .. } | Ty::Struct { .. }),
            bits,
        } => Some(parts_of(*ty, bits)),
        _ => None,
    }
}

/// `value.field`: a tuple element or a struct field.
pub(super) fn field(
    value: &Comptime,
    field: &crate::source::Spanned<FieldName>,
) -> ElabResult<Comptime> {
    let what = match value {
        Comptime::Constant { ty, .. } => Symbol::from(format!("`{ty}`").as_str()),
        _ => describe(value),
    };
    let unknown = |name: String, label: String| {
        error(
            ElabErrorKind::UnknownName(Symbol::from(name.as_str())),
            field.span,
        )
        .with_label(field.span, label)
    };
    let tuple = matches!(
        value,
        Comptime::Tuple(_)
            | Comptime::Constant {
                ty: Ty::Tuple { .. },
                ..
            }
    );
    let named = matches!(
        value,
        Comptime::Constant {
            ty: Ty::Struct { .. },
            ..
        }
    );
    match &field.value {
        FieldName::Index(index) if tuple => {
            let parts = parts(value).expect("a tuple has parts");
            match parts.into_iter().nth(*index as usize) {
                Some((_, part)) => Ok(part),
                None => Err(error(
                    ElabErrorKind::IndexOutOfRange {
                        index: i128::from(*index),
                        of: what,
                    },
                    field.span,
                )),
            }
        }
        FieldName::Named(name) if named => {
            let parts = parts(value).expect("a struct has parts");
            match parts
                .into_iter()
                .find(|(part, _)| part.as_ref() == Some(name))
            {
                Some((_, part)) => Ok(part),
                None => Err(unknown(
                    name.to_string(),
                    format!("{what} has no field `{name}`"),
                )),
            }
        }
        FieldName::Named(name) => Err(unknown(
            name.to_string(),
            format!("{what} has no field `{name}`"),
        )),
        FieldName::Index(index) => Err(unknown(
            index.to_string(),
            format!("{what} has no element `{index}`"),
        )),
    }
}

/// The elements of an array: a comptime array, or a constant of an array type.
pub(super) fn elements(value: &Comptime) -> Option<Vec<Comptime>> {
    match value {
        Comptime::Array(elements) => Some(elements.clone()),
        Comptime::Constant {
            ty: ty @ Ty::Array { .. },
            bits,
        } => Some(elements_of(*ty, bits)),
        _ => None,
    }
}

/// `value[index]`, `None` if `value` is no array.
pub(super) fn element(
    value: &Comptime,
    index: &BigInt,
    span: Span,
) -> ElabResult<Option<Comptime>> {
    let Some(elements) = elements(value) else {
        return Ok(None);
    };
    let found = usize::try_from(index)
        .ok()
        .and_then(|position| elements.get(position));
    match found {
        Some(element) => Ok(Some(element.clone())),
        None => {
            let of = match value {
                Comptime::Constant { ty, .. } => Symbol::from(ty.to_string().as_str()),
                _ => describe(value),
            };
            let index = i128::try_from(index).unwrap_or(i128::MAX);
            Err(error(ElabErrorKind::IndexOutOfRange { index, of }, span))
        }
    }
}

/// `a == b` on two compile-time values. `span` is the right operand's,
/// where a value that can't be compared with the left one is reported.
pub(super) fn equal(a: &Comptime, b: &Comptime, span: Span) -> ElabResult<bool> {
    let uncomparable = || {
        let expected = match a {
            Comptime::Int(_) => "an integer".to_owned(),
            Comptime::Bool(_) => "a `bool`".to_owned(),
            Comptime::Str(_) => "a string".to_owned(),
            Comptime::Tuple(_) => "a tuple".to_owned(),
            Comptime::Array(_) => "an array".to_owned(),
            Comptime::Constant { ty, .. } => format!("a `{ty}`"),
            Comptime::Function(_) => "a value that can be compared".to_owned(),
        };
        mismatch(None, Symbol::from(expected.as_str()), describe(b), span)
    };
    Ok(match (a, b) {
        (Comptime::Function(_), _) | (_, Comptime::Function(_)) => {
            let found = match b {
                Comptime::Function(_) => describe(b),
                _ => describe(a),
            };
            let expected = Symbol::from("a value that can be compared");
            return Err(mismatch(None, expected, found, span));
        }
        (Comptime::Int(a), Comptime::Int(b)) => a == b,
        (Comptime::Bool(a), Comptime::Bool(b)) => a == b,
        (Comptime::Str(a), Comptime::Str(b)) => a == b,
        (Comptime::Tuple(a), Comptime::Tuple(b)) | (Comptime::Array(a), Comptime::Array(b)) => {
            if a.len() != b.len() {
                return Ok(false);
            }
            for (a, b) in a.iter().zip(b) {
                if !equal(a, b, span)? {
                    return Ok(false);
                }
            }
            true
        }
        // A tuple or array constant compares part by part with a comptime one.
        (
            constant @ Comptime::Constant { ty, .. },
            other @ (Comptime::Tuple(_) | Comptime::Array(_)),
        )
        | (
            other @ (Comptime::Tuple(_) | Comptime::Array(_)),
            constant @ Comptime::Constant { ty, .. },
        ) if matches!(ty, Ty::Tuple { .. } | Ty::Array { .. }) => {
            let parts = match parts(constant) {
                Some(parts) => Comptime::Tuple(parts.into_iter().map(|(_, part)| part).collect()),
                None => Comptime::Array(elements(constant).expect("an array constant")),
            };
            equal(&parts, other, span)?
        }
        (Comptime::Constant { ty, bits }, other) | (other, Comptime::Constant { ty, bits }) => {
            *bits == to_bits(other, *ty, span)?
        }
        _ => return Err(uncomparable()),
    })
}

/// `a ++ b` on two comptime arrays or two strings, `None` for other values.
pub(super) fn concat(a: &Comptime, b: &Comptime, span: Span) -> ElabResult<Option<Comptime>> {
    Ok(Some(match (a, b) {
        (Comptime::Array(a), Comptime::Array(b)) => {
            Comptime::Array(a.iter().chain(b).cloned().collect())
        }
        (Comptime::Str(a), Comptime::Str(b)) => {
            Comptime::Str(Symbol::from(format!("{a}{b}").as_str()))
        }
        (Comptime::Array(_), _) => {
            return Err(mismatch(None, Symbol::from("an array"), describe(b), span));
        }
        (Comptime::Str(_), _) => {
            return Err(mismatch(None, Symbol::from("a string"), describe(b), span));
        }
        _ => return Ok(None),
    }))
}

/// `value.len()`, `None` if `value` is no comptime array, string or array constant.
pub(super) fn length(value: &Comptime) -> Option<BigInt> {
    match value {
        Comptime::Array(elements) => Some(BigInt::from(elements.len())),
        Comptime::Str(text) => Some(BigInt::from(text.as_str().len())),
        Comptime::Constant { ty, .. } => ty.as_array().map(|array| BigInt::from(array.length)),
        _ => None,
    }
}

/// How many values make up `value`, for the steps building it takes.
pub(super) fn size(value: &Comptime) -> u64 {
    match value {
        Comptime::Tuple(elements) | Comptime::Array(elements) => {
            1 + elements.iter().map(size).sum::<u64>()
        }
        Comptime::Str(text) => 1 + text.as_str().len() as u64 / 8,
        _ => 1,
    }
}

/// `value` in a Verilog name.
pub(super) fn mangled(value: &Comptime, domains: &Domains) -> String {
    let integer = |value: &BigInt| match value.sign() {
        Sign::Minus => format!("n{}", value.magnitude()),
        _ => value.to_string(),
    };
    let listed = |prefix: &str, elements: &[Comptime]| {
        let mut listed = format!("{prefix}{}", elements.len());
        for element in elements {
            listed.push('_');
            listed.push_str(&mangled(element, domains));
        }
        listed
    };
    match value {
        Comptime::Int(value) => integer(value),
        Comptime::Bool(value) => value.to_string(),
        Comptime::Str(text) if text.as_str().is_empty() => "s0".to_owned(),
        Comptime::Str(text) => {
            let hex: String = text
                .as_str()
                .bytes()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            format!("s{}_{hex}", text.as_str().len())
        }
        Comptime::Tuple(elements) => listed("t", elements),
        Comptime::Array(elements) => listed("a", elements),
        Comptime::Function(function) => {
            let mut mangled = format!("{}{}", function.name().len(), function.name());
            for bound in function.arguments.iter().flatten() {
                mangled.push('_');
                mangled.push_str(&bound.mangled(domains));
            }
            mangled
        }
        Comptime::Constant { ty, bits } => match from_bits(*ty, bits.clone()) {
            Comptime::Constant { .. } => format!("x{:x}", bits.to_biguint()),
            scalar => mangled(&scalar, domains),
        },
    }
}

/// `value` as messages write it.
pub(super) fn written(value: &Comptime, domains: &Domains) -> String {
    let listed = |open: &str, elements: &[Comptime], close: &str| {
        let elements: Vec<String> = elements
            .iter()
            .map(|element| written(element, domains))
            .collect();
        format!("{open}{}{close}", elements.join(", "))
    };
    match value {
        Comptime::Int(value) => value.to_string(),
        Comptime::Bool(value) => value.to_string(),
        Comptime::Str(text) => format!("{:?}", text.as_str()),
        Comptime::Tuple(elements) if elements.len() == 1 => listed("(", elements, ",)"),
        Comptime::Tuple(elements) => listed("(", elements, ")"),
        Comptime::Array(elements) => listed("[", elements, "]"),
        Comptime::Function(function) => function.written(domains),
        Comptime::Constant { ty, bits } => written_constant(*ty, bits, domains),
    }
}

/// A constant of hardware type `ty` as messages write it: `Pair { a: 1, b: 2 }`, `E::V(3)`.
fn written_constant(ty: Ty, bits: &Bits, domains: &Domains) -> String {
    let fields = |names: Vec<(Option<Symbol>, Comptime)>| {
        let fields: Vec<String> = names
            .into_iter()
            .map(|(name, value)| match name {
                Some(name) => format!("{name}: {}", written(&value, domains)),
                None => written(&value, domains),
            })
            .collect();
        fields.join(", ")
    };
    match ty {
        Ty::Tuple { .. } => {
            let values: Vec<Comptime> = parts_of(ty, bits).into_iter().map(|(_, v)| v).collect();
            written(&Comptime::Tuple(values), domains)
        }
        Ty::Array { .. } => written(&Comptime::Array(elements_of(ty, bits)), domains),
        Ty::Struct { .. } => {
            let definition = ty.as_struct().expect("a struct type");
            format!(
                "{} {{ {} }}",
                definition.origin.item,
                fields(parts_of(ty, bits))
            )
        }
        Ty::Enum { .. } => {
            let definition = ty.as_enum().expect("an enum type");
            let (index, payload) = variant_of(ty, bits);
            let variant = &definition.variants[index];
            let path = format!("{}::{}", definition.origin.item, variant.name);
            let named = variant
                .payload
                .iter()
                .map(|(name, _)| name.clone())
                .zip(payload)
                .collect();
            match variant.form {
                super::types::Form::Unit => path,
                super::types::Form::Tuple => format!("{path}({})", fields(named)),
                super::types::Form::Struct => format!("{path} {{ {} }}", fields(named)),
            }
        }
        _ => written(&from_bits(ty, bits.clone()), domains),
    }
}
