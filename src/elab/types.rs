use std::cell::RefCell;
use std::collections::HashMap;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, GenericArg, TypeKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::array::array_length;
use super::comptime::{Comptime, Names, require_argument};
use super::error::{ElabErrorKind, ElabResult, error, unsupported};
use super::generics::{argument_span, wrong_kind};

pub const MAX_WIDTH: u32 = 1 << 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ty {
    Bool,
    U(u32),
    S(u32),
    Index(u32),
    Array { id: TypeId, width: u32 },
}

thread_local! {
    /// The array types of the elaboration running on this thread.
    static TYPES: RefCell<Option<Types>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(u32);

/// `[element; length]`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Array {
    pub element: Ty,
    pub length: u32,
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

    pub fn width(self) -> u32 {
        match self {
            Self::Bool => 1,
            Self::U(width) | Self::S(width) => width,
            Self::Index(bound) => u32::BITS - (bound - 1).leading_zeros(),
            Self::Array { width, .. } => width,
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
            Self::Array { .. } => false,
        }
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
        }
    }
}

/// The array types of one elaboration.
#[derive(Debug, Default)]
pub(super) struct Types {
    arrays: Vec<Array>,
    ids: HashMap<Array, TypeId>,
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

pub(super) fn lower_type(ty: &ast::Type, names: Names) -> ElabResult<Ty> {
    let (path, arguments) = match &ty.kind {
        TypeKind::Path { path, arguments } => (path, arguments),
        TypeKind::Array { element, length } => {
            let element = lower_type(element, names)?;
            return array_type(element, array_length(length, names)?, ty.span);
        }
        TypeKind::Domain { .. } => {
            return Err(unsupported("`@` outside port and register types", ty.span));
        }
        _ => return Err(unsupported("this kind of type", ty.span)),
    };
    let Some(name) = path.as_single() else {
        return Err(unsupported("qualified type names", ty.span));
    };

    match (name.value.as_str(), arguments.as_slice()) {
        ("bool", []) => Ok(Ty::Bool),
        (prefix @ ("u" | "s"), [argument]) => integer(
            prefix == "s",
            width_argument(argument, names, prefix)?,
            ty.span,
        ),
        ("Index", [argument]) => {
            let bound = width_argument(argument, names, "Index")?;
            if bound < 2 {
                return Err(error(ElabErrorKind::InvalidIndexBound(bound), ty.span));
            }
            Ok(Ty::Index(bound))
        }
        _ => Err(unsupported(
            "types other than bool, u<N>, s<N>, Index<N> and arrays",
            ty.span,
        )),
    }
}

/// The width or bound of built-in `parameter` (`u`, `Index`, ...), which must be compile-time.
pub(super) fn width_argument(
    argument: &GenericArg,
    names: Names,
    parameter: &str,
) -> ElabResult<u32> {
    let span = argument_span(argument);
    match require_argument(argument, names)? {
        Some(Comptime::Int(value)) if value.sign() != Sign::Minus => {
            u32::try_from(&value).map_err(|_| unsupported("this width", span))
        }
        _ => Err(wrong_kind(&Symbol::from(parameter), "a `uint`", span)),
    }
}

pub(super) fn integer(signed: bool, width: u32, span: Span) -> ElabResult<Ty> {
    if !(1..=MAX_WIDTH).contains(&width) {
        return Err(unsupported("widths outside 1..=65536", span));
    }
    Ok(if signed { Ty::S(width) } else { Ty::U(width) })
}

/// `[element; length]`, if it has elements and fits the width limit.
pub(super) fn array_type(element: Ty, length: u32, span: Span) -> ElabResult<Ty> {
    if length == 0 {
        return Err(error(ElabErrorKind::EmptyArray, span));
    }

    if u64::from(element.width()) * u64::from(length) > u64::from(MAX_WIDTH) {
        return Err(unsupported("widths outside 1..=65536", span));
    }

    Ok(Ty::array(element, length))
}
