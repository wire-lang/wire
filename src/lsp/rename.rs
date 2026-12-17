//! Rename: the edits that give a declaration, or an alias, a new name, and
//! the check that the renamed program means what the program meant.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::diagnostics::Diagnostic;
use crate::source::{SourceId, Span};
use crate::spool::name_problem;

use super::analysis::{Analysis, Root};
use super::index::Kind;

/// The name under the cursor, if rename can rename it.
pub fn prepare(analysis: &Analysis, source: SourceId, offset: u32) -> Result<Span, String> {
    let model = analysis.model.as_ref().ok_or_else(unresolved)?;
    let (name, declaration) = model
        .index
        .at(source, offset)
        .ok_or_else(|| "there is no name here to rename".to_owned())?;
    let found = model
        .index
        .declarations
        .get(&declaration)
        .ok_or_else(|| "there is no name here to rename".to_owned())?;
    if text(analysis, name) != found.name.as_str() {
        return Ok(name);
    }
    if declaration.source.std_index().is_some() {
        return Err(format!(
            "`{}` is declared in the standard library",
            found.name
        ));
    }
    if found.kind == Kind::Package {
        return Err(format!(
            "package `{}` is named by its file, so rename the file",
            found.name
        ));
    }
    Ok(name)
}

/// The edits that rename the name at `offset` to `new`: each span of the
/// analysis and the text that replaces it.
pub fn edits(
    analysis: &Analysis,
    source: SourceId,
    offset: u32,
    new: &str,
) -> Result<Vec<(Span, String)>, String> {
    let name = prepare(analysis, source, offset)?;
    let model = analysis.model.as_ref().ok_or_else(unresolved)?;
    let index = &model.index;
    let (_, declaration) = index.at(source, offset).ok_or_else(unresolved)?;
    let found = &index.declarations[&declaration];
    let old = text(analysis, name);
    if let Some(problem) = name_problem(new) {
        return Err(format!("`{new}` {problem}"));
    }

    let mut edits: Vec<(Span, String)> = Vec::new();
    if old != found.name.as_str() {
        // An alias: every use written with its name, and its `as` names.
        for (at, to) in index.occurrences() {
            if to == declaration && text(analysis, at) == old {
                edits.push((at, new.to_owned()));
            }
        }
    } else {
        let is_member = matches!(
            found.kind,
            Kind::Field | Kind::InterfacePort | Kind::Input | Kind::Output | Kind::Inout
        );
        if is_member
            && let Some(access) = index.accesses.iter().find(|access| {
                access.name == found.name
                    && index.at(access.field.source, access.field.start).is_none()
            })
        {
            return Err(format!(
                "`.{}` at {} reads a value whose type is not known, so renaming `{}` could miss it",
                found.name,
                place(analysis, access.field),
                found.name
            ));
        }
        for at in index.references(declaration) {
            if text(analysis, at) != old {
                continue;
            }
            let replacement = match index.shorthands.get(&at) {
                Some(field) if *field == declaration => format!("{new}: {old}"),
                Some(_) if at == declaration => format!("{old}: {new}"),
                _ => new.to_owned(),
            };
            edits.push((at, replacement));
        }
    }
    if let Some((at, _)) = edits.iter().find(|(at, _)| at.source.std_index().is_some()) {
        return Err(format!(
            "`{old}` is used in the standard library, at {}",
            place(analysis, *at)
        ));
    }
    if old == new {
        edits.clear();
    }
    edits.sort_by_key(|(at, _)| (at.source, at.start));
    edits.dedup_by_key(|(at, _)| *at);
    Ok(edits)
}

