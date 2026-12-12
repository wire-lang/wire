//! Tuples, structs and enums: struct and enum items and type aliases,
//! literals, enum values, and destructuring `let`s.

use std::cell::RefCell;
use std::collections::HashMap;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, ExprKind, GenericArg, PatternKind, TypeKind, VariantFields};
use crate::bits::Bits;
use crate::ir::NodeKind;
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::{BODY, Eval, Names, ScopeId, evaluate, integer, require, typed_argument};
use super::error::{
    ElabError, ElabErrorKind, ElabResult, Limit, Valueless, error, loop_error, reported,
};
use super::generics::{NO_PARAMS, Params, Partial, Unbound};
use super::types::{
    Enum, Form, MAX_WIDTH, Origin, Part, Struct, Ty, Variant, invalid_width, lower_type,
    named_type, qualified,
};
use super::unused::{Reads, SignalKind};
use super::value::Comptime;
use super::{Lowerer, Value, attribute_word, check_attributes, check_reserved_word, duplicate};

/// The structs, enums, type aliases and interfaces of every file, by key.
/// Each instance is lowered on first use.
#[derive(Default)]
pub(super) struct TypeItems<'a> {
    items: HashMap<Symbol, (&'a Symbol, TypeItem<'a>)>,
    /// The instances lowered so far, by item and arguments.
    lowered: RefCell<HashMap<(Symbol, Params), Ty>>,
    /// The items being lowered, innermost last.
    active: RefCell<Vec<Symbol>>,
}

