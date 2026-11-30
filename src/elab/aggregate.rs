//! Tuples, structs and enums: struct and enum items and type aliases,
//! literals, enum values, and destructuring `let`s.

use std::cell::RefCell;
use std::collections::HashMap;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, ExprKind, PatternKind, VariantFields};
use crate::bits::Bits;
use crate::ir::NodeKind;
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::{BODY, Comptime, Names, ScopeId, require};
use super::error::{ElabErrorKind, ElabResult, Limit, error, loop_error, unsupported};
use super::generics::NO_PARAMS;
use super::types::{Enum, Form, MAX_WIDTH, Part, Struct, Ty, Variant, lower_type};
use super::{Lowerer, Value, check_attributes, duplicate};

/// The file's structs, enums and type aliases, each lowered on first use.
#[derive(Default)]
pub(super) struct TypeItems<'a> {
    items: HashMap<Symbol, TypeItem<'a>>,
    lowered: RefCell<HashMap<Symbol, Lowered>>,
}

#[derive(Clone, Copy)]
enum TypeItem<'a> {
    Struct(&'a ast::StructItem),
    /// An enum, and the encoding its attributes choose.
    Enum(&'a ast::EnumItem, Option<Encoding>),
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

    /// Adds an enum with the encoding an `#[encoding]` among its `attributes` chooses.
    pub(super) fn insert_enum(
        &mut self,
        item: &'a ast::EnumItem,
        attributes: &[ast::Attribute],
    ) -> ElabResult<()> {
        let encoding = encoding(item, attributes)?;
        self.items
            .insert(item.name.value.clone(), TypeItem::Enum(item, encoding));
        Ok(())
    }

    pub(super) fn insert_alias(&mut self, alias: &'a ast::TypeAlias) {
        self.items
            .insert(alias.name.value.clone(), TypeItem::Alias(alias));
    }

    /// Where the struct, enum or alias `name` is defined.
    pub(super) fn span(&self, name: &Symbol) -> Option<Span> {
        self.items.get(name).map(|item| match item {
            TypeItem::Struct(item) => item.name.span,
            TypeItem::Enum(item, _) => item.name.span,
            TypeItem::Alias(alias) => alias.name.span,
        })
    }

    /// The type `name` names, or `None` if no struct, enum or alias has that name.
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
            matched: &[],
            ..names
        };
        let ty = match item {
            TypeItem::Struct(item) => lower_struct(item, file)?,
            TypeItem::Enum(item, encoding) => lower_enum(item, encoding, file)?,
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

/// How `#[encoding(...)]` assigns the tags of a payload-free enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    /// Variant i has tag `1 << i`.
    OneHot,
    /// Variant i has tag `i ^ (i >> 1)`.
    Gray,
}

fn lower_enum(item: &ast::EnumItem, encoding: Option<Encoding>, names: Names) -> ElabResult<Ty> {
    if let Some(generic) = item.generics.first() {
        return Err(unsupported("generic enums", generic.span));
    }
    if item.variants.is_empty() {
        return Err(error(
            ElabErrorKind::NotPackable(item.name.value.clone()),
            item.name.span,
        ));
    }

    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    let mut payloads = Vec::new();
    for variant in &item.variants {
        check_attributes(&variant.attributes, &[], &[])?;
        if let Some(first) = seen.insert(&variant.name.value, variant.name.span) {
            return Err(duplicate(&variant.name.value, first, variant.name.span));
        }
        payloads.push(lower_payload(&variant.fields, names)?);
    }

    let repr = match &item.repr {
        Some(repr) => match lower_type(repr, names)? {
            ty @ (Ty::U(_) | Ty::S(_)) => Some(ty),
            other => return Err(error(ElabErrorKind::NotInteger(other), repr.span)),
        },
        None => None,
    };

    let mut tags: Vec<BigInt> = Vec::new();
    for (index, variant) in item.variants.iter().enumerate() {
        let tag = match (encoding, &variant.discriminant) {
            (Some(Encoding::OneHot), _) => BigInt::from(1) << index,
            (Some(Encoding::Gray), _) => BigInt::from(index ^ (index >> 1)),
            (None, Some(discriminant)) => match require(discriminant, names)? {
                Comptime::Int(value) => value,
                Comptime::Bool(_) => {
                    return Err(error(
                        ElabErrorKind::NotInteger(Ty::Bool),
                        discriminant.span,
                    ));
                }
            },
            (None, None) => tags.last().map_or(BigInt::ZERO, |previous| previous + 1),
        };
        tags.push(tag);
    }

    // A tag that doesn't fit is reported at its discriminant, else at its variant.
    let tag_span = |index: usize| {
        let variant = &item.variants[index];
        variant
            .discriminant
            .as_ref()
            .map_or(variant.span, |discriminant| discriminant.span)
    };
    let too_wide = || unsupported("widths outside 1..=65536", item.name.span);
    let tag_width = match (repr, encoding) {
        (Some(repr), _) => {
            if let Some(index) = tags.iter().position(|tag| !repr.fits(tag)) {
                return Err(error(
                    ElabErrorKind::ValueOutOfRange { ty: repr },
                    tag_span(index),
                ));
            }
            repr.width()
        }
        (None, Some(Encoding::OneHot)) => u32::try_from(tags.len()).map_err(|_| too_wide())?,
        (None, _) => {
            let bits = tags
                .iter()
                .filter(|tag| tag.sign() != Sign::Minus)
                .map(BigInt::bits)
                .max()
                .unwrap_or(0)
                .max(1);
            let width = u32::try_from(bits)
                .ok()
                .filter(|&width| width <= MAX_WIDTH)
                .ok_or_else(too_wide)?;
            if let Some(index) = tags.iter().position(|tag| tag.sign() == Sign::Minus) {
                return Err(error(
                    ElabErrorKind::ValueOutOfRange { ty: Ty::U(width) },
                    tag_span(index),
                ));
            }
            width
        }
    };

    let mut first_with: HashMap<&BigInt, usize> = HashMap::new();
    for (index, tag) in tags.iter().enumerate() {
        if let Some(&first) = first_with.get(tag) {
            let (variant, other) = (&item.variants[index].name, &item.variants[first].name);
            return Err(error(
                ElabErrorKind::DuplicateTag {
                    variant: variant.value.clone(),
                    other: other.value.clone(),
                },
                variant.span,
            )
            .with_label(other.span, format!("`{}` has tag {tag}", other.value)));
        }
        first_with.insert(tag, index);
    }

    let payload_width = payloads
        .iter()
        .map(|(_, payload)| payload.iter().map(|(_, ty)| u64::from(ty.width())).sum())
        .max()
        .unwrap_or(0);
    if u64::from(tag_width) + payload_width > u64::from(MAX_WIDTH) {
        return Err(too_wide());
    }

    let variants = item
        .variants
        .iter()
        .zip(payloads)
        .zip(&tags)
        .map(|((variant, (form, payload)), tag)| Variant {
            name: variant.name.value.clone(),
            form,
            tag: Bits::from_bigint(tag, tag_width),
            payload,
        })
        .collect();
    Ok(Ty::new_enum(Enum {
        name: item.name.value.clone(),
        tag_width,
        variants,
    }))
}

/// A variant's payload parts in order, named only in a struct variant.
type Payload = Vec<(Option<Symbol>, Ty)>;

/// A variant's form and payload, each type lowered with `names`.
fn lower_payload(fields: &VariantFields, names: Names) -> ElabResult<(Form, Payload)> {
    match fields {
        VariantFields::Unit => Ok((Form::Unit, Vec::new())),
        VariantFields::Tuple(types) => {
            let payload = types
                .iter()
                .map(|ty| Ok((None, lower_type(ty, names)?)))
                .collect::<ElabResult<_>>()?;
            Ok((Form::Tuple, payload))
        }
        VariantFields::Struct(fields) => {
            let mut seen: HashMap<&Symbol, Span> = HashMap::new();
            let mut payload = Vec::new();
            for field in fields {
                check_attributes(&field.attributes, &[], &[])?;
                if let Some(first) = seen.insert(&field.name.value, field.name.span) {
                    return Err(duplicate(&field.name.value, first, field.name.span));
                }
                payload.push((
                    Some(field.name.value.clone()),
                    lower_type(&field.ty, names)?,
                ));
            }
            Ok((Form::Struct, payload))
        }
    }
}

/// The encoding an `#[encoding(...)]` among `attributes` gives `item`, if there is one.
fn encoding(item: &ast::EnumItem, attributes: &[ast::Attribute]) -> ElabResult<Option<Encoding>> {
    let mut found: Option<(Encoding, Span)> = None;
    for attribute in attributes {
        let Some(name) = attribute.path.as_single() else {
            continue;
        };
        if name.value.as_str() != "encoding" {
            continue;
        }

        // Only a payload-free enum with implicit tags has an encoding to choose.
        let free = item.repr.is_none()
            && item.variants.iter().all(|variant| {
                variant.discriminant.is_none()
                    && match &variant.fields {
                        VariantFields::Unit => true,
                        VariantFields::Tuple(types) => types.is_empty(),
                        VariantFields::Struct(fields) => fields.is_empty(),
                    }
            });
        if !free {
            return Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                attribute.span,
            ));
        }
        if let Some((_, first)) = found {
            return Err(duplicate(&name.value, first, attribute.span));
        }

        let chosen = match attribute.arguments.as_deref() {
            Some(
                [
                    ast::AttributeArgument {
                        name: None,
                        value:
                            ast::AttributeValue::Expr(ast::Expr {
                                kind: ExprKind::Path(path),
                                ..
                            }),
                        ..
                    },
                ],
            ) if path.as_single().is_some() => path.as_single().expect("checked above"),
            _ => {
                return Err(unsupported(
                    "`#[encoding]` without exactly one encoding name",
                    attribute.span,
                ));
            }
        };
        let encoding = match chosen.value.as_str() {
            "one_hot" => Encoding::OneHot,
            "gray" => Encoding::Gray,
            _ => {
                return Err(error(
                    ElabErrorKind::UnknownName(chosen.value.clone()),
                    chosen.span,
                ));
            }
        };
        found = Some((encoding, attribute.span));
    }
    Ok(found.map(|(encoding, _)| encoding))
}

