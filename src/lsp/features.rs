//! Hover, definition and references on an analysis.

use crate::elab::facts::{Fact, TypeFact, VariantFact};
use crate::source::{SourceId, Span};

use super::analysis::Model;
use super::builtin;
use super::index::{Builtin, Declaration, Kind};

/// Results shown before the rest are elided.
const MAX_RESULTS: usize = 8;

/// The declaration the name at `offset` refers to, and the name's span.
pub fn at(model: &Model, source: SourceId, offset: u32) -> Option<(Span, Span)> {
    model.index.at(source, offset)
}

pub fn definition(model: &Model, source: SourceId, offset: u32) -> Option<Span> {
    at(model, source, offset).map(|(_, declaration)| declaration)
}

pub fn references(
    model: &Model,
    source: SourceId,
    offset: u32,
    with_declaration: bool,
) -> Vec<Span> {
    let Some((_, declaration)) = at(model, source, offset) else {
        return Vec::new();
    };
    model
        .index
        .references(declaration)
        .into_iter()
        .filter(|&span| with_declaration || span != declaration)
        .collect()
}

/// The uses in `source` of the declaration of the name at `offset`, the
/// declaration included, each with whether it writes: the declaration and
/// the names at the root of an assignment's target do.
pub fn highlights(model: &Model, source: SourceId, offset: u32) -> Vec<(Span, bool)> {
    let Some((_, declaration)) = at(model, source, offset) else {
        return Vec::new();
    };
    model
        .index
        .references(declaration)
        .into_iter()
        .filter(|span| span.source == source)
        .map(|span| {
            let write = span == declaration || model.index.writes.contains(&span);
            (span, write)
        })
        .collect()
}

/// The hover text of the name at `offset`, in Markdown, and the name's span.
pub fn hover(model: &Model, source: SourceId, offset: u32) -> Option<(Span, String)> {
    let Some((name, declaration)) = at(model, source, offset) else {
        let (name, builtin) = model.index.builtin_at(source, offset)?;
        let mut text = String::new();
        match builtin {
            Builtin::Method(method) => method_hover(&mut text, model, name, method),
            Builtin::Type(ty) => type_hover(&mut text, model, name, ty),
        }
        return Some((name, text));
    };
    let declaration = model.index.declarations.get(&declaration)?;
    let facts = model
        .facts
        .values
        .get(&name)
        .or_else(|| model.facts.values.get(&declaration.span))
        .filter(|facts| !facts.is_empty());

    let mut text = String::new();
    match facts {
        Some(facts) if declaration.kind.has_value() || is_constant(declaration.kind) => {
            let head = format!("{} {}", keyword(declaration.kind), declaration.name);
            elaborated(&mut text, &head, declaration.ty.as_deref(), facts)
        }
        _ if declaration.kind == Kind::Variant => variant_hover(&mut text, model, declaration),
        _ => code(&mut text, &declaration.detail),
    }
    if let Some(docs) = &declaration.docs {
        text.push_str("\n---\n\n");
        text.push_str(docs);
        text.push('\n');
    }
    Some((name, text))
}

/// A built-in method's form and what it gives, then the call's result.
fn method_hover(text: &mut String, model: &Model, name: Span, method: &str) {
    let (form, description) = builtin::method(method);
    code(text, form);
    text.push_str(description);
    text.push('\n');
    if let Some(facts) = model
        .facts
        .values
        .get(&name)
        .filter(|facts| !facts.is_empty())
    {
        text.push('\n');
        elaborated(text, "result", None, facts);
    }
}

/// A built-in type's values, then the type each instance lowers it to.
fn type_hover(text: &mut String, model: &Model, name: Span, ty: &str) {
    let (form, description) = builtin::ty(ty);
    code(text, form);
    text.push_str(description);
    text.push('\n');
    let Some(facts) = model
        .facts
        .types
        .get(&name)
        .filter(|facts| !facts.is_empty())
    else {
        return;
    };
    let mut distinct: Vec<&TypeFact> = Vec::new();
    for fact in facts {
        if distinct.iter().all(|seen| seen.ty != fact.ty) {
            distinct.push(fact);
        }
    }
    let shown = |fact: &TypeFact| format!("{}, {}", bits(fact.width), fact.range);
    text.push('\n');
    if let [fact] = &distinct[..] {
        code(text, &fact.ty);
        text.push_str(&shown(fact));
        text.push('\n');
        return;
    }
    let lines: Vec<String> = distinct
        .iter()
        .take(MAX_RESULTS)
        .map(|fact| format!("{}: {}  // {}", fact.instance, fact.ty, shown(fact)))
        .collect();
    code(text, &lines.join("\n"));
    more(text, distinct.len());
}