#[derive(Clone, Copy)]
enum TypeItem<'a> {
    Struct(&'a ast::StructItem),
    /// An enum, and the encoding its attributes choose.
    Enum(&'a ast::EnumItem, Option<Encoding>),
    Alias(&'a ast::TypeAlias),
    Interface(&'a ast::InterfaceItem),
}

impl<'a> TypeItem<'a> {
    fn name(self) -> &'a ast::Ident {
        match self {
            TypeItem::Struct(item) => &item.name,
            TypeItem::Enum(item, _) => &item.name,
            TypeItem::Alias(alias) => &alias.name,
            TypeItem::Interface(item) => &item.name,
        }
    }

    fn generics(self) -> &'a [ast::GenericParam] {
        match self {
            TypeItem::Struct(item) => &item.generics,
            TypeItem::Enum(item, _) => &item.generics,
            TypeItem::Alias(alias) => &alias.generics,
            TypeItem::Interface(item) => &item.generics,
        }
    }
}

/// Parts of a value, each with the type it is declared with.
type Parts<'a, 'e> = Vec<(&'a ast::Type, &'e ast::Expr)>;

/// A generic struct or enum, named in a value or pattern without
/// arguments, with its key.
#[derive(Clone, Copy)]
pub(super) struct GenericItem<'a>(TypeItem<'a>, &'a Symbol);

impl<'a> GenericItem<'a> {
    pub(super) fn name(self) -> &'a Symbol {
        &self.0.name().value
    }

    pub(super) fn key(self) -> &'a Symbol {
        self.1
    }

    pub(super) fn generics(self) -> &'a [ast::GenericParam] {
        self.0.generics()
    }

    /// The type field `name` of a struct is declared with.
    pub(super) fn field(self, name: &Symbol) -> Option<&'a ast::Type> {
        let TypeItem::Struct(item) = self.0 else {
            return None;
        };
        item.fields
            .iter()
            .find(|field| field.name.value == *name)
            .map(|field| &field.ty)
    }

    pub(super) fn is_enum(self) -> bool {
        matches!(self.0, TypeItem::Enum(..))
    }

    /// How variant `index` of an enum is declared.
    fn variant_fields(self, index: usize) -> &'a VariantFields {
        let TypeItem::Enum(item, _) = self.0 else {
            unreachable!("only an enum has variants");
        };
        &item.variants[index].fields
    }

    /// The parts of variant `index` as `written`, each with the type it is declared with.
    fn variant_parts<'e>(self, index: usize, written: Written<'e>) -> Parts<'a, 'e> {
        match (written, self.variant_fields(index)) {
            (Written::Tuple(arguments), VariantFields::Tuple(types)) => types
                .iter()
                .zip(arguments)
                .map(|(ty, argument)| (ty, &argument.value))
                .collect(),
            (Written::Struct(inits), VariantFields::Struct(fields)) => inits
                .iter()
                .filter_map(|init| {
                    let field = fields
                        .iter()
                        .find(|field| field.name.value == init.name.value)?;
                    Some((&field.ty, &init.value))
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The fields `inits` of a struct literal, each with the type it is declared with.
    pub(super) fn struct_parts<'e>(self, inits: &'e [ast::FieldInit]) -> Parts<'a, 'e> {
        inits
            .iter()
            .filter_map(|init| Some((self.field(&init.name.value)?, &init.value)))
            .collect()
    }

    fn variant_index(self, name: &Symbol) -> Option<usize> {
        let TypeItem::Enum(item, _) = self.0 else {
            return None;
        };
        item.variants
            .iter()
            .position(|variant| variant.name.value == *name)
    }

    /// Whether `ty` is an instance of this item.
    pub(super) fn has_instance(self, ty: Ty) -> bool {
        ty.origin().is_some_and(|(item, _)| item == *self.key())
    }
}

impl<'a> TypeItems<'a> {
    /// Whether the item `key` is a type alias.
    pub(super) fn is_alias(&self, key: &Symbol) -> bool {
        matches!(self.items.get(key), Some((_, TypeItem::Alias(_))))
    }

    pub(super) fn insert_struct(&mut self, key: &'a Symbol, item: &'a ast::StructItem) {
        self.items
            .insert(key.clone(), (key, TypeItem::Struct(item)));
    }

    /// Adds an enum with the encoding an `#[encoding]` among its `attributes` chooses.
    pub(super) fn insert_enum(
        &mut self,
        key: &'a Symbol,
        item: &'a ast::EnumItem,
        attributes: &[ast::Attribute],
    ) -> ElabResult<()> {
        // An enum whose encoding has an error is declared with the default one.
        let encoding = encoding(item, attributes);
        let chosen = encoding.as_ref().ok().copied().flatten();
        self.items
            .insert(key.clone(), (key, TypeItem::Enum(item, chosen)));
        encoding.map(|_| ())
    }

    pub(super) fn insert_alias(&mut self, key: &'a Symbol, alias: &'a ast::TypeAlias) {
        self.items
            .insert(key.clone(), (key, TypeItem::Alias(alias)));
    }

    pub(super) fn insert_interface(&mut self, key: &'a Symbol, item: &'a ast::InterfaceItem) {
        self.items
            .insert(key.clone(), (key, TypeItem::Interface(item)));
    }

    /// The generic parameters of interface `key`, or `None` if it is no interface.
    pub(super) fn interface_generics(&self, key: &Symbol) -> Option<&'a [ast::GenericParam]> {
        match self.items.get(key)?.1 {
            TypeItem::Interface(item) => Some(&item.generics),
            _ => None,
        }
    }

    /// `NotPackable` if `name`, the item `key`, is an interface, where a value is written.
    pub(super) fn not_interface(&self, key: &Symbol, name: &ast::Ident) -> ElabResult<()> {
        match self.items.get(key) {
            Some((_, TypeItem::Interface(_))) => Err(error(
                ElabErrorKind::NotPackable(name.value.clone()),
                name.span,
            )),
            _ => Ok(()),
        }
    }

    /// Lowers the item `key` if it is a struct, enum, alias or interface
    /// without generic parameters, so that one nothing uses is checked too.
    pub(super) fn check_plain(&self, key: &Symbol, names: Names) -> ElabResult<()> {
        let Some(&(_, item)) = self.items.get(key) else {
            return Ok(());
        };
        if !item.generics().is_empty() {
            return Ok(());
        }
        let name = item.name();
        self.resolve(key, name, &[], name.span, names).map(|_| ())
    }

    /// The generic struct or enum `key`, or `None` if it is something else.
    pub(super) fn generic(&self, key: &Symbol) -> Option<GenericItem<'a>> {
        let (key, item) = *self.items.get(key)?;
        let generic =
            matches!(item, TypeItem::Struct(_) | TypeItem::Enum(..)) && !item.generics().is_empty();
        generic.then_some(GenericItem(item, key))
    }

    /// The type the item `key`, named by `name`, with generic `arguments`
    /// names at `site`, or `None` if it is no struct, enum, alias or
    /// interface. Arguments left out take their defaults.
    pub(super) fn resolve(
        &self,
        key: &Symbol,
        name: &ast::Ident,
        arguments: &[GenericArg],
        site: Span,
        names: Names,
    ) -> ElabResult<Option<Ty>> {
        let Some(&(key, item)) = self.items.get(key) else {
            return Ok(None);
        };
        let partial = match item {
            TypeItem::Interface(_) => {
                Partial::explicit_interface(&name.value, key, item.generics(), arguments, names)?
            }
            _ => Partial::explicit(&name.value, key, item.generics(), arguments, names)?,
        };
        self.instance(item, key, name.span, partial, site, Unbound::Missing, names)
            .map(Some)
    }

    /// The instance of `generic` with the arguments `partial` binds and the
    /// defaults of the rest, for a value written at `site`.
    pub(super) fn instantiate(
        &self,
        generic: GenericItem<'a>,
        partial: Partial,
        site: Span,
        names: Names,
    ) -> ElabResult<Ty> {
        self.instance(
            generic.0,
            generic.1,
            site,
            partial,
            site,
            Unbound::Value,
            names,
        )
    }

    /// The instance of `item`, whose key is `key`, with `partial`'s
    /// arguments, finished with defaults. Reaching an item that is being
    /// lowered, with any arguments, is `ElaborationLimit` at `at`.
    #[allow(clippy::too_many_arguments)]
    fn instance(
        &self,
        item: TypeItem<'a>,
        key: &Symbol,
        at: Span,
        partial: Partial,
        site: Span,
        unbound: Unbound,
        names: Names,
    ) -> ElabResult<Ty> {
        if self.active.borrow().contains(key) {
            let name = item.name().value.clone();
            return Err(error(
                ElabErrorKind::ElaborationLimit(Limit::Type(name)),
                at,
            ));
        }
        self.active.borrow_mut().push(key.clone());
        let lowered = self.lower_instance(item, key, partial, site, unbound, names);
        self.active.borrow_mut().pop();
        lowered
    }

    fn lower_instance(
        &self,
        item: TypeItem<'a>,
        item_key: &Symbol,
        partial: Partial,
        site: Span,
        unbound: Unbound,
        names: Names,
    ) -> ElabResult<Ty> {
        // Items see only the names of their file and their own parameters.
        let file = Names {
            params: &NO_PARAMS,
            module: None,
            comb: None,
            scope: BODY,
            locals: &[],
            block: None,
            ..names.in_file_of(item_key)
        };
        let label = |failure| signature_label(item, failure, site);
        let params = partial.finish(Some(site), unbound, false, file, &label)?;

        let name = item.name().value.clone();
        let key = (item_key.clone(), params);
        if let Some(&ty) = self.lowered.borrow().get(&key) {
            return Ok(ty);
        }

        let params = &key.1;
        let interface = matches!(item, TypeItem::Interface(_));
        let written = |name: &Symbol| match interface {
            true => params.interface_name(name, names.domains),
            false => params.type_name(name, names.domains),
        };
        let naming = Naming {
            name: written(&name),
            qualified: qualified(|| written(item_key)),
            // An interface is never part of a Verilog name.
            mangled: match interface {
                true => name.clone(),
                false => params.type_mangled(&name, names.domains),
            },
            origin: Origin {
                item: item_key.clone(),
                params: params.clone(),
            },
        };
        let trace = |failure: ElabError| match params.bounds().next() {
            Some(_) => failure.with_label(site, format!("in `{}`, used here", naming.name)),
            None => failure,
        };
        let file = Names { params, ..file };
        let ty = super::facts::in_item(&naming.name, || match item {
            TypeItem::Struct(item) => lower_struct(item, naming.clone(), file),
            TypeItem::Enum(item, encoding) => lower_enum(item, encoding, naming.clone(), file),
            TypeItem::Alias(alias) => lower_type(&alias.ty, file),
            TypeItem::Interface(item) => {
                super::interface::lower_interface(item, naming.clone(), file)
            }
        })
        .map_err(trace)?;

        self.lowered.borrow_mut().insert(key, ty);
        Ok(ty)
    }
}

