//! Code actions: quick fixes for the diagnostics of a document, and for
//! the instantiation or `match` at a range of it.

use std::collections::HashSet;

use crate::ast::{
    Block, Expr, ExprKind, Item, ItemKind, MatchArm, ModuleSignature, Pattern, PatternKind, Stmt,
    StmtKind, TypeKind, UseTree, UseTreeKind, VariantFields,
};
use crate::diagnostics::Diagnostic;
use crate::lexer::Symbol;
use crate::resolve::{FileId, Target};
use crate::source::{SourceId, Span};

use super::analysis::Model;
use super::imports;
use super::index::Kind;
use super::text::Edit;

/// A quick fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub title: String,
    /// Each range of the document's text it replaces, and the new text.
    pub edits: Vec<(usize, usize, String)>,
    /// The diagnostic it fixes, by its index in the analysis's diagnostics.
    pub fixes: Option<usize>,
}

/// The quick fixes for the range from `start` to `end` of `text`, the text
/// of source `source` that `model` was analyzed from, whose diagnostics are
/// `diagnostics`.
pub fn actions(
    model: &Model,
    diagnostics: &[Diagnostic],
    source: SourceId,
    text: &str,
    start: u32,
    end: u32,
) -> Vec<Action> {
    let Some(&file) = model.index.files.get(&source) else {
        return Vec::new();
    };
    let fixer = Fixer {
        model,
        file,
        source,
        text,
        ast_items: &model.program.files[file.0 as usize].ast.items,
    };
    let mut nodes = Vec::new();
    for item in fixer.ast_items {
        item_nodes(item, &mut nodes);
    }

    let mut found: Vec<Action> = Vec::new();
    for (number, diagnostic) in diagnostics.iter().enumerate() {
        let span = diagnostic.span;
        if span.source != source || span.start > end || start > span.end {
            continue;
        }
        let fixes: Vec<Action> = match diagnostic.code {
            "UnknownName" => fixer.imports(span),
            "UnusedImport" => fixer.remove_import(span).into_iter().collect(),
            "UndrivenSignal" => nodes
                .iter()
                .filter(|node| node.expr.span == span && !node.matching)
                .filter_map(|node| fixer.connect(node.expr))
                .collect(),
            "NonExhaustiveMatch" => nodes
                .iter()
                .filter(|node| node.expr.span == span && node.matching)
                .filter_map(|node| fixer.arms(node.expr, node.valued))
                .collect(),
            _ => Vec::new(),
        };
        for mut action in fixes {
            action.fixes = Some(number);
            add(&mut found, action);
        }
    }

    let around = |node: &&Node| node.expr.span.start <= start && end <= node.expr.span.end;
    let mut calls: Vec<&Node> = nodes
        .iter()
        .filter(|node| !node.matching)
        .filter(around)
        .collect();
    calls.sort_by_key(|node| node.expr.span.end - node.expr.span.start);
    if let Some(action) = calls.iter().find_map(|node| fixer.connect(node.expr)) {
        add(&mut found, action);
    }
    let head = nodes
        .iter()
        .filter(|node| node.matching)
        .filter(|node| {
            let open = fixer.open_brace(node.expr);
            node.expr.span.start <= start && open.is_some_and(|open| end <= open)
        })
        .min_by_key(|node| node.expr.span.end - node.expr.span.start);
    if let Some(action) = head.and_then(|node| fixer.arms(node.expr, node.valued)) {
        add(&mut found, action);
    }
    found
}

/// Adds `action` to `found` unless an action with the same edits is there.
fn add(found: &mut Vec<Action>, action: Action) {
    if !found
        .iter()
        .any(|other| other.title == action.title && other.edits == action.edits)
    {
        found.push(action);
    }
}

/// An instantiation or a `match`, and whether its value is used.
struct Node<'a> {
    expr: &'a Expr,
    matching: bool,
    valued: bool,
}

fn item_nodes<'a>(item: &'a Item, nodes: &mut Vec<Node<'a>>) {
    match &item.kind {
        ItemKind::Module(module) => block_nodes(&module.body, false, nodes),
        ItemKind::Pipeline(pipeline) => block_nodes(&pipeline.body, true, nodes),
        ItemKind::Function(function) => {
            block_nodes(&function.body, function.return_type.is_some(), nodes);
        }
        ItemKind::Const(constant) => expr_nodes(&constant.value, true, nodes),
        _ => {}
    }
}

