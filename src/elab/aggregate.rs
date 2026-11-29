//! Tuples and structs: struct items and type aliases, literals, patterns,
//! and destructuring `let`s.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::ast::{self, PatternKind};
use crate::ir::NodeKind;
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::{BODY, Names, ScopeId};
use super::error::{ElabErrorKind, ElabResult, Limit, error, loop_error, unsupported};
use super::generics::NO_PARAMS;
use super::types::{MAX_WIDTH, Struct, Ty, lower_type};
use super::{Lowerer, Value, check_attributes, duplicate, single_name};

/// The file's structs and type aliases, each lowered on first use.
#[derive(Default)]
pub(super) struct TypeItems<'a> {
    items: HashMap<Symbol, TypeItem<'a>>,
    lowered: RefCell<HashMap<Symbol, Lowered>>,
}

#[derive(Clone, Copy)]
enum TypeItem<'a> {
    Struct(&'a ast::StructItem),
    Alias(&'a ast::TypeAlias),
}

#[derive(Clone, Copy)]
enum Lowered {
    InProgress,
    Done(Ty),
}

impl<'a> TypeItems<'a> {
    pub(super) fn insert_struct(&mut self, item: &'a ast::StructItem) {
        self.items
            .insert(item.name.value.clone(), TypeItem::Struct(item));
    }

    pub(super) fn insert_alias(&mut self, alias: &'a ast::TypeAlias) {
        self.items
            .insert(alias.name.value.clone(), TypeItem::Alias(alias));
    }

    /// Where the struct or alias `name` is defined.
    pub(super) fn span(&self, name: &Symbol) -> Option<Span> {
        self.items.get(name).map(|item| match item {
            TypeItem::Struct(item) => item.name.span,
            TypeItem::Alias(alias) => alias.name.span,
        })
    }

    /// The type `name` names, or `None` if no struct or alias has that name.
    pub(super) fn resolve(&self, name: &ast::Ident, names: Names) -> ElabResult<Option<Ty>> {
        let Some(&item) = self.items.get(&name.value) else {
            return Ok(None);
        };

        let state = self.lowered.borrow().get(&name.value).copied();
        match state {
            Some(Lowered::Done(ty)) => return Ok(Some(ty)),
            Some(Lowered::InProgress) => {
                return Err(error(
                    ElabErrorKind::ElaborationLimit(Limit::Type(name.value.clone())),
                    name.span,
                ));
            }
            None => {}
        }
        self.lowered
            .borrow_mut()
            .insert(name.value.clone(), Lowered::InProgress);

        // Items see only file names.
        let file = Names {
            params: &NO_PARAMS,
            module: None,
            comb: None,
            scope: BODY,
            ..names
        };
        let ty = match item {
            TypeItem::Struct(item) => lower_struct(item, file)?,
            TypeItem::Alias(alias) => {
                if let Some(generic) = alias.generics.first() {
                    return Err(unsupported("generic type aliases", generic.span));
                }
                lower_type(&alias.ty, file)?
            }
        };

        self.lowered
            .borrow_mut()
            .insert(name.value.clone(), Lowered::Done(ty));
        Ok(Some(ty))
    }
}

fn lower_struct(item: &ast::StructItem, names: Names) -> ElabResult<Ty> {
    if let Some(generic) = item.generics.first() {
        return Err(unsupported("generic structs", generic.span));
    }

    let mut fields: Vec<(Symbol, Ty)> = Vec::new();
    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    for field in &item.fields {
        check_attributes(&field.attributes, &[], &[])?;
        if let Some(first) = seen.insert(&field.name.value, field.name.span) {
            return Err(duplicate(&field.name.value, first, field.name.span));
        }
        fields.push((field.name.value.clone(), lower_type(&field.ty, names)?));
    }

    if fields.is_empty() {
        return Err(error(
            ElabErrorKind::NotPackable(item.name.value.clone()),
            item.name.span,
        ));
    }
    let width: u64 = fields.iter().map(|(_, ty)| u64::from(ty.width())).sum();
    if width > u64::from(MAX_WIDTH) {
        return Err(unsupported("widths outside 1..=65536", item.name.span));
    }

    Ok(Ty::new_struct(Struct {
        name: item.name.value.clone(),
        fields,
    }))
}

/// The initializers of a `P { ... }` literal in field order, or why they don't name each field once.
pub(super) fn struct_inits(
    ty: Ty,
    inits: &[ast::FieldInit],
    span: Span,
) -> ElabResult<Vec<&ast::FieldInit>> {
    let definition = ty.as_struct().expect("a struct type");

    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    for init in inits {
        if !definition
            .fields
            .iter()
            .any(|(field, _)| *field == init.name.value)
        {
            return Err(error(
                ElabErrorKind::UnknownName(init.name.value.clone()),
                init.name.span,
            ));
        }
        if let Some(first) = seen.insert(&init.name.value, init.name.span) {
            return Err(duplicate(&init.name.value, first, init.name.span));
        }
    }

    definition
        .fields
        .iter()
        .map(|(field, _)| {
            inits
                .iter()
                .find(|init| init.name.value == *field)
                .ok_or_else(|| {
                    error(
                        ElabErrorKind::MissingField {
                            ty,
                            field: field.clone(),
                        },
                        span,
                    )
                })
        })
        .collect()
}

/// The struct type `name` names, directly or through an alias.
pub(super) fn struct_type(name: &ast::Ident, names: Names) -> ElabResult<Ty> {
    match names.types.resolve(name, names)? {
        Some(ty @ Ty::Struct { .. }) => Ok(ty),
        Some(_) => Err(
            error(ElabErrorKind::UnknownName(name.value.clone()), name.span)
                .with_label(name.span, format!("`{}` is not a struct", name.value)),
        ),
        None => Err(error(
            ElabErrorKind::UnknownName(name.value.clone()),
            name.span,
        )),
    }
}

/// Whether some `Index` part of `ty` has bit patterns that are no value.
pub(super) fn needs_check(ty: Ty) -> bool {
    match ty {
        Ty::Index(bound) => !bound.is_power_of_two(),
        Ty::Array { .. } => needs_check(ty.as_array().expect("an array type").element),
        Ty::Tuple { .. } | Ty::Struct { .. } => ty
            .parts()
            .expect("a tuple or struct")
            .iter()
            .any(|part| needs_check(part.ty)),
        _ => false,
    }
}

/// A name a pattern binds, and the bits of the value it takes.
pub(super) struct Bound<'p> {
    pub(super) name: &'p ast::Ident,
    pub(super) lo: u32,
    pub(super) ty: Ty,
}