/// `failure`, an error in the signature of generic `item`, labelled with `site`.
fn signature_label(item: TypeItem, failure: ElabError, site: Span) -> ElabError {
    match item.generics().is_empty() {
        true => failure,
        false => failure.with_label(site, format!("in `{}`, used here", item.name().value)),
    }
}

/// A struct, enum or interface instance's names and origin.
#[derive(Clone)]
pub(super) struct Naming {
    pub(super) name: Symbol,
    pub(super) qualified: Symbol,
    pub(super) mangled: Symbol,
    pub(super) origin: Origin,
}

fn lower_struct(item: &ast::StructItem, naming: Naming, names: Names) -> ElabResult<Ty> {
    let mut fields: Vec<(Symbol, Ty)> = Vec::new();
    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    for field in &item.fields {
        check_attributes(&field.attributes, &[], &[])?;
        check_reserved_word(&field.name)?;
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
        return Err(invalid_width(&naming.name, width, item.name.span));
    }

    Ok(Ty::new_struct(Struct {
        name: naming.name,
        qualified: naming.qualified,
        mangled: naming.mangled,
        origin: naming.origin,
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

fn lower_enum(
    item: &ast::EnumItem,
    encoding: Option<Encoding>,
    naming: Naming,
    names: Names,
) -> ElabResult<Ty> {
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
        check_reserved_word(&variant.name)?;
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
            (None, Some(discriminant)) => integer(require(discriminant, names)?, discriminant)?,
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
    let payload_width: u64 = payloads
        .iter()
        .map(|(_, payload)| payload.iter().map(|(_, ty)| u64::from(ty.width())).sum())
        .max()
        .unwrap_or(0);
    let too_wide =
        |tag_width: u64| invalid_width(&naming.name, tag_width + payload_width, item.name.span);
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
        (None, Some(Encoding::OneHot)) => {
            u32::try_from(tags.len()).map_err(|_| too_wide(tags.len() as u64))?
        }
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
                .ok_or_else(|| too_wide(bits))?;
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

    if u64::from(tag_width) + payload_width > u64::from(MAX_WIDTH) {
        return Err(too_wide(u64::from(tag_width)));
    }

    let variants: Vec<Variant> = item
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
    if super::facts::recording() {
        let tag_ty = repr.unwrap_or(Ty::U(tag_width));
        let width = tag_width + payload_width as u32;
        for ((declared, variant), tag) in item.variants.iter().zip(&variants).zip(&tags) {
            let fact = variant_fact(&naming.name, variant, tag, tag_ty, width);
            super::facts::record_variant(declared.name.span, fact);
        }
    }
    Ok(Ty::new_enum(Enum {
        name: naming.name,
        qualified: naming.qualified,
        mangled: naming.mangled,
        origin: naming.origin,
        tag_width,
        variants,
    }))
}

/// What hover shows of `variant` of the enum `name`: `Maybe<u<8>>::Some(u<8>)`,
/// with tag `1 (0b1)`.
fn variant_fact(
    name: &Symbol,
    variant: &Variant,
    tag: &BigInt,
    tag_ty: Ty,
    width: u32,
) -> super::facts::VariantFact {
    let types = variant.payload.iter().map(|(field, ty)| match field {
        Some(field) => format!("{field}: {ty}"),
        None => ty.to_string(),
    });
    let payload = types.collect::<Vec<_>>().join(", ");
    let payload = match variant.form {
        Form::Unit => String::new(),
        Form::Tuple => format!("({payload})"),
        Form::Struct => format!(" {{ {payload} }}"),
    };
    let tag_width = tag_ty.width() as usize;
    let bits = match tag.sign() {
        Sign::Minus => tag + (BigInt::from(1) << tag_width),
        _ => tag.clone(),
    };
    super::facts::VariantFact {
        variant: format!("{name}::{}{payload}", variant.name),
        tag: format!("{tag} (0b{bits:0tag_width$b})"),
        tag_ty: tag_ty.to_string(),
        width,
    }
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
                check_reserved_word(&field.name)?;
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
            return Err(super::unknown_attribute(name, attribute.span));
        }
        if let Some((_, first)) = found {
            return Err(duplicate(&name.value, first, attribute.span));
        }

        let chosen = attribute_word(attribute, "`one_hot` or `gray`")?;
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

/// What a struct or enum name means where a value or pattern is written.
#[derive(Clone, Copy)]
pub(super) enum Named<'a> {
    Type(Ty),
    /// A generic struct or enum, whose arguments the value or its context give.
    Generic(GenericItem<'a>),
}

impl<'a> Named<'a> {
    /// Whether `ty` is this type, or an instance of this generic item.
    pub(super) fn names(self, ty: Ty) -> bool {
        match self {
            Named::Type(named) => named == ty,
            Named::Generic(generic) => generic.has_instance(ty),
        }
    }

    fn is_enum(self) -> bool {
        match self {
            Named::Type(ty) => matches!(ty, Ty::Enum { .. }),
            Named::Generic(generic) => generic.is_enum(),
        }
    }

    /// The index of variant `name`, if this is an enum that has it.
    pub(super) fn variant_index(self, name: &Symbol) -> Option<usize> {
        match self {
            Named::Type(ty) => ty.as_enum()?.variant(name),
            Named::Generic(generic) => generic.variant_index(name),
        }
    }

    /// Whether this is an enum with a variant `name` that has no payload.
    pub(super) fn has_unit_variant(self, name: &Symbol) -> bool {
        let Some(index) = self.variant_index(name) else {
            return false;
        };
        match self {
            Named::Type(ty) => ty
                .as_enum()
                .is_some_and(|definition| definition.variants[index].form == Form::Unit),
            Named::Generic(generic) => {
                matches!(generic.variant_fields(index), VariantFields::Unit)
            }
        }
    }
}

/// What `name` names where a value or pattern is written: a type
/// parameter, a struct, enum or alias, or a generic struct or enum
/// without arguments. `None` if it names none of them.
pub(super) fn named<'a>(
    name: &ast::Ident,
    types: &TypeItems<'a>,
    names: Names,
) -> ElabResult<Option<Named<'a>>> {
    if names.params.ty(&name.value).is_some() {
        return Ok(named_type(name, &[], name.span, names)?.map(Named::Type));
    }
    match names.item(name)? {
        Some(key) => named_key(&key, name, types, names),
        None => Ok(None),
    }
}

/// `named` for the item `key`, named by `name`.
fn named_key<'a>(
    key: &Symbol,
    name: &ast::Ident,
    types: &TypeItems<'a>,
    names: Names,
) -> ElabResult<Option<Named<'a>>> {
    types.not_interface(key, name)?;
    if let Some(generic) = types.generic(key) {
        return Ok(Some(Named::Generic(generic)));
    }
    Ok(types
        .resolve(key, name, &[], name.span, names)?
        .map(Named::Type))
}

