//! Completion: what the cursor's position accepts, as the parser finds it,
//! and the names, keywords and templates that fit there.

use std::cell::OnceCell;
use std::collections::HashSet;

use crate::ast::Ident;
use crate::elab::facts;
use crate::lexer::{Symbol, lex};
use crate::parser::{self, AttributePlace, BlockKind, Expected};
use crate::resolve::Target;
use crate::source::{SourceId, Span, Spanned};

use super::analysis::Model;
use super::imports;
use super::index::{BUILTIN_TYPES, Kind};
use super::text::Edit;

/// What a completion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completed {
    Declared(Kind),
    Method,
    BuiltinType,
    Keyword,
    /// A template that starts with no single keyword.
    Snippet,
    Attribute,
    /// A word an attribute takes as an argument.
    Value,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub label: String,
    pub kind: Completed,
    pub detail: Option<String>,
    /// Markdown.
    pub documentation: Option<String>,
    /// The text inserted, if not the label.
    pub insert: Option<String>,
    /// Whether `insert` is a template in the protocol's snippet syntax.
    pub template: bool,
    /// Lower ranks sort first.
    pub rank: u8,
    /// The `use` that picking it adds.
    pub import: Option<Import>,
}

/// A `use` added to the document: its path, and where and what it inserts
/// in the document's current text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub path: String,
    pub at: usize,
    pub text: String,
}

impl Completion {
    fn new(label: impl Into<String>, kind: Completed, rank: u8) -> Self {
        Self {
            label: label.into(),
            kind,
            detail: None,
            documentation: None,
            insert: None,
            template: false,
            rank,
            import: None,
        }
    }
}

/// The completions for the word from `start` to `end` of a document's text.
#[derive(Debug, Default)]
pub struct Completions {
    pub start: usize,
    pub end: usize,
    /// By rank, then label.
    pub found: Vec<Completion>,
}

/// A template in the protocol's snippet syntax: `${1:default}` is a tab
/// stop with its default, tab stops with one number are linked, and `$0`
/// is where the cursor ends.
pub struct Template {
    pub name: &'static str,
    pub detail: &'static str,
    pub body: &'static str,
}

/// The templates of keywords that start a construct.
pub const TEMPLATES: [Template; 14] = [
    Template {
        name: "module",
        detail: "module",
        body: "module ${1:Name}(${2:a: bool}) -> (${3:y: bool}) {\n    $0\n}",
    },
    Template {
        name: "extern",
        detail: "extern module",
        body: "extern module ${1:Name}(${2:a: bool}) -> (${3:y: bool});",
    },
    Template {
        name: "domain",
        detail: "domain",
        body: "domain ${1:Name} {\n    clock: ${2:clk},\n    reset: ${3:rst} ${4:sync} ${5:high},\n    period_ps: ${6:10_000},\n}",
    },
    Template {
        name: "struct",
        detail: "struct",
        body: "struct ${1:Name} {\n    ${2:field}: ${3:u<8>},\n}",
    },
    Template {
        name: "enum",
        detail: "enum",
        body: "enum ${1:Name} {\n    ${2:A},\n    ${3:B},\n}",
    },
    Template {
        name: "interface",
        detail: "interface",
        body: "interface ${1:Name} {\n    ${2:valid: out bool},\n}",
    },
    Template {
        name: "fn",
        detail: "function",
        body: "fn ${1:name}(${2:x: u<8>}) -> ${3:u<8>} {\n    $0\n}",
    },
    Template {
        name: "pipeline",
        detail: "pipeline",
        body: "pipeline ${1:name}(${2:x}: ${3:u<8>}) -> ${4:u<8>} latency 1 {\n    $0\n  stage;\n    ${2:x}\n}",
    },
    Template {
        name: "reg",
        detail: "register and its next value",
        body: "reg ${1:r}: ${2:u<8>} = ${3:0};\n${1:r}.next = ${1:r}$0;",
    },
    Template {
        name: "comb",
        detail: "comb block",
        body: "comb {\n    $0\n}",
    },
    Template {
        name: "if",
        detail: "if",
        body: "if ${1:condition} {\n    $0\n}",
    },
    Template {
        name: "else",
        detail: "else",
        body: "else {\n    $0\n}",
    },
    Template {
        name: "match",
        detail: "match",
        body: "match ${1:x} {\n    ${2:pattern} => {\n        $0\n    }\n    _ => {}\n}",
    },
    Template {
        name: "for",
        detail: "for loop",
        body: "for ${1:i} in ${2:0}..${3:N} {\n    $0\n}",
    },
];