/// The names `pattern` binds in a value of type `ty` whose lowest bit is `lo`.
pub(super) fn bind_pattern<'p>(
    pattern: &'p ast::Pattern,
    ty: Ty,
    lo: u32,
    names: Names,
    bound: &mut Vec<Bound<'p>>,
) -> ElabResult<()> {
    let mismatch = || error(ElabErrorKind::PatternMismatch { ty }, pattern.span);
    match &pattern.kind {
        PatternKind::Wildcard => Ok(()),
        PatternKind::Path(path) => {
            let name = single_name(path)?;
            if names.constant(name)?.is_some() {
                return Err(unsupported("constants in `let` patterns", pattern.span));
            }
            bound.push(Bound { name, lo, ty });
            Ok(())
        }
        PatternKind::Tuple(elements) => {
            let Ty::Tuple { .. } = ty else {
                return Err(mismatch());
            };
            let parts = ty.parts().expect("a tuple has parts");
            if parts.len() != elements.len() {
                return Err(mismatch());
            }
            for (element, part) in elements.iter().zip(parts) {
                bind_pattern(element, part.ty, lo + part.lo, names, bound)?;
            }
            Ok(())
        }
        PatternKind::Struct {
            path,
            fields,
            has_rest,
        } => {
            if names.types.resolve(single_name(path)?, names)? != Some(ty) {
                return Err(mismatch());
            }
            let parts = ty.parts().expect("a struct has parts");

            let mut seen: HashMap<&Symbol, Span> = HashMap::new();
            for field in fields {
                if let Some(first) = seen.insert(&field.name.value, field.name.span) {
                    return Err(duplicate(&field.name.value, first, field.name.span));
                }
                let Some(part) = parts
                    .iter()
                    .find(|part| part.name.as_ref() == Some(&field.name.value))
                else {
                    return Err(error(
                        ElabErrorKind::UnknownName(field.name.value.clone()),
                        field.name.span,
                    ));
                };
                match &field.pattern {
                    Some(inner) => bind_pattern(inner, part.ty, lo + part.lo, names, bound)?,
                    None => bound.push(Bound {
                        name: &field.name,
                        lo: lo + part.lo,
                        ty: part.ty,
                    }),
                }
            }

            if !has_rest
                && let Some(missing) = parts.iter().find(|part| {
                    !fields
                        .iter()
                        .any(|field| part.name.as_ref() == Some(&field.name.value))
                })
            {
                return Err(error(
                    ElabErrorKind::MissingField {
                        ty,
                        field: missing.name.clone().expect("struct fields are named"),
                    },
                    pattern.span,
                ));
            }
            Ok(())
        }
        _ => Err(unsupported("this pattern in a `let`", pattern.span)),
    }
}