/// `named` for the type a path names: a single name, or a qualified path
/// to an item. Also returns the segments after the item, which name a
/// variant. `None` if the path names no type.
pub(super) fn named_path<'a, 'p>(
    path: &'p ast::Path,
    types: &TypeItems<'a>,
    names: Names,
) -> ElabResult<Option<(Named<'a>, &'p [ast::Ident])>> {
    let first = &path.segments[0];
    if names.params.ty(&first.value).is_some() || names.is_signal(&first.value) {
        let named = named(first, types, names)?;
        return Ok(named.map(|named| (named, &path.segments[1..])));
    }
    let Some(item) = names.path_item(path)? else {
        return Ok(None);
    };
    let named = named_key(&item.key, item.name, types, names)?;
    Ok(named.map(|named| (named, item.rest)))
}

/// The type `named` stands for in a value at `site` whose parts bind
/// nothing: a generic item takes its arguments from `expected`, else
/// from its defaults.
pub(super) fn settle(
    named: Named,
    expected: Option<Ty>,
    site: Span,
    names: Names,
) -> ElabResult<Ty> {
    let generic = match named {
        Named::Type(ty) => return Ok(ty),
        Named::Generic(generic) => generic,
    };
    let mut partial = Partial::explicit(
        generic.name(),
        generic.key(),
        generic.generics(),
        &[],
        names,
    )?;
    if let Some((item, params)) = expected.and_then(Ty::origin)
        && item == *generic.key()
    {
        partial.infer_all(&params);
    }
    names.types.instantiate(generic, partial, site, names)
}