/// The nodes of `block`, whose tail is its value if `valued`.
fn block_nodes<'a>(block: &'a Block, valued: bool, nodes: &mut Vec<Node<'a>>) {
    for statement in &block.statements {
        statement_nodes(statement, valued, nodes);
    }
    if let Some(tail) = &block.tail {
        expr_nodes(tail, valued, nodes);
    }
}

fn statement_nodes<'a>(statement: &'a Stmt, valued: bool, nodes: &mut Vec<Node<'a>>) {
    match &statement.kind {
        StmtKind::Let { value, .. } => {
            if let Some(value) = value {
                expr_nodes(value, true, nodes);
            }
        }
        StmtKind::Reg { init, .. } | StmtKind::Mem { init, .. } => {
            if let Some(init) = init {
                expr_nodes(init, true, nodes);
            }
        }
        StmtKind::Const(constant) => expr_nodes(&constant.value, true, nodes),
        StmtKind::Assign { target, value } => {
            expr_nodes(target, true, nodes);
            expr_nodes(value, true, nodes);
        }
        StmtKind::Connect { left, right } => {
            expr_nodes(left, true, nodes);
            expr_nodes(right, true, nodes);
        }
        StmtKind::For { range, body, .. } => {
            expr_nodes(&range.start, true, nodes);
            expr_nodes(&range.end, true, nodes);
            block_nodes(body, false, nodes);
        }
        StmtKind::Assertion { condition, .. } => expr_nodes(condition, true, nodes),
        StmtKind::Return(value) => {
            if let Some(value) = value {
                expr_nodes(value, true, nodes);
            }
        }
        // A statement's branches may end the block they are in, so they
        // take its kind. The statement itself gives no value.
        StmtKind::Expr(expr) => match &expr.kind {
            ExprKind::Match { scrutinee, arms } => {
                nodes.push(Node {
                    expr,
                    matching: true,
                    valued: false,
                });
                arm_nodes(scrutinee, arms, valued, nodes);
            }
            _ => expr_nodes(expr, valued, nodes),
        },
        StmtKind::Empty | StmtKind::Stage => {}
    }
}

fn arm_nodes<'a>(
    scrutinee: &'a Expr,
    arms: &'a [MatchArm],
    valued: bool,
    nodes: &mut Vec<Node<'a>>,
) {
    expr_nodes(scrutinee, true, nodes);
    for arm in arms {
        if let Some(guard) = &arm.guard {
            expr_nodes(guard, true, nodes);
        }
        expr_nodes(&arm.body, valued, nodes);
    }
}

/// The nodes of `expr`, whose value is used if `valued`.
fn expr_nodes<'a>(expr: &'a Expr, valued: bool, nodes: &mut Vec<Node<'a>>) {
    let mut each = |inner: &'a Expr| expr_nodes(inner, true, nodes);
    match &expr.kind {
        ExprKind::Match { scrutinee, arms } => {
            nodes.push(Node {
                expr,
                matching: true,
                valued,
            });
            arm_nodes(scrutinee, arms, valued, nodes);
        }
        ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            expr_nodes(condition, true, nodes);
            block_nodes(then_branch, valued, nodes);
            if let Some(other) = else_branch {
                expr_nodes(other, valued, nodes);
            }
        }
        ExprKind::Block(block) => block_nodes(block, valued, nodes),
        ExprKind::Comb(block) => block_nodes(block, false, nodes),
        ExprKind::Call { callee, arguments } => {
            nodes.push(Node {
                expr,
                matching: false,
                valued,
            });
            expr_nodes(callee, true, nodes);
            for argument in arguments {
                expr_nodes(&argument.value, true, nodes);
            }
        }
        ExprKind::Unary { operand, .. } => each(operand),
        ExprKind::Binary { left, right, .. } => {
            each(left);
            expr_nodes(right, true, nodes);
        }
        ExprKind::Cast { value, .. }
        | ExprKind::Field { value, .. }
        | ExprKind::Parenthesized(value) => each(value),
        ExprKind::Generic { target, .. } => each(target),
        ExprKind::Index { value, index } => {
            each(value);
            expr_nodes(index, true, nodes);
        }
        ExprKind::Slice { value, high, low } => {
            each(value);
            expr_nodes(high, true, nodes);
            expr_nodes(low, true, nodes);
        }
        ExprKind::Tuple(elements) | ExprKind::Array(elements) => {
            for element in elements {
                expr_nodes(element, true, nodes);
            }
        }
        ExprKind::ArrayRepeat { value, length } => {
            each(value);
            expr_nodes(length, true, nodes);
        }
        ExprKind::Struct { fields, .. } => {
            for field in fields {
                expr_nodes(&field.value, true, nodes);
            }
        }
        ExprKind::Path(_)
        | ExprKind::Int(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::Dontcare => {}
    }
}