/// Checks that the program with `edits` applied, its other files as
/// `open` holds them, resolves, has no error the program did not have at
/// the same place, and has every name refer to what it referred to.
pub fn check(
    analysis: &Analysis,
    root: &Root,
    open: &HashMap<PathBuf, String>,
    edits: &[(Span, String)],
) -> Result<(), String> {
    let model = analysis.model.as_ref().ok_or_else(unresolved)?;
    let mut open = open.clone();
    let mut by_source: HashMap<SourceId, Vec<&(Span, String)>> = HashMap::new();
    for edit in edits {
        by_source.entry(edit.0.source).or_default().push(edit);
    }
    for (&source, edits) in &by_source {
        let mut text = analysis.sources.file(source).text.clone();
        for (at, replacement) in edits.iter().rev() {
            text.replace_range(at.start as usize..at.end as usize, replacement);
        }
        open.insert(analysis.paths[&source].clone(), text);
    }
    let renamed = Analysis::new(root.clone(), &open);

    // Where a span of the analysis is in the renamed program.
    let moved = |span: Span| -> Option<Span> {
        let source = match span.source.std_index() {
            Some(_) => span.source,
            None => *renamed.ids.get(analysis.paths.get(&span.source)?)?,
        };
        let edits = by_source.get(&span.source).map_or(&[][..], Vec::as_slice);
        let shift = |offset: u32| -> i64 {
            edits
                .iter()
                .take_while(|(at, _)| at.end <= offset)
                .map(|(at, text)| text.len() as i64 - (at.end - at.start) as i64)
                .sum()
        };
        let start = (span.start as i64 + shift(span.start)) as u32;
        // A field written out, `x: a`, keeps its binding after the `: `.
        let (start, end) = match edits.iter().find(|(at, _)| *at == span) {
            Some((_, text)) => match text.find(": ") {
                Some(colon) => (start + colon as u32 + 2, start + text.len() as u32),
                None => (start, start + text.len() as u32),
            },
            None => (start, (span.end as i64 + shift(span.end)) as u32),
        };
        Some(Span::new(source, start, end))
    };
    // The fields that written-out shorthand fields name, which the renamed
    // program has as names of their own.
    let written_out: HashSet<Span> = edits
        .iter()
        .filter_map(|(at, text)| {
            let colon = text.find(": ")? as u32;
            let binding = moved(*at)?;
            let start = binding.start - colon - 2;
            Some(Span::new(binding.source, start, start + colon))
        })
        .collect();

    let Some(after) = renamed.model.as_ref() else {
        let error = renamed
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.is_error());
        return Err(match error {
            Some(error) => format!(
                "the renamed program would not resolve: {} at {}",
                error.message,
                place(&renamed, error.span)
            ),
            None => "the renamed program would not resolve".to_owned(),
        });
    };

    let errors = |found: &Analysis,
                  map: &dyn Fn(Span) -> Option<Span>|
     -> HashMap<(&'static str, Option<Span>), usize> {
        let mut counted = HashMap::new();
        for diagnostic in found
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.is_error())
        {
            *counted
                .entry((diagnostic.code, map(diagnostic.span)))
                .or_default() += 1;
        }
        counted
    };
    let before = errors(analysis, &moved);
    let mut now = errors(&renamed, &|span| Some(span));
    let mut new_errors: Vec<&Diagnostic> = Vec::new();
    for diagnostic in renamed
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.is_error())
    {
        let key = (diagnostic.code, Some(diagnostic.span));
        let had = before.get(&key).copied().unwrap_or(0);
        let count = now.entry(key).or_default();
        if *count > had {
            new_errors.push(diagnostic);
            *count -= 1;
        }
    }
    if let Some(error) = new_errors.first() {
        return Err(format!(
            "the rename would make an error: {} at {}",
            error.message,
            place(&renamed, error.span)
        ));
    }

    let referred: HashSet<(Span, Option<Span>)> = model
        .index
        .occurrences()
        .filter_map(|(at, to)| Some((moved(at)?, moved(to))))
        .collect();
    let refers: HashSet<(Span, Option<Span>)> = after
        .index
        .occurrences()
        .map(|(at, to)| (at, Some(to)))
        .filter(|(at, _)| !written_out.contains(at))
        .collect();
    let mut changed: Vec<Span> = referred
        .symmetric_difference(&refers)
        .map(|(at, _)| *at)
        .collect();
    changed.sort_by_key(|at| (at.source, at.start));
    if let Some(at) = changed.first() {
        return Err(format!(
            "after the rename, `{}` at {} would refer to another declaration",
            text(&renamed, *at),
            place(&renamed, *at)
        ));
    }
    Ok(())
}

fn unresolved() -> String {
    "the program does not parse and resolve, so nothing can be renamed".to_owned()
}

/// The text `span` covers in `analysis`.
fn text(analysis: &Analysis, span: Span) -> &str {
    let text = &analysis.sources.file(span.source).text;
    text.get(span.start as usize..span.end as usize)
        .unwrap_or_default()
}

/// Where `span` is, as `file:line:column`, the file relative to the spool.
fn place(analysis: &Analysis, span: Span) -> String {
    let file = analysis.sources.file(span.source);
    let (line, column) = file.location(span.start);
    let path = Path::new(&file.name);
    let name = match &analysis.root {
        Root::Spool(directory) => path.strip_prefix(directory).unwrap_or(path),
        Root::File(_) => Path::new(path.file_name().unwrap_or(path.as_os_str())),
    };
    format!("{}:{line}:{column}", name.display())
}
