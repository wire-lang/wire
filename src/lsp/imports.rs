//! Adding a `use` to a file: the items a file could import, the path that
//! imports each, and where the new `use` goes.

use std::collections::HashSet;

use crate::ast::{ItemKind, SourceFile};
use crate::lexer::Symbol;
use crate::resolve::{FileId, Resolver, Target};
use crate::source::Span;

use super::analysis::Model;
use super::index::Kind;
use super::text::Edit;

/// An item a file does not see by its name, and the path that imports it.
pub struct Importable {
    /// Where the item is named.
    pub declaration: Span,
    pub name: Symbol,
    pub kind: Kind,
    pub path: String,
}

/// The `pub` items of the packages other than `file`'s, the standard
/// library's included, whose names `bound` and the scope of `file` leave free.
pub fn importable(model: &Model, file: FileId, bound: &HashSet<Symbol>) -> Vec<Importable> {
    let resolver = &model.resolver;
    let here = resolver.file_package(file);
    let in_scope: HashSet<Symbol> = resolver
        .scope_names(file)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let mut found = Vec::new();
    for (_, item) in resolver.declared_items() {
        if !item.public
            || resolver.file_package(item.at.0) == here
            || bound.contains(&item.name)
            || in_scope.contains(&item.name)
            || matches!(item.name.as_str(), "root" | "std")
        {
            continue;
        }
        let Some(declaration) = model.index.declarations.get(&item.at.2) else {
            continue;
        };
        found.push(Importable {
            declaration: item.at.2,
            name: item.name.clone(),
            kind: declaration.kind,
            path: import_path(resolver, file, &item.key, item.std),
        });
    }
    found.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
    found
}

/// The path a `use` in `file` imports the item `key` by: its key, after
/// `root::` when the item is in the root package or the key's first
/// package has a name that the scope of `file` binds to something else.
fn import_path(resolver: &Resolver, file: FileId, key: &Symbol, std: bool) -> String {
    let key = key.as_str();
    if std {
        return key.to_owned();
    }
    let Some((first, _)) = key.split_once("::") else {
        return format!("root::{key}");
    };
    let package = resolver
        .package(&[Symbol::from(first)])
        .map(Target::Package);
    match resolver.find(file, &Symbol::from(first)) == package {
        true => key.to_owned(),
        false => format!("root::{key}"),
    }
}

/// Where `use <path>;` goes in `text`, the document's current text, and
/// what is inserted there: in the run of `use` items that starts at the
/// file's first one, at its sorted place, else before the first item and
/// its doc comments, else at the end. `file` and `analyzed` are the syntax
/// tree and text of the last analysis, and `edit` the edits from
/// `analyzed` to `text`. `None` where the place has been edited since.
pub fn insertion(
    file: &SourceFile,
    analyzed: &str,
    text: &str,
    edit: &Edit,
    path: &str,
) -> Option<(usize, String)> {
    let line = format!("use {path};");
    let at = |offset: usize| edit.to_new(offset as u32).map(|offset| offset as usize);
    let items = &file.items;
    let Some(first) = items
        .iter()
        .position(|item| matches!(item.kind, ItemKind::Use(_)))
    else {
        return match items.first() {
            Some(item) => {
                let start = with_docs(analyzed, item.span.start as usize);
                Some((at(start)?, format!("{line}\n\n")))
            }
            None => {
                let separator = match text.is_empty() || text.ends_with('\n') {
                    true => "",
                    false => "\n",
                };
                Some((text.len(), format!("{separator}{line}\n")))
            }
        };
    };

    let mut run = vec![&items[first]];
    for pair in items[first..].windows(2) {
        let [before, item] = pair else { break };
        let between = &analyzed[before.span.end as usize..item.span.start as usize];
        let next = matches!(item.kind, ItemKind::Use(_))
            && item.docs.is_none()
            && item.attributes.is_empty()
            && between.trim().is_empty()
            && between.matches('\n').count() < 2;
        if !next {
            break;
        }
        run.push(item);
    }
    let greater = run.iter().find(|item| {
        let written = &analyzed[item.span.start as usize..item.span.end as usize];
        let written = written.strip_prefix("pub").map_or(written, str::trim_start);
        written > line.as_str()
    });
    match greater {
        Some(item) => Some((at(item.span.start as usize)?, format!("{line}\n"))),
        None => {
            let last = run.last().expect("a run has a use");
            Some((at(last.span.end as usize)?, format!("\n{line}")))
        }
    }
}

/// The start of the doc comments on the lines right before offset `start`
/// of `text`, or `start` if there are none.
fn with_docs(text: &str, start: usize) -> usize {
    let mut from = start;
    let mut line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
    while line_start > 0 {
        let previous = text[..line_start - 1].rfind('\n').map_or(0, |at| at + 1);
        if !text[previous..line_start].trim_start().starts_with("///") {
            break;
        }
        from = previous;
        line_start = previous;
    }
    from
}