struct Fixer<'a> {
    model: &'a Model,
    file: FileId,
    source: SourceId,
    text: &'a str,
    ast_items: &'a [Item],
}

impl Fixer<'_> {
    fn written(&self, span: Span) -> &str {
        &self.text[span.start as usize..span.end as usize]
    }

    /// The items with the unknown name at `span` that the file could import.
    fn imports(&self, span: Span) -> Vec<Action> {
        let word = self.written(span);
        let is_word = !word.is_empty()
            && !word.starts_with(|c: char| c.is_ascii_digit())
            && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !is_word || !self.starts_path(span) {
            return Vec::new();
        }
        let ast = &self.model.program.files[self.file.0 as usize].ast;
        let unchanged = Edit::new(self.text, self.text);
        imports::importable(self.model, self.file, &HashSet::new())
            .into_iter()
            .filter(|item| item.name.as_str() == word)
            .filter_map(|item| {
                let (at, inserted) =
                    imports::insertion(ast, self.text, self.text, &unchanged, &item.path)?;
                Some(Action {
                    title: format!("Import `{}`", item.path),
                    edits: vec![(at, at, inserted)],
                    fixes: None,
                })
            })
            .collect()
    }

    /// Whether the identifier at `span` starts a path: it follows no `.`
    /// or `::`, comes before no single `:`, and names no attribute.
    fn starts_path(&self, span: Span) -> bool {
        let before = self.text[..span.start as usize].trim_end();
        let after = self.text[span.end as usize..].trim_start();
        if (before.ends_with('.') && !before.ends_with(".."))
            || before.ends_with("::")
            || (after.starts_with(':') && !after.starts_with("::"))
        {
            return false;
        }
        // An attribute's name follows the `#[` or a `,` of its list.
        if !(before.ends_with('[') || before.ends_with(',')) {
            return true;
        }
        let mut depth = 0;
        for (at, character) in before.char_indices().rev() {
            match character {
                ')' | ']' | '}' => depth += 1,
                '(' | '{' if depth == 0 => return true,
                '(' | '{' => depth -= 1,
                '[' if depth == 0 => return !before[..at].ends_with('#'),
                '[' => depth -= 1,
                _ => {}
            }
        }
        true
    }

    /// Removes the import whose entry is at `span`.
    fn remove_import(&self, span: Span) -> Option<Action> {
        let item = self.ast_items.iter().find(|item| {
            matches!(item.kind, ItemKind::Use(_))
                && item.span.start <= span.start
                && span.end <= item.span.end
        })?;
        let ItemKind::Use(tree) = &item.kind else {
            return None;
        };
        let mut trail = Vec::new();
        if !trail_to(tree, span, &mut trail) {
            return None;
        }
        // The entry removed: the import's, or the smallest around it that
        // holds more than it.
        let mut removed = trail.len() - 1;
        while removed > 0 && list_len(trail[removed - 1]) == 1 {
            removed -= 1;
        }
        let range = match removed {
            0 => self.whole_lines(item.span),
            _ => {
                let UseTreeKind::List { items, .. } = &trail[removed - 1].kind else {
                    return None;
                };
                let at = items
                    .iter()
                    .position(|entry| entry.span == trail[removed].span)?;
                let entry = &items[at];
                match items.get(at + 1) {
                    Some(next) => (entry.span.start as usize, next.span.start as usize),
                    None => (items[at - 1].span.end as usize, entry.span.end as usize),
                }
            }
        };
        Some(Action {
            title: "Remove unused import".to_owned(),
            edits: vec![(range.0, range.1, String::new())],
            fixes: None,
        })
    }

    /// `span`, and its line with its line break when nothing else is on it.
    fn whole_lines(&self, span: Span) -> (usize, usize) {
        let (start, end) = (span.start as usize, span.end as usize);
        let line_start = self.text[..start].rfind('\n').map_or(0, |at| at + 1);
        let line_end = self.text[end..]
            .find('\n')
            .map_or(self.text.len(), |at| end + at);
        let alone = self.text[line_start..start].trim().is_empty()
            && self.text[end..line_end].trim().is_empty();
        match alone {
            true => (line_start, (line_end + 1).min(self.text.len())),
            false => (start, end),
        }
    }

    /// The declaration the name at `span` refers to.
    fn refers(&self, span: Span) -> Option<Span> {
        let (at, declaration) = self.model.index.at(self.source, span.start)?;
        (at == span).then_some(declaration)
    }

    fn kind(&self, declaration: Span) -> Option<Kind> {
        Some(self.model.index.declarations.get(&declaration)?.kind)
    }

    /// The item named at `declaration`.
    fn item(&self, declaration: Span) -> Option<&Item> {
        let resolver = &self.model.resolver;
        let (_, item) = resolver
            .declared_items()
            .find(|(_, item)| item.at.2 == declaration)?;
        let (file, index) = item.declared();
        self.model.program.files[file.0 as usize]
            .ast
            .items
            .get(index)
    }

    /// Adds an argument for each input of the instantiation `call` that has none.
    fn connect(&self, call: &Expr) -> Option<Action> {
        let ExprKind::Call { callee, arguments } = &call.kind else {
            return None;
        };
        let target = match &callee.kind {
            ExprKind::Generic { target, .. } => target,
            _ => callee,
        };
        let ExprKind::Path(path) = &target.kind else {
            return None;
        };
        let declaration = self.refers(path.segments.last()?.span)?;
        let (signature, external): (&ModuleSignature, bool) = match &self.item(declaration)?.kind {
            ItemKind::Module(module) => (&module.signature, false),
            ItemKind::ExternModule(signature) => (signature, true),
            _ => return None,
        };
        let inputs: Vec<&Symbol> = signature
            .inputs
            .iter()
            .filter(|port| !(external && clock_or_reset(&port.ty.kind)))
            .map(|port| &port.name.value)
            .collect();
        let named =
            arguments.is_empty() || arguments.iter().any(|argument| argument.name.is_some());
        let missing: Vec<&Symbol> = match named {
            true => {
                let written: HashSet<&Symbol> = arguments
                    .iter()
                    .filter_map(|argument| Some(&argument.name.as_ref()?.value))
                    .collect();
                inputs
                    .into_iter()
                    .filter(|input| !written.contains(input))
                    .collect()
            }
            false => inputs.into_iter().skip(arguments.len()).collect(),
        };
        if missing.is_empty() {
            return None;
        }
        let added: Vec<String> = missing
            .iter()
            .map(|name| {
                let value = match self.names_value(name, call.span.start) {
                    true => name.to_string(),
                    false => "dontcare".to_owned(),
                };
                match named {
                    true => format!("{name}: {value}"),
                    false => value,
                }
            })
            .collect();
        let edit = match arguments.last() {
            Some(last) => {
                let at = last.span.end as usize;
                (at, at, format!(", {}", added.join(", ")))
            }
            None => {
                let close = self.text[..call.span.end as usize].rfind(')')?;
                (close, close, added.join(", "))
            }
        };
        Some(Action {
            title: "Connect missing inputs".to_owned(),
            edits: vec![edit],
            fixes: None,
        })
    }

    /// Whether `name` names a value at `offset`: a local that is not an
    /// instance, a port, a parameter, a loop variable or a constant.
    fn names_value(&self, name: &Symbol, offset: u32) -> bool {
        let index = &self.model.index;
        let local = index
            .visible(index.scope_at(self.source, offset), offset)
            .into_iter()
            .find(|(bound, _)| bound == name)
            .map(|(_, declaration)| declaration);
        let declaration = local.or_else(|| match self.model.resolver.find(self.file, name)? {
            Target::Item(item) => Some(self.model.resolver.item(item).at.2),
            Target::Package(_) => None,
        });
        declaration
            .and_then(|declaration| self.kind(declaration))
            .is_some_and(|kind| {
                kind != Kind::Instance && kind.has_value()
                    || matches!(kind, Kind::Const | Kind::ConstParam | Kind::LoopVariable)
            })
    }

    /// Where the `{` of the `match` `expr` is.
    fn open_brace(&self, expr: &Expr) -> Option<u32> {
        let ExprKind::Match { scrutinee, .. } = &expr.kind else {
            return None;
        };
        let after = scrutinee.span.end as usize;
        let open = after + self.text[after..expr.span.end as usize].find('{')?;
        Some(open as u32)
    }

    /// Adds an arm for each variant of the enum `expr` matches on that no
    /// arm names. `valued` if the `match` gives a value.
    fn arms(&self, expr: &Expr, valued: bool) -> Option<Action> {
        let ExprKind::Match { scrutinee, arms } = &expr.kind else {
            return None;
        };
        if arms
            .iter()
            .any(|arm| arm.guard.is_none() && self.catches_all(&arm.pattern))
        {
            return None;
        }

        // The enum and the prefix its variants are written with.
        let mut named: HashSet<Span> = HashSet::new();
        let mut written: Option<(Span, String)> = None;
        for arm in arms {
            for alternative in alternatives(&arm.pattern) {
                let Some(path) = pattern_path(alternative) else {
                    continue;
                };
                let Some(variant) = path
                    .segments
                    .last()
                    .and_then(|last| self.refers(last.span))
                    .filter(|&declaration| self.kind(declaration) == Some(Kind::Variant))
                else {
                    continue;
                };
                named.insert(variant);
                if written.is_none()
                    && let Some(enumeration) = self.enum_of(variant)
                    && let Some((_, enum_path)) = path.segments.split_last()
                    && let (Some(first), Some(last)) = (enum_path.first(), enum_path.last())
                {
                    let prefix = &self.text[first.span.start as usize..last.span.end as usize];
                    written = Some((enumeration, prefix.to_owned()));
                }
            }
        }
        let (enumeration, prefix) = match written {
            Some(found) => found,
            None => {
                let enumeration = self.scrutinee_enum(scrutinee)?;
                let name = self.enum_name(enumeration, expr.span.start)?;
                (enumeration, name.to_string())
            }
        };
        let ItemKind::Enum(definition) = &self.item(enumeration)?.kind else {
            return None;
        };

        let body = match valued {
            true => " => dontcare,",
            false => " => {}",
        };
        let added: Vec<String> = definition
            .variants
            .iter()
            .filter(|variant| !named.contains(&variant.name.span))
            .map(|variant| {
                let fields = match &variant.fields {
                    VariantFields::Unit => String::new(),
                    VariantFields::Tuple(types) => {
                        format!("({})", vec!["_"; types.len()].join(", "))
                    }
                    VariantFields::Struct(_) => " { .. }".to_owned(),
                };
                format!("{prefix}::{}{fields}{body}", variant.name.value)
            })
            .collect();
        if added.is_empty() {
            return None;
        }

        let edits = match arms.last() {
            Some(last) => {
                let indent = self.indentation(last.span.start);
                let end = last.span.end as usize;
                let rest = &self.text[end..expr.span.end as usize];
                let after = rest.len() - rest.trim_start().len();
                let (ended, comma) = match rest.trim_start().starts_with(',') {
                    true => (end + after + 1, false),
                    false => (end, !last.body.is_block_like()),
                };
                // After a comment that ends the arm's line, else right after it.
                let line_end = self.text[ended..]
                    .find('\n')
                    .map_or(self.text.len(), |at| ended + at);
                let tail = self.text[ended..line_end].trim();
                let at = match tail.is_empty() || tail.starts_with("//") {
                    true => line_end,
                    false => ended,
                };
                let lines: String = added.iter().map(|arm| format!("\n{indent}{arm}")).collect();
                match (comma, at == end) {
                    (true, true) => vec![(at, at, format!(",{lines}"))],
                    (true, false) => vec![(end, end, ",".to_owned()), (at, at, lines)],
                    (false, _) => vec![(at, at, lines)],
                }
            }
            None => {
                let indent = self.indentation(expr.span.start);
                let open = self.open_brace(expr)? as usize;
                let close = self.text[..expr.span.end as usize].rfind('}')?;
                let lines: String = added
                    .iter()
                    .map(|arm| format!("\n{indent}    {arm}"))
                    .collect();
                vec![(open + 1, close, format!("{lines}\n{indent}"))]
            }
        };
        Some(Action {
            title: "Add missing arms".to_owned(),
            edits,
            fixes: None,
        })
    }

    /// Whether `pattern`, or one of its alternatives, is `_` or a binding.
    fn catches_all(&self, pattern: &Pattern) -> bool {
        alternatives(pattern)
            .into_iter()
            .any(|alternative| match &alternative.kind {
                PatternKind::Wildcard => true,
                PatternKind::Path(path) => match path.as_single() {
                    Some(name) => !self.refers(name.span).is_some_and(|declaration| {
                        declaration != name.span
                            && matches!(
                                self.kind(declaration),
                                Some(Kind::Const | Kind::ConstParam | Kind::Variant)
                            )
                    }),
                    None => false,
                },
                _ => false,
            })
    }

    /// The enum whose variant is declared at `variant`.
    fn enum_of(&self, variant: Span) -> Option<Span> {
        self.model
            .index
            .declarations
            .values()
            .find(|declaration| {
                declaration.kind == Kind::Enum
                    && declaration
                        .members
                        .iter()
                        .any(|(_, member)| *member == variant)
            })
            .map(|declaration| declaration.span)
    }

    /// The enum of the scrutinee `expr`: as elaboration found it, else the
    /// type written at the declaration of the name it is.
    fn scrutinee_enum(&self, expr: &Expr) -> Option<Span> {
        let facts = &self.model.facts.values;
        let from_facts = |span: Span| {
            facts
                .get(&span)
                .and_then(|found| found.iter().find_map(|fact| fact.item))
        };
        let scrutinee = self
            .model
            .facts
            .scrutinees
            .get(&expr.span)
            .and_then(|items| items.first().copied());
        let item = scrutinee.or_else(|| match &expr.kind {
            ExprKind::Path(path) => {
                let declaration = self.refers(path.as_single()?.span)?;
                from_facts(declaration)
                    .or_else(|| self.model.index.declarations.get(&declaration)?.item)
            }
            ExprKind::Field { field, .. } => from_facts(field.span),
            _ => None,
        })?;
        (self.kind(item) == Some(Kind::Enum)).then_some(item)
    }

    /// The name the enum declared at `enumeration` has in the file's scope
    /// at `offset`, where no local hides it.
    fn enum_name(&self, enumeration: Span, offset: u32) -> Option<Symbol> {
        let resolver = &self.model.resolver;
        let index = &self.model.index;
        let locals: HashSet<Symbol> = index
            .visible(index.scope_at(self.source, offset), offset)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let declared = &index.declarations.get(&enumeration)?.name;
        let names_it = |name: &Symbol| {
            !locals.contains(name)
                && match resolver.find(self.file, name) {
                    Some(Target::Item(item)) => resolver.item(item).at.2 == enumeration,
                    _ => false,
                }
        };
        if names_it(declared) {
            return Some(declared.clone());
        }
        resolver
            .scope_names(self.file)
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| names_it(name))
            .min_by(|a, b| a.as_str().cmp(b.as_str()))
    }

    /// The indentation of the line `offset` is on.
    fn indentation(&self, offset: u32) -> &str {
        let start = self.text[..offset as usize]
            .rfind('\n')
            .map_or(0, |at| at + 1);
        let line = &self.text[start..];
        &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
    }
}

