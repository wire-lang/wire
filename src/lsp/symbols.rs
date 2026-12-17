//! Document symbols, an outline of a file's items, and the items that
//! workspace symbols search.

use crate::ast::{self, Block, ExprKind, Item, ItemKind, Stmt, StmtKind};
use crate::source::Span;

use super::index::{Index, Kind};

/// A symbol of a document's outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    pub name: String,
    pub kind: Kind,
    /// The type as written, where it has one.
    pub detail: Option<String>,
    /// The declaration.
    pub span: Span,
    pub name_span: Span,
    pub children: Vec<Outline>,
}

/// The outline of `file`, its items with their members and the names a
/// module body declares. `index` gives the kinds and types of those names.
pub fn document(file: &ast::SourceFile, index: &Index) -> Vec<Outline> {
    file.items
        .iter()
        .filter_map(|item| {
            let (name, kind) = item_name(item)?;
            let mut outline = symbol(index, name, kind, item.span);
            outline.children = members(item, index);
            Some(outline)
        })
        .collect()
}

/// The name and kind of an item other than a `use`.
pub fn item_name(item: &Item) -> Option<(&ast::Ident, Kind)> {
    Some(match &item.kind {
        ItemKind::Use(_) => return None,
        ItemKind::Const(constant) => (&constant.name, Kind::Const),
        ItemKind::TypeAlias(alias) => (&alias.name, Kind::TypeAlias),
        ItemKind::Domain(domain) => (&domain.name, Kind::Domain),
        ItemKind::Struct(definition) => (&definition.name, Kind::Struct),
        ItemKind::Enum(definition) => (&definition.name, Kind::Enum),
        ItemKind::Interface(definition) => (&definition.name, Kind::Interface),
        ItemKind::Module(module) => (&module.signature.name, Kind::Module),
        ItemKind::ExternModule(signature) => (&signature.name, Kind::ExternModule),
        ItemKind::Pipeline(pipeline) => (&pipeline.name, Kind::Pipeline),
        ItemKind::Function(function) => (&function.name, Kind::Function),
    })
}

/// Whether the characters of `query` appear in `name` in order, ignoring case.
pub fn matches(query: &str, name: &str) -> bool {
    let mut name = name.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|wanted| name.any(|found| found == wanted))
}

fn symbol(index: &Index, name: &ast::Ident, kind: Kind, span: Span) -> Outline {
    let declaration = index.declarations.get(&name.span);
    Outline {
        name: name.value.to_string(),
        kind: declaration.map_or(kind, |declaration| declaration.kind),
        detail: declaration.and_then(|declaration| declaration.ty.clone()),
        span,
        name_span: name.span,
        children: Vec::new(),
    }
}

fn members(item: &Item, index: &Index) -> Vec<Outline> {
    let ports = |ports: &[ast::Port], kind: Kind| -> Vec<Outline> {
        ports
            .iter()
            .map(|port| symbol(index, &port.name, kind, port.span))
            .collect()
    };
    let fields = |fields: &[ast::FieldDecl]| -> Vec<Outline> {
        fields
            .iter()
            .map(|field| symbol(index, &field.name, Kind::Field, field.span))
            .collect()
    };
    match &item.kind {
        ItemKind::Module(module) => {
            let mut found = ports(&module.signature.inputs, Kind::Input);
            found.extend(ports(&module.signature.outputs, Kind::Output));
            body(&module.body, index, &mut found);
            found
        }
        ItemKind::ExternModule(signature) => {
            let mut found = ports(&signature.inputs, Kind::Input);
            found.extend(ports(&signature.outputs, Kind::Output));
            found
        }
        ItemKind::Struct(definition) => fields(&definition.fields),
        ItemKind::Enum(definition) => definition
            .variants
            .iter()
            .map(|variant| {
                let mut outline = symbol(index, &variant.name, Kind::Variant, variant.span);
                if let ast::VariantFields::Struct(declared) = &variant.fields {
                    outline.children = fields(declared);
                }
                outline
            })
            .collect(),
        ItemKind::Interface(definition) => ports(&definition.ports, Kind::InterfacePort),
        _ => Vec::new(),
    }
}

/// The names the statements of a module body's `block` declare, those
/// of generate constructs and `comb` blocks in it included.
fn body(block: &Block, index: &Index, found: &mut Vec<Outline>) {
    for statement in &block.statements {
        declared(statement, index, found);
    }
    if let Some(tail) = &block.tail {
        nested(tail, index, found);
    }
}

fn declared(statement: &Stmt, index: &Index, found: &mut Vec<Outline>) {
    match &statement.kind {
        StmtKind::Let { pattern, .. } => {
            let mut names = Vec::new();
            bound(pattern, &mut names);
            for name in names {
                found.push(symbol(index, name, Kind::Let, statement.span));
            }
        }
        StmtKind::Reg { name, .. } => found.push(symbol(index, name, Kind::Reg, statement.span)),
        StmtKind::Mem { name, .. } => found.push(symbol(index, name, Kind::Mem, statement.span)),
        StmtKind::Const(constant) => {
            found.push(symbol(index, &constant.name, Kind::Const, statement.span))
        }
        StmtKind::For { body: inner, .. } => body(inner, index, found),
        StmtKind::Expr(expr) => nested(expr, index, found),
        _ => {}
    }
}

/// The names declared in a generate construct or `comb` block.
fn nested(expr: &ast::Expr, index: &Index, found: &mut Vec<Outline>) {
    match &expr.kind {
        ExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            body(then_branch, index, found);
            if let Some(otherwise) = else_branch {
                nested(otherwise, index, found);
            }
        }
        ExprKind::Match { arms, .. } => {
            for arm in arms {
                nested(&arm.body, index, found);
            }
        }
        ExprKind::Comb(block) | ExprKind::Block(block) => body(block, index, found),
        _ => {}
    }
}

/// The names `pattern` binds, in order: those an index declares for a `let`.
pub fn bound<'a>(pattern: &'a ast::Pattern, names: &mut Vec<&'a ast::Ident>) {
    match &pattern.kind {
        ast::PatternKind::Path(path) => names.extend(path.as_single()),
        ast::PatternKind::TupleStruct { elements, .. } | ast::PatternKind::Tuple(elements) => {
            for element in elements {
                bound(element, names);
            }
        }
        ast::PatternKind::Struct { fields, .. } => {
            for field in fields {
                match &field.pattern {
                    Some(inner) => bound(inner, names),
                    None => names.push(&field.name),
                }
            }
        }
        ast::PatternKind::Or(alternatives) => {
            for alternative in alternatives {
                bound(alternative, names);
            }
        }
        _ => {}
    }
}