/// The template of `if` where its value is used.
pub const IF_ELSE: Template = Template {
    name: "if",
    detail: "if with else",
    body: "if ${1:condition} {\n    $2\n} else {\n    $0\n}",
};

/// Templates that start with no single keyword, offered where an item
/// starts at a file's top level.
pub const SNIPPETS: [Template; 2] = [
    Template {
        name: "top",
        detail: "#[top] module",
        body: "#[top]\nmodule ${1:Top}(${2:a: bool}) -> (${3:y: bool}) {\n    $0\n}",
    },
    Template {
        name: "test",
        detail: "#[test] module",
        body: "#[test(cycles = ${1:8}, reset_cycles = ${2:1})]\nmodule ${3:name}() {\n    $0\n}",
    },
];

const ITEM_KEYWORDS: [&str; 12] = [
    "use",
    "pub",
    "const",
    "type",
    "domain",
    "struct",
    "enum",
    "interface",
    "module",
    "extern",
    "pipeline",
    "fn",
];

const EXPRESSION_KEYWORDS: [&str; 5] = ["if", "match", "true", "false", "dontcare"];

fn statement_keywords(block: BlockKind) -> &'static [&'static str] {
    match block {
        BlockKind::Module => &[
            "let", "reg", "mem", "const", "comb", "if", "match", "for", "assert", "assume", "cover",
        ],
        BlockKind::Pipeline => &[
            "let", "stage", "const", "if", "match", "for", "assert", "assume", "cover",
        ],
        BlockKind::Function => &[
            "let", "const", "if", "match", "for", "return", "assert", "assume", "cover",
        ],
        BlockKind::Other => &[
            "let", "const", "if", "match", "for", "assert", "assume", "cover",
        ],
    }
}

fn attributes(place: AttributePlace) -> &'static [&'static str] {
    match place {
        AttributePlace::Item => &[
            "top", "test", "formal", "crossing", "encoding", "name", "params", "sim", "verilog",
        ],
        AttributePlace::Port => &["name", "allow", "verilog"],
        AttributePlace::Statement => &[
            "name",
            "reset",
            "read",
            "read_during_write",
            "trace",
            "init_file",
            "allow",
            "verilog",
        ],
        AttributePlace::InterfacePort | AttributePlace::Field | AttributePlace::Variant => &[],
    }
}

/// What an attribute takes as arguments.
enum Takes {
    /// Arguments `name = value`, each once.
    Named(&'static [&'static str]),
    /// One of these words.
    Words(&'static [&'static str]),
    Expression,
    Nothing,
}

fn takes(attribute: &str) -> Takes {
    match attribute {
        "test" => Takes::Named(&["cycles", "reset_cycles"]),
        "formal" => Takes::Named(&["reset_cycles"]),
        "encoding" => Takes::Words(&["one_hot", "gray"]),
        "read" => Takes::Words(&["sync", "async"]),
        "read_during_write" => Takes::Words(&["old", "new"]),
        "allow" => Takes::Words(&["unused"]),
        "reset" | "sim" | "trace" => Takes::Expression,
        _ => Takes::Nothing,
    }
}

/// The names that fit a position.
#[derive(Debug, Clone, Copy)]
enum Fits {
    Expression,
    Type,
    Domain,
    Pattern,
    /// What a `let` pattern destructures.
    Destructure,
    Any,
}

