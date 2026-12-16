//! Patterns and `match`: checking a pattern against a type, the condition
//! it tests, exhaustiveness, and lowering generate and hardware `match`.

use std::collections::HashMap;

use num_bigint::{BigInt, BigUint, Sign};

use crate::ast::{self, PatternKind};
use crate::bits::Bits;
use crate::ir::{BinaryOp, NodeId, NodeKind};
use crate::lexer::{IntLiteral, Symbol};
use crate::source::Span;

use super::aggregate::named_path;
use super::comb::{Comb, Local};
use super::comptime::{Budget, Comptime, Eval, Mode, Names, condition, evaluate};
use super::error::{ElabError, ElabErrorKind, ElabResult, error};
use super::types::{Form, Part, Ty};
use super::unused::{Cover, Reads, unreachable_arm};
use super::value;
use super::{Lowerer, Value, duplicate};

/// A pattern checked against a type.
#[derive(Debug, Clone)]
pub(super) enum Pat {
    /// `_` or a name. A name is in `Checked::bindings`.
    Wild,
    Bool(bool),
    /// Literals, constants, ranges and bit patterns of an integer or `Index` value.
    Int(Vec<IntPat>),
    /// Variant `index` with its payload's patterns.
    Variant(usize, Vec<Pat>),
    /// The parts of a tuple or struct.
    Parts(Vec<Pat>),
    Or(Vec<Pat>),
}

#[derive(Debug, Clone)]
pub(super) enum IntPat {
    /// Bits of the value.
    Value(Bits),
    /// An inclusive range of values, possibly empty.
    Range { lo: BigInt, hi: BigInt },
    /// The values whose bits under `mask` are `value`.
    Masked { value: Bits, mask: Bits },
}

pub(super) struct Checked<'p> {
    pub(super) pat: Pat,
    /// Each name with the bits of the scrutinee it binds: their lowest bit and type.
    pub(super) bindings: Vec<(&'p ast::Ident, u32, Ty)>,
}

/// Where a pattern is written, which decides what a plain name in it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Site {
    /// A `match` arm, where the name of a constant matches that constant.
    Arm,
    /// A `let`, where every name binds.
    Let,
}

/// The names a pattern binds, collected as it is checked.
struct Bindings<'p> {
    site: Site,
    /// Each name with the bits of the scrutinee it binds: their lowest bit and type.
    names: Vec<(&'p ast::Ident, u32, Ty)>,
}

/// Whether a `match` is a generate construct.
pub(super) enum MatchKind<'e> {
    /// A `match` on a compile-time value, which acts like an `if` chain: the
    /// arms whose guards read hardware, in order, then the arm that ends it.
    Generate {
        alternatives: Vec<ChainArm<'e>>,
        last: ChainArm<'e>,
    },
    /// Hardware control: the scrutinee reads a hardware value.
    Hardware,
}

/// An arm of a `match` expression whose value is lowered once a later arm gives its type.
struct DeferredArm<'e> {
    index: usize,
    body: &'e ast::Expr,
    bindings: Vec<(Symbol, Local)>,
    /// The path its value runs on.
    path: Vec<(NodeId, bool)>,
}

/// Removes the decisions whose indices are in `ranges`.
fn drop_decisions<T>(decisions: &mut Vec<T>, ranges: &[std::ops::Range<usize>]) {
    let mut index = 0;
    decisions.retain(|_| {
        let keep = !ranges.iter().any(|range| range.contains(&index));
        index += 1;
        keep
    });
}

/// An arm of a generate `match`'s chain, and the name its pattern binds with its value.
pub(super) struct ChainArm<'e> {
    pub(super) arm: &'e ast::MatchArm,
    pub(super) bindings: Vec<(&'e ast::Ident, Comptime)>,
}

/// How a variant pattern is written: `E::V`, `E::V(a, b)` or `E::V { f, .. }`.
#[derive(Clone, Copy)]
enum Shape<'p> {
    Unit,
    Tuple(&'p [ast::Pattern]),
    Struct {
        fields: &'p [ast::FieldPattern],
        has_rest: bool,
    },
}

/// `ty` as `PatternMismatch` and `NonExhaustiveMatch` name it.
fn type_symbol(ty: Ty) -> Symbol {
    Symbol::from(ty.to_string().as_str())
}

fn literal_value(literal: &IntLiteral, negative: bool) -> BigInt {
    let value = BigInt::from(literal.value.clone());
    if negative { -value } else { value }
}

/// The value of an end of a range pattern, which the parser makes an integer.
fn range_end(end: &ast::Pattern) -> BigInt {
    let PatternKind::Int { value, negative } = &end.kind else {
        unreachable!("both ends of a range pattern are integers");
    };
    literal_value(value, *negative)
}

/// `PatternMismatch` unless integer patterns can match a `ty`.
fn require_integer(ty: Ty, span: Span) -> ElabResult<()> {
    match ty {
        Ty::U(_) | Ty::S(_) | Ty::Index(_) => Ok(()),
        Ty::Bool => Err(error(ElabErrorKind::IntegerAsBool, span)),
        _ => Err(error(
            ElabErrorKind::PatternMismatch {
                ty: type_symbol(ty),
            },
            span,
        )),
    }
}

/// `ValueOutOfRange` unless `value` is one of `ty`'s values.
fn require_value(value: &BigInt, ty: Ty, span: Span) -> ElabResult<()> {
    if ty.fits(value) {
        Ok(())
    } else {
        Err(error(ElabErrorKind::ValueOutOfRange { ty }, span))
    }
}