/// The names `pattern` binds, from its syntax alone.
pub(super) fn pattern_names<'p>(pattern: &'p ast::Pattern, names: &mut Vec<&'p ast::Ident>) {
    match &pattern.kind {
        PatternKind::Path(path) => names.extend(path.as_single()),
        PatternKind::Tuple(elements) => {
            for element in elements {
                pattern_names(element, names);
            }
        }
        PatternKind::Struct { fields, .. } => {
            for field in fields {
                match &field.pattern {
                    Some(inner) => pattern_names(inner, names),
                    None => names.push(&field.name),
                }
            }
        }
        _ => {}
    }
}

/// A module-level `let` with a pattern, lowered when one of its names is first read.
pub(super) struct Destructured<'a> {
    pub(super) pattern: &'a ast::Pattern,
    pub(super) ty: Option<&'a ast::Type>,
    pub(super) value: &'a ast::Expr,
    pub(super) scope: ScopeId,
    pub(super) state: PatternState,
}

pub(super) enum PatternState {
    Pending,
    InProgress,
    /// Each bound name's wire.
    Done(HashMap<Symbol, Value>),
}

impl<'a> Lowerer<'a, '_> {
    /// The value destructuring `let` `index` binds to `name`, lowering the `let` on first use.
    pub(super) fn force_part(&mut self, index: usize, name: &Symbol) -> ElabResult<Value> {
        self.force_destructured(index)?;
        let PatternState::Done(values) = &self.destructured[index].state else {
            unreachable!("a forced `let` is lowered");
        };
        Ok(values[name])
    }

    /// Lowers destructuring `let` `index` in its scope, unless it already is.
    pub(super) fn force_destructured(&mut self, index: usize) -> ElabResult<()> {
        let entry = &self.destructured[index];
        match entry.state {
            PatternState::Done(_) => return Ok(()),
            PatternState::InProgress => return Err(loop_error(vec![entry.pattern.span])),
            PatternState::Pending => {}
        }

        let (pattern, ty, value) = (entry.pattern, entry.ty, entry.value);
        let outer = std::mem::replace(&mut self.current, entry.scope);
        self.destructured[index].state = PatternState::InProgress;

        // Module-level names don't see the locals of the `comb` block that reads them.
        let comb = self.comb.take();
        let lowered = self.lower_destructured(pattern, ty, value);
        self.comb = comb;
        self.current = outer;

        self.destructured[index].state = PatternState::Done(lowered?);
        Ok(())
    }

    /// Lowers `let pattern: ty = value;`: each bound name gets a wire over its part.
    fn lower_destructured(
        &mut self,
        pattern: &'a ast::Pattern,
        ty: Option<&ast::Type>,
        value: &ast::Expr,
    ) -> ElabResult<HashMap<Symbol, Value>> {
        let ty = ty.map(|ty| lower_type(ty, self.names())).transpose()?;
        let whole = self.lower_expr(value, ty)?;
        if let Some(ty) = ty {
            self.expect_type(whole, ty, value.span)?;
        }

        let mut bound = Vec::new();
        bind_pattern(pattern, whole.ty, 0, self.names(), &mut bound)?;

        let mut values = HashMap::new();
        for Bound { name, lo, ty } in bound {
            let part = self.slice(whole, lo, ty, name.span);
            let wire = self.push_value(NodeKind::Wire { driver: part.node }, ty, name.span);
            self.name_node(wire.node, &name.value);
            values.insert(name.value.clone(), wire);
        }
        Ok(values)
    }
}
