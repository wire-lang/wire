use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, GenericArg, TypeKind};
use crate::bits::Bits;
use crate::ir::{DomainId, Layout, LayoutField, Limit};
use crate::lexer::Symbol;
use crate::source::Span;

use super::array::array_length;
use super::comptime::{Comptime, Names, require_argument};
use super::error::{
    ElabError, ElabErrorKind, ElabResult, GenericProblem, TypeWidth, error, unsupported,
};
use super::generics::{Params, argument_span, wrong_kind};

pub const MAX_WIDTH: u32 = 1 << 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ty {
    Bool,
    U(u32),
    S(u32),
    Index(u32),
    Array {
        id: TypeId,
        width: u32,
    },
    /// Equal element types share an id.
    Tuple {
        id: TypeId,
        width: u32,
    },
    /// Each struct item has its own id.
    Struct {
        id: TypeId,
        width: u32,
    },
    /// Each enum item has its own id.
    Enum {
        id: TypeId,
        width: u32,
    },
    /// Each interface instance has its own id. A flipped interface has every direction reversed.
    Interface {
        id: TypeId,
        flipped: bool,
    },
}

thread_local! {
    /// The array, tuple, struct and enum types of the elaboration running on this thread.
    static TYPES: RefCell<Option<Types>> = const { RefCell::new(None) };
    /// Whether types display with their paths from the root package.
    static QUALIFIED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `render` with struct, enum and interface types written with their
/// paths from the root package: `a::Pair<4>`.
pub(super) fn qualified<T>(render: impl FnOnce() -> T) -> T {
    let previous = QUALIFIED.replace(true);
    let rendered = render();
    QUALIFIED.set(previous);
    rendered
}

/// `a` and `b` as messages write them: with their paths from the root
/// package if they are different types that would read the same.
pub(super) fn distinct(a: Ty, b: Ty) -> [String; 2] {
    let short = [a.to_string(), b.to_string()];
    match short[0] == short[1] && a != b {
        true => qualified(|| [a.to_string(), b.to_string()]),
        false => short,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(u32);

/// `[element; length]`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Array {
    pub element: Ty,
    pub length: u32,
}

/// The item a struct or enum type instantiates, and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub(super) item: Symbol,
    pub(super) params: Params,
}

/// A struct item instance: its name as written, and its fields in declaration order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Struct {
    /// `Pair<u<8>>`
    pub name: Symbol,
    /// `a::Pair<u<8>>`, with the paths of its type arguments too.
    pub qualified: Symbol,
    /// `4Pair_u8`
    pub mangled: Symbol,
    pub origin: Origin,
    pub fields: Vec<(Symbol, Ty)>,
}

/// An enum item instance: its tag width and its variants in declaration order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enum {
    /// `Maybe<u<8>>`
    pub name: Symbol,
    /// `a::Maybe<u<8>>`, with the paths of its type arguments too.
    pub qualified: Symbol,
    /// `5Maybe_u8`
    pub mangled: Symbol,
    pub origin: Origin,
    pub tag_width: u32,
    pub variants: Vec<Variant>,
}

/// An interface instance: its name as written, and its fields in declaration order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// `Stream<u<8>>`, without domain arguments.
    pub name: Symbol,
    /// `a::Stream<u<8>>`, with the paths of its type arguments too.
    pub qualified: Symbol,
    pub origin: Origin,
    /// The number of its domain parameters.
    pub domain_params: usize,
    pub fields: Vec<InterfaceField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceField {
    pub name: Symbol,
    /// Declared `in`.
    pub flipped: bool,
    /// A hardware type or an interface.
    pub ty: Ty,
    /// The `@D` it is written with.
    pub domain: Option<DomainRef>,
    /// For a field of an interface type, that interface's domain arguments in parameter order.
    pub domains: Vec<DomainRef>,
}

/// A domain an interface field names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainRef {
    Domain(DomainId),
    /// The interface's domain parameter of this index among its domain parameters.
    Param(usize),
}

/// How a variant is declared and written: `V`, `V(a, b)` or `V { f: a }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Unit,
    Tuple,
    Struct,
}

impl Form {
    /// How messages name this form: `unit`, `tuple` or `struct`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Tuple => "tuple",
            Self::Struct => "struct",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub name: Symbol,
    pub form: Form,
    pub tag: Bits,
    /// The payload's parts in order, named only in a struct variant.
    pub payload: Vec<(Option<Symbol>, Ty)>,
}