impl<'a> Lowerer<'a, '_> {
    /// `pattern`, written at `site`, checked against values of `ty`.
    pub(super) fn check_pattern<'p>(
        &self,
        pattern: &'p ast::Pattern,
        ty: Ty,
        site: Site,
    ) -> ElabResult<Checked<'p>> {
        let mut bindings = Bindings {
            site,
            names: Vec::new(),
        };
        let pat = self.check_at(pattern, ty, 0, &mut bindings)?;

        let mut seen: HashMap<&Symbol, Span> = HashMap::new();
        for (name, _, _) in &bindings.names {
            if let Some(first) = seen.insert(&name.value, name.span) {
                return Err(duplicate(&name.value, first, name.span));
            }
        }
        Ok(Checked {
            pat,
            bindings: bindings.names,
        })
    }

    /// `pattern` checked against `ty`, which it must match every value of, as in a `let`.
    pub(super) fn check_irrefutable<'p>(
        &mut self,
        pattern: &'p ast::Pattern,
        ty: Ty,
    ) -> ElabResult<Checked<'p>> {
        let checked = self.check_pattern(pattern, ty, Site::Let)?;
        if !self.exhaustive(std::slice::from_ref(&checked.pat), ty, pattern.span)? {
            return Err(error(
                ElabErrorKind::NonExhaustiveMatch {
                    ty: type_symbol(ty),
                },
                pattern.span,
            ));
        }
        Ok(checked)
    }

    /// `check_pattern` for a part of the scrutinee whose lowest bit is `lo`.
    fn check_at<'p>(
        &self,
        pattern: &'p ast::Pattern,
        ty: Ty,
        lo: u32,
        bindings: &mut Bindings<'p>,
    ) -> ElabResult<Pat> {
        let mismatch = || {
            error(
                ElabErrorKind::PatternMismatch {
                    ty: type_symbol(ty),
                },
                pattern.span,
            )
        };
        match &pattern.kind {
            PatternKind::Wildcard => Ok(Pat::Wild),
            PatternKind::Path(path) => match path.segments.as_slice() {
                [name] => self.check_name(name, ty, lo, pattern.span, bindings),
                _ => self.check_variant(pattern, path, Shape::Unit, ty, lo, bindings),
            },
            PatternKind::TupleStruct { path, elements } if path.as_single().is_none() => {
                self.check_variant(pattern, path, Shape::Tuple(elements), ty, lo, bindings)
            }
            PatternKind::Struct {
                path,
                fields,
                has_rest,
            } => {
                // `S { .. }` and `p::S { .. }` name a struct, `E::V { .. }` a variant.
                let named = named_path(path, &self.elaborator.types, self.names())?;
                if path.as_single().is_none() && !matches!(named, Some((_, []))) {
                    let shape = Shape::Struct {
                        fields,
                        has_rest: *has_rest,
                    };
                    return self.check_variant(pattern, path, shape, ty, lo, bindings);
                }
                let names_ty = named.is_some_and(|(named, _)| named.names(ty));
                if !matches!(ty, Ty::Struct { .. }) || !names_ty {
                    return Err(mismatch());
                }
                let parts = ty.parts().expect("a struct has parts");
                let pats =
                    self.check_fields(pattern, fields, *has_rest, &parts, ty, lo, bindings)?;
                Ok(Pat::Parts(pats))
            }
            PatternKind::Tuple(elements) => {
                let Ty::Tuple { .. } = ty else {
                    return Err(mismatch());
                };
                let parts = ty.parts().expect("a tuple has parts");
                if parts.len() != elements.len() {
                    return Err(mismatch());
                }
                let mut pats = Vec::new();
                for (element, part) in elements.iter().zip(parts) {
                    pats.push(self.check_at(element, part.ty, lo + part.lo, bindings)?);
                }
                Ok(Pat::Parts(pats))
            }
            // There are no tuple structs, only tuple variants.
            PatternKind::TupleStruct { .. } => Err(mismatch()),
            PatternKind::Int { value, negative } => {
                require_integer(ty, pattern.span)?;
                let value = literal_value(value, *negative);
                require_value(&value, ty, pattern.span)?;
                let bits = Bits::from_bigint(&value, ty.width());
                Ok(Pat::Int(vec![IntPat::Value(bits)]))
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                require_integer(ty, pattern.span)?;
                let lo = range_end(start);
                let hi = if *inclusive {
                    range_end(end)
                } else {
                    range_end(end) - 1
                };
                // The first and last values must be the type's. An empty range has none.
                if lo <= hi {
                    require_value(&lo, ty, start.span)?;
                    require_value(&hi, ty, end.span)?;
                }
                Ok(Pat::Int(vec![IntPat::Range { lo, hi }]))
            }
            PatternKind::BitPattern(written) => {
                if !matches!(ty, Ty::U(_) | Ty::S(_) | Ty::Index(_)) {
                    return Err(mismatch());
                }
                if written.width != ty.width() {
                    return Err(error(
                        ElabErrorKind::WidthMismatch {
                            expected: ty.width(),
                            actual: written.width,
                            ty: None,
                        },
                        pattern.span,
                    ));
                }
                let bits =
                    |value: &BigUint| Bits::from_bigint(&BigInt::from(value.clone()), ty.width());
                Ok(Pat::Int(vec![IntPat::Masked {
                    value: bits(&written.value),
                    mask: bits(&written.mask),
                }]))
            }
            PatternKind::Bool(value) if ty == Ty::Bool => Ok(Pat::Bool(*value)),
            PatternKind::Bool(_) => Err(mismatch()),
            PatternKind::Or(alternatives) => {
                let mut pats = Vec::new();
                for alternative in alternatives {
                    let mut inner = Bindings {
                        site: bindings.site,
                        names: Vec::new(),
                    };
                    pats.push(self.check_at(alternative, ty, lo, &mut inner)?);
                    if let Some((name, _, _)) = inner.names.first() {
                        return Err(binding_in_alternative(name));
                    }
                }
                Ok(Pat::Or(pats))
            }
            PatternKind::String(_) => Err(mismatch()),
        }
    }

    /// A name in a pattern: in a `match` arm, the constant it names, else a
    /// binding of the part whose lowest bit is `lo`.
    fn check_name<'p>(
        &self,
        name: &'p ast::Ident,
        ty: Ty,
        lo: u32,
        span: Span,
        bindings: &mut Bindings<'p>,
    ) -> ElabResult<Pat> {
        if bindings.site == Site::Arm
            && let Some(constant) = self.names().constant(name)?
        {
            return constant_pattern(&constant.value, ty, span);
        }
        bindings.names.push((name, lo, ty));
        Ok(Pat::Wild)
    }

    /// A pattern `E::V`, `E::V(...)` or `E::V { ... }` of shape `shape`, checked against `ty`.
    fn check_variant<'p>(
        &self,
        pattern: &ast::Pattern,
        path: &ast::Path,
        shape: Shape<'p>,
        ty: Ty,
        lo: u32,
        bindings: &mut Bindings<'p>,
    ) -> ElabResult<Pat> {
        let mismatch = || {
            error(
                ElabErrorKind::PatternMismatch {
                    ty: type_symbol(ty),
                },
                pattern.span,
            )
        };
        let Some((named, rest)) = named_path(path, &self.elaborator.types, self.names())? else {
            return Err(mismatch());
        };
        let variant = match rest {
            [variant] => variant,
            [] => return Err(mismatch()),
            [_, extra, ..] => {
                return Err(error(
                    ElabErrorKind::UnknownName(extra.value.clone()),
                    extra.span,
                ));
            }
        };
        if !named.names(ty) {
            return Err(mismatch());
        }
        let Some(definition) = ty.as_enum() else {
            return Err(mismatch());
        };
        let Some(index) = definition.variant(&variant.value) else {
            return Err(error(
                ElabErrorKind::UnknownName(variant.value.clone()),
                variant.span,
            ));
        };

        let declared = &definition.variants[index];
        let parts = definition.parts(index);
        let pats = match (shape, declared.form) {
            (Shape::Unit, Form::Unit) => Vec::new(),
            (Shape::Tuple(elements), Form::Tuple) => {
                if elements.len() != parts.len() {
                    return Err(mismatch());
                }
                let mut pats = Vec::new();
                for (element, part) in elements.iter().zip(&parts) {
                    pats.push(self.check_at(element, part.ty, lo + part.lo, bindings)?);
                }
                pats
            }
            (Shape::Struct { fields, has_rest }, Form::Struct) => {
                self.check_fields(pattern, fields, has_rest, &parts, ty, lo, bindings)?
            }
            (_, form) => {
                return Err(error(
                    ElabErrorKind::VariantForm {
                        variant: declared.name.clone(),
                        form: form.name(),
                    },
                    pattern.span,
                ));
            }
        };
        Ok(Pat::Variant(index, pats))
    }

    /// The patterns of a struct pattern's `fields` in the order of `parts`,
    /// the fields of struct or variant `ty`. A part left out with `..` is `Wild`.
    #[allow(clippy::too_many_arguments)]
    fn check_fields<'p>(
        &self,
        pattern: &ast::Pattern,
        fields: &'p [ast::FieldPattern],
        has_rest: bool,
        parts: &[Part],
        ty: Ty,
        lo: u32,
        bindings: &mut Bindings<'p>,
    ) -> ElabResult<Vec<Pat>> {
        let mut pats = vec![Pat::Wild; parts.len()];
        let mut seen: HashMap<&Symbol, Span> = HashMap::new();
        for field in fields {
            if let Some(first) = seen.insert(&field.name.value, field.name.span) {
                return Err(duplicate(&field.name.value, first, field.name.span));
            }
            let Some(index) = parts
                .iter()
                .position(|part| part.name.as_ref() == Some(&field.name.value))
            else {
                return Err(error(
                    ElabErrorKind::UnknownName(field.name.value.clone()),
                    field.name.span,
                ));
            };
            let part = &parts[index];
            pats[index] = match &field.pattern {
                Some(inner) => self.check_at(inner, part.ty, lo + part.lo, bindings)?,
                // `x` is short for `x: x`.
                None => {
                    let name = &field.name;
                    self.check_name(name, part.ty, lo + part.lo, name.span, bindings)?
                }
            };
        }

        if !has_rest
            && let Some(missing) = parts.iter().find(|part| {
                part.name
                    .as_ref()
                    .is_some_and(|name| !seen.contains_key(name))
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
        Ok(pats)
    }

    /// What `pat` tests of `scrutinee`, or `None` if it matches every value.
    pub(super) fn condition(&mut self, pat: &Pat, scrutinee: Value, span: Span) -> Option<NodeId> {
        match pat {
            Pat::Wild => None,
            Pat::Bool(true) => Some(scrutinee.node),
            Pat::Bool(false) => Some(self.push(NodeKind::Not(scrutinee.node), 1, span)),
            Pat::Int(pats) => {
                let mut tests = Vec::new();
                for pat in pats {
                    tests.push(self.int_condition(pat, scrutinee, span)?);
                }
                Some(self.any(tests, span))
            }
            Pat::Variant(index, pats) => {
                let definition = scrutinee
                    .ty
                    .as_enum()
                    .expect("a variant pattern on an enum");
                let tag = self.tag_of(scrutinee, span);
                let expected = self.push_tag(scrutinee.ty, *index, span);
                let mut test =
                    Some(self.push(NodeKind::Binary(BinaryOp::Eq, tag.node, expected), 1, span));
                for (pat, part) in pats.iter().zip(definition.parts(*index)) {
                    let piece = self.slice(scrutinee, part.lo, part.ty, span);
                    let inner = self.condition(pat, piece, span);
                    test = self.all(test, inner, span);
                }
                test
            }
            Pat::Parts(pats) => {
                let parts = scrutinee.ty.parts().expect("a tuple or struct");
                let mut test = None;
                for (pat, part) in pats.iter().zip(parts) {
                    let piece = self.slice(scrutinee, part.lo, part.ty, span);
                    let inner = self.condition(pat, piece, span);
                    test = self.all(test, inner, span);
                }
                test
            }
            Pat::Or(alternatives) => {
                let mut tests = Vec::new();
                for alternative in alternatives {
                    tests.push(self.condition(alternative, scrutinee, span)?);
                }
                Some(self.any(tests, span))
            }
        }
    }

    /// What `pat` tests of the integer or `Index` value `x`, or `None` if it matches every value.
    fn int_condition(&mut self, pat: &IntPat, x: Value, span: Span) -> Option<NodeId> {
        let width = x.ty.width();
        match pat {
            IntPat::Value(bits) => {
                let expected = self.push_const(bits.clone(), span);
                Some(self.push(NodeKind::Binary(BinaryOp::Eq, x.node, expected), 1, span))
            }
            IntPat::Range { lo, hi } => {
                if lo > hi {
                    return Some(self.push_const(Bits::from_bool(false), span));
                }
                let (min, max) = bounds(x.ty);
                let le = if x.ty.is_signed() {
                    BinaryOp::LeS
                } else {
                    BinaryOp::LeU
                };
                let mut test = None;
                if *lo > min {
                    let lo = self.push_const(Bits::from_bigint(lo, width), span);
                    let above = self.push(NodeKind::Binary(le, lo, x.node), 1, span);
                    test = self.all(test, Some(above), span);
                }
                if *hi < max {
                    let hi = self.push_const(Bits::from_bigint(hi, width), span);
                    let below = self.push(NodeKind::Binary(le, x.node, hi), 1, span);
                    test = self.all(test, Some(below), span);
                }
                test
            }
            IntPat::Masked { value, mask } => {
                if mask.is_zero() {
                    return None;
                }
                let mask = self.push_const(mask.clone(), span);
                let masked = self.push(NodeKind::Binary(BinaryOp::And, x.node, mask), width, span);
                let expected = self.push_const(value.clone(), span);
                Some(self.push(NodeKind::Binary(BinaryOp::Eq, masked, expected), 1, span))
            }
        }
    }

    /// `a && b`, where `None` is true.
    fn all(&mut self, a: Option<NodeId>, b: Option<NodeId>, span: Span) -> Option<NodeId> {
        match (a, b) {
            (None, test) | (test, None) => test,
            (Some(a), Some(b)) => Some(self.push(NodeKind::Binary(BinaryOp::And, a, b), 1, span)),
        }
    }

    /// The OR of `tests`, or false if there are none.
    fn any(&mut self, tests: Vec<NodeId>, span: Span) -> NodeId {
        let mut tests = tests.into_iter();
        let Some(first) = tests.next() else {
            return self.push_const(Bits::from_bool(false), span);
        };
        tests.fold(first, |a, b| {
            self.push(NodeKind::Binary(BinaryOp::Or, a, b), 1, span)
        })
    }

    /// Whether a `match` is a generate construct, which its scrutinee decides.
    pub(super) fn match_kind<'e>(
        &mut self,
        scrutinee: &'e ast::Expr,
        arms: &'e [ast::MatchArm],
        span: Span,
    ) -> ElabResult<MatchKind<'e>> {
        match evaluate(scrutinee, self.names())? {
            Eval::Value(value) => {
                let (alternatives, last) =
                    generate_chain(value, arms, span, self.names(), Mode::Hardware)?;
                Ok(MatchKind::Generate { alternatives, last })
            }
            Eval::Runtime { .. } => Ok(MatchKind::Hardware),
        }
    }

    /// The hardware scrutinee of a `match` and each arm's pattern checked
    /// against its type, or `NonExhaustiveMatch` if the unguarded arms miss a value.
    fn check_match<'e>(
        &mut self,
        scrutinee: &ast::Expr,
        arms: &'e [ast::MatchArm],
        span: Span,
    ) -> ElabResult<(Value, Vec<Checked<'e>>)> {
        let value = self.lower_expr(scrutinee, None)?;
        if super::facts::recording() {
            let resolver = self.elaborator.resolver;
            let item = value
                .ty
                .origin()
                .and_then(|(key, _)| resolver.by_key(&key))
                .map(|item| resolver.item(item).at.2);
            if let Some(item) = item {
                super::facts::record_scrutinee(scrutinee.span, item);
            }
        }
        let checked = arms
            .iter()
            .map(|arm| self.check_pattern(&arm.pattern, value.ty, Site::Arm))
            .collect::<ElabResult<Vec<_>>>()?;

        let unguarded: Vec<Pat> = arms
            .iter()
            .zip(&checked)
            .filter(|(arm, _)| arm.guard.is_none())
            .map(|(_, checked)| checked.pat.clone())
            .collect();
        if !self.exhaustive(&unguarded, value.ty, span)? {
            return Err(error(
                ElabErrorKind::NonExhaustiveMatch {
                    ty: type_symbol(value.ty),
                },
                span,
            ));
        }
        self.check_reachable(arms, &checked, value.ty, span);
        Ok((value, checked))
    }

    /// Checks which arms of the hardware `match` at `span`, on a value of
    /// `ty`, a value reaches. An arm with `p | q` that one reaches is checked
    /// alternative by alternative. A `match` in `std` is not checked.
    ///
    /// The check takes no steps of the budget. If it would run out of them,
    /// every arm counts as reached.
    fn check_reachable(&mut self, arms: &[ast::MatchArm], checked: &[Checked], ty: Ty, span: Span) {
        if span.source.std_index().is_some() {
            return;
        }
        let steps = self.budget.steps();

        // Each arm's alternatives, or its whole pattern, and where each is written.
        let written: Vec<Vec<(&Pat, Span)>> = arms
            .iter()
            .zip(checked)
            .map(|(arm, checked)| match (&checked.pat, &arm.pattern.kind) {
                (Pat::Or(pats), PatternKind::Or(alternatives)) => pats
                    .iter()
                    .zip(alternatives)
                    .map(|(pat, alternative)| (pat, alternative.span))
                    .collect(),
                _ => vec![(&checked.pat, arm.pattern.span)],
            })
            .collect();
        let mut rows = Vec::new();
        for (index, (arm, alternatives)) in arms.iter().zip(&written).enumerate() {
            for &(pat, _) in alternatives {
                rows.push(ArmRow {
                    pats: vec![pat],
                    arm: index,
                    alternative: rows.len(),
                    takes: arm.guard.is_none(),
                });
            }
        }
        let mut reached = vec![false; rows.len()];
        if self
            .coverage(span)
            .reach(rows, &[ty], &mut reached)
            .is_err()
        {
            reached.fill(true);
        }

        // The patterns of the arms without guards so far, and where each is written.
        let mut earlier: Vec<(&Pat, Span)> = Vec::new();
        let mut first = 0;
        for ((arm, checked), alternatives) in arms.iter().zip(checked).zip(&written) {
            let at = arm.pattern.span;
            let reached = &reached[first..first + alternatives.len()];
            first += alternatives.len();

            if !reached.contains(&true) {
                let cover = self.cover(&earlier, &checked.pat, ty, span);
                self.add_arm(false, at, Some(cover));
            } else {
                self.add_arm(false, at, None);
            }
            if reached.contains(&true) && alternatives.len() > 1 {
                for (index, (&(pat, at), reached)) in alternatives.iter().zip(reached).enumerate() {
                    let cover = (!reached).then(|| {
                        let before = earlier.iter().chain(&alternatives[..index]);
                        let rows: Vec<(&Pat, Span)> = before.copied().collect();
                        self.cover(&rows, pat, ty, span)
                    });
                    self.add_arm(true, at, cover);
                }
            }

            if arm.guard.is_none() {
                earlier.push((&checked.pat, at));
            }
        }
        self.budget.restore(steps);
    }

    /// Records whether a value reaches the arm whose pattern is at `span`,
    /// or the `alternative` there: `cover` keeps every value from it.
    fn add_arm(&mut self, alternative: bool, span: Span, cover: Option<Cover>) {
        let reached = Reads::Known(cover.is_none());
        let warning = unreachable_arm(alternative, span, cover);
        self.elaborator.usage.add(warning, None, reached);
    }

    /// What keeps every value of `ty` from reaching `pat`, which none
    /// reaches after the patterns in `earlier`. If finding the one earlier
    /// pattern that covers it runs out of steps, they cover it together.
    fn cover(&mut self, earlier: &[(&Pat, Span)], pat: &Pat, ty: Ty, span: Span) -> Cover {
        let mut coverage = self.coverage(span);
        let mut find = || {
            if !coverage.useful(Vec::new(), vec![pat], &[ty])? {
                return Ok(Cover::Empty);
            }
            for &(row, at) in earlier {
                if !coverage.useful(vec![vec![row]], vec![pat], &[ty])? {
                    return Ok(Cover::By(at));
                }
            }
            Ok(Cover::Together)
        };
        let found: ElabResult<Cover> = find();
        found.unwrap_or(Cover::Together)
    }

    /// The coverage check of the `match` or `let` at `span`.
    fn coverage(&self, span: Span) -> Coverage<'_> {
        Coverage {
            budget: &self.budget,
            owner: &self.written,
            span: self.loop_span.unwrap_or(span),
        }
    }

    /// Whether every value of `ty` matches one of `rows`. Each comparison of a
    /// region of integer values with a row is a step of elaboration.
    fn exhaustive(&mut self, rows: &[Pat], ty: Ty, span: Span) -> ElabResult<bool> {
        let matrix = rows.iter().map(|pat| vec![pat]).collect();
        Ok(!self.coverage(span).uncovered(matrix, &[ty])?)
    }

    /// The values `checked` binds in `scrutinee`. None may repeat a name of the module body.
    fn arm_values(
        &mut self,
        checked: &Checked,
        scrutinee: Value,
    ) -> ElabResult<Vec<(Symbol, Value)>> {
        let mut values = Vec::new();
        for &(name, lo, ty) in &checked.bindings {
            self.check_local_name(name)?;
            values.push((name.value.clone(), self.slice(scrutinee, lo, ty, name.span)));
        }
        Ok(values)
    }

    /// What selects `arm` among the arms left: its pattern's condition and,
    /// where that holds, its guard, with the arm's bindings in scope. `None`
    /// if it takes every value that reaches it, as the `last` arm does
    /// without a guard.
    fn arm_test(
        &mut self,
        arm: &ast::MatchArm,
        checked: &Checked,
        scrutinee: Value,
        last: bool,
    ) -> ElabResult<Option<NodeId>> {
        let span = arm.pattern.span;
        let test = if last && arm.guard.is_none() {
            None
        } else {
            self.condition(&checked.pat, scrutinee, span)
        };
        if let Some(test) = test {
            self.decide(test, span);
        }
        let Some(guard) = &arm.guard else {
            return Ok(test);
        };
        let Some(test) = test else {
            return self.lower_guard(guard).map(Some);
        };
        let guard = self.on_path(test, true, |this| this.lower_guard(guard))?;
        let unmatched = self.push_const(Bits::from_bool(false), span);
        let select = NodeKind::Mux {
            select: test,
            then: guard,
            otherwise: unmatched,
        };
        Ok(Some(self.push(select, 1, span)))
    }

    /// A guard that reads hardware, as a `bool`.
    fn lower_guard(&mut self, guard: &ast::Expr) -> ElabResult<NodeId> {
        let lowered = self.lower_expr(guard, Some(Ty::Bool))?;
        self.expect_type(lowered, Ty::Bool, guard.span)?;
        self.decide(lowered.node, guard.span);
        Ok(lowered.node)
    }

    /// A `match` expression: a generate `match`'s chain, else a priority
    /// chain of muxes in arm order.
    pub(super) fn lower_match_expr(
        &mut self,
        scrutinee: &ast::Expr,
        arms: &[ast::MatchArm],
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        if let MatchKind::Generate { alternatives, last } =
            self.match_kind(scrutinee, arms, span)?
        {
            return self.lower_chain_expr(&alternatives, &last, expected, span);
        }

        let (value, checked) = self.check_match(scrutinee, arms, span)?;
        let mut ty: Option<Ty> = None;
        let mut lowered: Vec<(Option<NodeId>, Option<Value>)> = Vec::new();
        // The arms before the first with a type of its own take its type,
        // so their values are lowered after it.
        let typed = match expected {
            Some(_) => 0,
            None => self.first_typed_arm(arms.iter().map(|arm| &arm.body)),
        };
        let mut deferred = Vec::new();
        // Each arm runs where no earlier arm matched. Those after one that
        // takes every value never run, so nothing in them decides anything.
        let depth = self.path.len();
        let mut reached = None;
        let mut decided = Vec::new();
        for (index, (arm, checked)) in arms.iter().zip(&checked).enumerate() {
            let start = self.decisions.len();
            let bindings = self.arm_values(checked, value)?;
            let mark = self.open_locals();
            for (name, value) in &bindings {
                self.bind_local(name.clone(), Local::Value(*value));
            }
            let last = index + 1 == arms.len();
            let arm_value = match index < typed {
                true => self
                    .arm_test(arm, checked, value, last)
                    .map(|test| (test, None)),
                false => self
                    .lower_arm(arm, checked, value, last, ty.or(expected))
                    .map(|(test, body)| (test, Some(body))),
            };
            self.close_locals(mark);

            let (test, body) = arm_value.inspect_err(|_| self.path.truncate(depth))?;
            if body.is_none() {
                let mut path = self.path.clone();
                path.extend(test.map(|test| (test, true)));
                deferred.push(DeferredArm {
                    index,
                    body: &arm.body,
                    bindings: bindings
                        .into_iter()
                        .map(|(name, value)| (name, Local::Value(value)))
                        .collect(),
                    path,
                });
            }
            match test {
                Some(test) => self.path.push((test, false)),
                None => {
                    reached.get_or_insert(index);
                }
            }
            if let Some(body) = body {
                if let Some(ty) = ty {
                    self.expect_type(body, ty, arm.body.span)?;
                }
                ty.get_or_insert(body.ty);
            }
            lowered.push((test, body));
            decided.push((index, start..self.decisions.len()));

            if index == typed {
                let ty = ty.expect("the arm has a type of its own");
                for arm in std::mem::take(&mut deferred) {
                    let start = self.decisions.len();
                    let body = self
                        .lower_deferred_arm(&arm, ty)
                        .inspect_err(|_| self.path.truncate(depth))?;
                    lowered[arm.index].1 = Some(body);
                    decided.push((arm.index, start..self.decisions.len()));
                }
            }
        }
        self.path.truncate(depth);
        if let Some(reached) = reached {
            let unreached: Vec<_> = decided
                .into_iter()
                .filter(|(index, _)| *index > reached)
                .map(|(_, range)| range)
                .collect();
            drop_decisions(&mut self.decisions, &unreached);
        }
        let lowered: Vec<(Option<NodeId>, Value)> = lowered
            .into_iter()
            .map(|(test, body)| (test, body.expect("every arm is lowered")))
            .collect();

        // An arm that takes every value reaching it ends the chain.
        let ty = ty.expect("an exhaustive `match` has arms");
        let mut result: Option<NodeId> = None;
        for (test, body) in lowered.into_iter().rev() {
            result = Some(match test {
                None => body.node,
                Some(select) => {
                    let otherwise = match result {
                        Some(otherwise) => otherwise,
                        None => self.push(NodeKind::Poison, ty.width(), span),
                    };
                    self.push(
                        NodeKind::Mux {
                            select,
                            then: body.node,
                            otherwise,
                        },
                        ty.width(),
                        span,
                    )
                }
            });
        }
        Ok(Value {
            node: result.expect("an exhaustive `match` has arms"),
            ty,
        })
    }

    /// A generate `match` expression: `g_1 ? v_1 : (g_2 ? v_2 : ... v_last)`,
    /// where `g_i` is the guard of alternative i. Each arm sees its binding as
    /// a compile-time value.
    fn lower_chain_expr(
        &mut self,
        alternatives: &[ChainArm],
        last: &ChainArm,
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        let mut ty: Option<Ty> = None;
        let mut lowered: Vec<(Option<NodeId>, Option<Value>)> = Vec::new();
        let chain: Vec<&ChainArm> = alternatives.iter().chain([last]).collect();
        // The arms before the first with a type of its own take its type,
        // so their values are lowered after it.
        let typed = match expected {
            Some(_) => 0,
            None => self.first_typed_chain_arm(&chain),
        };
        let mut deferred = Vec::new();
        let depth = self.path.len();
        for (index, chained) in chain.into_iter().enumerate() {
            // The last arm's guard, if it has one, was true at elaboration.
            let guard = chained
                .arm
                .guard
                .as_ref()
                .filter(|_| index < alternatives.len());
            for (name, _) in &chained.bindings {
                self.check_local_name(name)?;
            }
            let mark = self.open_locals();
            for (name, value) in &chained.bindings {
                self.bind_local(name.value.clone(), Local::Variable(value.clone()));
            }
            let arm_value = match index < typed {
                true => guard
                    .map(|guard| self.lower_guard(guard))
                    .transpose()
                    .map(|guard| (guard, None)),
                false => self
                    .lower_chain_arm(guard, &chained.arm.body, ty.or(expected))
                    .map(|(guard, body)| (guard, Some(body))),
            };
            self.close_locals(mark);

            let (guard, body) = arm_value.inspect_err(|_| self.path.truncate(depth))?;
            if body.is_none() {
                let mut path = self.path.clone();
                path.extend(guard.map(|guard| (guard, true)));
                deferred.push(DeferredArm {
                    index,
                    body: &chained.arm.body,
                    bindings: chained
                        .bindings
                        .iter()
                        .map(|(name, value)| (name.value.clone(), Local::Variable(value.clone())))
                        .collect(),
                    path,
                });
            }
            if let Some(guard) = guard {
                self.path.push((guard, false));
            }
            if let Some(body) = body {
                if let Some(ty) = ty {
                    self.expect_type(body, ty, chained.arm.body.span)?;
                }
                ty.get_or_insert(body.ty);
            }
            lowered.push((guard, body));

            if index == typed {
                let ty = ty.expect("the arm has a type of its own");
                for arm in std::mem::take(&mut deferred) {
                    let body = self
                        .lower_deferred_arm(&arm, ty)
                        .inspect_err(|_| self.path.truncate(depth))?;
                    lowered[arm.index].1 = Some(body);
                }
            }
        }

        self.path.truncate(depth);
        let mut lowered: Vec<(Option<NodeId>, Value)> = lowered
            .into_iter()
            .map(|(guard, body)| (guard, body.expect("every arm is lowered")))
            .collect();
        let (_, last_value) = lowered.pop().expect("the chain ends at an arm");
        let mut result = last_value.node;
        for (guard, body) in lowered.into_iter().rev() {
            let select = guard.expect("an alternative's guard reads hardware");
            let mux = NodeKind::Mux {
                select,
                then: body.node,
                otherwise: result,
            };
            result = self.push(mux, last_value.ty.width(), span);
        }
        Ok(Value {
            node: result,
            ty: last_value.ty,
        })
    }

    /// The index of the first of `bodies` with a type of its own, or 0 if none has one.
    fn first_typed_arm<'b>(&self, bodies: impl Iterator<Item = &'b ast::Expr>) -> usize {
        let mut bodies = bodies;
        bodies
            .position(|body| !self.takes_context_type(body))
            .unwrap_or(0)
    }

    /// The index of the first of `chain`'s arms with a type of its own, each
    /// seen with its bindings, or 0 if none has one.
    fn first_typed_chain_arm(&mut self, chain: &[&ChainArm]) -> usize {
        chain
            .iter()
            .position(|chained| {
                let mark = self.open_locals();
                for (name, value) in &chained.bindings {
                    self.bind_local(name.value.clone(), Local::Variable(value.clone()));
                }
                let typed = !self.takes_context_type(&chained.arm.body);
                self.close_locals(mark);
                typed
            })
            .unwrap_or(0)
    }

    /// Lowers the value of `arm` as `ty`, on the path and with the bindings it had.
    fn lower_deferred_arm(&mut self, arm: &DeferredArm, ty: Ty) -> ElabResult<Value> {
        let path = std::mem::replace(&mut self.path, arm.path.clone());
        let mark = self.open_locals();
        for (name, local) in &arm.bindings {
            self.bind_local(name.clone(), local.clone());
        }
        let body = self.lower_expr(arm.body, Some(ty));
        self.close_locals(mark);
        self.path = path;
        let body = body?;
        self.expect_type(body, ty, arm.body.span)?;
        Ok(body)
    }

    /// The lowered guard, if any, and value of one arm of a generate `match` expression.
    fn lower_chain_arm(
        &mut self,
        guard: Option<&ast::Expr>,
        body: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<(Option<NodeId>, Value)> {
        let guard = guard.map(|guard| self.lower_guard(guard)).transpose()?;
        let body = match guard {
            Some(guard) => self.on_path(guard, true, |this| this.lower_expr(body, expected))?,
            None => self.lower_expr(body, expected)?,
        };
        Ok((guard, body))
    }

    /// The test and value of one arm of a hardware `match` expression, with its bindings in scope.
    fn lower_arm(
        &mut self,
        arm: &ast::MatchArm,
        checked: &Checked,
        scrutinee: Value,
        last: bool,
        expected: Option<Ty>,
    ) -> ElabResult<(Option<NodeId>, Value)> {
        let test = self.arm_test(arm, checked, scrutinee, last)?;
        let body = match test {
            Some(test) => self.on_path(test, true, |this| this.lower_expr(&arm.body, expected))?,
            None => self.lower_expr(&arm.body, expected)?,
        };
        Ok((test, body))
    }

    /// A `match` statement in a `comb` block: a generate `match`'s chain, else
    /// `if c_1 { arm_1 } else if c_2 { arm_2 } ...`.
    pub(super) fn lower_comb_match(
        &mut self,
        scrutinee: &ast::Expr,
        arms: &[ast::MatchArm],
        span: Span,
    ) -> ElabResult<()> {
        if let MatchKind::Generate { alternatives, last } =
            self.match_kind(scrutinee, arms, span)?
        {
            return self.lower_comb_chain(&alternatives, &last, span);
        }

        let (value, checked) = self.check_match(scrutinee, arms, span)?;
        let arms: Vec<(&ast::MatchArm, &Checked)> = arms.iter().zip(&checked).collect();
        self.lower_comb_arms(&arms, value, span)
    }

    /// A generate `match` statement from the first of `alternatives`:
    /// `if g_1 { arm_1 } else if g_2 { arm_2 } ... else { last }`, where `g_i`
    /// is the guard of alternative i.
    fn lower_comb_chain(
        &mut self,
        alternatives: &[ChainArm],
        last: &ChainArm,
        span: Span,
    ) -> ElabResult<()> {
        let Some((chained, rest)) = alternatives.split_first() else {
            let scope = self.chain_scope(last)?;
            self.comb().scopes.push(scope);
            self.lower_comb_control(&last.arm.body)?;
            self.comb().scopes.pop();
            return Ok(());
        };

        let scope = self.chain_scope(chained)?;
        self.comb().scopes.push(scope);
        let guard = chained.arm.guard.as_ref();
        let guard = guard.expect("an alternative's guard reads hardware");
        let select = self.lower_guard(guard)?;

        let before = self.comb().env.clone();
        let held = self.comb().held.clone();
        self.on_path(select, true, |this| {
            this.lower_comb_control(&chained.arm.body)
        })?;
        self.comb().scopes.pop();
        let then_env = std::mem::replace(&mut self.comb().env, before);
        let then_held = std::mem::replace(&mut self.comb().held, held);
        self.on_path(select, false, |this| {
            this.lower_comb_chain(rest, last, span)
        })?;
        let else_env = std::mem::take(&mut self.comb().env);

        let merged = self.merge(select, &then_env, &else_env, span);
        let comb = self.comb();
        comb.env = merged;
        comb.held = Comb::join(&then_held, &comb.held);
        Ok(())
    }

    /// The `comb` scope of an arm of a generate `match`, which holds its bindings.
    pub(super) fn chain_scope(&self, chained: &ChainArm) -> ElabResult<HashMap<Symbol, Local>> {
        let mut scope = HashMap::new();
        for (name, value) in &chained.bindings {
            self.check_local_name(name)?;
            if scope.contains_key(&name.value) {
                return Err(error(
                    ElabErrorKind::DuplicateName(name.value.clone()),
                    name.span,
                ));
            }
            scope.insert(name.value.clone(), Local::Variable(value.clone()));
        }
        Ok(scope)
    }

    /// The arms of a hardware `match` statement from the first in `arms`,
    /// each tested only where the ones before it didn't match.
    fn lower_comb_arms(
        &mut self,
        arms: &[(&ast::MatchArm, &Checked)],
        scrutinee: Value,
        span: Span,
    ) -> ElabResult<()> {
        let Some((&(arm, checked), rest)) = arms.split_first() else {
            // Every value matched an earlier arm, so every target counts as
            // assigned here. No write port runs on this path.
            let slots = self.comb().slot_types();
            let env = slots
                .into_iter()
                .enumerate()
                .map(|(slot, ty)| match self.comb().write_part(slot) {
                    Some(_) => None,
                    None => Some(self.push(NodeKind::Poison, ty.width(), span)),
                })
                .collect();
            let comb = self.comb();
            comb.env = env;
            comb.held = Vec::new();
            return Ok(());
        };

        let scope = self
            .arm_values(checked, scrutinee)?
            .into_iter()
            .map(|(name, value)| (name, Local::Value(value)))
            .collect();
        self.comb().scopes.push(scope);
        let select = self.arm_test(arm, checked, scrutinee, rest.is_empty())?;

        let before = self.comb().env.clone();
        let held = self.comb().held.clone();
        match select {
            Some(select) => {
                self.on_path(select, true, |this| this.lower_comb_control(&arm.body))?
            }
            None => self.lower_comb_control(&arm.body)?,
        }
        self.comb().scopes.pop();
        let then_env = std::mem::replace(&mut self.comb().env, before);
        let then_held = std::mem::replace(&mut self.comb().held, held);

        let Some(select) = select else {
            // The arms after one that takes every value are checked, but
            // never run, so nothing in them decides or reads anything.
            if !rest.is_empty() {
                let reached = self.decisions.len();
                let reads = self.read_state();
                self.lower_comb_arms(rest, scrutinee, span)?;
                self.decisions.truncate(reached);
                self.restore_reads(reads);
            }
            let comb = self.comb();
            comb.env = then_env;
            comb.held = then_held;
            return Ok(());
        };
        self.on_path(select, false, |this| {
            this.lower_comb_arms(rest, scrutinee, span)
        })?;
        let else_env = std::mem::take(&mut self.comb().env);

        let merged = self.merge(select, &then_env, &else_env, span);
        let comb = self.comb();
        comb.env = merged;
        comb.held = Comb::join(&then_held, &comb.held);
        Ok(())
    }
}