/// The enum `E` and the name `V` of a path `E::V`, or `None` if the path has another shape or `E` is no enum.
pub(super) fn enum_path<'p>(
    path: &'p ast::Path,
    names: Names,
) -> ElabResult<Option<(Ty, &'p ast::Ident)>> {
    let [ty, variant] = path.segments.as_slice() else {
        return Ok(None);
    };
    match names.types.resolve(ty, names)? {
        Some(ty @ Ty::Enum { .. }) => Ok(Some((ty, variant))),
        _ => Ok(None),
    }
}

/// The enum and variant index a path `E::V` names, or `None` if `E` is no enum.
pub(super) fn variant_path(path: &ast::Path, names: Names) -> ElabResult<Option<(Ty, usize)>> {
    let Some((ty, variant)) = enum_path(path, names)? else {
        return Ok(None);
    };
    match ty.as_enum().expect("an enum type").variant(&variant.value) {
        Some(index) => Ok(Some((ty, index))),
        None => Err(error(
            ElabErrorKind::UnknownName(variant.value.clone()),
            variant.span,
        )),
    }
}

/// How an enum value is written: `E::V`, `E::V(a, b)` or `E::V { f: a }`.
#[derive(Debug, Clone, Copy)]
pub(super) enum Written<'e> {
    Unit,
    Tuple(&'e [ast::Argument]),
    Struct(&'e [ast::FieldInit]),
}

/// The expressions of the payload of variant `index` of `ty`, written as
/// `written` at `span`, in part order.
pub(super) fn variant_payload<'e>(
    ty: Ty,
    index: usize,
    written: Written<'e>,
    path: &ast::Path,
    span: Span,
) -> ElabResult<Vec<&'e ast::Expr>> {
    let definition = ty.as_enum().expect("an enum type");
    let variant = &definition.variants[index];
    match (written, variant.form) {
        (Written::Unit, Form::Unit) => Ok(Vec::new()),
        (Written::Tuple(arguments), Form::Tuple) => {
            if let Some(name) = arguments.iter().find_map(|argument| argument.name.as_ref()) {
                return Err(error(
                    ElabErrorKind::UnknownName(name.value.clone()),
                    name.span,
                ));
            }
            if arguments.len() != variant.payload.len() {
                let callee: Vec<&str> = path
                    .segments
                    .iter()
                    .map(|segment| segment.value.as_str())
                    .collect();
                return Err(error(
                    ElabErrorKind::ArgumentCount {
                        callee: Symbol::from(callee.join("::").as_str()),
                        expected: variant.payload.len(),
                        found: arguments.len(),
                    },
                    span,
                ));
            }
            Ok(arguments.iter().map(|argument| &argument.value).collect())
        }
        (Written::Struct(inits), Form::Struct) => {
            let parts = definition.parts(index);
            Ok(struct_inits(&parts, ty, inits, span)?
                .into_iter()
                .map(|init| &init.value)
                .collect())
        }
        (_, form) => Err(error(
            ElabErrorKind::VariantForm {
                variant: variant.name.clone(),
                form: form.name(),
            },
            span,
        )),
    }
}