impl Fits {
    fn takes(self, kind: Kind) -> bool {
        match self {
            Fits::Expression => kind != Kind::Interface,
            Fits::Type => matches!(
                kind,
                Kind::Struct
                    | Kind::Enum
                    | Kind::TypeAlias
                    | Kind::Interface
                    | Kind::TypeParam
                    | Kind::Package
            ),
            Fits::Domain => matches!(kind, Kind::Domain | Kind::DomainParam),
            Fits::Pattern => matches!(
                kind,
                Kind::Const | Kind::ConstParam | Kind::Enum | Kind::Struct | Kind::Package
            ),
            Fits::Destructure => matches!(kind, Kind::Struct | Kind::Package),
            Fits::Any => true,
        }
    }
}

/// What the text before the word asks to complete.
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

/// The end of the identifier that starts at `start`.
fn ident_end(text: &str, start: usize) -> usize {
    text[start..]
        .find(|character: char| !is_ident(character))
        .map_or(text.len(), |at| start + at)
}

/// What completes at the word that starts at `start`.
pub fn context(text: &str, start: usize) -> Context {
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
    context.unwrap_or(Context::Other)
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

/// The names written before `separator` in the list that opens at offset
/// `open` of `text`, `name: value` or `name = value`, but in the element
/// that holds offset `cursor`.
pub fn written(text: &str, open: usize, separator: char, cursor: usize) -> HashSet<String> {
    let mut named = HashSet::new();
    let mut depth = 0;
    let mut element = open + 1;
    let mut end = text.len();
    let mut take = |from: usize, to: usize| {
        if !(from..=to).contains(&cursor) {
            named.extend(element_name(&text[from..to], separator));
        }
    };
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
                take(element, at);
                element = at + 1;
            }
            _ => {}
        }
    }
    take(element, end);
    named
}

/// The name of `name: value` or `name = value`, by `separator`.
fn element_name(element: &str, separator: char) -> Option<String> {
    let element = element.trim_start();
    let end = element
        .find(|character: char| !is_ident(character))
        .unwrap_or(element.len());
    let after = element[end..].trim_start().strip_prefix(separator)?;
    (end > 0 && !after.starts_with(separator)).then(|| element[..end].to_owned())
}

/// The completions for the word around `cursor` in `text`, a document's
/// current text. `analyzed` is the text the model was analyzed from.
/// Templates are among them if `snippets` is set.
pub fn complete(
    model: &Model,
    source: SourceId,
    analyzed: &str,
    text: &str,
    cursor: usize,
    snippets: bool,
) -> Completions {
    let cursor = cursor.min(text.len());
    let start = ident_start(text, cursor);
    let mut completions = Completions {
        start,
        end: ident_end(text, start),
        found: Vec::new(),
    };
    if in_comment_or_string(text, start) || text[start..].starts_with(|c: char| c.is_ascii_digit())
    {
        return completions;
    }

    let (from, analyzed_from) = item_start(model, source, analyzed, text, start);
    let offset = analyzed_from as u32
        + Edit::new(&analyzed[analyzed_from..], &text[from..]).to_old((start - from) as u32);
    let Ok(tokens) = lex(source, &text[from..start]) else {
        return completions;
    };
    let Some(expected) = parser::expected_at_end(source, tokens) else {
        return completions;
    };

    let place = Place {
        model,
        source,
        offset,
        text,
        analyzed,
        cursor: start,
        from,
        importable: OnceCell::new(),
    };
    let use_member = expected.iter().find_map(|expected| match expected {
        Expected::UseMember(path) => Some(path),
        _ => None,
    });
    let mut found = match (use_member, context(text, start)) {
        (Some(path), _) => {
            let path: Vec<String> = path.iter().map(ToString::to_string).collect();
            place.path_items(&path)
        }
        (None, Context::Name) => place.offered(&expected, snippets),
        (None, Context::Member(chain)) => place.members(&chain),
        (None, Context::Path(path)) => place.path_items(&path),
        (None, Context::Other) => Vec::new(),
    };
    let mut seen = HashSet::new();
    found.retain(|completion| {
        let import = completion.import.as_ref().map(|import| import.path.clone());
        seen.insert((completion.label.clone(), completion.insert.clone(), import))
    });
    found.sort_by(|a, b| (a.rank, &a.label).cmp(&(b.rank, &b.label)));
    completions.found = found;
    completions
}