/// The chain of a generate `match` on `value`, with guards evaluated in
/// `mode`. It acts like an `if` chain over the arms whose pattern matches the
/// value: a guard is evaluated with its arm's bindings, one that reads
/// hardware makes its arm an alternative, and the chain ends at the first
/// arm whose guard is absent or true. Returns the alternatives, then that arm.
pub(super) fn generate_chain<'e>(
    value: Comptime,
    arms: &'e [ast::MatchArm],
    span: Span,
    names: Names,
    mode: Mode,
) -> ElabResult<(Vec<ChainArm<'e>>, ChainArm<'e>)> {
    // The arms after the one that ends the chain are never checked.
    let ty = type_name(&value);
    let mut alternatives = Vec::new();
    for arm in arms {
        let mut bindings = Vec::new();
        if !generate_matches(&arm.pattern, &value, &ty, names, &mut bindings)? {
            continue;
        }
        let chained = ChainArm { arm, bindings };
        let Some(guard) = &arm.guard else {
            return Ok((alternatives, chained));
        };

        let mut locals = names.locals.to_vec();
        for (name, value) in &chained.bindings {
            locals.push((name.value.clone(), Local::Variable(value.clone())));
        }
        let guarded = Names {
            locals: &locals,
            ..names
        };
        match condition(guard, guarded, mode)? {
            Some(true) => return Ok((alternatives, chained)),
            Some(false) => {}
            None => alternatives.push(chained),
        }
    }
    Err(error(ElabErrorKind::NonExhaustiveMatch { ty }, span))
}