/// The generic enum and the parts of the value `E::V` written as
/// `written`, or `None` if the path names no variant of a generic enum.
fn generic_variant<'a, 'e>(
    path: &ast::Path,
    written: Written<'e>,
    types: &TypeItems<'a>,
    names: Names,
) -> ElabResult<Option<(GenericItem<'a>, Parts<'a, 'e>)>> {
    let Some((Named::Generic(generic), variant)) = enum_path(path, types, names)? else {
        return Ok(None);
    };
    Ok(generic
        .variant_index(&variant.value)
        .map(|index| (generic, generic.variant_parts(index, written))))
}

/// The enum `E` and the name `V` of a path `E::V`, or `None` if the path has another shape or `E` is no enum.
pub(super) fn enum_path<'p, 'a>(
    path: &'p ast::Path,
    types: &TypeItems<'a>,
    names: Names,
) -> ElabResult<Option<(Named<'a>, &'p ast::Ident)>> {
    if path.segments.len() < 2 {
        return Ok(None);
    }
    match named_path(path, types, names)? {
        Some((named, [variant])) if named.is_enum() => Ok(Some((named, variant))),
        _ => Ok(None),
    }
}

/// The enum and variant index a path `E::V` names, or `None` if `E` is no enum.
pub(super) fn variant_path<'a>(
    path: &ast::Path,
    types: &TypeItems<'a>,
    names: Names,
) -> ElabResult<Option<(Named<'a>, usize)>> {
    let Some((named, variant)) = enum_path(path, types, names)? else {
        return Ok(None);
    };
    match named.variant_index(&variant.value) {
        Some(index) => Ok(Some((named, index))),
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

/// The struct `name` names, directly, through an alias or as a generic struct.
pub(super) fn struct_named<'a>(
    path: &ast::Path,
    types: &TypeItems<'a>,
    names: Names,
) -> ElabResult<Named<'a>> {
    let name = path.segments.last().expect("a path has a segment");
    match named_path(path, types, names)? {
        Some((named @ Named::Type(Ty::Struct { .. }), [])) => Ok(named),
        Some((Named::Generic(generic), [])) if !generic.is_enum() => Ok(Named::Generic(generic)),
        Some((_, [])) => Err(
            error(ElabErrorKind::UnknownName(name.value.clone()), name.span)
                .with_label(name.span, format!("`{}` is not a struct", name.value)),
        ),
        Some((_, [next, ..])) => Err(error(
            ElabErrorKind::UnknownName(next.value.clone()),
            next.span,
        )),
        None => Err(unknown_path(path, names)),
    }
}

/// The error for `path`, which names nothing where it is written:
/// `UnknownName` at its first segment that names nothing, labelled if a
/// prefix names a package.
pub(super) fn unknown_path(path: &ast::Path, names: Names) -> ElabError {
    let unknown =
        |name: &ast::Ident| error(ElabErrorKind::UnknownName(name.value.clone()), name.span);
    let last = path.segments.last().expect("a path has a segment");
    match names.path_item(path) {
        Err(failure) => failure,
        Ok(Some(item)) => match item.rest.first() {
            Some(next) => unknown(next),
            None => unknown(last),
        },
        Ok(None) => match names.is_package(path) {
            Ok(true) => {
                unknown(last).with_label(last.span, format!("`{}` is a package", last.value))
            }
            _ => unknown(&path.segments[0]),
        },
    }
}