/// Where in `text` the item around offset `start` starts, and where that
/// is in `analyzed`, the text the model was analyzed from: the item the
/// model has there, else the end of the item before, else the start of
/// the file. An item is where the edits since map it, or where its text
/// appears once in `text`.
pub(super) fn item_start(
    model: &Model,
    source: SourceId,
    analyzed: &str,
    text: &str,
    start: usize,
) -> (usize, usize) {
    let Some(file) = model
        .program
        .files
        .iter()
        .find(|file| file.ast.span.source == source)
    else {
        return (0, 0);
    };
    let edit = Edit::new(analyzed, text);
    let mut from = (0, 0);
    for item in &file.ast.items {
        let span = item.span.start as usize..item.span.end as usize;
        let found = match edit.to_new(item.span.start) {
            Some(new) => Some((
                new as usize,
                edit.to_new(item.span.end).map(|end| end as usize),
            )),
            None => once(text, &analyzed[span.clone()]).map(|at| (at, Some(at + span.len()))),
        };
        let Some((item_start, item_end)) = found else {
            continue;
        };
        let candidate = match item_end {
            Some(end) if end <= start => (end, span.end),
            _ => (item_start, span.start),
        };
        if item_start <= start && candidate.0 > from.0 {
            from = candidate;
        }
    }
    from
}

/// The declaration `path` names at `offset` of the analyzed text of
/// `source`: an item, a package or a variant. `text` is the document's
/// current text.
pub(super) fn resolve_at(
    model: &Model,
    source: SourceId,
    offset: u32,
    text: &str,
    path: &[String],
) -> Option<Span> {
    let place = Place {
        model,
        source,
        offset,
        text,
        analyzed: text,
        cursor: 0,
        from: 0,
        importable: OnceCell::new(),
    };
    place.resolve(path)
}

/// Where `needle` is in `text`, if it is there once.
fn once(text: &str, needle: &str) -> Option<usize> {
    let mut found = text.match_indices(needle).map(|(at, _)| at);
    let at = found.next()?;
    found.next().is_none().then_some(at)
}

/// A keyword, inserting its template if `template` is one.
fn keyword(word: &'static str, template: Option<&Template>) -> Completion {
    let mut completion = Completion::new(word, Completed::Keyword, 4);
    match template {
        Some(template) => {
            completion.detail = Some(template.detail.to_owned());
            completion.insert = Some(template.body.to_owned());
            completion.template = true;
        }
        None => {
            completion.insert = match word {
                "true" | "false" | "dontcare" => None,
                "stage" => Some("stage;".to_owned()),
                _ => Some(format!("{word} ")),
            };
        }
    }
    completion
}

fn template(word: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|template| template.name == word)
}

/// The position completion answers at.
struct Place<'a> {
    model: &'a Model,
    source: SourceId,
    /// The word's start in the analyzed text.
    offset: u32,
    /// The document's current text.
    text: &'a str,
    /// The text the model was analyzed from.
    analyzed: &'a str,
    /// The word's start in `text`.
    cursor: usize,
    /// Where the parsed text starts in `text`, which the offsets the
    /// parser gives count from.
    from: usize,
    /// The items to import here, each with its kind, once found.
    importable: OnceCell<Vec<(Kind, Completion)>>,
}