/// The names `pattern` of a `let` binds in compile-time `value`, or `None`
/// if the value doesn't match it.
pub(super) fn bind_comptime<'p>(
    pattern: &'p ast::Pattern,
    value: &Comptime,
    names: Names,
) -> ElabResult<Option<Vec<(&'p ast::Ident, Comptime)>>> {
    let mut bindings = Vec::new();
    let ty = type_name(value);
    let matched = let_matches(pattern, value, &ty, names, &mut bindings)?;
    Ok(matched.then_some(bindings))
}

/// How messages name the type of a compile-time value: `bool`, the
/// narrowest integer type holding an integer, `str`, or the type of a constant.
pub(super) fn type_name(value: &Comptime) -> Symbol {
    let width = |bits: u64| u32::try_from(bits.max(1)).unwrap_or(u32::MAX);
    let listed = |elements: &[Comptime]| {
        let names: Vec<String> = elements.iter().map(part_name).collect();
        names.join(", ")
    };
    let name = match value {
        Comptime::Bool(_) => "bool".to_owned(),
        Comptime::Int(value) if value.sign() == Sign::Minus => {
            Ty::S(width((-value - 1u8).bits() + 1)).to_string()
        }
        Comptime::Int(value) => Ty::U(width(value.bits())).to_string(),
        Comptime::Str(_) => "str".to_owned(),
        Comptime::Tuple(elements) if elements.len() == 1 => format!("({},)", listed(elements)),
        Comptime::Tuple(elements) => format!("({})", listed(elements)),
        Comptime::Array(elements) => match elements.first() {
            Some(first) => format!("[{}; {}]", part_name(first), elements.len()),
            None => "[_; 0]".to_owned(),
        },
        Comptime::Function(function) => format!("fn {}", function.name()),
        Comptime::Constant { ty, .. } => ty.to_string(),
    };
    Symbol::from(name.as_str())
}