impl Enum {
    /// The width of the widest payload.
    pub fn payload_width(&self) -> u32 {
        self.variants
            .iter()
            .map(|variant| variant.payload.iter().map(|(_, ty)| ty.width()).sum())
            .max()
            .unwrap_or(0)
    }

    /// The parts of variant `index`'s payload, placed right below the tag.
    pub fn parts(&self, index: usize) -> Vec<Part> {
        let mut lo = self.payload_width();
        self.variants[index]
            .payload
            .iter()
            .map(|(name, ty)| {
                lo -= ty.width();
                Part {
                    name: name.clone(),
                    ty: *ty,
                    lo,
                }
            })
            .collect()
    }

    pub fn variant(&self, name: &Symbol) -> Option<usize> {
        self.variants
            .iter()
            .position(|variant| variant.name == *name)
    }
}

/// A part of a tuple, struct or enum variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// `None` for a tuple element.
    pub name: Option<Symbol>,
    pub ty: Ty,
    /// Its lowest bit in the value.
    pub lo: u32,
}

impl Ty {
    /// `[element; length]`. Equal array types share an id, so comparing `Ty`s
    /// compares structure.
    pub fn array(element: Ty, length: u32) -> Self {
        let array = Array { element, length };
        let id = Types::with(|types| match types.ids.get(&array) {
            Some(&id) => id,
            None => {
                let id = TypeId(types.arrays.len() as u32);
                types.arrays.push(array);
                types.ids.insert(array, id);
                id
            }
        });
        Self::Array {
            id,
            width: element.width().saturating_mul(length),
        }
    }

    pub fn as_array(self) -> Option<Array> {
        match self {
            Self::Array { id, .. } => Some(Types::with(|types| types.arrays[id.0 as usize])),
            _ => None,
        }
    }

    /// `(elements...)`. Equal element types share an id.
    pub fn tuple(elements: Vec<Ty>) -> Self {
        let width = elements
            .iter()
            .fold(0u32, |sum, ty| sum.saturating_add(ty.width()));
        let id = Types::with(|types| match types.tuple_ids.get(&elements) {
            Some(&id) => id,
            None => {
                let id = TypeId(types.tuples.len() as u32);
                types.tuples.push(elements.clone());
                types.tuple_ids.insert(elements, id);
                id
            }
        });
        Self::Tuple { id, width }
    }

    /// A new struct type, equal to no other.
    pub fn new_struct(definition: Struct) -> Self {
        let width = definition
            .fields
            .iter()
            .fold(0u32, |sum, (_, ty)| sum.saturating_add(ty.width()));
        let id = Types::with(|types| {
            types.structs.push(definition);
            TypeId(types.structs.len() as u32 - 1)
        });
        Self::Struct { id, width }
    }

    pub fn as_struct(self) -> Option<Struct> {
        match self {
            Self::Struct { id, .. } => {
                Some(Types::with(|types| types.structs[id.0 as usize].clone()))
            }
            _ => None,
        }
    }

    /// A new enum type, equal to no other.
    pub fn new_enum(definition: Enum) -> Self {
        let width = definition.tag_width + definition.payload_width();
        let id = Types::with(|types| {
            types.enums.push(definition);
            TypeId(types.enums.len() as u32 - 1)
        });
        Self::Enum { id, width }
    }

    pub fn as_enum(self) -> Option<Enum> {
        match self {
            Self::Enum { id, .. } => Some(Types::with(|types| types.enums[id.0 as usize].clone())),
            _ => None,
        }
    }

    /// A new interface type, equal to no other.
    pub fn new_interface(definition: Interface) -> Self {
        let id = Types::with(|types| {
            types.interfaces.push(definition);
            TypeId(types.interfaces.len() as u32 - 1)
        });
        Self::Interface { id, flipped: false }
    }

    /// The interface definition, and whether this type flips it.
    pub fn as_interface(self) -> Option<(Interface, bool)> {
        match self {
            Self::Interface { id, flipped } => Some((
                Types::with(|types| types.interfaces[id.0 as usize].clone()),
                flipped,
            )),
            _ => None,
        }
    }

    pub fn is_interface(self) -> bool {
        matches!(self, Self::Interface { .. })
    }