/// A variant with its enum and payload types and its encoding, in each
/// enum instance, or as written where no instance elaborates.
fn variant_hover(text: &mut String, model: &Model, declaration: &Declaration) {
    let facts = model.facts.variants.get(&declaration.span);
    let encoding =
        |fact: &VariantFact| format!("tag {}: {}, {}", fact.tag, fact.tag_ty, bits(fact.width));
    match facts.map(Vec::as_slice).unwrap_or_default() {
        [] => {
            let header = model
                .index
                .declarations
                .values()
                .find(|item| {
                    item.kind == Kind::Enum
                        && item.members.iter().any(|(_, at)| *at == declaration.span)
                })
                .and_then(|item| Some(item.detail.split_once('{')?.0.trim_end().to_owned()));
            match header {
                Some(header) => code(
                    text,
                    &format!("{header} {{\n    {}\n}}", declaration.detail),
                ),
                None => code(text, &declaration.detail),
            }
        }
        [fact] => {
            code(text, &fact.variant);
            text.push_str(&encoding(fact));
            text.push('\n');
        }
        facts => {
            let mut lines = vec![format!("variant {}", declaration.detail)];
            for fact in facts.iter().take(MAX_RESULTS) {
                lines.push(format!("{}  // {}", fact.variant, encoding(fact)));
            }
            code(text, &lines.join("\n"));
            more(text, facts.len());
        }
    }
}

fn is_constant(kind: Kind) -> bool {
    matches!(kind, Kind::Const | Kind::ConstParam)
}

/// The word hover writes before a value's name.
fn keyword(kind: Kind) -> &'static str {
    match kind {
        Kind::Reg => "reg",
        Kind::Let => "let",
        Kind::Mem => "mem",
        Kind::Const | Kind::ConstParam => "const",
        Kind::Field | Kind::InterfacePort => "field",
        Kind::Param => "param",
        kind => kind.describe(),
    }
}

/// One result of elaboration: `u<8> @Sys`, `u<8> = 3`. `written` is the
/// type as written, for a fact without one.
fn result(written: Option<&str>, fact: &Fact) -> String {
    let mut text = match (fact.ty.as_str(), written) {
        ("", Some(written)) => written.to_owned(),
        (ty, _) => ty.to_owned(),
    };
    if let Some(domain) = &fact.domain {
        text.push_str(&format!(" @{domain}"));
    }
    if let Some(value) = &fact.value {
        text = match text.is_empty() {
            true => format!("= {value}"),
            false => format!("{text} = {value}"),
        };
    }
    text
}

fn bits(width: u32) -> String {
    match width {
        1 => "1 bit".to_owned(),
        width => format!("{width} bits"),
    }
}

/// A value's type, width, domain or value in each distinct elaboration,
/// after `head`: `reg count`, `result`.
fn elaborated(text: &mut String, head: &str, written: Option<&str>, facts: &[Fact]) {
    let mut distinct: Vec<(&Fact, String)> = Vec::new();
    for fact in facts {
        let shown = result(written, fact);
        if distinct
            .iter()
            .all(|(seen, text)| *text != shown || seen.width != fact.width)
        {
            distinct.push((fact, shown));
        }
    }
    let joined = |result: &str| match result.starts_with('=') {
        true => format!("{head} {result}"),
        false => format!("{head}: {result}"),
    };
    if let [(fact, shown)] = &distinct[..] {
        code(text, &joined(shown));
        if let Some(width) = fact.width {
            text.push_str(&bits(width));
            text.push('\n');
        }
        return;
    }
    let mut lines = vec![head.to_owned()];
    for (fact, shown) in distinct.iter().take(MAX_RESULTS) {
        let separator = if shown.starts_with('=') { " " } else { ": " };
        let mut line = format!("{}{separator}{shown}", fact.instance);
        if let Some(width) = fact.width {
            line.push_str(&format!("  // {}", bits(width)));
        }
        lines.push(line);
    }
    code(text, &lines.join("\n"));
    more(text, distinct.len());
}

/// `and N more` after the results shown, if some are not.
fn more(text: &mut String, count: usize) {
    if count > MAX_RESULTS {
        text.push_str(&format!("and {} more\n", count - MAX_RESULTS));
    }
}

fn code(text: &mut String, source: &str) {
    text.push_str("```wire\n");
    text.push_str(source);
    text.push_str("\n```\n");
}