/// Whether a port's type is `clock` or `reset`, with or without a domain.
fn clock_or_reset(ty: &TypeKind) -> bool {
    let ty = match ty {
        TypeKind::Domain { ty, .. } => &ty.kind,
        ty => ty,
    };
    match ty {
        TypeKind::Path { path, .. } => path
            .as_single()
            .is_some_and(|name| matches!(name.value.as_str(), "clock" | "reset")),
        _ => false,
    }
}

/// The alternatives at the top of `pattern`.
fn alternatives(pattern: &Pattern) -> Vec<&Pattern> {
    match &pattern.kind {
        PatternKind::Or(inner) => inner.iter().flat_map(|each| alternatives(each)).collect(),
        _ => vec![pattern],
    }
}

/// The path of a variant pattern.
fn pattern_path(pattern: &Pattern) -> Option<&crate::ast::Path> {
    match &pattern.kind {
        PatternKind::Path(path)
        | PatternKind::TupleStruct { path, .. }
        | PatternKind::Struct { path, .. } => Some(path),
        _ => None,
    }
}

/// The trees from `tree` down to the one whose span is `span`, in `trail`.
fn trail_to<'a>(tree: &'a UseTree, span: Span, trail: &mut Vec<&'a UseTree>) -> bool {
    trail.push(tree);
    if tree.span == span {
        return true;
    }
    if let UseTreeKind::List { items, .. } = &tree.kind {
        for item in items {
            if trail_to(item, span, trail) {
                return true;
            }
        }
    }
    trail.pop();
    false
}

/// The number of entries of `tree` if it is a list.
fn list_len(tree: &UseTree) -> usize {
    match &tree.kind {
        UseTreeKind::List { items, .. } => items.len(),
        _ => 0,
    }
}