    /// This interface type with every direction reversed. Other types are returned unchanged.
    pub fn flip(self) -> Self {
        match self {
            Self::Interface { id, flipped } => Self::Interface {
                id,
                flipped: !flipped,
            },
            ty => ty,
        }
    }

    /// The parts of a value of this type at bit `lo` that not every bit
    /// pattern is a value of: `Index` types whose bound is not a power of
    /// two, and enums whose tags or payloads leave patterns out.
    pub fn limits(self, lo: u32) -> Vec<Limit> {
        match self {
            Self::Index(bound) => {
                let width = self.width();
                if u64::from(bound) < 1 << width {
                    vec![Limit::Index { lo, width, bound }]
                } else {
                    Vec::new()
                }
            }
            Self::Array { .. } => {
                let array = self.as_array().expect("an array type");
                let width = array.element.width();
                (0..array.length)
                    .flat_map(|index| array.element.limits(lo + index * width))
                    .collect()
            }
            Self::Tuple { .. } | Self::Struct { .. } => {
                let parts = self.parts().expect("a tuple or struct");
                parts
                    .into_iter()
                    .flat_map(|part| part.ty.limits(lo + part.lo))
                    .collect()
            }
            Self::Enum { .. } => {
                let definition = self.as_enum().expect("an enum type");
                let variants: Vec<(Bits, Vec<Limit>)> = (0..definition.variants.len())
                    .map(|index| {
                        let parts = definition.parts(index).into_iter();
                        let limits = parts.flat_map(|part| part.ty.limits(lo + part.lo));
                        (definition.variants[index].tag.clone(), limits.collect())
                    })
                    .collect();
                let every_tag = 1u64
                    .checked_shl(definition.tag_width)
                    .is_none_or(|count| variants.len() as u64 >= count);
                if every_tag && variants.iter().all(|(_, limits)| limits.is_empty()) {
                    return Vec::new();
                }
                vec![Limit::Enum {
                    lo: lo + definition.payload_width(),
                    width: definition.tag_width,
                    variants,
                }]
            }
            _ => Vec::new(),
        }
    }

    /// The fields of a struct or tuple type, for a port of it.
    pub fn layout(self) -> Option<Layout> {
        self.parts()?;
        let mut fields = Vec::new();
        self.layout_fields("", 0, &mut fields);
        Some(Layout {
            ty: self.to_string(),
            fields,
        })
    }

    /// Adds the fields of a value of this type at bit `lo`, each named
    /// `path` and its own name. Any type but a struct or tuple is one field.
    fn layout_fields(self, path: &str, lo: u32, fields: &mut Vec<LayoutField>) {
        let Some(parts) = self.parts() else {
            fields.push(LayoutField {
                name: path.to_string(),
                lo,
                width: self.width(),
            });
            return;
        };
        for (index, part) in parts.into_iter().enumerate() {
            let name = match &part.name {
                Some(name) => name.to_string(),
                None => index.to_string(),
            };
            let path = match path.is_empty() {
                true => name,
                false => format!("{path}.{name}"),
            };
            part.ty.layout_fields(&path, lo + part.lo, fields);
        }
    }

    /// The parts of a tuple or struct in order. The first has the highest bits.
    pub fn parts(self) -> Option<Vec<Part>> {
        let parts: Vec<(Option<Symbol>, Ty)> = match self {
            Self::Tuple { id, .. } => Types::with(|types| {
                types.tuples[id.0 as usize]
                    .iter()
                    .map(|&ty| (None, ty))
                    .collect()
            }),
            Self::Struct { id, .. } => Types::with(|types| {
                let fields = &types.structs[id.0 as usize].fields;
                fields
                    .iter()
                    .map(|(name, ty)| (Some(name.clone()), *ty))
                    .collect()
            }),
            _ => return None,
        };
        let mut lo = self.width();
        Some(
            parts
                .into_iter()
                .map(|(name, ty)| {
                    lo -= ty.width();
                    Part { name, ty, lo }
                })
                .collect(),
        )
    }

    /// The item and arguments a struct or enum type instantiates.
    pub(super) fn origin(self) -> Option<(Symbol, Params)> {
        let origin = match self {
            Self::Struct { .. } => self.as_struct()?.origin,
            Self::Enum { .. } => self.as_enum()?.origin,
            Self::Interface { .. } => self.as_interface()?.0.origin,
            _ => return None,
        };
        Some((origin.item, origin.params))
    }

