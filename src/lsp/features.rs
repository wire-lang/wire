//! Hover, definition, references and completion on an analysis.

use std::collections::HashSet;

use crate::ast::Ident;
use crate::elab::facts::{self, Fact};
use crate::lexer::{Symbol, Token, lex};
use crate::resolve::Target;
use crate::source::{SourceId, Span, Spanned};

use super::analysis::Model;
use super::index::{Declaration, Kind, ScopeKind};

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

/// What the text before the cursor asks to complete.
#[derive(Debug, PartialEq, Eq)]
pub enum Context {
    /// A name.
    Name,
    /// A member of `a.b.c`.
    Member(Vec<String>),
    /// An item of `a::b`.
    Path(Vec<String>),
    /// After a `.` or `::` that follows no name or path, as in `f().`.
    Other,
}

/// The argument list of a call around the cursor.
#[derive(Debug, PartialEq, Eq)]
pub struct Arguments {
    /// The callee's path.
    pub callee: Vec<String>,
    /// The names of the named arguments written so far.
    pub named: HashSet<String>,
    /// Whether the cursor is where an argument's name goes.
    pub at_name: bool,
}

fn is_ident(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

/// The start of the identifier that ends at `end`.
fn ident_start(text: &str, end: usize) -> usize {
    text[..end]
        .char_indices()
        .rev()
        .take_while(|&(_, character)| is_ident(character))
        .last()
        .map_or(end, |(at, _)| at)
}

/// The start of the word the cursor is in, and what completes there.
pub fn context(text: &str, cursor: usize) -> (usize, Context) {
    let cursor = cursor.min(text.len());
    let start = ident_start(text, cursor);
    let before = &text[..start];
    let separated = |separator: &str| {
        let mut segments = Vec::new();
        let mut end = before.len();
        while text[..end].ends_with(separator) {
            let segment_end = end - separator.len();
            let segment_start = ident_start(text, segment_end);
            let segment = &text[segment_start..segment_end];
            if segment.is_empty() || segment.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            segments.push(segment.to_owned());
            end = segment_start;
        }
        segments.reverse();
        Some(segments)
    };
    let context = if before.ends_with("::") {
        separated("::").map(Context::Path)
    } else if before.ends_with('.') && !before.ends_with("..") {
        separated(".").map(Context::Member)
    } else {
        Some(Context::Name)
    };
    (start, context.unwrap_or(Context::Other))
}

/// Whether offset `at` of `text` is inside a comment or a string.
pub fn in_comment_or_string(text: &str, at: usize) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < at {
        let rest = &bytes[index..];
        if rest.starts_with(b"//") {
            match text[index..].find('\n') {
                Some(newline) if index + newline < at => index += newline,
                _ => return true,
            }
        } else if rest.starts_with(b"/*") {
            let mut depth = 0;
            let mut scan = index;
            loop {
                match (bytes.get(scan), bytes.get(scan + 1)) {
                    (Some(b'/'), Some(b'*')) => {
                        depth += 1;
                        scan += 2;
                    }
                    (Some(b'*'), Some(b'/')) => {
                        depth -= 1;
                        scan += 2;
                        if depth == 0 {
                            break;
                        }
                    }
                    (Some(_), _) => scan += 1,
                    (None, _) => return true,
                }
            }
            if scan > at {
                return true;
            }
            index = scan;
        } else if rest[0] == b'"' {
            let mut scan = index + 1;
            loop {
                match bytes.get(scan) {
                    Some(b'\\') => scan += 2,
                    Some(b'"' | b'\n' | b'\r') | None => break,
                    Some(_) => scan += 1,
                }
            }
            if scan >= at {
                return true;
            }
            index = scan + 1;
        } else {
            index += 1;
        }
    }
    false
}

