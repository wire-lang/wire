//! Hover, definition and references on an analysis.

use crate::elab::facts::Fact;
use crate::source::{SourceId, Span};

use super::analysis::Model;
use super::index::{Declaration, Kind};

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

/// The hover text of the name at `offset`, in Markdown, and the name's span.
pub fn hover(model: &Model, source: SourceId, offset: u32) -> Option<(Span, String)> {
    let (name, declaration) = at(model, source, offset)?;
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
            elaborated(&mut text, declaration, facts)
        }
        _ => code(&mut text, &declaration.detail),
    }
    if let Some(docs) = &declaration.docs {
        text.push_str("\n---\n\n");
        text.push_str(docs);
        text.push('\n');
    }
    Some((name, text))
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

/// One result of elaboration: `u<8> @Sys`, `u<8> = 3`.
fn result(declaration: &Declaration, fact: &Fact) -> String {
    let mut text = match (fact.ty.as_str(), &declaration.ty) {
        ("", Some(written)) => written.clone(),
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

/// A value's type, width, domain or value in each distinct elaboration.
fn elaborated(text: &mut String, declaration: &Declaration, facts: &[Fact]) {
    let mut distinct: Vec<(&Fact, String)> = Vec::new();
    for fact in facts {
        let shown = result(declaration, fact);
        if distinct
            .iter()
            .all(|(seen, text)| *text != shown || seen.width != fact.width)
        {
            distinct.push((fact, shown));
        }
    }
    let head = format!("{} {}", keyword(declaration.kind), declaration.name);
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
    let mut lines = vec![head.clone()];
    for (fact, shown) in distinct.iter().take(MAX_RESULTS) {
        let separator = if shown.starts_with('=') { " " } else { ": " };
        let mut line = format!("{}{separator}{shown}", fact.instance);
        if let Some(width) = fact.width {
            line.push_str(&format!("  // {}", bits(width)));
        }
        lines.push(line);
    }
    code(text, &lines.join("\n"));
    if distinct.len() > MAX_RESULTS {
        text.push_str(&format!("and {} more\n", distinct.len() - MAX_RESULTS));
    }
}

fn code(text: &mut String, source: &str) {
    text.push_str("```wire\n");
    text.push_str(source);
    text.push_str("\n```\n");
}