    /// The type's name in a Verilog name: `u8`, `idx10`, `a4_u8`, `t2_u8_bool`, `4Pair_u8`.
    pub fn mangled(self) -> String {
        match self {
            Self::Bool => "bool".to_owned(),
            Self::U(width) => format!("u{width}"),
            Self::S(width) => format!("s{width}"),
            Self::Index(bound) => format!("idx{bound}"),
            Self::Array { .. } => {
                let array = self.as_array().expect("an array type");
                format!("a{}_{}", array.length, array.element.mangled())
            }
            Self::Tuple { .. } => {
                let parts = self.parts().expect("a tuple type");
                let mut mangled = format!("t{}", parts.len());
                for part in parts {
                    mangled.push('_');
                    mangled.push_str(&part.ty.mangled());
                }
                mangled
            }
            Self::Struct { .. } => self.as_struct().expect("a struct type").mangled.to_string(),
            Self::Enum { .. } => self.as_enum().expect("an enum type").mangled.to_string(),
            Self::Interface { .. } => unreachable!("an interface is never part of a Verilog name"),
        }
    }

    pub fn width(self) -> u32 {
        match self {
            Self::Bool => 1,
            Self::U(width) | Self::S(width) => width,
            Self::Index(bound) => u32::BITS - (bound - 1).leading_zeros(),
            Self::Array { width, .. }
            | Self::Tuple { width, .. }
            | Self::Struct { width, .. }
            | Self::Enum { width, .. } => width,
            Self::Interface { .. } => unreachable!("an interface has no width"),
        }
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Self::S(_))
    }

    /// Whether `value` is one of this type's values.
    pub fn fits(self, value: &BigInt) -> bool {
        match self {
            Self::Bool => crate::bits::fits(value, 1, false),
            Self::U(width) => crate::bits::fits(value, width, false),
            Self::S(width) => crate::bits::fits(value, width, true),
            Self::Index(bound) => value.sign() != Sign::Minus && *value < BigInt::from(bound),
            Self::Array { .. }
            | Self::Tuple { .. }
            | Self::Struct { .. }
            | Self::Enum { .. }
            | Self::Interface { .. } => false,
        }
    }
}

/// `name`, or `qualified` while types display with their paths.
fn written<'s>(name: &'s Symbol, qualified: &'s Symbol) -> &'s str {
    match QUALIFIED.get() {
        true => qualified.as_str(),
        false => name.as_str(),
    }
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool => f.write_str("bool"),
            Self::U(width) => write!(f, "u<{width}>"),
            Self::S(width) => write!(f, "s<{width}>"),
            Self::Index(bound) => write!(f, "Index<{bound}>"),
            Self::Array { .. } => {
                let array = self.as_array().expect("an array type");
                write!(f, "[{}; {}]", array.element, array.length)
            }
            Self::Tuple { .. } => {
                let parts = self.parts().expect("a tuple type");
                f.write_str("(")?;
                for (index, part) in parts.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", part.ty)?;
                }
                if parts.len() == 1 {
                    f.write_str(",")?;
                }
                f.write_str(")")
            }
            Self::Struct { .. } => {
                let definition = self.as_struct().expect("a struct type");
                f.write_str(written(&definition.name, &definition.qualified))
            }
            Self::Enum { .. } => {
                let definition = self.as_enum().expect("an enum type");
                f.write_str(written(&definition.name, &definition.qualified))
            }
            Self::Interface { .. } => {
                let (definition, flipped) = self.as_interface().expect("an interface type");
                let name = written(&definition.name, &definition.qualified);
                match flipped {
                    true => write!(f, "flip {name}"),
                    false => f.write_str(name),
                }
            }
        }
    }
}

/// The array, tuple, struct, enum and interface types of one elaboration.
#[derive(Debug, Default)]
pub(super) struct Types {
    arrays: Vec<Array>,
    ids: HashMap<Array, TypeId>,
    tuples: Vec<Vec<Ty>>,
    tuple_ids: HashMap<Vec<Ty>, TypeId>,
    structs: Vec<Struct>,
    enums: Vec<Enum>,
    interfaces: Vec<Interface>,
}