/// How `type_name` names a part of a tuple or array: an integer is `int`
/// or `uint`.
fn part_name(value: &Comptime) -> String {
    match value {
        Comptime::Int(value) if value.sign() == Sign::Minus => "int".to_owned(),
        Comptime::Int(_) => "uint".to_owned(),
        _ => type_name(value).to_string(),
    }
}

/// Whether the pattern of a `let` matches `value`. Every name binds.
fn let_matches<'p>(
    pattern: &'p ast::Pattern,
    value: &Comptime,
    ty: &Symbol,
    names: Names,
    bindings: &mut Vec<(&'p ast::Ident, Comptime)>,
) -> ElabResult<bool> {
    if let PatternKind::Path(path) = &pattern.kind
        && let Some(name) = path.as_single()
    {
        bindings.push((name, value.clone()));
        return Ok(true);
    }
    matches_value(pattern, value, ty, names, Site::Let, bindings)
}

/// Whether compile-time `value` matches `pattern` of a generate `match`,
/// whose names that aren't constants bind. `ty` names the value's type in errors.
fn generate_matches<'p>(
    pattern: &'p ast::Pattern,
    value: &Comptime,
    ty: &Symbol,
    names: Names,
    bindings: &mut Vec<(&'p ast::Ident, Comptime)>,
) -> ElabResult<bool> {
    matches_value(pattern, value, ty, names, Site::Arm, bindings)
}