/// The argument list of the call the cursor at `start`, the start of a
/// word, is in.
pub fn arguments(text: &str, start: usize) -> Option<Arguments> {
    let mut depth = 0;
    let mut open = None;
    for (at, character) in text[..start].char_indices().rev() {
        match character {
            ')' | ']' => depth += 1,
            '(' | '[' if depth > 0 => depth -= 1,
            '(' => {
                open = Some(at);
                break;
            }
            '[' | '{' | '}' | ';' if depth == 0 => return None,
            _ => {}
        }
    }
    let open = open?;

    let mut end = text[..open].trim_end().len();
    if text[..end].ends_with('>') {
        let mut depth = 0;
        let mut at = end;
        for (index, character) in text[..end].char_indices().rev() {
            match character {
                '>' => depth += 1,
                '<' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                at = index;
                break;
            }
        }
        end = text[..at].strip_suffix("::")?.len();
    }
    let mut callee = Vec::new();
    loop {
        let segment_start = ident_start(text, end);
        if segment_start == end {
            return None;
        }
        callee.push(text[segment_start..end].to_owned());
        match text[..segment_start].strip_suffix("::") {
            Some(before) => end = before.len(),
            None => break,
        }
    }
    callee.reverse();

    let mut depth = 0;
    let mut last = open;
    for (index, character) in text[open + 1..start].char_indices() {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => last = open + 1 + index,
            _ => {}
        }
    }
    let at_name = depth == 0 && text[last + 1..start].trim().is_empty();

    let mut named = HashSet::new();
    let mut depth = 0;
    let mut argument = open + 1;
    let mut end = text.len();
    for (index, character) in text[open + 1..].char_indices() {
        let at = open + 1 + index;
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => {
                end = at;
                break;
            }
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                named.extend(argument_name(&text[argument..at]));
                argument = at + 1;
            }
            _ => {}
        }
    }
    named.extend(argument_name(&text[argument..end]));
    Some(Arguments {
        callee,
        named,
        at_name,
    })
}

/// The name of a named argument: `name: value`.
fn argument_name(argument: &str) -> Option<String> {
    let argument = argument.trim_start();
    let end = argument
        .find(|character: char| !is_ident(character))
        .unwrap_or(argument.len());
    let rest = argument[end..].trim_start();
    (end > 0 && rest.starts_with(':') && !rest.starts_with("::"))
        .then(|| argument[..end].to_owned())
}

/// What a completion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completed {
    Declared(Kind),
    Method,
    /// A template, `insert`, that the client expands.
    Snippet,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub label: String,
    pub kind: Completed,
    pub detail: Option<String>,
    /// The text inserted, if not the label.
    pub insert: Option<String>,
    /// Lower ranks sort first.
    pub rank: u8,
}

/// The completions at `offset` in `source` of the analysis, for the word
/// that starts at `start` in `text`, the document's current text. Snippets
/// are among them if `snippets` is set.
pub fn complete(
    model: &Model,
    source: SourceId,
    offset: u32,
    text: &str,
    start: usize,
    context: &Context,
    snippets: bool,
) -> Vec<Completion> {
    if in_comment_or_string(text, start) {
        return Vec::new();
    }
    let mut found = match context {
        Context::Name => {
            let mut found = Vec::new();
            if let Some(arguments) = arguments(text, start)
                && arguments.at_name
            {
                found.extend(inputs(model, source, offset, &arguments));
            }
            found.extend(names(model, source, offset));
            if snippets {
                found.extend(templates(model, source, offset, text, start));
            }
            found
        }
        Context::Member(chain) => members(model, source, offset, chain),
        Context::Path(path) => path_items(model, source, offset, path),
        Context::Other => Vec::new(),
    };
    let mut seen = HashSet::new();
    found.retain(|completion| seen.insert((completion.label.clone(), completion.insert.clone())));
    found
}

fn declared(model: &Model, name: &Symbol, declaration: Span, rank: u8) -> Option<Completion> {
    let found = model.index.declarations.get(&declaration)?;
    let detail = match (&found.ty, found.kind) {
        (Some(ty), kind) if kind.has_value() => Some(ty.clone()),
        _ => found.detail.lines().next().map(str::to_owned),
    };
    Some(Completion {
        label: name.to_string(),
        kind: Completed::Declared(found.kind),
        detail,
        insert: None,
        rank,
    })
}