/// The initializers of a `P { ... }` or `E::V { ... }` literal in the order of
/// `parts`, or why they don't name each part once. A missing one is a
/// `MissingField` of `ty`.
pub(super) fn struct_inits<'i>(
    parts: &[Part],
    ty: Ty,
    inits: &'i [ast::FieldInit],
    span: Span,
) -> ElabResult<Vec<&'i ast::FieldInit>> {
    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    for init in inits {
        if !parts
            .iter()
            .any(|part| part.name.as_ref() == Some(&init.name.value))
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

    parts
        .iter()
        .map(|part| {
            let field = part.name.as_ref().expect("struct fields are named");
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

/// Whether `ty` has bit patterns that are no value, or enum padding to clear.
pub(super) fn needs_check(ty: Ty) -> bool {
    match ty {
        Ty::Index(bound) => !bound.is_power_of_two(),
        Ty::Array { .. } => needs_check(ty.as_array().expect("an array type").element),
        Ty::Tuple { .. } | Ty::Struct { .. } => ty
            .parts()
            .expect("a tuple or struct")
            .iter()
            .any(|part| needs_check(part.ty)),
        Ty::Enum { .. } => {
            let definition = ty.as_enum().expect("an enum type");
            // The tags are distinct, so as many as there are tag patterns cover them all.
            let covered = definition.tag_width < usize::BITS
                && definition.variants.len() == 1 << definition.tag_width;
            let full = definition.payload_width();
            !covered
                || definition.variants.iter().any(|variant| {
                    variant
                        .payload
                        .iter()
                        .map(|(_, ty)| ty.width())
                        .sum::<u32>()
                        != full
                        || variant.payload.iter().any(|&(_, ty)| needs_check(ty))
                })
        }
        _ => false,
    }
}

/// The names `pattern` binds, from its syntax alone.
pub(super) fn pattern_names<'p>(pattern: &'p ast::Pattern, names: &mut Vec<&'p ast::Ident>) {
    match &pattern.kind {
        PatternKind::Path(path) => names.extend(path.as_single()),
        PatternKind::Tuple(elements)
        | PatternKind::TupleStruct { elements, .. }
        | PatternKind::Or(elements) => {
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
    /// Variant `index` of enum `ty`: its tag on top, then its payload, then zero padding.
    pub(super) fn variant_value(
        &mut self,
        ty: Ty,
        index: usize,
        payload: &[Value],
        span: Span,
    ) -> Value {
        let definition = ty.as_enum().expect("an enum type");
        let tag = self.push_const(definition.variants[index].tag.clone(), span);
        let mut value = Value {
            node: tag,
            ty: Ty::U(definition.tag_width),
        };
        for &part in payload {
            value = self.concat(value, part, span);
        }
        let padding = ty.width() - value.ty.width();
        if padding > 0 {
            let zeros = Value {
                node: self.push_const(Bits::zero(padding), span),
                ty: Ty::U(padding),
            };
            value = self.concat(value, zeros, span);
        }
        Value {
            node: value.node,
            ty,
        }
    }

    /// The enum value `E::V`, `E::V(a, b)` or `E::V { f: a }` at `span`.
    pub(super) fn lower_variant(
        &mut self,
        ty: Ty,
        index: usize,
        written: Written,
        path: &ast::Path,
        span: Span,
    ) -> ElabResult<Value> {
        let payload = variant_payload(ty, index, written, path, span)?;
        let parts = ty.as_enum().expect("an enum type").parts(index);

        let mut values = Vec::new();
        for (expr, part) in payload.into_iter().zip(parts) {
            let value = self.lower_expr(expr, Some(part.ty))?;
            self.expect_type(value, part.ty, expr.span)?;
            values.push(value);
        }
        Ok(self.variant_value(ty, index, &values, span))
    }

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

        // Module-level names don't see the locals and `match` bindings around the read.
        let comb = self.comb.take();
        let matched = std::mem::take(&mut self.matched);
        let arms = std::mem::take(&mut self.arm_bindings);
        let lowered = self.lower_destructured(pattern, ty, value);
        self.comb = comb;
        self.matched = matched;
        self.arm_bindings = arms;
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

        let checked = self.check_irrefutable(pattern, whole.ty)?;

        let mut values = HashMap::new();
        for (name, lo, ty) in checked.bindings {
            let part = self.slice(whole, lo, ty, name.span);
            let wire = self.push_value(NodeKind::Wire { driver: part.node }, ty, name.span);
            self.name_node(wire.node, &name.value);
            values.insert(name.value.clone(), wire);
        }
        Ok(values)
    }
}