/// Whether `value` matches `pattern` written at `site`, collecting the names it binds.
fn matches_value<'p>(
    pattern: &'p ast::Pattern,
    value: &Comptime,
    ty: &Symbol,
    names: Names,
    site: Site,
    bindings: &mut Vec<(&'p ast::Ident, Comptime)>,
) -> ElabResult<bool> {
    let mismatch = || {
        error(
            ElabErrorKind::PatternMismatch { ty: ty.clone() },
            pattern.span,
        )
    };
    let part = |pattern: &'p ast::Pattern,
                value: &Comptime,
                bindings: &mut Vec<(&'p ast::Ident, Comptime)>| {
        let ty = type_name(value);
        match site {
            Site::Let => let_matches(pattern, value, &ty, names, bindings),
            Site::Arm => matches_value(pattern, value, &ty, names, site, bindings),
        }
    };

    // A literal pattern doesn't cover every value, so a `let` never matches it.
    let literal = matches!(
        pattern.kind,
        PatternKind::Int { .. }
            | PatternKind::BitPattern(_)
            | PatternKind::Bool(_)
            | PatternKind::String(_)
            | PatternKind::Range { .. }
    );
    if literal && site == Site::Let {
        matches_value(pattern, value, ty, names, Site::Arm, bindings)?;
        return Ok(false);
    }

    match (&pattern.kind, value) {
        (PatternKind::Wildcard, _) => Ok(true),
        (PatternKind::Path(path), _) => {
            let Some(name) = path.as_single() else {
                return matches_variant(
                    pattern,
                    path,
                    Shape::Unit,
                    value,
                    ty,
                    names,
                    site,
                    bindings,
                );
            };
            let Some(constant) = names.constant(name)? else {
                // A name binds the whole value.
                bindings.push((name, value.clone()));
                return Ok(true);
            };
            match (constant.value, value) {
                (Comptime::Int(constant), Comptime::Int(value)) => Ok(constant == *value),
                (Comptime::Int(_), Comptime::Bool(_)) => {
                    Err(error(ElabErrorKind::IntegerAsBool, pattern.span))
                }
                (Comptime::Bool(constant), Comptime::Bool(value)) => Ok(constant == *value),
                (Comptime::Bool(_), Comptime::Int(_)) => Err(mismatch()),
                (constant, value) => value::equal(value, &constant, pattern.span),
            }
        }
        (
            PatternKind::Int { .. } | PatternKind::Range { .. } | PatternKind::BitPattern(_),
            Comptime::Bool(_),
        ) => Err(error(ElabErrorKind::IntegerAsBool, pattern.span)),
        (
            PatternKind::Int {
                value: literal,
                negative,
            },
            Comptime::Int(value),
        ) => Ok(literal_value(literal, *negative) == *value),
        (
            PatternKind::Range {
                start,
                end,
                inclusive,
            },
            Comptime::Int(value),
        ) => {
            let (lo, end) = (range_end(start), range_end(end));
            let before_end = if *inclusive {
                *value <= end
            } else {
                *value < end
            };
            Ok(lo <= *value && before_end)
        }
        // A `w`-bit pattern holds only the values from 0 up to `2^w - 1`.
        (PatternKind::BitPattern(written), Comptime::Int(value)) => {
            let fits = value.sign() != Sign::Minus && value.bits() <= u64::from(written.width);
            let masked = value & BigInt::from(written.mask.clone());
            Ok(fits && masked == BigInt::from(written.value.clone()))
        }
        (PatternKind::Bool(written), Comptime::Bool(value)) => Ok(written == value),
        (PatternKind::String(written), Comptime::Str(value)) => Ok(**written == *value.as_str()),
        (PatternKind::Tuple(elements), _)
            if matches!(
                value,
                Comptime::Tuple(_)
                    | Comptime::Constant {
                        ty: Ty::Tuple { .. },
                        ..
                    }
            ) =>
        {
            let parts = value::parts(value).expect("a tuple has parts");
            if parts.len() != elements.len() {
                return Err(mismatch());
            }
            let mut matched = true;
            for (element, (_, part_value)) in elements.iter().zip(&parts) {
                matched &= part(element, part_value, bindings)?;
            }
            Ok(matched)
        }
        (
            PatternKind::Struct {
                path,
                fields,
                has_rest,
            },
            Comptime::Constant {
                ty: struct_ty @ Ty::Struct { .. },
                ..
            },
        ) => {
            let named = named_path(path, names.types, names)?;
            if path.as_single().is_none() && !matches!(named, Some((_, []))) {
                let shape = Shape::Struct {
                    fields,
                    has_rest: *has_rest,
                };
                return matches_variant(pattern, path, shape, value, ty, names, site, bindings);
            }
            if !named.is_some_and(|(named, _)| named.names(*struct_ty)) {
                return Err(mismatch());
            }
            let parts = value::parts(value).expect("a struct has parts");
            let parts = struct_parts(*struct_ty, &parts);
            matches_fields(
                pattern, fields, *has_rest, &parts, *struct_ty, part, bindings,
            )
        }
        (
            PatternKind::Struct {
                path,
                fields,
                has_rest,
            },
            _,
        ) => {
            let shape = Shape::Struct {
                fields,
                has_rest: *has_rest,
            };
            matches_variant(pattern, path, shape, value, ty, names, site, bindings)
        }
        (PatternKind::TupleStruct { path, elements }, _) => {
            let shape = Shape::Tuple(elements);
            matches_variant(pattern, path, shape, value, ty, names, site, bindings)
        }
        (PatternKind::Or(alternatives), _) => {
            let mut matches = false;
            for alternative in alternatives {
                let mut inner = Vec::new();
                matches |= matches_value(alternative, value, ty, names, site, &mut inner)?;
                if let Some((name, _)) = inner.first() {
                    return Err(binding_in_alternative(name));
                }
            }
            Ok(matches)
        }
        _ => Err(mismatch()),
    }
}

/// The parts of a struct constant with their types, for `matches_fields`.
fn struct_parts(ty: Ty, values: &[(Option<Symbol>, Comptime)]) -> Vec<(Part, Comptime)> {
    ty.parts()
        .expect("a struct has parts")
        .into_iter()
        .zip(values.iter().map(|(_, value)| value.clone()))
        .collect()
}

/// Whether the `fields` of a struct pattern match `parts`, the parts of
/// struct or variant `ty` with their values. `part` matches one of them.
fn matches_fields<'p>(
    pattern: &ast::Pattern,
    fields: &'p [ast::FieldPattern],
    has_rest: bool,
    parts: &[(Part, Comptime)],
    ty: Ty,
    part: impl Fn(&'p ast::Pattern, &Comptime, &mut Vec<(&'p ast::Ident, Comptime)>) -> ElabResult<bool>,
    bindings: &mut Vec<(&'p ast::Ident, Comptime)>,
) -> ElabResult<bool> {
    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    let mut matched = true;
    for field in fields {
        if let Some(first) = seen.insert(&field.name.value, field.name.span) {
            return Err(duplicate(&field.name.value, first, field.name.span));
        }
        let Some((_, value)) = parts
            .iter()
            .find(|(part, _)| part.name.as_ref() == Some(&field.name.value))
        else {
            return Err(error(
                ElabErrorKind::UnknownName(field.name.value.clone()),
                field.name.span,
            ));
        };
        match &field.pattern {
            Some(inner) => matched &= part(inner, value, bindings)?,
            // `x` is short for `x: x`.
            None => bindings.push((&field.name, value.clone())),
        }
    }

    if !has_rest
        && let Some((missing, _)) = parts.iter().find(|(part, _)| {
            part.name
                .as_ref()
                .is_some_and(|name| !seen.contains_key(name))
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
    Ok(matched)
}

/// Whether enum constant `value` matches variant pattern `path`, written in `shape`.
#[allow(clippy::too_many_arguments)]
fn matches_variant<'p>(
    pattern: &'p ast::Pattern,
    path: &'p ast::Path,
    shape: Shape<'p>,
    value: &Comptime,
    ty: &Symbol,
    names: Names,
    site: Site,
    bindings: &mut Vec<(&'p ast::Ident, Comptime)>,
) -> ElabResult<bool> {
    let mismatch = || {
        error(
            ElabErrorKind::PatternMismatch { ty: ty.clone() },
            pattern.span,
        )
    };
    let Comptime::Constant {
        ty: enum_ty @ Ty::Enum { .. },
        bits,
    } = value
    else {
        return Err(mismatch());
    };
    let Some((named, rest)) = named_path(path, names.types, names)? else {
        return Err(mismatch());
    };
    let variant = match rest {
        [variant] => variant,
        [] => return Err(mismatch()),
        [_, extra, ..] => {
            return Err(error(
                ElabErrorKind::UnknownName(extra.value.clone()),
                extra.span,
            ));
        }
    };
    if !named.names(*enum_ty) {
        return Err(mismatch());
    }
    let definition = enum_ty.as_enum().expect("an enum type");
    let Some(index) = definition.variant(&variant.value) else {
        return Err(error(
            ElabErrorKind::UnknownName(variant.value.clone()),
            variant.span,
        ));
    };

    let declared = &definition.variants[index];
    let (held, payload) = value::variant_of(*enum_ty, bits);
    let part = |pattern: &'p ast::Pattern,
                value: &Comptime,
                bindings: &mut Vec<(&'p ast::Ident, Comptime)>| {
        let ty = type_name(value);
        match site {
            Site::Let => let_matches(pattern, value, &ty, names, bindings),
            Site::Arm => matches_value(pattern, value, &ty, names, site, bindings),
        }
    };
    let parts: Vec<(Part, Comptime)> = definition.parts(index).into_iter().zip(payload).collect();
    // In a `let`, a variant pattern covers every value only if it names the only variant.
    let covers = site == Site::Arm || definition.variants.len() == 1;
    let mut matched = held == index && covers;
    match (shape, declared.form) {
        (Shape::Unit, Form::Unit) => {}
        (Shape::Tuple(elements), Form::Tuple) => {
            if elements.len() != parts.len() {
                return Err(mismatch());
            }
            // The payload of another variant doesn't exist, so its parts aren't matched.
            if matched {
                for (element, (_, value)) in elements.iter().zip(&parts) {
                    matched &= part(element, value, bindings)?;
                }
            }
        }
        (Shape::Struct { fields, has_rest }, Form::Struct) if matched => {
            matched &= matches_fields(pattern, fields, has_rest, &parts, *enum_ty, part, bindings)?;
        }
        (Shape::Struct { .. }, Form::Struct) => {}
        (_, form) => {
            return Err(error(
                ElabErrorKind::VariantForm {
                    variant: declared.name.clone(),
                    form: form.name(),
                },
                pattern.span,
            ));
        }
    }
    Ok(matched)
}

/// A pattern of a hardware scrutinee of type `ty`, as a constant names it.
fn constant_pattern(value: &Comptime, ty: Ty, span: Span) -> ElabResult<Pat> {
    let mismatch = || {
        error(
            ElabErrorKind::PatternMismatch {
                ty: type_symbol(ty),
            },
            span,
        )
    };
    match value {
        Comptime::Int(value) => {
            require_integer(ty, span)?;
            require_value(value, ty, span)?;
            Ok(Pat::Int(vec![IntPat::Value(Bits::from_bigint(
                value,
                ty.width(),
            ))]))
        }
        Comptime::Bool(value) if ty == Ty::Bool => Ok(Pat::Bool(*value)),
        Comptime::Constant { ty: held, bits } if *held == ty => match ty {
            Ty::Enum { .. } => {
                let (index, payload) = value::variant_of(ty, bits);
                let definition = ty.as_enum().expect("an enum type");
                let pats = payload
                    .iter()
                    .zip(definition.parts(index))
                    .map(|(value, part)| constant_pattern(value, part.ty, span))
                    .collect::<ElabResult<_>>()?;
                Ok(Pat::Variant(index, pats))
            }
            Ty::Tuple { .. } | Ty::Struct { .. } => {
                let parts = value::parts(value).expect("a tuple or struct has parts");
                let pats = parts
                    .iter()
                    .zip(ty.parts().expect("a tuple or struct has parts"))
                    .map(|((_, value), part)| constant_pattern(value, part.ty, span))
                    .collect::<ElabResult<_>>()?;
                Ok(Pat::Parts(pats))
            }
            _ => Err(mismatch()),
        },
        Comptime::Tuple(elements) if matches!(ty, Ty::Tuple { .. }) => {
            let parts = ty.parts().expect("a tuple has parts");
            if parts.len() != elements.len() {
                return Err(mismatch());
            }
            let pats = elements
                .iter()
                .zip(parts)
                .map(|(value, part)| constant_pattern(value, part.ty, span))
                .collect::<ElabResult<_>>()?;
            Ok(Pat::Parts(pats))
        }
        _ => Err(mismatch()),
    }
}

/// The least and greatest values of an integer or `Index` type.
fn bounds(ty: Ty) -> (BigInt, BigInt) {
    match ty {
        Ty::U(width) => (BigInt::ZERO, (BigInt::from(1) << width) - 1),
        Ty::S(width) => {
            let half = BigInt::from(1) << (width - 1);
            (-half.clone(), half - 1)
        }
        Ty::Index(bound) => (BigInt::ZERO, BigInt::from(bound - 1)),
        _ => unreachable!("only integers and `Index` have integer patterns"),
    }
}

/// What fills a constructor's parts when a row that starts with `_` is specialized.
static WILD: Pat = Pat::Wild;

/// Maranget's usefulness check, which counts each comparison of a region of
/// integer values with a row as a step of elaboration.
struct Coverage<'s> {
    budget: &'s Budget,
    /// Whose steps `budget` counts.
    owner: &'s Symbol,
    /// Where running out of steps is reported.
    span: Span,
}

/// A row of the patterns of a `match`, for finding the arms a value reaches.
#[derive(Clone)]
struct ArmRow<'p> {
    pats: Vec<&'p Pat>,
    /// The arm it is of.
    arm: usize,
    /// Which of the alternatives of all arms it is of.
    alternative: usize,
    /// Whether its arm has no guard, so that it takes every value that matches it.
    takes: bool,
}