/// Where `target` is declared.
fn target_span(model: &Model, target: Target) -> Option<Span> {
    match target {
        Target::Item(item) => Some(model.resolver.item(item).at.2),
        Target::Package(package) => {
            let file = model.resolver.package_file(package)?;
            let source = model.program.files[file.0 as usize].ast.span.source;
            Some(Span::new(source, 0, 0))
        }
    }
}

/// Where a snippet is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A file's top level.
    Item,
    /// A module body, or a block of a generate construct in one.
    ModuleBlock,
    /// Any block.
    Block,
}

/// A template in the protocol's snippet syntax: `${1:default}` is a tab
/// stop with its default, tab stops with one number are linked, and `$0`
/// is where the cursor ends.
pub struct Snippet {
    pub name: &'static str,
    pub detail: &'static str,
    pub place: Place,
    pub body: &'static str,
}

pub const SNIPPETS: [Snippet; 14] = [
    Snippet {
        name: "module",
        detail: "module",
        place: Place::Item,
        body: "module ${1:Name}(${2:a: in bool}) -> (${3:y: out bool}) {\n    $0\n}",
    },
    Snippet {
        name: "top",
        detail: "#[top] module",
        place: Place::Item,
        body: "#[top]\nmodule ${1:Top}(${2:a: in bool}) -> (${3:y: out bool}) {\n    $0\n}",
    },
    Snippet {
        name: "test",
        detail: "#[test] module",
        place: Place::Item,
        body: "#[test(cycles = ${1:8}, reset_cycles = ${2:1})]\nmodule ${3:name}() {\n    $0\n}",
    },
    Snippet {
        name: "extern",
        detail: "extern module",
        place: Place::Item,
        body: "extern module ${1:Name}(${2:a: in bool}) -> (${3:y: out bool});",
    },
    Snippet {
        name: "domain",
        detail: "domain",
        place: Place::Item,
        body: "domain ${1:Name} {\n    clock: ${2:clk},\n    reset: ${3:rst} ${4:sync} ${5:high},\n    period_ps: ${6:10_000},\n}",
    },
    Snippet {
        name: "struct",
        detail: "struct",
        place: Place::Item,
        body: "struct ${1:Name} {\n    ${2:field}: ${3:u<8>},\n}",
    },
    Snippet {
        name: "enum",
        detail: "enum",
        place: Place::Item,
        body: "enum ${1:Name} {\n    ${2:A},\n    ${3:B},\n}",
    },
    Snippet {
        name: "interface",
        detail: "interface",
        place: Place::Item,
        body: "interface ${1:Name} {\n    ${2:valid: out bool},\n}",
    },
    Snippet {
        name: "fn",
        detail: "function",
        place: Place::Item,
        body: "fn ${1:name}(${2:x: u<8>}) -> ${3:u<8>} {\n    $0\n}",
    },
    Snippet {
        name: "pipeline",
        detail: "pipeline",
        place: Place::Item,
        body: "pipeline ${1:name}(${2:x}: ${3:u<8>}) -> ${4:u<8>} latency 1 {\n    $0\n  stage;\n    ${2:x}\n}",
    },
    Snippet {
        name: "reg",
        detail: "register and its next value",
        place: Place::ModuleBlock,
        body: "reg ${1:r}: ${2:u<8>} = ${3:0};\n${1:r}.next = ${1:r}$0;",
    },
    Snippet {
        name: "comb",
        detail: "comb block",
        place: Place::ModuleBlock,
        body: "comb {\n    $0\n}",
    },
    Snippet {
        name: "match",
        detail: "match",
        place: Place::Block,
        body: "match ${1:x} {\n    ${2:pattern} => {\n        $0\n    }\n    _ => {}\n}",
    },
    Snippet {
        name: "for",
        detail: "for loop",
        place: Place::Block,
        body: "for ${1:i} in ${2:0}..${3:N} {\n    $0\n}",
    },
];