impl Types {
    /// Runs `f` with a fresh table installed for this thread.
    pub(super) fn scope<R>(f: impl FnOnce() -> R) -> R {
        struct Uninstall;
        impl Drop for Uninstall {
            fn drop(&mut self) {
                TYPES.set(None);
            }
        }

        let previous = TYPES.replace(Some(Types::default()));
        assert!(previous.is_none(), "elaboration is already running");
        let _uninstall = Uninstall;
        f()
    }

    fn with<R>(f: impl FnOnce(&mut Types) -> R) -> R {
        TYPES.with_borrow_mut(|types| {
            f(types
                .as_mut()
                .expect("array types only exist during elaboration"))
        })
    }
}

/// The hardware type `ty` names. An interface is `NotPackable`.
pub(super) fn lower_type(ty: &ast::Type, names: Names) -> ElabResult<Ty> {
    let lowered = lower_port_type(ty, names)?;
    if lowered.is_interface() {
        let written = Symbol::from(lowered.to_string().as_str());
        return Err(error(ElabErrorKind::NotPackable(written), ty.span));
    }
    Ok(lowered)
}

/// The hardware type or interface `ty` names.
pub(super) fn lower_port_type(ty: &ast::Type, names: Names) -> ElabResult<Ty> {
    let (path, arguments) = match &ty.kind {
        TypeKind::Flip(inner) => {
            let inner = lower_port_type(inner, names)?;
            if !inner.is_interface() {
                return Err(error(ElabErrorKind::NotAnInterface, ty.span));
            }
            return Ok(inner.flip());
        }
        TypeKind::Path { path, arguments } => (path, arguments),
        TypeKind::Array { element, length } => {
            let element = lower_type(element, names)?;
            return array_type(element, array_length(length, names)?, ty.span);
        }
        TypeKind::Tuple(elements) => {
            if elements.is_empty() {
                let empty = ElabErrorKind::NotPackable(Symbol::from("()"));
                return Err(error(empty, ty.span));
            }
            let elements = elements
                .iter()
                .map(|element| lower_type(element, names))
                .collect::<ElabResult<_>>()?;
            return tuple_type(elements, ty.span);
        }
        TypeKind::Domain { .. } => {
            return Err(error(ElabErrorKind::UnexpectedDomain, ty.span));
        }
        TypeKind::Function { .. } => {
            let written = super::value::declared_type(ty, names)?.to_string();
            return Err(error(
                ElabErrorKind::NotPackable(Symbol::from(written.as_str())),
                ty.span,
            ));
        }
    };
    let Some(name) = path.as_single() else {
        return match names.path_item(path)? {
            Some(item) if item.rest.is_empty() => {
                match names
                    .types
                    .resolve(&item.key, item.name, arguments, ty.span, names)?
                {
                    Some(ty) => Ok(ty),
                    None => Err(error(
                        ElabErrorKind::UnknownName(item.name.value.clone()),
                        item.name.span,
                    )),
                }
            }
            _ => Err(super::aggregate::unknown_path(path, names)),
        };
    };

    match (name.value.as_str(), arguments.as_slice()) {
        ("uint" | "int" | "str" | "type" | "domain" | "clock" | "reset", _) => Err(error(
            ElabErrorKind::NotPackable(name.value.clone()),
            ty.span,
        )),
        ("bool", []) => Ok(builtin(name, Ty::Bool, names)),
        (prefix @ ("u" | "s"), [argument]) => {
            let width = uint_argument(argument, names, prefix)?;
            match u32::try_from(&width) {
                Ok(width) => Ok(builtin(
                    name,
                    integer(prefix == "s", width, ty.span)?,
                    names,
                )),
                Err(_) => Err(invalid_width(format!("{prefix}<{width}>"), width, ty.span)),
            }
        }
        ("Index", [argument]) => {
            let bound = width_argument(argument, names, "Index")?;
            if bound < 2 {
                return Err(error(ElabErrorKind::InvalidIndexBound(bound), ty.span));
            }
            Ok(builtin(name, Ty::Index(bound), names))
        }
        ("bool" | "u" | "s" | "Index", arguments) => {
            let count = usize::from(name.value.as_str() != "bool");
            let problem = match arguments.get(count) {
                Some(_) => GenericProblem::TooMany {
                    module: name.value.clone(),
                    count,
                },
                None => GenericProblem::Missing(name.value.clone()),
            };
            let span = arguments.get(count).map_or(ty.span, argument_span);
            Err(error(ElabErrorKind::InvalidGenericArgument(problem), span))
        }
        _ => match named_type(name, arguments, ty.span, names)? {
            Some(ty) => Ok(ty),
            None => Err(super::aggregate::unknown_path(path, names)),
        },
    }
}