impl ArmRow<'_> {
    /// Whether it takes every value of the columns from `from` on.
    fn takes_all(&self, from: usize) -> bool {
        self.takes && self.pats[from..].iter().all(|pat| matches!(pat, Pat::Wild))
    }
}

/// A row whose first column is an integer or `Index`.
struct IntRow<'p> {
    /// The cubes of the first pattern, or `None` for `_`, which matches every value.
    cubes: Option<Vec<Cube>>,
    /// The patterns of the other columns.
    rest: Vec<&'p Pat>,
}

impl Coverage<'_> {
    fn step(&mut self) -> ElabResult<()> {
        self.budget.step(self.span, self.owner)
    }

    /// Whether some value of `types`, one per column, matches no row of `rows`:
    /// Maranget's usefulness of a row of wildcards.
    fn uncovered(&mut self, rows: Vec<Vec<&Pat>>, types: &[Ty]) -> ElabResult<bool> {
        self.useful(rows, vec![&WILD; types.len()], types)
    }

    /// Whether some value of `types`, one per column, matches `query` and no
    /// row of `rows`: Maranget's usefulness of `query`.
    fn useful(&mut self, rows: Vec<Vec<&Pat>>, query: Vec<&Pat>, types: &[Ty]) -> ElabResult<bool> {
        let Some((&ty, rest)) = types.split_first() else {
            return Ok(rows.is_empty());
        };
        if let Pat::Or(alternatives) = query[0] {
            for alternative in alternatives {
                let mut one = query.clone();
                one[0] = alternative;
                if self.useful(rows.clone(), one, types)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let rows = expand_or(rows);
        if rows.is_empty() && query.iter().all(|pat| matches!(pat, Pat::Wild)) {
            // No row is left, and every type has a value.
            return Ok(true);
        }
        let query = [query];

        match ty {
            Ty::Bool => {
                for value in [false, true] {
                    let uncovered =
                        self.specialized(&rows, &query, &[], rest, &|pat| match pat {
                            Pat::Bool(written) if *written == value => Some(Vec::new()),
                            _ => None,
                        })?;
                    if uncovered {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Ty::Enum { .. } => {
                let definition = ty.as_enum().expect("an enum type");
                for index in 0..definition.variants.len() {
                    let parts: Vec<Ty> =
                        definition.parts(index).iter().map(|part| part.ty).collect();
                    let uncovered =
                        self.specialized(&rows, &query, &parts, rest, &|pat| match pat {
                            Pat::Variant(written, pats) if *written == index => {
                                Some(pats.iter().collect())
                            }
                            _ => None,
                        })?;
                    if uncovered {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Ty::Tuple { .. } | Ty::Struct { .. } => {
                let parts: Vec<Ty> = ty
                    .parts()
                    .expect("a tuple or struct")
                    .iter()
                    .map(|part| part.ty)
                    .collect();
                self.specialized(&rows, &query, &parts, rest, &|pat| match pat {
                    Pat::Parts(pats) => Some(pats.iter().collect()),
                    _ => None,
                })
            }
            Ty::U(_) | Ty::S(_) | Ty::Index(_) => self.useful_integers(&rows, &query[0], ty, rest),
            // Arrays have no patterns of their own, so only a wildcard covers one.
            Ty::Array { .. } => self.specialized(&rows, &query, &[], rest, &|_| None),
            Ty::Interface { .. } => unreachable!("an interface is never matched"),
        }
    }

    /// `useful` for the values of one constructor of the first column,
    /// whose parts have the types `parts`. `query` holds the one row asked
    /// about. `head` is as for `specialize`.
    fn specialized<'p>(
        &mut self,
        rows: &[Vec<&'p Pat>],
        query: &[Vec<&'p Pat>],
        parts: &[Ty],
        rest: &[Ty],
        head: &dyn Fn(&'p Pat) -> Option<Vec<&'p Pat>>,
    ) -> ElabResult<bool> {
        // A query of another constructor matches none of these values.
        let Some(query) = specialize(query, parts.len(), head).pop() else {
            return Ok(false);
        };
        let rows = specialize(rows, parts.len(), head);
        let types: Vec<Ty> = parts.iter().chain(rest).copied().collect();
        self.useful(rows, query, &types)
    }

    /// `useful` when the first column is an integer or `Index` of type `ty`.
    ///
    /// The check looks at regions of the column's bit patterns, starting with
    /// those the query's first pattern matches. A region is covered when the
    /// rows that match all of it cover the other columns for the rest of the
    /// query. If they don't, and no row matches only part of the region, it
    /// holds an uncovered value. Otherwise it is split in two on the highest
    /// bit that such a row fixes and the region doesn't.
    fn useful_integers(
        &mut self,
        rows: &[Vec<&Pat>],
        query: &[&Pat],
        ty: Ty,
        rest: &[Ty],
    ) -> ElabResult<bool> {
        let width = ty.width();
        let full = (BigUint::from(1u8) << width) - 1u8;
        let rows: Vec<IntRow> = rows
            .iter()
            .map(|row| IntRow {
                cubes: match row[0] {
                    Pat::Int(pats) => {
                        Some(pats.iter().flat_map(|pat| int_cubes(pat, ty)).collect())
                    }
                    _ => None,
                },
                rest: row[1..].to_vec(),
            })
            .collect();

        // Values of an `Index<N>` from N up don't exist.
        let mut missing = Vec::new();
        if let Ty::Index(bound) = ty
            && !bound.is_power_of_two()
        {
            range_cubes(BigUint::from(bound), &full, width, &mut missing);
        }

        // Each region with the rows that match some of it.
        let regions = match query[0] {
            Pat::Int(pats) => pats.iter().flat_map(|pat| int_cubes(pat, ty)).collect(),
            _ => vec![Cube::new(BigUint::ZERO, BigUint::ZERO)],
        };
        let mut pending: Vec<(Cube, Vec<&IntRow>)> = regions
            .into_iter()
            .map(|region| (region, rows.iter().collect()))
            .collect();
        while let Some((region, rows)) = pending.pop() {
            if missing.iter().any(|cube| cube.contains(&region)) {
                continue;
            }

            let mut whole = Vec::new();
            let mut partial = Vec::new();
            for row in rows {
                self.step()?;
                match &row.cubes {
                    None => whole.push(row),
                    Some(cubes) if cubes.iter().any(|cube| cube.contains(&region)) => {
                        whole.push(row);
                    }
                    Some(cubes) if cubes.iter().any(|cube| !cube.disjoint(&region)) => {
                        partial.push(row);
                    }
                    Some(_) => {}
                }
            }
            let covering = whole.iter().map(|row| row.rest.clone()).collect();
            if !self.useful(covering, query[1..].to_vec(), rest)? {
                continue;
            }

            let free = &full ^ &region.mask;
            let split = partial
                .iter()
                .flat_map(|row| row.cubes.iter().flatten())
                .chain(&missing)
                .filter(|cube| !cube.disjoint(&region))
                .fold(BigUint::ZERO, |split, cube| split | (&cube.mask & &free));
            if split == BigUint::ZERO {
                return Ok(true);
            }

            let bit = BigUint::from(1u8) << (split.bits() - 1);
            let mask = &region.mask | &bit;
            let low = Cube::new(region.value.clone(), mask.clone());
            let high = Cube::new(&region.value | &bit, mask);
            let rows: Vec<&IntRow> = whole.into_iter().chain(partial).collect();
            pending.push((low, rows.clone()));
            pending.push((high, rows));
        }
        Ok(false)
    }

    /// Marks in `reached` the alternative of each row of `rows` that some
    /// value of `types`, one per column, reaches. A value reaches the rows
    /// that match it, in order, up to the first that takes it, except those
    /// after another alternative of their own arm. Values that only reach
    /// rows already marked are not looked at.
    fn reach(&mut self, rows: Vec<ArmRow>, types: &[Ty], reached: &mut [bool]) -> ElabResult<()> {
        let Some((&ty, rest)) = types.split_first() else {
            let mut matched: Option<&ArmRow> = None;
            for row in &rows {
                if matched.is_none_or(|matched| matched.arm != row.arm) {
                    matched = Some(row);
                    reached[row.alternative] = true;
                }
                if row.takes {
                    break;
                }
            }
            return Ok(());
        };
        let mut rows: Vec<ArmRow> = rows
            .into_iter()
            .flat_map(|row| {
                let expanded = expand_or(vec![row.pats.clone()]);
                expanded.into_iter().map(move |pats| ArmRow {
                    pats,
                    ..row.clone()
                })
            })
            .collect();
        // No value gets past a row that takes them all.
        if let Some(last) = rows.iter().position(|row| row.takes_all(0)) {
            rows.truncate(last + 1);
        }
        if rows.iter().all(|row| reached[row.alternative]) {
            return Ok(());
        }

        let mut constructor = |this: &mut Self,
                               parts: &[Ty],
                               head: &dyn Fn(&Pat) -> Option<Vec<&Pat>>|
         -> ElabResult<()> {
            let rows = rows
                .iter()
                .filter_map(|row| {
                    let row_pats = std::slice::from_ref(&row.pats);
                    let pats = specialize(row_pats, parts.len(), head).pop()?;
                    Some(ArmRow {
                        pats,
                        ..row.clone()
                    })
                })
                .collect();
            let types: Vec<Ty> = parts.iter().chain(rest).copied().collect();
            this.reach(rows, &types, reached)
        };
        match ty {
            Ty::Bool => {
                for value in [false, true] {
                    constructor(self, &[], &|pat| match pat {
                        Pat::Bool(written) if *written == value => Some(Vec::new()),
                        _ => None,
                    })?;
                }
                Ok(())
            }
            Ty::Enum { .. } => {
                let definition = ty.as_enum().expect("an enum type");
                for index in 0..definition.variants.len() {
                    let parts: Vec<Ty> =
                        definition.parts(index).iter().map(|part| part.ty).collect();
                    constructor(self, &parts, &|pat| match pat {
                        Pat::Variant(written, pats) if *written == index => {
                            Some(pats.iter().collect())
                        }
                        _ => None,
                    })?;
                }
                Ok(())
            }
            Ty::Tuple { .. } | Ty::Struct { .. } => {
                let parts: Vec<Ty> = ty
                    .parts()
                    .expect("a tuple or struct")
                    .iter()
                    .map(|part| part.ty)
                    .collect();
                constructor(self, &parts, &|pat| match pat {
                    Pat::Parts(pats) => Some(pats.iter().collect()),
                    _ => None,
                })
            }
            Ty::U(_) | Ty::S(_) | Ty::Index(_) => self.reach_integers(&rows, ty, rest, reached),
            Ty::Array { .. } => constructor(self, &[], &|_| None),
            Ty::Interface { .. } => unreachable!("an interface is never matched"),
        }
    }

    /// `reach` when the first column is an integer or `Index` of type `ty`.
    ///
    /// It looks at regions of the column's bit patterns, starting with all of
    /// them. The rows after one that takes all of a region are left out
    /// there, and a region whose rows are all marked is skipped. A region
    /// that every row left matches all of or none of is one value of the
    /// column. Any other is split in two on the highest
    /// bit that a row matching only part of it fixes and the region doesn't.
    fn reach_integers(
        &mut self,
        rows: &[ArmRow],
        ty: Ty,
        rest: &[Ty],
        reached: &mut [bool],
    ) -> ElabResult<()> {
        let width = ty.width();
        let full = (BigUint::from(1u8) << width) - 1u8;
        // The cubes of each row's first pattern, or `None` for `_`.
        let cubes: Vec<Option<Vec<Cube>>> = rows
            .iter()
            .map(|row| match row.pats[0] {
                Pat::Int(pats) => Some(pats.iter().flat_map(|pat| int_cubes(pat, ty)).collect()),
                _ => None,
            })
            .collect();

        // Values of an `Index<N>` from N up don't exist.
        let mut missing = Vec::new();
        if let Ty::Index(bound) = ty
            && !bound.is_power_of_two()
        {
            range_cubes(BigUint::from(bound), &full, width, &mut missing);
        }

        // Each region with the rows that match some of it, in order.
        let all = Cube::new(BigUint::ZERO, BigUint::ZERO);
        let mut pending: Vec<(Cube, Vec<usize>)> = vec![(all, (0..rows.len()).collect())];
        while let Some((region, indices)) = pending.pop() {
            if missing.iter().any(|cube| cube.contains(&region)) {
                continue;
            }

            let mut matching = Vec::new();
            let mut partial = Vec::new();
            for index in indices {
                self.step()?;
                let whole = match &cubes[index] {
                    None => true,
                    Some(cubes) if cubes.iter().any(|cube| cube.contains(&region)) => true,
                    Some(cubes) if cubes.iter().any(|cube| !cube.disjoint(&region)) => false,
                    Some(_) => continue,
                };
                matching.push(index);
                if !whole {
                    partial.push(index);
                } else if rows[index].takes_all(1) {
                    break;
                }
            }
            if matching
                .iter()
                .all(|&index| reached[rows[index].alternative])
            {
                continue;
            }
            if partial.is_empty() {
                let rows = matching
                    .into_iter()
                    .map(|index| ArmRow {
                        pats: rows[index].pats[1..].to_vec(),
                        ..rows[index].clone()
                    })
                    .collect();
                self.reach(rows, rest, reached)?;
                continue;
            }

            // A row that matches only part of the region fixes a bit the region doesn't.
            let free = &full ^ &region.mask;
            let split = partial
                .iter()
                .flat_map(|&index| cubes[index].iter().flatten())
                .filter(|cube| !cube.disjoint(&region))
                .fold(BigUint::ZERO, |split, cube| split | (&cube.mask & &free));
            let bit = BigUint::from(1u8) << (split.bits() - 1);
            let mask = &region.mask | &bit;
            let low = Cube::new(region.value.clone(), mask.clone());
            let high = Cube::new(&region.value | &bit, mask);
            pending.push((low, matching.clone()));
            pending.push((high, matching));
        }
        Ok(())
    }
}

/// `rows` with each row whose first pattern is `p | q` replaced by a row per alternative.
fn expand_or(rows: Vec<Vec<&Pat>>) -> Vec<Vec<&Pat>> {
    let mut expanded = Vec::new();
    let mut pending: Vec<Vec<&Pat>> = rows.into_iter().rev().collect();
    while let Some(row) = pending.pop() {
        match row[0] {
            Pat::Or(alternatives) => {
                for alternative in alternatives.iter().rev() {
                    let mut alternative_row = row.clone();
                    alternative_row[0] = alternative;
                    pending.push(alternative_row);
                }
            }
            _ => expanded.push(row),
        }
    }
    expanded
}

/// The rows that match a constructor of `arity` parts, with their first
/// pattern replaced by the patterns of those parts. `head` gives them for
/// a pattern other than `_`, or `None` if it doesn't match.
fn specialize<'p>(
    rows: &[Vec<&'p Pat>],
    arity: usize,
    head: &dyn Fn(&'p Pat) -> Option<Vec<&'p Pat>>,
) -> Vec<Vec<&'p Pat>> {
    rows.iter()
        .filter_map(|row| {
            let mut specialized = match row[0] {
                Pat::Wild => vec![&WILD; arity],
                pat => head(pat)?,
            };
            specialized.extend_from_slice(&row[1..]);
            Some(specialized)
        })
        .collect()
}

/// The values whose bits under `mask` equal `value`. `value` is zero elsewhere.
#[derive(Debug, Clone)]
struct Cube {
    value: BigUint,
    mask: BigUint,
}

impl Cube {
    fn new(value: BigUint, mask: BigUint) -> Self {
        Self {
            value: value & &mask,
            mask,
        }
    }

    /// Whether every value of `other` is one of this cube's.
    fn contains(&self, other: &Cube) -> bool {
        (&self.mask & &other.mask) == self.mask
            && ((&self.value ^ &other.value) & &self.mask) == BigUint::ZERO
    }

    /// Whether no value is both this cube's and `other`'s.
    fn disjoint(&self, other: &Cube) -> bool {
        (&self.value ^ &other.value) & &self.mask & &other.mask != BigUint::ZERO
    }
}

/// The cubes of the `width(ty)`-bit patterns `pat` matches.
fn int_cubes(pat: &IntPat, ty: Ty) -> Vec<Cube> {
    let width = ty.width();
    let full = (BigUint::from(1u8) << width) - 1u8;
    match pat {
        IntPat::Value(bits) => vec![Cube::new(bits.to_biguint(), full)],
        IntPat::Masked { value, mask } => vec![Cube::new(value.to_biguint(), mask.to_biguint())],
        IntPat::Range { lo, hi } => {
            let mut cubes = Vec::new();
            // A negative value of an `s<N>` is the pattern of its value plus 2^N.
            let pattern = |value: &BigInt| {
                let value = if value.sign() == Sign::Minus {
                    value + (BigInt::from(1) << width)
                } else {
                    value.clone()
                };
                value.to_biguint().expect("a non-negative value")
            };
            let zero = BigInt::ZERO;
            if lo < &zero {
                let end = hi.min(&BigInt::from(-1)).clone();
                if lo <= &end {
                    range_cubes(pattern(lo), &pattern(&end), width, &mut cubes);
                }
            }
            let start = lo.max(&zero).clone();
            if &start <= hi {
                range_cubes(pattern(&start), &pattern(hi), width, &mut cubes);
            }
            cubes
        }
    }
}

/// Adds the aligned cubes that make up the patterns `lo..=hi` to `cubes`.
fn range_cubes(mut lo: BigUint, hi: &BigUint, width: u32, cubes: &mut Vec<Cube>) {
    let full = (BigUint::from(1u8) << width) - 1u8;
    while lo <= *hi {
        // The largest block of 2^size patterns that starts at `lo` and ends by `hi`.
        let mut size = lo
            .trailing_zeros()
            .map_or(u64::from(width), |zeros| zeros.min(u64::from(width)));
        while &lo + (BigUint::from(1u8) << size) - 1u8 > *hi {
            size -= 1;
        }
        let block = BigUint::from(1u8) << size;
        cubes.push(Cube::new(lo.clone(), &full ^ (&block - 1u8)));
        lo += block;
    }
}

/// `UnknownName` for a name an alternative of `|` would bind: it names no
/// constant or variant, and alternatives bind no names.
fn binding_in_alternative(name: &ast::Ident) -> ElabError {
    error(ElabErrorKind::UnknownName(name.value.clone()), name.span)
        .with_label(name.span, "alternatives of `|` bind no names")
}