/// The snippets offered for the word that starts at `start` in `text`.
fn templates(
    model: &Model,
    source: SourceId,
    offset: u32,
    text: &str,
    start: usize,
) -> Vec<Completion> {
    let public = match opening(source, &text[..start]) {
        Opening::None => return Vec::new(),
        Opening::Construct => false,
        Opening::Public => true,
    };
    let places: &[Place] = match model.index.scope_inside(source, offset) {
        None => &[Place::Item],
        Some(_) if public => &[],
        Some(scope) => match scope.kind {
            ScopeKind::ModuleBlock => &[Place::ModuleBlock, Place::Block],
            ScopeKind::Block => &[Place::Block],
            ScopeKind::Item | ScopeKind::Arms | ScopeKind::Arm | ScopeKind::Fields => &[],
        },
    };
    SNIPPETS
        .iter()
        .filter(|snippet| places.contains(&snippet.place))
        // An attribute goes before `pub`.
        .filter(|snippet| !(public && snippet.body.starts_with('#')))
        .map(|snippet| Completion {
            label: snippet.name.to_owned(),
            kind: Completed::Snippet,
            detail: Some(snippet.detail.to_owned()),
            insert: Some(snippet.body.to_owned()),
            rank: 3,
        })
        .collect()
}

/// What can start after a text.
enum Opening {
    /// Nothing a snippet inserts.
    None,
    /// An item or a statement.
    Construct,
    /// The rest of an item, after its `pub`.
    Public,
}

/// What can start after `before`, from its tokens with doc comments left
/// out.
fn opening(source: SourceId, before: &str) -> Opening {
    let Ok(tokens) = lex(source, before) else {
        return Opening::None;
    };
    let mut tokens: Vec<&Token> = tokens
        .iter()
        .map(|token| &token.value)
        .filter(|token| !matches!(token, Token::DocComment(_) | Token::Eof))
        .collect();
    let public = matches!(tokens.last(), Some(Token::Pub));
    if public {
        tokens.pop();
    }
    match (starts_statement(&tokens), public) {
        (false, _) => Opening::None,
        (true, false) => Opening::Construct,
        (true, true) => Opening::Public,
    }
}

/// Whether an item or a statement can start after `tokens`: they are none
/// or end with `{`, `}`, `;` or the `]` of an attribute.
fn starts_statement(tokens: &[&Token]) -> bool {
    match tokens.last() {
        None | Some(Token::LeftBrace | Token::RightBrace | Token::Semicolon) => true,
        Some(Token::RightBracket) => {
            let mut depth = 0;
            for (at, token) in tokens.iter().enumerate().rev() {
                match token {
                    Token::RightBracket => depth += 1,
                    Token::LeftBracket => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    return at > 0 && matches!(tokens[at - 1], Token::Hash);
                }
            }
            false
        }
        Some(_) => false,
    }
}

fn package(name: &Symbol, rank: u8) -> Completion {
    Completion {
        label: name.to_string(),
        kind: Completed::Declared(Kind::Package),
        detail: None,
        insert: None,
        rank,
    }
}

/// The names visible at `offset`: locals first, then the file's scope.
fn names(model: &Model, source: SourceId, offset: u32) -> Vec<Completion> {
    let index = &model.index;
    let mut found = Vec::new();
    for (name, declaration) in index.visible(index.scope_at(source, offset), offset) {
        found.extend(declared(model, &name, declaration, 1));
    }
    let Some(&file) = index.files.get(&source) else {
        return found;
    };
    for start in ["root", "std"] {
        found.push(package(&Symbol::from(start), 2));
    }
    for (name, target) in model.resolver.scope_names(file) {
        let completion = match target {
            Target::Package(_) => Some(package(&name, 2)),
            Target::Item(_) => {
                target_span(model, target).and_then(|span| declared(model, &name, span, 2))
            }
        };
        found.extend(completion);
    }
    found
}

/// The declaration `name` refers to at `offset`.
fn lookup(model: &Model, source: SourceId, offset: u32, name: &str) -> Option<Span> {
    let index = &model.index;
    let local = index
        .visible(index.scope_at(source, offset), offset)
        .into_iter()
        .find(|(local, _)| local.as_str() == name);
    if let Some((_, declaration)) = local {
        return Some(declaration);
    }
    let file = *index.files.get(&source)?;
    let target = model.resolver.find(file, &Symbol::from(name))?;
    target_span(model, target)
}