impl Place<'_> {
    /// What fits where the parser expects `expected`.
    fn offered(&self, expected: &[Expected], snippets: bool) -> Vec<Completion> {
        let attribute = expected.iter().find_map(|expected| match expected {
            Expected::AttributeArgument { name, open } => Some((name, *open)),
            _ => None,
        });
        if let Some((name, open)) = attribute {
            match takes(name.as_str()) {
                Takes::Named(names) => {
                    let written = written(self.text, self.from + open as usize, '=', self.cursor);
                    return names
                        .iter()
                        .filter(|name| !written.contains(**name))
                        .map(|name| {
                            let mut completion =
                                Completion::new(format!("{name} ="), Completed::Value, 0);
                            completion.insert = Some(format!("{name} = "));
                            completion
                        })
                        .collect();
                }
                Takes::Words(words) => {
                    return words
                        .iter()
                        .map(|word| Completion::new(*word, Completed::Value, 0))
                        .collect();
                }
                Takes::Nothing => return Vec::new(),
                Takes::Expression => {}
            }
        }

        let with_template =
            |word: &'static str| keyword(word, snippets.then(|| template(word)).flatten());
        let mut found = Vec::new();
        for expected in expected {
            match expected {
                Expected::Item { public } => {
                    for word in ITEM_KEYWORDS {
                        if !(*public && word == "pub") {
                            found.push(with_template(word));
                        }
                    }
                    if snippets && !public {
                        found.extend(SNIPPETS.iter().map(|snippet| {
                            let mut completion =
                                Completion::new(snippet.name, Completed::Snippet, 4);
                            completion.detail = Some(snippet.detail.to_owned());
                            completion.insert = Some(snippet.body.to_owned());
                            completion.template = true;
                            completion
                        }));
                    }
                }
                Expected::Statement { block, valued } => {
                    found.extend(self.names(Fits::Expression));
                    found.extend(self.importable(Fits::Expression));
                    found.extend(
                        statement_keywords(*block)
                            .iter()
                            .map(|word| with_template(word)),
                    );
                    if *valued && snippets {
                        found.push(keyword("if", Some(&IF_ELSE)));
                    }
                }
                Expected::Expression { value } => {
                    found.extend(self.variants(value.as_deref()));
                    found.extend(self.names(Fits::Expression));
                    found.extend(self.importable(Fits::Expression));
                    for word in EXPRESSION_KEYWORDS {
                        let template = match word {
                            "if" => Some(&IF_ELSE),
                            _ => template(word),
                        };
                        found.push(keyword(word, template.filter(|_| snippets)));
                    }
                }
                Expected::Type => {
                    found.extend(self.names(Fits::Type));
                    found.extend(self.importable(Fits::Type));
                    found.extend(builtin_types());
                    found.push(keyword("flip", None));
                }
                Expected::GenericArgument => {
                    found.extend(self.names(Fits::Any));
                    found.extend(self.importable(Fits::Any));
                    found.extend(builtin_types());
                }
                Expected::Domain => {
                    found.extend(self.names(Fits::Domain));
                    found.extend(self.importable(Fits::Domain));
                }
                Expected::Pattern { value } => {
                    found.extend(self.variants(value.as_deref()));
                    found.extend(self.names(Fits::Pattern));
                    found.extend(self.importable(Fits::Pattern));
                }
                Expected::LetPattern => {
                    found.extend(self.names(Fits::Destructure));
                    found.extend(self.importable(Fits::Destructure));
                }
                Expected::UsePath => found.extend(self.names(Fits::Any)),
                Expected::UseMember(_) | Expected::AttributeArgument { .. } => {}
                Expected::Attribute(place) => found.extend(
                    attributes(*place)
                        .iter()
                        .map(|name| Completion::new(*name, Completed::Attribute, 1)),
                ),
                Expected::LiteralField { path, open } => {
                    let written = written(self.text, self.from + *open as usize, ':', self.cursor);
                    found.extend(self.unwritten(path, &written, Kind::Struct, Kind::Field));
                    found.extend(self.unwritten(path, &written, Kind::Variant, Kind::Field));
                }
                Expected::Argument { callee, open } => {
                    let written = written(self.text, self.from + *open as usize, ':', self.cursor);
                    found.extend(self.unwritten(callee, &written, Kind::Module, Kind::Input));
                    found.extend(self.unwritten(callee, &written, Kind::ExternModule, Kind::Input));
                }
                Expected::Keyword(word) => {
                    let template = template(word).filter(|_| snippets && *word == "else");
                    found.push(keyword(word, template));
                }
            }
        }
        found
    }

    fn declared(&self, name: &Symbol, declaration: Span, rank: u8) -> Option<Completion> {
        let found = self.model.index.declarations.get(&declaration)?;
        let mut completion = Completion::new(name.as_str(), Completed::Declared(found.kind), rank);
        completion.detail = match (&found.ty, found.kind) {
            (Some(ty), kind) if kind.has_value() => Some(ty.clone()),
            _ => found.detail.lines().next().map(str::to_owned),
        };
        completion.documentation = found.docs.as_deref().map(str::to_owned);
        Some(completion)
    }

    /// The names visible here that fit: locals first, then the file's scope.
    fn names(&self, fits: Fits) -> Vec<Completion> {
        let model = self.model;
        let index = &model.index;
        let mut found = Vec::new();
        let scope = index.scope_at(self.source, self.offset);
        for (name, declaration) in index.visible(scope, self.offset) {
            found.extend(self.declared(&name, declaration, 1));
        }
        if let Some(&file) = index.files.get(&self.source) {
            for start in ["root", "std"] {
                found.push(package(&Symbol::from(start), 2));
            }
            for (name, target) in model.resolver.scope_names(file) {
                let completion = match target {
                    Target::Package(_) => Some(package(&name, 2)),
                    Target::Item(_) => {
                        target_span(model, target).and_then(|span| self.declared(&name, span, 2))
                    }
                };
                found.extend(completion);
            }
        }
        found.retain(|completion| match completion.kind {
            Completed::Declared(kind) => fits.takes(kind),
            _ => true,
        });
        found
    }

    /// The items of other packages that fit and whose names nothing here
    /// binds, each adding the `use` that imports it.
    fn importable(&self, fits: Fits) -> Vec<Completion> {
        self.importable
            .get_or_init(|| self.find_importable())
            .iter()
            .filter(|(kind, _)| fits.takes(*kind))
            .map(|(_, completion)| completion.clone())
            .collect()
    }

    fn find_importable(&self) -> Vec<(Kind, Completion)> {
        let model = self.model;
        let Some(&file) = model.index.files.get(&self.source) else {
            return Vec::new();
        };
        let Some(ast) = model
            .program
            .files
            .get(file.0 as usize)
            .map(|program_file| &program_file.ast)
        else {
            return Vec::new();
        };
        if self.source.std_index().is_some() {
            return Vec::new();
        }
        let index = &model.index;
        let bound: HashSet<Symbol> = index
            .visible(index.scope_at(self.source, self.offset), self.offset)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let edit = Edit::new(self.analyzed, self.text);
        let mut found = Vec::new();
        for item in imports::importable(model, file, &bound) {
            let Some((at, text)) =
                imports::insertion(ast, self.analyzed, self.text, &edit, &item.path)
            else {
                continue;
            };
            let Some(mut completion) = self.declared(&item.name, item.declaration, 3) else {
                continue;
            };
            completion.detail = Some(item.path.clone());
            completion.import = Some(Import {
                path: item.path,
                at,
                text,
            });
            found.push((item.kind, completion));
        }
        found
    }

    /// The declaration `name` refers to here.
    fn lookup(&self, name: &str) -> Option<Span> {
        let index = &self.model.index;
        let local = index
            .visible(index.scope_at(self.source, self.offset), self.offset)
            .into_iter()
            .find(|(local, _)| local.as_str() == name);
        if let Some((_, declaration)) = local {
            return Some(declaration);
        }
        let file = *index.files.get(&self.source)?;
        let target = self.model.resolver.find(file, &Symbol::from(name))?;
        target_span(self.model, target)
    }

    /// The declaration `path` names here: an item, a package or a variant.
    fn resolve(&self, path: &[String]) -> Option<Span> {
        if let [name] = path {
            return self.lookup(name);
        }
        let file = *self.model.index.files.get(&self.source)?;
        let segments: Vec<Ident> = path
            .iter()
            .map(|segment| Spanned {
                value: Symbol::from(segment.as_str()),
                span: Span::new(self.source, self.offset, self.offset),
            })
            .collect();
        let resolved = self.model.resolver.resolve(file, &segments).ok()??;
        let target = target_span(self.model, resolved.target)?;
        match resolved.rest {
            [] => Some(target),
            [variant] => {
                let item = self.model.index.declarations.get(&target)?;
                let mut members = item.members.iter();
                (item.kind == Kind::Enum)
                    .then(|| members.find(|(name, _)| *name == variant.value))?
                    .map(|(_, declaration)| *declaration)
            }
            _ => None,
        }
    }

    /// The declaration of the value `chain` names: a name, then fields or
    /// ports read through it, or `next` of a register.
    fn value(&self, chain: &[String]) -> Option<Span> {
        let (first, rest) = chain.split_first()?;
        let mut declaration = self.lookup(first)?;
        for name in rest {
            let register = self
                .model
                .index
                .declarations
                .get(&declaration)
                .is_some_and(|found| found.kind == Kind::Reg);
            if register && name == "next" {
                continue;
            }
            declaration = item_of(self.model, declaration)
                .and_then(|item| self.model.index.member(item, &Symbol::from(name.as_str())))?;
        }
        Some(declaration)
    }

    /// The variants of the enum the value `chain` has, as `E::V`, if `E`
    /// names the enum here.
    fn variants(&self, chain: Option<&[Symbol]>) -> Vec<Completion> {
        let Some(chain) = chain else {
            return Vec::new();
        };
        let chain: Vec<String> = chain.iter().map(ToString::to_string).collect();
        let Some(item) = self
            .value(&chain)
            .and_then(|declaration| item_of(self.model, declaration))
        else {
            return Vec::new();
        };
        let Some(found) = self.model.index.declarations.get(&item) else {
            return Vec::new();
        };
        if found.kind != Kind::Enum {
            return Vec::new();
        }
        let Some(named) = self.name_of(item, &found.name) else {
            return Vec::new();
        };
        found
            .members
            .iter()
            .filter_map(|(name, variant)| {
                let mut completion = self.declared(name, *variant, 0)?;
                completion.label = format!("{named}::{name}");
                Some(completion)
            })
            .collect()
    }

    /// The name the item declared at `item` as `declared` has here: its own
    /// name if that refers to it, else the first other name in the file's
    /// scope that does.
    fn name_of(&self, item: Span, declared: &Symbol) -> Option<Symbol> {
        if self.lookup(declared.as_str()) == Some(item) {
            return Some(declared.clone());
        }
        let file = *self.model.index.files.get(&self.source)?;
        self.model
            .resolver
            .scope_names(file)
            .into_iter()
            .filter(|(name, target)| {
                target_span(self.model, *target) == Some(item)
                    && self.lookup(name.as_str()) == Some(item)
            })
            .map(|(name, _)| name)
            .min_by(|a, b| a.as_str().cmp(b.as_str()))
    }

    /// The members of kind `member` of the item of kind `kind` that `path`
    /// names, but those `written`, each inserted as `name: `.
    fn unwritten(
        &self,
        path: &[Symbol],
        written: &HashSet<String>,
        kind: Kind,
        member: Kind,
    ) -> Vec<Completion> {
        let path: Vec<String> = path.iter().map(ToString::to_string).collect();
        let Some(item) = self
            .resolve(&path)
            .and_then(|span| self.model.index.declarations.get(&span))
        else {
            return Vec::new();
        };
        if item.kind != kind {
            return Vec::new();
        }
        item.members
            .iter()
            .filter(|(name, _)| !written.contains(name.as_str()))
            .filter_map(|(name, declaration)| {
                let mut completion = self.declared(name, *declaration, 0)?;
                if completion.kind != Completed::Declared(member) {
                    return None;
                }
                completion.label = format!("{name}:");
                completion.insert = Some(format!("{name}: "));
                Some(completion)
            })
            .collect()
    }

    /// The fields, ports and methods of the value `chain` names.
    fn members(&self, chain: &[String]) -> Vec<Completion> {
        let model = self.model;
        let Some(declaration) = self.value(chain) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        if let Some(item) = item_of(model, declaration)
            && let Some(found_item) = model.index.declarations.get(&item)
            && matches!(
                found_item.kind,
                Kind::Struct | Kind::Interface | Kind::Module | Kind::ExternModule
            )
        {
            for (name, member) in &found_item.members {
                found.extend(self.declared(name, *member, 1));
            }
            // The fields of a single interface output, after the ports.
            let fields = model
                .index
                .single_interface(found_item)
                .and_then(|interface| model.index.declarations.get(&interface))
                .map_or(&[][..], |interface| &interface.members);
            for (name, field) in fields {
                if found_item.members.iter().all(|(port, _)| port != name) {
                    found.extend(self.declared(name, *field, 1));
                }
            }
        }
        for method in methods(model, declaration) {
            found.push(Completion::new(method, Completed::Method, 2));
        }
        let domain = model
            .index
            .declarations
            .get(&declaration)
            .is_some_and(|found| matches!(found.kind, Kind::Domain | Kind::DomainParam));
        if domain {
            for field in ["has_reset", "async_reset", "in_reset"] {
                let mut completion = Completion::new(field, Completed::Declared(Kind::Field), 1);
                completion.detail = Some("bool".to_owned());
                found.push(completion);
            }
        }
        found
    }

    /// The items and packages of the package `path` names, or the
    /// variants of the enum it names.
    fn path_items(&self, path: &[String]) -> Vec<Completion> {
        let model = self.model;
        let Some(&file) = model.index.files.get(&self.source) else {
            return Vec::new();
        };
        let segments: Vec<Ident> = path
            .iter()
            .map(|segment| Spanned {
                value: Symbol::from(segment.as_str()),
                span: Span::new(self.source, self.offset, self.offset),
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
                        Target::Item(_) => target_span(model, target)
                            .and_then(|span| self.declared(&name, span, 1)),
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
                        found.extend(self.declared(name, *variant, 1));
                    }
                }
            }
        }
        found
    }
}