/// The error for `path` where a value is expected and it names none:
/// `NotAValue` for a package, else `UnknownName`.
pub(super) fn not_a_value_path(path: &ast::Path, names: Names) -> ElabError {
    if let Ok(true) = names.is_package(path) {
        let last = path.segments.last().expect("a path has a segment");
        let kind = ElabErrorKind::NotAValue {
            name: last.value.clone(),
            what: Valueless::Package,
        };
        return error(kind, path.span);
    }
    unknown_path(path, names)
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
    /// Whether `#[allow(unused)]` is on it.
    pub(super) allowed: bool,
}

pub(super) enum PatternState {
    Pending,
    InProgress,
    /// Each bound name's wire.
    Done(HashMap<Symbol, Value>),
    /// Its value has an error.
    Failed,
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
        let tag = self.push_tag(ty, index, span);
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
    /// A generic enum takes its arguments from the payload, then from `expected`.
    pub(super) fn lower_variant(
        &mut self,
        named: Named<'a>,
        index: usize,
        written: Written,
        path: &ast::Path,
        span: Span,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        self.with_inferred(|lowerer| {
            let ty = match named {
                Named::Type(ty) => ty,
                Named::Generic(generic) => {
                    let parts = generic.variant_parts(index, written);
                    lowerer.infer_literal(generic, &parts, expected, span)?
                }
            };

            let payload = variant_payload(ty, index, written, path, span)?;
            let parts = ty.as_enum().expect("an enum type").parts(index);

            let mut values = Vec::new();
            for (expr, part) in payload.into_iter().zip(parts) {
                values.push(lowerer.lower_part(expr, part.ty)?);
            }
            Ok(lowerer.variant_value(ty, index, &values, span))
        })
    }