/// The struct, enum, interface or module whose members the value
/// declared at `declaration` has.
fn item_of(model: &Model, declaration: Span) -> Option<Span> {
    model
        .facts
        .values
        .get(&declaration)
        .and_then(|facts| facts.iter().find_map(|fact| fact.item))
        .or_else(|| model.index.declarations.get(&declaration)?.item)
}

/// The fields, ports and methods of the value `chain` names.
fn members(model: &Model, source: SourceId, offset: u32, chain: &[String]) -> Vec<Completion> {
    let Some((first, rest)) = chain.split_first() else {
        return Vec::new();
    };
    let Some(mut declaration) = lookup(model, source, offset, first) else {
        return Vec::new();
    };
    for name in rest {
        let member = item_of(model, declaration)
            .and_then(|item| model.index.member(item, &Symbol::from(name.as_str())));
        match member {
            Some(member) => declaration = member,
            None => return Vec::new(),
        }
    }

    let mut found = Vec::new();
    if let Some(item) = item_of(model, declaration)
        && let Some(found_item) = model.index.declarations.get(&item)
        && matches!(
            found_item.kind,
            Kind::Struct | Kind::Interface | Kind::Module | Kind::ExternModule
        )
    {
        for (name, member) in &found_item.members {
            found.extend(declared(model, name, *member, 1));
        }
    }
    for method in methods(model, declaration) {
        found.push(Completion {
            label: method.to_owned(),
            kind: Completed::Method,
            detail: None,
            insert: None,
            rank: 2,
        });
    }
    found
}

/// The built-in methods of the value declared at `declaration`: those
/// elaboration found, else those of the type written there.
fn methods(model: &Model, declaration: Span) -> Vec<&'static str> {
    if let Some(facts) = model.facts.values.get(&declaration) {
        let mut found: Vec<&'static str> = Vec::new();
        for method in facts.iter().flat_map(|fact| fact.methods) {
            if !found.contains(method) {
                found.push(method);
            }
        }
        return found;
    }
    let Some(declared) = model.index.declarations.get(&declaration) else {
        return Vec::new();
    };
    let interface = declared
        .item
        .and_then(|item| model.index.declarations.get(&item))
        .is_some_and(|item| item.kind == Kind::Interface);
    if interface {
        return Vec::new();
    }
    let ty = declared.ty.as_deref().unwrap_or_default();
    let register = declared.kind == Kind::Reg;
    let list: &[&str] = match declared.kind {
        Kind::Mem => &facts::MEMORY,
        Kind::Instance | Kind::Module | Kind::ExternModule => &[],
        _ if ty.starts_with("u<") && register => &facts::UNSIGNED_REGISTER,
        _ if ty.starts_with("u<") => &facts::INTEGER,
        _ if ty.starts_with("s<") && register => &facts::SIGNED_REGISTER,
        _ if ty.starts_with("s<") => &facts::SIGNED,
        _ if ty.is_empty() => &[],
        _ if register => &["bits", "next"],
        _ => &["bits"],
    };
    list.to_vec()
}

/// The items and packages of the package `path` names, or the variants
/// of the enum it names.
fn path_items(model: &Model, source: SourceId, offset: u32, path: &[String]) -> Vec<Completion> {
    let Some(&file) = model.index.files.get(&source) else {
        return Vec::new();
    };
    let segments: Vec<Ident> = path
        .iter()
        .map(|segment| Spanned {
            value: Symbol::from(segment.as_str()),
            span: Span::new(source, offset, offset),
        })
        .collect();
    let Ok(Some(resolved)) = model.resolver.resolve(file, &segments) else {
        return Vec::new();
    };
    if !resolved.rest.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    match resolved.target {
        Target::Package(from) => {
            let here = model.resolver.file_package(file);
            for (name, target) in model.resolver.members(from, here) {
                let completion = match target {
                    Target::Package(_) => Some(package(&name, 1)),
                    Target::Item(_) => {
                        target_span(model, target).and_then(|span| declared(model, &name, span, 1))
                    }
                };
                found.extend(completion);
            }
        }
        Target::Item(_) => {
            let Some(item) = target_span(model, resolved.target) else {
                return found;
            };
            if let Some(declaration) = model.index.declarations.get(&item)
                && declaration.kind == Kind::Enum
            {
                for (name, variant) in &declaration.members {
                    found.extend(declared(model, name, *variant, 1));
                }
            }
        }
    }
    found
}

