//! `wire fmt`: lays out a source file in the canonical layout. Comments come
//! from the lexer next to the syntax tree, and each prints before the first
//! code that follows it, so none is lost.

mod doc;

use std::cell::Cell;
use std::cmp::Ordering;

use crate::ast::*;
use crate::compile::CompileError;
use crate::lexer::{Token, TokenKind, lex_with_comments};
use crate::parser::parse_source_file;
use crate::source::{SourceId, Span};
use doc::{Doc, concat, group, if_break, indent, text};
use strum::IntoDiscriminant;

/// The width lines are kept to.
pub const WIDTH: usize = 100;

/// `source` in the canonical layout, or its first lex or parse error.
pub fn format_source(source_id: SourceId, source: &str) -> Result<String, CompileError> {
    let tokens = lex_with_comments(source_id, source)?;
    let mut code = Vec::new();
    let mut positions = Vec::new();
    let mut comments = Vec::new();

    for (index, token) in tokens.iter().enumerate() {
        let span = token.span;
        match token.value {
            Token::LineComment | Token::BlockComment => {
                let before = match index {
                    0 => 0,
                    _ => tokens[index - 1].span.end,
                };
                let after = tokens
                    .get(index + 1)
                    .map_or(span.end, |next| next.span.start);
                let starts_line =
                    index == 0 || source[before as usize..span.start as usize].contains('\n');
                let ends_line = tokens
                    .get(index + 1)
                    .is_none_or(|next| next.value == Token::Eof)
                    || source[span.end as usize..after as usize].contains('\n');
                let place = match (starts_line, ends_line) {
                    (_, false) => Place::Inline,
                    (true, true) => Place::OwnLine,
                    (false, true) => Place::EndOfLine,
                };
                comments.push(Comment {
                    start: span.start,
                    end: span.end,
                    text: comment_text(&source[span.start as usize..span.end as usize]),
                    place,
                });
            }
            _ => {
                positions.push(Position {
                    start: span.start,
                    end: span.end,
                    kind: token.value.discriminant(),
                });
                code.push(token.clone());
            }
        }
    }

    let file = parse_source_file(source_id, code)?;
    let mut formatter = Formatter {
        source,
        tokens: positions,
        comments,
        next: 0,
    };
    let doc = formatter.file(&file);
    Ok(doc::print(doc, WIDTH))
}

/// A comment's text with trailing whitespace removed from each line.
fn comment_text(text: &str) -> String {
    text.split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where a comment is on its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Alone on its lines.
    OwnLine,
    /// After code, at the end of its line.
    EndOfLine,
    /// With code after it on its line.
    Inline,
}

struct Comment {
    start: u32,
    end: u32,
    text: String,
    place: Place,
}

/// A code token's place in the source.
struct Position {
    start: u32,
    end: u32,
    kind: TokenKind,
}

/// How the entries of a list are laid out.
#[derive(Clone, Copy)]
struct Style {
    /// One entry per line always, as in blocks and struct bodies.
    hard: bool,
    /// A space inside each delimiter when on one line: `P { a: 1 }`.
    padded: bool,
    comma: Comma,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comma {
    /// Statements and items, which end themselves.
    None,
    /// After each entry, and after the last only when the list breaks.
    Between,
    /// After every entry.
    Always,
}

const SOFT: Style = Style {
    hard: false,
    padded: false,
    comma: Comma::Between,
};
const PADDED: Style = Style {
    hard: false,
    padded: true,
    comma: Comma::Between,
};
const BODY: Style = Style {
    hard: true,
    padded: false,
    comma: Comma::Always,
};
const STATEMENTS: Style = Style {
    hard: true,
    padded: false,
    comma: Comma::None,
};

/// Whether a block-like expression is where a value is expected.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Value,
    Statement,
}

/// An entry of a block: a statement, or the block's value.
enum BlockEntry<'a> {
    Statement(&'a Stmt, bool),
    Value(&'a Expr),
}

struct Formatter<'s> {
    source: &'s str,
    tokens: Vec<Position>,
    comments: Vec<Comment>,
    /// The first comment not printed yet.
    next: usize,
}