    /// The type of a struct literal or enum value of `generic` at `span`,
    /// with `parts` written for parts declared with the given types. Its
    /// arguments come from those parts, then from `expected`, then from
    /// defaults. The parts lowered to bind them stay in `inferred`.
    pub(super) fn infer_literal(
        &mut self,
        generic: GenericItem<'a>,
        parts: &[(&ast::Type, &ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Ty> {
        let mut partial = Partial::explicit(
            generic.name(),
            generic.key(),
            generic.generics(),
            &[],
            self.names(),
        )?;
        self.infer_parts(&mut partial, parts, false, |partial| {
            if let Some((item, params)) = expected.and_then(Ty::origin)
                && item == *generic.key()
            {
                partial.infer_all(&params);
            }
            Ok(())
        })?;
        self.elaborator
            .types
            .instantiate(generic, partial, span, self.names())
    }

    /// Binds the parameters `partial` leaves unbound from `parts`, then
    /// from `expected`. A part binds from its own type, which lowering it
    /// gives, and a constant of a hardware type from that type. A part
    /// whose type comes from its context binds only after `expected`, and
    /// only what is left. So does any other comptime part: an array binds
    /// its length and its elements, a tuple its elements. The parts lowered
    /// go in `inferred`, for `lower_expr` to reuse. With `ports`, the parts
    /// are a module instance's inputs, which may be interfaces.
    pub(super) fn infer_parts(
        &mut self,
        partial: &mut Partial,
        parts: &[(&ast::Type, &ast::Expr)],
        ports: bool,
        expected: impl FnOnce(&mut Partial) -> ElabResult<()>,
    ) -> ElabResult<()> {
        let mut sorted = Sorted::default();
        for &(declared, expr) in parts {
            self.sort_part(partial, declared, expr, &mut sorted)?;
        }
        for (declared, expr) in sorted.typed {
            self.infer_part(partial, declared, expr, ports)?;
        }
        expected(partial)?;
        for (declared, expr, value) in sorted.comptime {
            let resolver = self.elaborator.resolver;
            partial.infer_comptime(declared, &value, None, expr.span, resolver)?;
        }
        for (declared, expr) in sorted.contextual {
            self.infer_part(partial, declared, expr, ports)?;
        }
        Ok(())
    }

    /// Sorts `expr`, a part declared as `declared` that can bind a
    /// parameter, into `sorted`. A constant of a hardware type binds now. A
    /// tuple or array literal of a tuple or array type is sorted element by
    /// element, and binds an array length from its own.
    fn sort_part<'t, 'e>(
        &self,
        partial: &mut Partial,
        declared: &'t ast::Type,
        expr: &'e ast::Expr,
        sorted: &mut Sorted<'t, 'e>,
    ) -> ElabResult<()> {
        if !partial.binds(declared, self.elaborator.resolver, &self.elaborator.types) {
            return Ok(());
        }
        if self.is_comptime_value(expr)? {
            // Lowering the part spends its steps, so reading its value here spends none.
            let names = self.names();
            let steps = names.budget.steps();
            let (value, ty) = typed_argument(expr, names)?;
            names.budget.restore(steps);
            if ty.is_some() || matches!(value, Comptime::Constant { .. }) {
                let resolver = self.elaborator.resolver;
                return partial.infer_comptime(declared, &value, ty, expr.span, resolver);
            }
            sorted.comptime.push((declared, expr, value));
            return Ok(());
        }
        match (&declared.kind, &expr.kind) {
            (_, ExprKind::Parenthesized(inner)) => self.sort_part(partial, declared, inner, sorted),
            (TypeKind::Domain { ty, .. }, _) => self.sort_part(partial, ty, expr, sorted),
            (TypeKind::Tuple(types), ExprKind::Tuple(elements))
                if types.len() == elements.len() =>
            {
                for (declared, element) in types.iter().zip(elements) {
                    self.sort_part(partial, declared, element, sorted)?;
                }
                Ok(())
            }
            (TypeKind::Array { element, length }, ExprKind::Array(elements))
                if !elements.is_empty() =>
            {
                partial.infer_length(length, elements.len(), expr.span)?;
                for value in elements {
                    self.sort_part(partial, element, value, sorted)?;
                }
                Ok(())
            }
            _ if self.needs_context(expr)? => {
                sorted.contextual.push((declared, expr));
                Ok(())
            }
            _ => {
                sorted.typed.push((declared, expr));
                Ok(())
            }
        }
    }

    /// Lowers `expr` without an expected type and binds what `declared`
    /// still leaves unbound from its type. With `ports`, `declared` is an
    /// input port's type.
    fn infer_part(
        &mut self,
        partial: &mut Partial,
        declared: &ast::Type,
        expr: &ast::Expr,
        ports: bool,
    ) -> ElabResult<()> {
        if !partial.binds(declared, self.elaborator.resolver, &self.elaborator.types) {
            return Ok(());
        }
        // An interface argument has the type the port's module sees, the
        // flip of the input's declared type.
        let port = ports && self.declares_interface(declared, partial.key());
        let instantiate = port && self.returns_interface(expr);
        if let Some(interface) = self.resolve_interface(expr, instantiate)? {
            if !port {
                return Err(super::interface::not_a_value(interface.ty, expr.span));
            }
            partial.infer(
                declared,
                interface.ty.flip(),
                expr.span,
                self.elaborator.resolver,
            )?;
            self.inferred_interfaces.push((expr, interface));
            return Ok(());
        }
        if port {
            return Err(error(ElabErrorKind::NotAnInterface, expr.span));
        }
        let value = self.lower_expr(expr, None)?;
        partial.infer(declared, value.ty, expr.span, self.elaborator.resolver)?;
        self.inferred.push((expr, value));
        Ok(())
    }

    /// Runs `lower`, then drops the values it lowered to bind generic
    /// arguments, which only `lower` reads.
    pub(super) fn with_inferred<T>(
        &mut self,
        lower: impl FnOnce(&mut Self) -> ElabResult<T>,
    ) -> ElabResult<T> {
        let mark = (self.inferred.len(), self.inferred_interfaces.len());
        let lowered = lower(self);
        self.inferred.truncate(mark.0);
        self.inferred_interfaces.truncate(mark.1);
        lowered
    }

    /// The value lowered for `expr` to bind generic arguments, if there is one.
    pub(super) fn inferred_value(&self, expr: &ast::Expr) -> Option<Value> {
        self.inferred
            .iter()
            .rev()
            .find(|(part, _)| std::ptr::eq(*part, expr))
            .map(|&(_, value)| value)
    }

    /// Whether `expr` is a comptime value: one the evaluator computes, or
    /// an array or tuple of them. Its steps are given back, since lowering
    /// it spends them again.
    fn is_comptime_value(&self, expr: &ast::Expr) -> ElabResult<bool> {
        match &expr.kind {
            ExprKind::Parenthesized(inner) => self.is_comptime_value(inner),
            ExprKind::ArrayRepeat { value, .. } => self.is_comptime_value(value),
            ExprKind::Array(elements) | ExprKind::Tuple(elements) if !elements.is_empty() => {
                for element in elements {
                    if !self.is_comptime_value(element)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => {
                let names = self.names();
                let steps = names.budget.steps();
                let evaluated = evaluate(expr, names)?;
                names.budget.restore(steps);
                Ok(matches!(evaluated, Eval::Value(_)))
            }
        }
    }

    /// Whether lowering `expr` needs an expected type: a don't-care, a
    /// struct literal or enum value of a generic item whose parts bind
    /// nothing, or a tuple or array with such an element or a comptime one.
    fn needs_context(&self, expr: &ast::Expr) -> ElabResult<bool> {
        let types = &self.elaborator.types;
        let names = self.names();
        let generic = match &expr.kind {
            ExprKind::Parenthesized(inner) => return self.needs_context(inner),
            ExprKind::Dontcare => return Ok(true),
            ExprKind::Tuple(elements) | ExprKind::Array(elements) => {
                for element in elements {
                    if self.is_comptime_value(element)? || self.needs_context(element)? {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            ExprKind::ArrayRepeat { value, .. } => {
                return Ok(self.is_comptime_value(value)? || self.needs_context(value)?);
            }
            ExprKind::Path(path) => generic_variant(path, Written::Unit, types, names)?,
            ExprKind::Call { callee, arguments } => match &callee.kind {
                ExprKind::Path(path) => {
                    generic_variant(path, Written::Tuple(arguments), types, names)?
                }
                _ => None,
            },
            ExprKind::Struct { path, fields } => {
                match generic_variant(path, Written::Struct(fields), types, names)? {
                    Some(variant) => Some(variant),
                    None => match named_path(path, types, names)? {
                        Some((Named::Generic(generic), [])) if !generic.is_enum() => {
                            Some((generic, generic.struct_parts(fields)))
                        }
                        _ => None,
                    },
                }
            }
            _ => None,
        };
        let Some((generic, parts)) = generic else {
            return Ok(false);
        };
        let partial = Partial::explicit(
            generic.name(),
            generic.key(),
            generic.generics(),
            &[],
            names,
        )?;
        for (declared, part) in parts {
            if partial.binds(declared, self.elaborator.resolver, &self.elaborator.types)
                && !self.is_comptime_value(part)?
                && !self.needs_context(part)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `expr` as a part of type `ty`.
    pub(super) fn lower_part(&mut self, expr: &ast::Expr, ty: Ty) -> ElabResult<Value> {
        let value = self.lower_expr(expr, Some(ty))?;
        self.expect_type(value, ty, expr.span)?;
        Ok(value)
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
            PatternState::Failed => return Err(reported(entry.pattern.span)),
            PatternState::Pending => {}
        }

        let (pattern, ty, value, allowed) = (entry.pattern, entry.ty, entry.value, entry.allowed);
        let outer = std::mem::replace(&mut self.current, entry.scope);
        self.destructured[index].state = PatternState::InProgress;

        // Module-level names don't see the locals around the read.
        let comb = self.comb.take();
        let locals = std::mem::take(&mut self.locals);
        let path = std::mem::take(&mut self.path);
        let lowered = self.lower_destructured(pattern, ty, value, allowed);
        self.comb = comb;
        self.locals = locals;
        self.path = path;
        self.current = outer;

        self.destructured[index].state = match lowered {
            Ok(values) => PatternState::Done(values),
            Err(failure) => {
                self.destructured[index].state = PatternState::Failed;
                return Err(failure);
            }
        };
        Ok(())
    }

    /// Lowers `let pattern: ty = value;`: each bound name gets a wire over its part.
    fn lower_destructured(
        &mut self,
        pattern: &'a ast::Pattern,
        ty: Option<&ast::Type>,
        value: &ast::Expr,
        allowed: bool,
    ) -> ElabResult<HashMap<Symbol, Value>> {
        let (ty, domain) = match ty {
            Some(ty) => {
                let (ty, domain) = self.let_type(ty)?;
                (Some(ty), domain)
            }
            None => (None, None),
        };
        let whole = self.lower_expr(value, ty)?;
        if let Some(ty) = ty {
            self.expect_type(whole, ty, value.span)?;
        }

        let checked = self.check_irrefutable(pattern, whole.ty)?;

        let mut values = HashMap::new();
        for (name, lo, ty) in checked.bindings {
            let part = self.slice(whole, lo, ty, name.span);
            let wire = match domain {
                Some(domain) => self.pinned_wire(part, domain, name, value.span),
                None => self.push_value(NodeKind::Wire { driver: part.node }, ty, name.span),
            };
            self.name_node(wire.node, &name.value);
            let reads = Reads::Nodes(vec![wire.node]);
            self.check_unused(SignalKind::Signal, name, allowed, reads);
            values.insert(name.value.clone(), wire);
        }
        Ok(values)
    }
}

/// The parts of a call that can bind generic parameters, by when they bind.
#[derive(Default)]
struct Sorted<'t, 'e> {
    /// Parts with a type of their own, which bind first.
    typed: Vec<(&'t ast::Type, &'e ast::Expr)>,
    /// Comptime parts, with their values, which bind after the expected type.
    comptime: Vec<(&'t ast::Type, &'e ast::Expr, Comptime)>,
    /// Parts whose type comes from their context, which bind last.
    contextual: Vec<(&'t ast::Type, &'e ast::Expr)>,
}