/// The inputs of the module `arguments` instantiates that no named
/// argument connects yet, each inserted as `name: `.
fn inputs(model: &Model, source: SourceId, offset: u32, arguments: &Arguments) -> Vec<Completion> {
    let callee = match &arguments.callee[..] {
        [name] => lookup(model, source, offset, name),
        path => {
            let Some(&file) = model.index.files.get(&source) else {
                return Vec::new();
            };
            let segments: Vec<Ident> = path
                .iter()
                .map(|segment| Spanned {
                    value: Symbol::from(segment.as_str()),
                    span: Span::new(source, offset, offset),
                })
                .collect();
            match model.resolver.resolve(file, &segments) {
                Ok(Some(resolved)) if resolved.rest.is_empty() => {
                    target_span(model, resolved.target)
                }
                _ => None,
            }
        }
    };
    let Some(module) = callee.and_then(|callee| model.index.declarations.get(&callee)) else {
        return Vec::new();
    };
    if !matches!(module.kind, Kind::Module | Kind::ExternModule) {
        return Vec::new();
    }
    module
        .members
        .iter()
        .filter(|(name, _)| !arguments.named.contains(name.as_str()))
        .filter_map(|(name, port)| {
            let port = model.index.declarations.get(port)?;
            (port.kind == Kind::Input).then(|| Completion {
                label: format!("{name}:"),
                kind: Completed::Declared(Kind::Input),
                detail: port.ty.clone(),
                insert: Some(format!("{name}: ")),
                rank: 0,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_come_from_the_text_before_the_cursor() {
        let text = "a.b.c";
        assert_eq!(
            context(text, 5),
            (4, Context::Member(vec!["a".into(), "b".into()]))
        );
        assert_eq!(
            context("std::ma", 7),
            (5, Context::Path(vec!["std".into()]))
        );
        assert_eq!(context("x + y", 5), (4, Context::Name));
        assert_eq!(context("0..", 3), (3, Context::Name));
        assert_eq!(context("f().", 4), (4, Context::Other));
        assert_eq!(context("a[0].b", 6), (5, Context::Other));
        assert_eq!(context("t.0.", 4), (4, Context::Other));
        assert_eq!(context("Core::<8>::", 11), (11, Context::Other));
    }

    #[test]
    fn comments_and_strings_hold_no_completion() {
        let text = "a // b\nc /* d /* e */ f */ g \"h \\\" i\" j \"k\nl";
        let inside = |word: &str| in_comment_or_string(text, text.find(word).unwrap());
        for word in ["b", "d", "e", "f", "h", "i", "k"] {
            assert!(inside(word), "{word}");
        }
        for word in ["a", "c", "g", "j", "l"] {
            assert!(!inside(word), "{word}");
        }
        assert!(in_comment_or_string("x /* open", 9));
        assert!(in_comment_or_string("x // end", 8));
    }

    #[test]
    fn arguments_list_the_named_ones_written() {
        let text = "let d = Delay::<8>(value: x, en";
        let arguments = arguments(text, text.len() - 2).unwrap();
        assert_eq!(arguments.callee, vec!["Delay".to_owned()]);
        assert!(arguments.named.contains("value"));
        assert!(arguments.at_name);

        let text = "let d = m::Delay(value: f(a, b), x";
        let arguments = super::arguments(text, text.len()).unwrap();
        assert_eq!(arguments.callee, vec!["m".to_owned(), "Delay".to_owned()]);
        assert_eq!(arguments.named.len(), 1);

        let text = "let d = Delay(value: ";
        assert!(!super::arguments(text, text.len()).unwrap().at_name);
        assert!(super::arguments("x = { y", 7).is_none());
    }
}