impl Formatter<'_> {
    fn slice(&self, span: Span) -> &str {
        &self.source[span.start as usize..span.end as usize]
    }

    fn source_text(&mut self, span: Span) -> Doc {
        let comments = self.comments_before(span.start);
        concat(vec![comments, text(self.slice(span))])
    }

    /// The index of the first code token that starts at or after `at`.
    fn token_at(&self, at: u32) -> usize {
        self.tokens.partition_point(|token| token.start < at)
    }

    /// Where the closing delimiter after a list entry ending at `end` starts,
    /// past a trailing comma.
    fn closer_after(&self, end: u32) -> Option<u32> {
        let mut index = self.token_at(end);
        if self.tokens.get(index)?.kind == TokenKind::Comma {
            index += 1;
        }
        self.tokens.get(index).map(|token| token.start)
    }

    /// The start of the code a declaration at `start` begins with, its doc
    /// comments and the `#[` of its attributes included.
    fn leading_start(&self, start: u32) -> u32 {
        let mut index = self.token_at(start);
        while index > 0
            && matches!(
                self.tokens[index - 1].kind,
                TokenKind::DocComment | TokenKind::Hash | TokenKind::LeftBracket
            )
        {
            index -= 1;
        }
        self.tokens.get(index).map_or(start, |token| token.start)
    }

    /// The text of the code token that ends at `end`.
    fn token_ending_at(&self, end: u32) -> &str {
        let index = self.tokens.partition_point(|token| token.end < end);
        let token = &self.tokens[index];
        &self.source[token.start as usize..token.end as usize]
    }

    fn pending(&self) -> Option<&Comment> {
        self.comments.get(self.next)
    }

    fn has_comment_in(&self, span: Span) -> bool {
        let index = self
            .comments
            .partition_point(|comment| comment.start < span.start);
        self.comments
            .get(index)
            .is_some_and(|comment| comment.start < span.end)
    }

    /// Whether a comment follows the code ending at `end` on its line.
    fn has_trailing_comment(&self, end: u32) -> bool {
        let index = self.comments.partition_point(|comment| comment.start < end);
        self.comments.get(index).is_some_and(|comment| {
            comment.place == Place::EndOfLine
                && !self.source[end as usize..comment.start as usize].contains('\n')
        })
    }

    /// The comments not printed yet that start before `at`, each followed by
    /// what comes after it on its line.
    fn comments_before(&mut self, at: u32) -> Doc {
        let mut docs = Vec::new();
        while let Some(comment) = self.pending()
            && comment.start < at
        {
            docs.push(match comment.place {
                Place::OwnLine => Doc::OwnLineComment(comment.text.clone()),
                Place::EndOfLine => Doc::TrailingComment(comment.text.clone()),
                Place::Inline => concat(vec![Doc::Comment(comment.text.clone()), text(" ")]),
            });
            self.next += 1;
        }
        concat(docs)
    }

    /// The comments not printed yet that start before the closing delimiter
    /// at `at`.
    fn comments_closing(&mut self, at: u32) -> Doc {
        let mut docs = Vec::new();
        while let Some(comment) = self.pending()
            && comment.start < at
        {
            docs.push(match comment.place {
                Place::OwnLine => Doc::OwnLineComment(comment.text.clone()),
                Place::EndOfLine => Doc::TrailingComment(comment.text.clone()),
                Place::Inline => concat(vec![text(" "), Doc::Comment(comment.text.clone())]),
            });
            self.next += 1;
        }
        concat(docs)
    }

    /// The comments not printed yet with code after them on their line that
    /// start between the list entry ending at `end` and the `,` after it.
    fn comments_before_comma(&mut self, end: u32) -> Doc {
        let comma = match self.tokens.get(self.token_at(end)) {
            Some(token) if token.kind == TokenKind::Comma => token.start,
            _ => return Doc::Nil,
        };
        let mut docs = Vec::new();
        while let Some(comment) = self.pending()
            && comment.place == Place::Inline
            && comment.start < comma
        {
            docs.push(text(" "));
            docs.push(Doc::Comment(comment.text.clone()));
            self.next += 1;
        }
        concat(docs)
    }

    /// The comments at the end of the current line that start before
    /// `limit`. Returns them and where the last one ends.
    fn trailing(&mut self, limit: u32) -> (Doc, Option<u32>) {
        let mut docs = Vec::new();
        let mut end = None;
        while let Some(comment) = self.pending()
            && comment.place == Place::EndOfLine
            && comment.start < limit
        {
            docs.push(Doc::TrailingComment(comment.text.clone()));
            end = Some(comment.end);
            self.next += 1;
        }
        (concat(docs), end)
    }

    /// Whether the source from `from` to `to` holds a blank line.
    fn blank_between(&self, from: u32, to: u32) -> bool {
        if from >= to {
            return false;
        }
        let between = &self.source[from as usize..to as usize];
        let lines: Vec<&str> = between.split('\n').collect();
        lines.len() > 2
            && lines[1..lines.len() - 1]
                .iter()
                .any(|line| line.trim().is_empty())
    }

    /// The entries `items` between `open` and `close`, laid out as `style`
    /// says. `start` gives where an entry's code begins, `end` where it
    /// ends, and `close_at` where the closing delimiter starts, if known.
    /// `rest` adds a last entry `..`.
    #[allow(clippy::too_many_arguments)]
    fn list<T>(
        &mut self,
        open: &str,
        close: &str,
        items: &[T],
        style: Style,
        close_at: Option<u32>,
        rest: bool,
        start: impl Fn(&Self, &T) -> u32,
        end: impl Fn(&T) -> u32,
        mut print: impl FnMut(&mut Self, &T) -> Doc,
    ) -> Doc {
        let printed = self.next;
        let first = items.first().map(|item| start(self, item)).or(close_at);
        let (opening, _) = self.trailing(first.unwrap_or(0));

        let between = if style.hard { Doc::HardLine } else { Doc::Line };
        let blank = if style.hard {
            Doc::HardLine
        } else {
            if_break(Doc::HardLine)
        };
        let mut body: Vec<Doc> = Vec::new();
        let mut previous: Option<u32> = None;
        let mut separate = |body: &mut Vec<Doc>, previous: Option<u32>, at: u32, this: &Self| {
            if let Some(previous) = previous {
                if this.blank_between(previous, at) {
                    body.push(blank.clone());
                }
                body.push(between.clone());
            }
        };

        for (index, item) in items.iter().enumerate() {
            let at = start(self, item);
            self.own_line_comments(at, &mut body, &mut previous, &mut separate);
            let next_start = self.pending().map_or(at, |comment| comment.start.min(at));
            separate(&mut body, previous, next_start, self);

            let leading = self.comments_before(at);
            let entry = print(self, item);
            let before_comma = self.comments_before_comma(end(item));
            let inside = self.comments_closing(end(item));
            let last = index + 1 == items.len();
            let comma = match (style.comma, last && !rest) {
                (Comma::None, _) => Doc::Nil,
                (Comma::Between, true) => if_break(text(",")),
                _ => text(","),
            };
            let limit = match items.get(index + 1) {
                Some(next) => start(self, next),
                None => close_at.unwrap_or(0),
            };
            let (trailing, trailing_end) = self.trailing(limit);
            body.push(concat(vec![
                leading,
                entry,
                before_comma,
                comma,
                inside,
                trailing,
            ]));
            previous = Some(trailing_end.unwrap_or(end(item)).max(previous.unwrap_or(0)));
        }

        if rest {
            separate(&mut body, previous, previous.unwrap_or(0), self);
            body.push(text(".."));
        }
        if let Some(at) = close_at {
            self.own_line_comments(at, &mut body, &mut previous, &mut separate);
            let closing = self.comments_closing(at);
            body.push(closing);
        }

        if items.is_empty() && !rest && self.next == printed {
            return text(format!("{open}{close}"));
        }

        let (first_break, last_break) = match (style.hard, style.padded) {
            (true, _) => (Doc::HardLine, Doc::HardLine),
            (false, true) => (Doc::Line, Doc::Line),
            (false, false) => (Doc::SoftLine, Doc::SoftLine),
        };
        group(concat(vec![
            text(open),
            indent(concat(vec![opening, first_break, concat(body)])),
            last_break,
            text(close),
        ]))
    }

    /// Adds the comments alone on their lines that start before `at` to
    /// `body`, each as an entry of its own.
    fn own_line_comments(
        &mut self,
        at: u32,
        body: &mut Vec<Doc>,
        previous: &mut Option<u32>,
        separate: &mut impl FnMut(&mut Vec<Doc>, Option<u32>, u32, &Self),
    ) {
        while let Some(comment) = self.pending()
            && comment.start < at
            && comment.place == Place::OwnLine
        {
            let (start, end) = (comment.start, comment.end);
            let doc = Doc::OwnLineComment(comment.text.clone());
            self.next += 1;
            separate(body, *previous, start, self);
            body.push(doc);
            *previous = Some(end);
        }
    }

    fn file(&mut self, file: &SourceFile) -> Doc {
        let order = self.item_order(&file.items);
        let items: Vec<&Item> = order.iter().map(|&index| &file.items[index]).collect();
        let mut body = Vec::new();
        let mut previous: Option<u32> = None;
        // Whether the next separator is a blank line whatever the source
        // has there.
        let blank = Cell::new(false);
        let mut separate = |body: &mut Vec<Doc>, previous: Option<u32>, at: u32, this: &Self| {
            if let Some(previous) = previous {
                if blank.replace(false) || this.blank_between(previous, at) {
                    body.push(Doc::HardLine);
                }
                body.push(Doc::HardLine);
            }
        };
        let mut multiline = false;

        for (index, item) in items.iter().enumerate() {
            let at = self.item_start(item);

            // The item is laid out before the comments that lead it, which
            // come before it in the list of comments.
            let first = self.next;
            let leading_end = first + self.comments[first..].partition_point(|c| c.start < at);
            self.next = leading_end;
            let (decoration, code) = self.item(item);
            let after = self.next;
            self.next = first;

            let spans_lines = doc::print(code.clone(), WIDTH).trim_end().contains('\n');
            blank.set(index > 0 && (multiline || spans_lines));
            multiline = spans_lines;

            self.own_line_comments(at, &mut body, &mut previous, &mut separate);
            let next_start = self.pending().map_or(at, |comment| comment.start.min(at));
            separate(&mut body, previous, next_start, self);
            let leading = self.comments_before(at);
            self.next = after;

            let entry = concat(vec![decoration, code]);
            let inside = self.comments_closing(item.span.end);
            let limit = items
                .get(index + 1)
                .map_or(u32::MAX, |next| self.item_start(next));
            let (trailing, trailing_end) = self.trailing(limit);
            body.push(concat(vec![leading, entry, inside, trailing]));
            previous = Some(
                trailing_end
                    .unwrap_or(item.span.end)
                    .max(previous.unwrap_or(0)),
            );
        }
        self.own_line_comments(u32::MAX, &mut body, &mut previous, &mut separate);
        body.push(self.comments_closing(u32::MAX));
        concat(body)
    }

    fn item_start(&self, item: &Item) -> u32 {
        match item.docs.is_some() || !item.attributes.is_empty() {
            true => self.leading_start(item.span.start),
            false => item.span.start,
        }
    }

    /// The order the items print in: runs of `use` items sorted.
    fn item_order(&self, items: &[Item]) -> Vec<usize> {
        let sortable = |item: &Item| {
            matches!(item.kind, ItemKind::Use(_))
                && item.docs.is_none()
                && item.attributes.is_empty()
                && !self.has_comment_in(item.span)
                && !self.has_trailing_comment(item.span.end)
        };
        let joined = |before: &Item, after: &Item| {
            let gap = Span::new(before.span.source, before.span.end, after.span.start);
            !self.blank_between(gap.start, gap.end) && !self.has_comment_in(gap)
        };

        let mut order: Vec<usize> = (0..items.len()).collect();
        let mut index = 0;
        while index < items.len() {
            let start = index;
            index += 1;
            if !sortable(&items[start]) {
                continue;
            }
            while index < items.len()
                && sortable(&items[index])
                && joined(&items[index - 1], &items[index])
            {
                index += 1;
            }
            order[start..index].sort_by(|&a, &b| compare_uses(&items[a], &items[b]));
        }
        order
    }

    fn docs(&self, docs: &Docs) -> Doc {
        let Some(docs) = docs else {
            return Doc::Nil;
        };
        let lines = docs.split('\n').map(|line| {
            let line = line.trim_end();
            let comment = match line.is_empty() {
                true => "///".to_owned(),
                false => format!("/// {line}"),
            };
            concat(vec![text(comment), Doc::HardLine])
        });
        concat(lines.collect())
    }

    /// Where the `#[` of `attribute` starts, or for an attribute that
    /// follows another in one `#[...]`, where its path starts.
    fn attribute_start(&self, attribute: &Attribute) -> u32 {
        let index = self.token_at(attribute.span.start);
        match (
            index.checked_sub(2).map(|hash| &self.tokens[hash]),
            index.checked_sub(1),
        ) {
            (Some(hash), Some(bracket))
                if hash.kind == TokenKind::Hash
                    && self.tokens[bracket].kind == TokenKind::LeftBracket =>
            {
                hash.start
            }
            _ => attribute.span.start,
        }
    }

    /// Attributes, each on a line of its own.
    fn attributes_on_lines(&mut self, attributes: &[Attribute], next: u32) -> Doc {
        let mut docs = Vec::new();
        for (index, attribute) in attributes.iter().enumerate() {
            docs.push(self.comments_before(self.attribute_start(attribute)));
            docs.push(self.attribute(attribute));
            let limit = attributes
                .get(index + 1)
                .map_or(next, |next| next.span.start);
            docs.push(self.trailing(limit).0);
            docs.push(Doc::HardLine);
        }
        concat(docs)
    }

    /// Attributes on the line of their declaration.
    fn attributes_inline(&mut self, attributes: &[Attribute]) -> Doc {
        let docs = attributes
            .iter()
            .map(|attribute| {
                let comments = self.comments_before(self.attribute_start(attribute));
                concat(vec![comments, self.attribute(attribute), text(" ")])
            })
            .collect();
        concat(docs)
    }

    fn attribute(&mut self, attribute: &Attribute) -> Doc {
        let path = self.path(&attribute.path);
        let arguments = match &attribute.arguments {
            None => Doc::Nil,
            Some(arguments) => self.list(
                "(",
                ")",
                arguments,
                SOFT,
                Some(attribute.span.end - 1),
                false,
                |_, argument| argument.span.start,
                |argument| argument.span.end,
                |this, argument| {
                    let name = match &argument.name {
                        Some(name) => concat(vec![this.ident(name), text(" = ")]),
                        None => Doc::Nil,
                    };
                    concat(vec![name, this.expr(&argument.value)])
                },
            ),
        };
        concat(vec![text("#["), path, arguments, text("]")])
    }

    /// The position of the first code token after the attributes of a
    /// declaration starting at `start`.
    fn after_attributes(&self, attributes: &[Attribute], start: u32) -> u32 {
        let Some(last) = attributes.last() else {
            return start;
        };
        let mut index = self.token_at(last.span.end);
        if self
            .tokens
            .get(index)
            .is_some_and(|token| token.kind == TokenKind::RightBracket)
        {
            index += 1;
        }
        self.tokens.get(index).map_or(start, |token| token.start)
    }

    /// An item's docs, attributes and the comments after them, and its
    /// code.
    fn item(&mut self, item: &Item) -> (Doc, Doc) {
        let docs = self.docs(&item.docs);
        let keyword = self.after_attributes(&item.attributes, item.span.start);
        let attributes = self.attributes_on_lines(&item.attributes, keyword);
        let leading = self.comments_before(keyword);
        let visibility = match item.visibility {
            Visibility::Public(span) => {
                concat(vec![self.comments_before(span.start), text("pub ")])
            }
            Visibility::Private => Doc::Nil,
        };
        let close = item.span.end - 1;
        let kind = match &item.kind {
            ItemKind::Use(tree) => {
                let tree = self.use_tree(tree);
                let closing = self.comments_closing(close);
                concat(vec![text("use "), tree, closing, text(";")])
            }
            ItemKind::Const(constant) => self.const_item(constant, item.span.end),
            ItemKind::TypeAlias(alias) => concat(vec![
                text("type "),
                self.ident(&alias.name),
                self.generic_params(&alias.generics),
                text(" = "),
                self.ty(&alias.ty),
                self.semicolon(item.span.end),
            ]),
            ItemKind::Domain(domain) => {
                let name = self.ident(&domain.name);
                let fields = self.list(
                    "{",
                    "}",
                    &domain.fields,
                    BODY,
                    Some(close),
                    false,
                    |_, field| field.span.start,
                    |field| field.span.end,
                    Self::domain_field,
                );
                concat(vec![text("domain "), name, text(" "), fields])
            }
            ItemKind::Struct(item) => {
                let name = self.ident(&item.name);
                let generics = self.generic_params(&item.generics);
                let fields = self.field_decls(&item.fields, BODY, Some(close));
                concat(vec![text("struct "), name, generics, text(" "), fields])
            }
            ItemKind::Enum(item) => {
                let name = self.ident(&item.name);
                let generics = self.generic_params(&item.generics);
                let repr = match &item.repr {
                    Some(repr) => concat(vec![text(": "), self.ty(repr)]),
                    None => Doc::Nil,
                };
                let variants = self.list(
                    "{",
                    "}",
                    &item.variants,
                    BODY,
                    Some(close),
                    false,
                    |this, variant| {
                        this.decorated_start(variant.span.start, &variant.docs, &variant.attributes)
                    },
                    |variant| variant.span.end,
                    Self::variant,
                );
                concat(vec![
                    text("enum "),
                    name,
                    generics,
                    repr,
                    text(" "),
                    variants,
                ])
            }
            ItemKind::Interface(item) => {
                let name = self.ident(&item.name);
                let generics = self.generic_params(&item.generics);
                let ports = self.ports(&item.ports, BODY, Some(close));
                concat(vec![text("interface "), name, generics, text(" "), ports])
            }
            ItemKind::Module(module) => {
                let signature = self.signature(&module.signature);
                let body = self.block(&module.body, Role::Statement);
                concat(vec![signature, text(" "), body])
            }
            ItemKind::ExternModule(signature) => {
                let signature = self.signature(signature);
                concat(vec![
                    text("extern "),
                    signature,
                    self.semicolon(item.span.end),
                ])
            }
            ItemKind::Pipeline(pipeline) => {
                let name = self.ident(&pipeline.name);
                let generics = self.generic_params(&pipeline.generics);
                let parameters = self.params(&pipeline.parameters);
                let return_type = self.ty(&pipeline.return_type);
                let latency = self.expr(&pipeline.latency);
                let domain = self.domain_annotation(&pipeline.domain);
                let body = self.block(&pipeline.body, Role::Statement);
                concat(vec![
                    text("pipeline "),
                    name,
                    generics,
                    parameters,
                    text(" -> "),
                    return_type,
                    text(" latency "),
                    latency,
                    domain,
                    text(" "),
                    body,
                ])
            }
            ItemKind::Function(function) => {
                let name = self.ident(&function.name);
                let generics = self.generic_params(&function.generics);
                let parameters = self.params(&function.parameters);
                let return_type = match &function.return_type {
                    Some(ty) => concat(vec![text(" -> "), self.ty(ty)]),
                    None => Doc::Nil,
                };
                let body = self.block(&function.body, Role::Statement);
                concat(vec![
                    text("fn "),
                    name,
                    generics,
                    parameters,
                    return_type,
                    text(" "),
                    body,
                ])
            }
        };
        (
            concat(vec![docs, attributes, leading]),
            concat(vec![visibility, kind]),
        )
    }

    /// Where a declaration with `docs` and `attributes` that starts at
    /// `start` begins.
    fn decorated_start(&self, start: u32, docs: &Docs, attributes: &[Attribute]) -> u32 {
        let first = attributes
            .first()
            .map_or(start, |attribute| attribute.span.start.min(start));
        match docs.is_some() || !attributes.is_empty() {
            true => self.leading_start(first),
            false => start,
        }
    }

    /// ` word`, a word written at `span` that follows the code before it.
    fn word(&mut self, span: Span, word: &str) -> Doc {
        let comments = self.comments_before(span.start);
        concat(vec![text(" "), comments, text(word)])
    }

    /// `;`, after the comments before the `;` that ends at `end`.
    fn semicolon(&mut self, end: u32) -> Doc {
        let at = match self.source.as_bytes().get(end as usize - 1) {
            Some(b';') => end - 1,
            _ => end,
        };
        concat(vec![self.comments_closing(at), text(";")])
    }

    /// A `const` that ends at `end`.
    fn const_item(&mut self, constant: &ConstItem, end: u32) -> Doc {
        let name = self.ident(&constant.name);
        let ty = match &constant.ty {
            Some(ty) => concat(vec![text(": "), self.ty(ty)]),
            None => Doc::Nil,
        };
        let value = self.assigned(" = ", &constant.value);
        concat(vec![text("const "), name, ty, value, self.semicolon(end)])
    }

    fn domain_field(&mut self, field: &DomainField) -> Doc {
        match &field.kind {
            DomainFieldKind::Clock { signal } => concat(vec![text("clock: "), self.ident(signal)]),
            DomainFieldKind::Reset {
                signal,
                kind,
                polarity,
            } => {
                let signal = self.ident(signal);
                let kind = match kind {
                    Some(kind) => {
                        let word = match kind.value {
                            ResetKind::Sync => "sync",
                            ResetKind::Async => "async",
                        };
                        self.word(kind.span, word)
                    }
                    None => Doc::Nil,
                };
                let polarity = match polarity {
                    Some(polarity) => {
                        let word = match polarity.value {
                            ResetPolarity::High => "high",
                            ResetPolarity::Low => "low",
                        };
                        self.word(polarity.span, word)
                    }
                    None => Doc::Nil,
                };
                concat(vec![text("reset: "), signal, kind, polarity])
            }
            DomainFieldKind::Property { name, value } => {
                concat(vec![self.ident(name), text(": "), self.expr(value)])
            }
        }
    }

    fn field_decls(&mut self, fields: &[FieldDecl], style: Style, close_at: Option<u32>) -> Doc {
        let close_at = close_at.or_else(|| {
            fields
                .last()
                .and_then(|field| self.closer_after(field.span.end))
        });
        self.list(
            "{",
            "}",
            fields,
            style,
            close_at,
            false,
            |this, field| this.decorated_start(field.span.start, &field.docs, &field.attributes),
            |field| field.span.end,
            |this, field| {
                let docs = this.docs(&field.docs);
                let attributes = this.attributes_inline(&field.attributes);
                let name = this.ident(&field.name);
                let ty = this.ty(&field.ty);
                concat(vec![docs, attributes, name, text(": "), ty])
            },
        )
    }

    fn variant(&mut self, variant: &Variant) -> Doc {
        let docs = self.docs(&variant.docs);
        let attributes = self.attributes_inline(&variant.attributes);
        let name = self.ident(&variant.name);
        let fields = match &variant.fields {
            VariantFields::Unit => Doc::Nil,
            VariantFields::Tuple(types) => {
                let close_at = types.last().and_then(|ty| self.closer_after(ty.span.end));
                self.list(
                    "(",
                    ")",
                    types,
                    SOFT,
                    close_at,
                    false,
                    |_, ty| ty.span.start,
                    |ty| ty.span.end,
                    Self::ty,
                )
            }
            VariantFields::Struct(fields) => {
                concat(vec![text(" "), self.field_decls(fields, PADDED, None)])
            }
        };
        let discriminant = match &variant.discriminant {
            Some(value) => concat(vec![text(" = "), self.expr(value)]),
            None => Doc::Nil,
        };
        concat(vec![docs, attributes, name, fields, discriminant])
    }

    fn ports(&mut self, ports: &[Port], style: Style, close_at: Option<u32>) -> Doc {
        let (open, close) = match style.hard {
            true => ("{", "}"),
            false => ("(", ")"),
        };
        let close_at = close_at.or_else(|| {
            ports
                .last()
                .and_then(|port| self.closer_after(port.span.end))
        });
        self.list(
            open,
            close,
            ports,
            style,
            close_at,
            false,
            |this, port| this.decorated_start(port.span.start, &port.docs, &port.attributes),
            |port| port.span.end,
            |this, port| {
                let docs = this.docs(&port.docs);
                let attributes = this.attributes_inline(&port.attributes);
                let name = this.ident(&port.name);
                let direction = match &port.direction {
                    Some(direction) => {
                        let comments = this.comments_before(direction.span.start);
                        let word = match direction.value {
                            Direction::In => "in ",
                            Direction::Out => "out ",
                            Direction::Inout => "inout ",
                        };
                        concat(vec![comments, text(word)])
                    }
                    None => Doc::Nil,
                };
                let ty = this.ty(&port.ty);
                concat(vec![docs, attributes, name, text(": "), direction, ty])
            },
        )
    }

    fn signature(&mut self, signature: &ModuleSignature) -> Doc {
        let name = self.ident(&signature.name);
        let generics = self.generic_params(&signature.generics);
        let inputs = self.ports(&signature.inputs, SOFT, None);
        let outputs = match signature.outputs.is_empty() {
            true => Doc::Nil,
            false => concat(vec![
                text(" -> "),
                self.ports(&signature.outputs, SOFT, None),
            ]),
        };
        let domain = self.domain_annotation(&signature.domain);
        concat(vec![
            text("module "),
            name,
            generics,
            inputs,
            outputs,
            domain,
        ])
    }

    fn domain_annotation(&mut self, domain: &Option<Ident>) -> Doc {
        match domain {
            Some(domain) => concat(vec![text(" @"), self.ident(domain)]),
            None => Doc::Nil,
        }
    }

    fn params(&mut self, params: &[Param]) -> Doc {
        let close_at = params
            .last()
            .and_then(|param| self.closer_after(param.span.end));
        self.list(
            "(",
            ")",
            params,
            SOFT,
            close_at,
            false,
            |this, param| this.decorated_start(param.span.start, &param.docs, &[]),
            |param| param.span.end,
            |this, param| {
                let docs = this.docs(&param.docs);
                let constant = match param.is_const {
                    true => text("const "),
                    false => Doc::Nil,
                };
                let name = this.ident(&param.name);
                let ty = this.ty(&param.ty);
                concat(vec![docs, constant, name, text(": "), ty])
            },
        )
    }

    fn generic_params(&mut self, params: &[GenericParam]) -> Doc {
        if params.is_empty() {
            return Doc::Nil;
        }
        let close_at = params
            .last()
            .and_then(|param| self.closer_after(param.span.end));
        self.list(
            "<",
            ">",
            params,
            SOFT,
            close_at,
            false,
            |this, param| this.decorated_start(param.span.start, &param.docs, &[]),
            |param| param.span.end,
            |this, param| {
                let docs = this.docs(&param.docs);
                let kind = match &param.kind {
                    GenericParamKind::Type { name, default } => {
                        let name = this.ident(name);
                        let default = match default {
                            Some(ty) => concat(vec![text(" = "), this.ty(ty)]),
                            None => Doc::Nil,
                        };
                        concat(vec![name, default])
                    }
                    GenericParamKind::Const { name, ty, default } => {
                        let name = this.ident(name);
                        let ty = this.ty(ty);
                        let default = match default {
                            Some(value) => concat(vec![text(" = "), this.expr(value)]),
                            None => Doc::Nil,
                        };
                        concat(vec![text("const "), name, text(": "), ty, default])
                    }
                    GenericParamKind::Domain { name } => {
                        concat(vec![text("domain "), this.ident(name)])
                    }
                };
                concat(vec![docs, kind])
            },
        )
    }

    fn generic_args(&mut self, arguments: &[GenericArg], close_at: Option<u32>) -> Doc {
        self.list(
            "<",
            ">",
            arguments,
            SOFT,
            close_at,
            false,
            |_, argument| generic_arg_span(argument).start,
            |argument| generic_arg_span(argument).end,
            |this, argument| match argument {
                GenericArg::Type(ty) => this.ty(ty),
                GenericArg::Const(value) => this.expr(value),
                GenericArg::Infer(span) => {
                    concat(vec![this.comments_before(span.start), text("_")])
                }
            },
        )
    }

    fn ident(&mut self, ident: &Ident) -> Doc {
        let comments = self.comments_before(ident.span.start);
        concat(vec![comments, text(ident.value.as_str())])
    }

    fn path(&mut self, path: &Path) -> Doc {
        let mut docs = Vec::new();
        for (index, segment) in path.segments.iter().enumerate() {
            if index > 0 {
                docs.push(text("::"));
            }
            docs.push(self.ident(segment));
        }
        concat(docs)
    }

    fn use_tree(&mut self, tree: &UseTree) -> Doc {
        match &tree.kind {
            UseTreeKind::Path { path, alias } => {
                let path = self.path(path);
                let alias = match alias {
                    Some(alias) => concat(vec![text(" as "), self.ident(alias)]),
                    None => Doc::Nil,
                };
                concat(vec![path, alias])
            }
            UseTreeKind::Glob { prefix } => {
                let prefix = self.path(prefix);
                let comments = self.comments_before(tree.span.end - 1);
                concat(vec![prefix, comments, text("::*")])
            }
            UseTreeKind::List { prefix, items } => {
                let prefix = self.path(prefix);
                let mut sorted: Vec<&UseTree> = items.iter().collect();
                if !self.has_comment_in(tree.span) {
                    sorted.sort_by_key(|item| use_text(item));
                }
                let list = self.list(
                    "{",
                    "}",
                    &sorted,
                    SOFT,
                    Some(tree.span.end - 1),
                    false,
                    |_, item| item.span.start,
                    |item| item.span.end,
                    |this, item| this.use_tree(item),
                );
                concat(vec![prefix, text("::"), list])
            }
        }
    }

    fn ty(&mut self, ty: &Type) -> Doc {
        let comments = self.comments_before(ty.span.start);
        let doc = match &ty.kind {
            TypeKind::Path { path, arguments } => {
                let path = self.path(path);
                let arguments = match arguments.is_empty() {
                    true => Doc::Nil,
                    false => self.generic_args(arguments, Some(ty.span.end - 1)),
                };
                concat(vec![path, arguments])
            }
            TypeKind::Array { element, length } => concat(vec![
                text("["),
                self.ty(element),
                text("; "),
                self.expr(length),
                self.comments_closing(ty.span.end - 1),
                text("]"),
            ]),
            TypeKind::Tuple(types) => {
                self.tuple(types, ty.span, |this, ty| this.ty(ty), |ty| ty.span)
            }
            TypeKind::Flip(inner) => {
                let parenthesized = matches!(inner.kind, TypeKind::Domain { .. });
                concat(vec![text("flip "), self.type_atom(inner, parenthesized)])
            }
            TypeKind::Function { params, returns } => {
                let close_at = params
                    .last()
                    .and_then(|param| self.closer_after(param.span.end));
                let params = self.list(
                    "(",
                    ")",
                    params,
                    SOFT,
                    close_at,
                    false,
                    |_, ty| ty.span.start,
                    |ty| ty.span.end,
                    Self::ty,
                );
                let returns = match returns {
                    Some(returns) => concat(vec![text(" -> "), self.ty(returns)]),
                    None => Doc::Nil,
                };
                concat(vec![text("fn"), params, returns])
            }
            TypeKind::Domain { ty: inner, domain } => {
                let parenthesized = matches!(
                    inner.kind,
                    TypeKind::Domain { .. }
                        | TypeKind::Function {
                            returns: Some(_),
                            ..
                        }
                );
                let inner = self.type_atom(inner, parenthesized);
                concat(vec![inner, text(" @"), self.ident(domain)])
            }
        };
        concat(vec![comments, doc])
    }

    fn type_atom(&mut self, ty: &Type, parenthesized: bool) -> Doc {
        match parenthesized {
            true => concat(vec![text("("), self.ty(ty), text(")")]),
            false => self.ty(ty),
        }
    }

    /// A tuple of `items` whose span is `span`.
    fn tuple<T>(
        &mut self,
        items: &[T],
        span: Span,
        print: impl FnMut(&mut Self, &T) -> Doc,
        span_of: impl Fn(&T) -> Span,
    ) -> Doc {
        let style = match items.len() {
            1 => Style {
                comma: Comma::Always,
                ..SOFT
            },
            _ => SOFT,
        };
        self.list(
            "(",
            ")",
            items,
            style,
            Some(span.end - 1),
            false,
            |_, item| span_of(item).start,
            |item| span_of(item).end,
            print,
        )
    }

    /// A block, laid out on one line where `place` allows it and it fits.
    fn block(&mut self, block: &Block, place: Role) -> Doc {
        group(self.block_lines(block, place))
    }

    /// A block's lines, which break with the group around them.
    fn block_lines(&mut self, block: &Block, place: Role) -> Doc {
        let comments = self.comments_before(block.span.start);
        concat(vec![comments, self.block_body(block, place)])
    }

    fn block_body(&mut self, block: &Block, place: Role) -> Doc {
        let close = block.span.end - 1;
        let inside = Span::new(block.span.source, block.span.start + 1, close);
        if place == Role::Value
            && block.statements.is_empty()
            && !self.has_comment_in(inside)
            && let Some(value) = &block.tail
        {
            let value = self.expr(value);
            return concat(vec![
                text("{"),
                indent(concat(vec![Doc::Line, value])),
                Doc::Line,
                text("}"),
            ]);
        }

        let statements: Vec<&Stmt> = block
            .statements
            .iter()
            .filter(|statement| {
                !matches!(statement.kind, StmtKind::Empty) || !statement.attributes.is_empty()
            })
            .collect();
        let count = statements.len();
        let mut entries: Vec<BlockEntry> = statements
            .into_iter()
            .enumerate()
            .map(|(index, statement)| {
                BlockEntry::Statement(statement, index + 1 == count && block.tail.is_none())
            })
            .collect();
        if let Some(value) = &block.tail {
            entries.push(BlockEntry::Value(value));
        }
        self.list(
            "{",
            "}",
            &entries,
            STATEMENTS,
            Some(close),
            false,
            |this, entry| match entry {
                BlockEntry::Statement(statement, _) => this.statement_start(statement),
                BlockEntry::Value(value) => value.span.start,
            },
            |entry| match entry {
                BlockEntry::Statement(statement, _) => statement.span.end,
                BlockEntry::Value(value) => value.span.end,
            },
            |this, entry| match entry {
                BlockEntry::Statement(statement, last) => this.statement(statement, *last),
                BlockEntry::Value(value) => this.expr(value),
            },
        )
    }

    fn statement_start(&self, statement: &Stmt) -> u32 {
        self.decorated_start(statement.span.start, &statement.docs, &statement.attributes)
    }

    /// `last` is set for the last statement of a block without a value.
    fn statement(&mut self, statement: &Stmt, last: bool) -> Doc {
        let docs = self.docs(&statement.docs);
        let attributes = self.attributes_on_lines(&statement.attributes, statement.span.start);
        let leading = self.comments_before(statement.span.start);
        let end = statement.span.end;
        let kind = match &statement.kind {
            StmtKind::Empty => text(";"),
            StmtKind::Let { pattern, ty, value } => {
                let pattern = self.pattern(pattern);
                let ty = match ty {
                    Some(ty) => concat(vec![text(": "), self.ty(ty)]),
                    None => Doc::Nil,
                };
                let value = match value {
                    Some(value) => self.assigned(" = ", value),
                    None => Doc::Nil,
                };
                concat(vec![text("let "), pattern, ty, value, self.semicolon(end)])
            }
            StmtKind::Reg { name, ty, init } => self.declaration("reg ", name, ty, init, end),
            StmtKind::Mem { name, ty, init } => self.declaration("mem ", name, ty, init, end),
            StmtKind::Const(constant) => self.const_item(constant, end),
            StmtKind::Assign { target, value } => concat(vec![
                self.expr(target),
                self.assigned(" = ", value),
                self.semicolon(end),
            ]),
            StmtKind::Connect { left, right } => concat(vec![
                self.expr(left),
                self.assigned(" <> ", right),
                self.semicolon(end),
            ]),
            StmtKind::For {
                variable,
                range,
                body,
            } => {
                let variable = match variable {
                    Some(variable) => self.ident(variable),
                    None => text("_"),
                };
                let start = self.expr(&range.start);
                let operator = match range.inclusive {
                    true => "..=",
                    false => "..",
                };
                let end = self.expr(&range.end);
                let body = self.block(body, Role::Statement);
                concat(vec![
                    text("for "),
                    variable,
                    text(" in "),
                    start,
                    text(operator),
                    end,
                    text(" "),
                    body,
                ])
            }
            StmtKind::Stage => text("stage;"),
            StmtKind::Assertion {
                kind,
                condition,
                message,
            } => {
                let keyword = match kind {
                    AssertionKind::Assert => "assert ",
                    AssertionKind::Assume => "assume ",
                    AssertionKind::Cover => "cover ",
                };
                let condition = self.expr(condition);
                let message = match message {
                    Some(message) => {
                        let message = self.source_text(message.span);
                        concat(vec![
                            text(","),
                            group(indent(concat(vec![Doc::Line, message]))),
                        ])
                    }
                    None => Doc::Nil,
                };
                concat(vec![text(keyword), condition, message, self.semicolon(end)])
            }
            StmtKind::Return(value) => match value {
                Some(value) => {
                    let value = self.expr(value);
                    concat(vec![text("return "), value, self.semicolon(end)])
                }
                None => text("return;"),
            },
            StmtKind::Expr(expression) if expression.is_block_like() => {
                let doc = self.expr_in(expression, Role::Statement);
                match last {
                    true => concat(vec![doc, text(";")]),
                    false => doc,
                }
            }
            StmtKind::Expr(expression) => {
                let expression = self.expr(expression);
                concat(vec![expression, self.semicolon(end)])
            }
        };
        concat(vec![docs, attributes, leading, kind])
    }

    fn declaration(
        &mut self,
        keyword: &str,
        name: &Ident,
        ty: &Type,
        init: &Option<Expr>,
        end: u32,
    ) -> Doc {
        let name = self.ident(name);
        let ty = self.ty(ty);
        let init = match init {
            Some(init) => self.assigned(" = ", init),
            None => Doc::Nil,
        };
        concat(vec![
            text(keyword),
            name,
            text(": "),
            ty,
            init,
            self.semicolon(end),
        ])
    }

    /// `operator` and `value`. A comment that ends the line after
    /// `operator` puts `value` on the next line, one level deeper.
    fn assigned(&mut self, operator: &str, value: &Expr) -> Doc {
        let flushed = self.next;
        let comments = self.comments_before(value.span.start);
        let breaks = self.next > flushed && self.comments[self.next - 1].place != Place::Inline;
        let value = self.expr(value);
        let value = match breaks {
            true => indent(value),
            false => value,
        };
        concat(vec![text(operator), comments, value])
    }

    fn expr(&mut self, expression: &Expr) -> Doc {
        self.expr_in(expression, Role::Value)
    }

    fn expr_in(&mut self, expression: &Expr, place: Role) -> Doc {
        let comments = self.comments_before(expression.span.start);
        let span = expression.span;
        let doc = match &expression.kind {
            ExprKind::Path(path) => self.path(path),
            ExprKind::Int(_) | ExprKind::String(_) => text(self.slice(span)),
            ExprKind::Bool(true) => text("true"),
            ExprKind::Bool(false) => text("false"),
            ExprKind::Dontcare => text("dontcare"),
            ExprKind::Unary { operator, operand } => {
                let operator = match operator {
                    UnaryOperator::Not => "!",
                    UnaryOperator::Negate => "-",
                };
                concat(vec![text(operator), self.expr(operand)])
            }
            ExprKind::Binary { operator, .. } => {
                let power = precedence(*operator);
                let mut operands = Vec::new();
                let mut left = expression;
                while let ExprKind::Binary {
                    left: inner,
                    operator,
                    right,
                } = &left.kind
                    && precedence(*operator) == power
                {
                    operands.push((*operator, right.as_ref()));
                    left = inner;
                }
                operands.reverse();
                let first = self.expr(left);
                let mut before = left.span.end;
                let rest = operands
                    .into_iter()
                    .map(|(operator, right)| {
                        let at = self
                            .tokens
                            .get(self.token_at(before))
                            .map_or(before, |token| token.start);
                        let (trailing, _) = self.trailing(at);
                        let right_doc = self.expr(right);
                        before = right.span.end;
                        concat(vec![
                            trailing,
                            Doc::Line,
                            text(binary_text(operator)),
                            text(" "),
                            right_doc,
                        ])
                    })
                    .collect();
                group(concat(vec![first, indent(concat(rest))]))
            }
            ExprKind::Cast { value, ty } => {
                concat(vec![self.expr(value), text(" as "), self.ty(ty)])
            }
            ExprKind::Call { callee, arguments } => {
                let callee = self.expr(callee);
                let hugged = self.hugged_arguments(arguments, span);
                let arguments = self.list(
                    "(",
                    ")",
                    arguments,
                    SOFT,
                    Some(span.end - 1),
                    false,
                    |_, argument| argument.span.start,
                    |argument| argument.span.end,
                    Self::argument,
                );
                let arguments = match hugged {
                    Some(hugged) => Doc::Choice(Box::new(arguments), Box::new(hugged)),
                    None => arguments,
                };
                concat(vec![callee, arguments])
            }
            ExprKind::Generic { target, arguments } => {
                let target = self.expr(target);
                let arguments = self.generic_args(arguments, Some(span.end - 1));
                concat(vec![target, text("::"), arguments])
            }
            ExprKind::Field { value, field } => {
                let value = self.expr(value);
                let field = self.source_text(field.span);
                concat(vec![value, text("."), field])
            }
            ExprKind::Index { value, index } => concat(vec![
                self.expr(value),
                text("["),
                self.expr(index),
                self.comments_closing(span.end - 1),
                text("]"),
            ]),
            ExprKind::Slice { value, high, low } => concat(vec![
                self.expr(value),
                text("["),
                self.expr(high),
                text(":"),
                self.expr(low),
                self.comments_closing(span.end - 1),
                text("]"),
            ]),
            ExprKind::Parenthesized(inner) => {
                let inner = self.expr(inner);
                let closing = self.comments_closing(span.end - 1);
                concat(vec![text("("), inner, closing, text(")")])
            }
            ExprKind::Tuple(elements) => self.tuple(
                elements,
                span,
                |this, element| this.expr(element),
                |element| element.span,
            ),
            ExprKind::Array(elements) => self.list(
                "[",
                "]",
                elements,
                SOFT,
                Some(span.end - 1),
                false,
                |_, element| element.span.start,
                |element| element.span.end,
                |this, element| this.expr(element),
            ),
            ExprKind::ArrayRepeat { value, length } => concat(vec![
                text("["),
                self.expr(value),
                text("; "),
                self.expr(length),
                self.comments_closing(span.end - 1),
                text("]"),
            ]),
            ExprKind::Struct { path, fields } => {
                let path = self.path(path);
                let fields = self.list(
                    "{",
                    "}",
                    fields,
                    PADDED,
                    Some(span.end - 1),
                    false,
                    |_, field| field.span.start,
                    |field| field.span.end,
                    |this, field| {
                        let name = this.ident(&field.name);
                        concat(vec![name, text(": "), this.expr(&field.value)])
                    },
                );
                concat(vec![path, text(" "), fields])
            }
            ExprKind::Block(block) => self.block(block, place),
            ExprKind::Comb(block) => {
                concat(vec![text("comb "), self.block(block, Role::Statement)])
            }
            ExprKind::If { .. } => group(self.if_lines(expression, place)),
            ExprKind::Match { scrutinee, arms } => {
                let scrutinee = self.expr(scrutinee);
                let arms = self.list(
                    "{",
                    "}",
                    arms,
                    STATEMENTS,
                    Some(span.end - 1),
                    false,
                    |_, arm| arm.span.start,
                    |arm| arm.span.end,
                    Self::arm,
                );
                concat(vec![text("match "), scrutinee, text(" "), arms])
            }
        };
        concat(vec![comments, doc])
    }

    /// An `if` and its `else` branches, which break together.
    fn if_lines(&mut self, expression: &Expr, place: Role) -> Doc {
        let ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } = &expression.kind
        else {
            return self.expr_in(expression, place);
        };
        let condition = self.expr(condition);
        let then_branch_end = then_branch.span.end;
        let then_branch = self.block_lines(then_branch, place);
        let else_branch = match else_branch.as_deref() {
            None => Doc::Nil,
            Some(branch) => {
                let keyword = self.tokens[self.token_at(then_branch_end)].start;
                let flushed = self.next;
                let before = self.comments_closing(keyword);
                let breaks =
                    self.next > flushed && self.comments[self.next - 1].place != Place::Inline;
                let keyword = match breaks {
                    true => text("else "),
                    false => text(" else "),
                };
                let comments = self.comments_before(branch.span.start);
                let branch = match &branch.kind {
                    ExprKind::If { .. } => self.if_lines(branch, place),
                    ExprKind::Block(block) => self.block_lines(block, place),
                    _ => self.expr_in(branch, place),
                };
                concat(vec![before, keyword, comments, branch])
            }
        };
        concat(vec![
            text("if "),
            condition,
            text(" "),
            then_branch,
            else_branch,
        ])
    }

    fn argument(&mut self, argument: &Argument) -> Doc {
        let name = match &argument.name {
            Some(name) => concat(vec![self.ident(name), text(": ")]),
            None => Doc::Nil,
        };
        concat(vec![name, self.expr(&argument.value)])
    }

    /// The arguments of a call whose last argument is an array, a struct
    /// literal or a block, laid out with that argument broken and the
    /// others on the call's line. `None` for other calls, and for calls
    /// that hold a comment.
    fn hugged_arguments(&mut self, arguments: &[Argument], span: Span) -> Option<Doc> {
        let last = arguments.last()?;
        let huggable = matches!(
            last.value.kind,
            ExprKind::Array(_) | ExprKind::Struct { .. } | ExprKind::Block(_)
        );
        if !huggable || self.has_comment_in(span) {
            return None;
        }
        let mut docs = vec![text("(")];
        for argument in &arguments[..arguments.len() - 1] {
            docs.push(self.argument(argument));
            docs.push(text(", "));
        }
        docs.push(doc::expanded(self.argument(last)));
        docs.push(text(")"));
        Some(concat(docs))
    }

    fn arm(&mut self, arm: &MatchArm) -> Doc {
        let pattern = self.pattern(&arm.pattern);
        let guard = match &arm.guard {
            Some(guard) => concat(vec![text(" if "), self.expr(guard)]),
            None => Doc::Nil,
        };
        let body = self.expr(&arm.body);
        let before_comma = self.comments_before_comma(arm.span.end);
        let comma = match arm.body.is_block() {
            true => Doc::Nil,
            false => text(","),
        };
        concat(vec![
            pattern,
            guard,
            text(" => "),
            body,
            before_comma,
            comma,
        ])
    }

    fn pattern(&mut self, pattern: &Pattern) -> Doc {
        let comments = self.comments_before(pattern.span.start);
        let span = pattern.span;
        let doc = match &pattern.kind {
            PatternKind::Wildcard => text("_"),
            PatternKind::Path(path) => self.path(path),
            PatternKind::Int { negative: true, .. } => {
                let digits = self.token_ending_at(span.end).to_owned();
                let comments = self.comments_before(span.end);
                concat(vec![text("-"), comments, text(digits)])
            }
            PatternKind::Int { .. } | PatternKind::BitPattern(_) | PatternKind::String(_) => {
                text(self.slice(span))
            }
            PatternKind::Bool(true) => text("true"),
            PatternKind::Bool(false) => text("false"),
            PatternKind::Tuple(elements) => {
                self.tuple(elements, span, Self::pattern, |element| element.span)
            }
            PatternKind::TupleStruct { path, elements } => {
                let path = self.path(path);
                let elements = self.list(
                    "(",
                    ")",
                    elements,
                    SOFT,
                    Some(span.end - 1),
                    false,
                    |_, element| element.span.start,
                    |element| element.span.end,
                    Self::pattern,
                );
                concat(vec![path, elements])
            }
            PatternKind::Struct {
                path,
                fields,
                has_rest,
            } => {
                let path = self.path(path);
                let fields = self.list(
                    "{",
                    "}",
                    fields,
                    PADDED,
                    Some(span.end - 1),
                    *has_rest,
                    |_, field| field.span.start,
                    |field| field.span.end,
                    |this, field| {
                        let name = this.ident(&field.name);
                        match &field.pattern {
                            Some(pattern) => concat(vec![name, text(": "), this.pattern(pattern)]),
                            None => name,
                        }
                    },
                );
                concat(vec![path, text(" "), fields])
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let start = self.pattern(start);
                let operator = match inclusive {
                    true => "..=",
                    false => "..",
                };
                let end = self.pattern(end);
                concat(vec![start, text(operator), end])
            }
            PatternKind::Or(alternatives) => {
                let mut docs = Vec::new();
                for (index, alternative) in alternatives.iter().enumerate() {
                    if index > 0 {
                        docs.push(text(" | "));
                    }
                    docs.push(self.pattern(alternative));
                }
                concat(docs)
            }
        };
        concat(vec![comments, doc])
    }
}