fn builtin_types() -> impl Iterator<Item = Completion> {
    BUILTIN_TYPES
        .iter()
        .map(|name| Completion::new(*name, Completed::BuiltinType, 2))
}

fn package(name: &Symbol, rank: u8) -> Completion {
    Completion::new(name.as_str(), Completed::Declared(Kind::Package), rank)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_come_from_the_text_before_the_word() {
        assert_eq!(
            context("a.b.c", 4),
            Context::Member(vec!["a".into(), "b".into()])
        );
        assert_eq!(context("std::ma", 5), Context::Path(vec!["std".into()]));
        assert_eq!(context("x + y", 4), Context::Name);
        assert_eq!(context("0..", 3), Context::Name);
        assert_eq!(context("f().", 4), Context::Other);
        assert_eq!(context("a[0].b", 5), Context::Other);
        assert_eq!(context("t.0.", 4), Context::Other);
        assert_eq!(context("Core::<8>::", 11), Context::Other);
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
    fn written_names_are_found_on_both_sides_of_the_cursor() {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let text = "Delay(value: f(a, b), x, en: y)";
        let at = text.find('x').unwrap();
        assert_eq!(written(text, 5, ':', at), names(&["value", "en"]));
        let at = text.find("en").unwrap();
        assert_eq!(written(text, 5, ':', at), names(&["value"]));

        let text = "P { a: 1, b";
        assert_eq!(written(text, 2, ':', text.len()), names(&["a"]));

        let text = "test(cycles = 8, reset_cycles == 1)";
        assert_eq!(written(text, 4, '=', 0), names(&["cycles"]));
        assert!(written("f(m::x)", 1, ':', 0).is_empty());
    }
}