/// `ty`, the built-in type `name` names, recorded for the language server.
fn builtin(name: &ast::Ident, ty: Ty, names: Names) -> Ty {
    if super::facts::recording() {
        let fact = super::facts::TypeFact {
            instance: super::facts::label(names.owner),
            ty: ty.to_string(),
            width: ty.width(),
            range: super::facts::range(ty),
        };
        super::facts::record_type(name.span, fact);
    }
    ty
}

/// The type `name` with generic `arguments` names at `site`: a type
/// parameter, or a struct, enum or alias. `None` if it names none of them.
pub(super) fn named_type(
    name: &ast::Ident,
    arguments: &[GenericArg],
    site: Span,
    names: Names,
) -> ElabResult<Option<Ty>> {
    if let Some(ty) = names.params.ty(&name.value) {
        if let Some(argument) = arguments.first() {
            let problem = super::error::GenericProblem::TooMany {
                module: name.value.clone(),
                count: 0,
            };
            return Err(error(
                ElabErrorKind::InvalidGenericArgument(problem),
                argument_span(argument),
            ));
        }
        return Ok(Some(ty));
    }
    match names.item(name)? {
        Some(key) => names.types.resolve(&key, name, arguments, site, names),
        None => Ok(None),
    }
}

/// The value of built-in `parameter` (`u`, `Index`, ...), a compile-time `uint`.
fn uint_argument(argument: &GenericArg, names: Names, parameter: &str) -> ElabResult<BigInt> {
    match require_argument(argument, names)? {
        Some(Comptime::Int(value)) if value.sign() != Sign::Minus => Ok(value),
        _ => Err(wrong_kind(
            &Symbol::from(parameter),
            "a `uint`",
            argument_span(argument),
        )),
    }
}

/// The width or bound of built-in `parameter` (`Index`, `trunc`, ...), which must be compile-time.
pub(super) fn width_argument(
    argument: &GenericArg,
    names: Names,
    parameter: &str,
) -> ElabResult<u32> {
    let value = uint_argument(argument, names, parameter)?;
    u32::try_from(&value).map_err(|_| unsupported("this width", argument_span(argument)))
}

/// `InvalidWidth` for type `ty`, written as messages name it, which is `width` bits wide.
pub(super) fn invalid_width(
    ty: impl std::fmt::Display,
    width: impl Into<BigInt>,
    span: Span,
) -> ElabError {
    let kind = ElabErrorKind::InvalidWidth(Box::new(TypeWidth {
        ty: Symbol::from(ty.to_string().as_str()),
        width: width.into(),
    }));
    error(kind, span)
}

pub(super) fn integer(signed: bool, width: u32, span: Span) -> ElabResult<Ty> {
    let ty = if signed { Ty::S(width) } else { Ty::U(width) };
    if !(1..=MAX_WIDTH).contains(&width) {
        return Err(invalid_width(ty, width, span));
    }
    Ok(ty)
}

/// `[element; length]`, if it has elements and fits the width limit.
pub(super) fn array_type(element: Ty, length: u32, span: Span) -> ElabResult<Ty> {
    if length == 0 {
        return Err(error(ElabErrorKind::EmptyArray, span));
    }

    let width = u64::from(element.width()) * u64::from(length);
    if width > u64::from(MAX_WIDTH) {
        return Err(invalid_width(format!("[{element}; {length}]"), width, span));
    }

    Ok(Ty::array(element, length))
}

/// `(elements...)`, if it fits the width limit.
pub(super) fn tuple_type(elements: Vec<Ty>, span: Span) -> ElabResult<Ty> {
    let width: u64 = elements.iter().map(|ty| u64::from(ty.width())).sum();
    if width > u64::from(MAX_WIDTH) {
        let mut written = elements
            .iter()
            .map(Ty::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        if elements.len() == 1 {
            written.push(',');
        }
        return Err(invalid_width(format!("({written})"), width, span));
    }
    Ok(Ty::tuple(elements))
}