fn generic_arg_span(argument: &GenericArg) -> Span {
    match argument {
        GenericArg::Type(ty) => ty.span,
        GenericArg::Const(value) => value.span,
        GenericArg::Infer(span) => *span,
    }
}

/// The binding power of a binary operator.
fn precedence(operator: BinaryOperator) -> u8 {
    use BinaryOperator::*;
    match operator {
        Or => 1,
        And => 2,
        Equal | NotEqual | Less | LessEqual | Greater | GreaterEqual => 3,
        BitOr => 4,
        BitXor => 5,
        BitAnd => 6,
        ShiftLeft | ShiftRight => 7,
        Concat => 8,
        Add | Subtract | WrappingAdd | WrappingSubtract => 9,
        Multiply | WrappingMultiply | Divide | Remainder => 10,
    }
}

fn binary_text(operator: BinaryOperator) -> &'static str {
    use BinaryOperator::*;
    match operator {
        Or => "||",
        And => "&&",
        Equal => "==",
        NotEqual => "!=",
        Less => "<",
        LessEqual => "<=",
        Greater => ">",
        GreaterEqual => ">=",
        BitOr => "|",
        BitXor => "^",
        BitAnd => "&",
        ShiftLeft => "<<",
        ShiftRight => ">>",
        Concat => "++",
        Add => "+",
        Subtract => "-",
        WrappingAdd => "+%",
        WrappingSubtract => "-%",
        Multiply => "*",
        WrappingMultiply => "*%",
        Divide => "/",
        Remainder => "%",
    }
}

/// An import's text on one line, its lists sorted, which imports sort by.
fn use_text(tree: &UseTree) -> String {
    let path = |path: &Path| {
        path.segments
            .iter()
            .map(|segment| segment.value.as_str())
            .collect::<Vec<_>>()
            .join("::")
    };
    match &tree.kind {
        UseTreeKind::Path { path: p, alias } => match alias {
            Some(alias) => format!("{} as {}", path(p), alias.value),
            None => path(p),
        },
        UseTreeKind::Glob { prefix } => format!("{}::*", path(prefix)),
        UseTreeKind::List { prefix, items } => {
            let mut items: Vec<String> = items.iter().map(use_text).collect();
            items.sort();
            format!("{}::{{{}}}", path(prefix), items.join(", "))
        }
    }
}

fn compare_uses(a: &Item, b: &Item) -> Ordering {
    match (&a.kind, &b.kind) {
        (ItemKind::Use(a), ItemKind::Use(b)) => use_text(a).cmp(&use_text(b)),
        _ => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests;
