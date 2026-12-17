//! Inlay hints: the type, domain and width elaboration gives each name a
//! `let` binds without a written type, and the domain after a written type.

use crate::ast::{self, Block, Expr, ExprKind, ItemKind, StmtKind};
use crate::elab::facts::{Fact, Facts};
use crate::source::Span;

use super::symbols::bound;

/// A hint: its text, and the span it follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub after: Span,
    pub label: String,
}

/// The hints of the `let`s of `file`, in order.
pub fn hints(file: &ast::SourceFile, facts: &Facts) -> Vec<Hint> {
    let mut walker = Walker {
        facts,
        found: Vec::new(),
    };
    for item in &file.items {
        match &item.kind {
            ItemKind::Module(module) => walker.block(&module.body),
            ItemKind::Pipeline(pipeline) => walker.block(&pipeline.body),
            ItemKind::Function(function) => walker.block(&function.body),
            _ => {}
        }
    }
    walker.found.sort_by_key(|hint| hint.after.start);
    walker.found
}

struct Walker<'a> {
    facts: &'a Facts,
    found: Vec<Hint>,
}

impl Walker<'_> {
    fn block(&mut self, block: &Block) {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Let { pattern, ty, value } => {
                    self.binds(pattern, ty.as_ref());
                    if let Some(value) = value {
                        self.expr(value);
                    }
                }
                StmtKind::Reg { init, .. } | StmtKind::Mem { init, .. } => {
                    if let Some(init) = init {
                        self.expr(init);
                    }
                }
                StmtKind::Const(constant) => self.expr(&constant.value),
                StmtKind::Assign { target, value } => {
                    self.expr(target);
                    self.expr(value);
                }
                StmtKind::Connect { left, right } => {
                    self.expr(left);
                    self.expr(right);
                }
                StmtKind::For { body, .. } => self.block(body),
                StmtKind::Assertion { condition, .. } => self.expr(condition),
                StmtKind::Return(Some(value)) | StmtKind::Expr(value) => self.expr(value),
                StmtKind::Return(None) | StmtKind::Empty | StmtKind::Stage => {}
            }
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
    }

    /// The hints of a `let` whose pattern is `pattern` and whose written
    /// type, if any, is `ty`.
    fn binds(&mut self, pattern: &ast::Pattern, ty: Option<&ast::Type>) {
        let mut names = Vec::new();
        bound(pattern, &mut names);
        match ty {
            None => {
                for name in names {
                    if let Some(fact) = self.agreed(name.span)
                        && fact.value.is_none()
                        && let Some(width) = fact.width
                    {
                        let mut label = format!(": {}", fact.ty);
                        if let Some(domain) = &fact.domain {
                            label.push_str(&format!(" @{domain}"));
                        }
                        if !states_width(&fact.ty) {
                            label.push_str(&format!(", {}", bits(width)));
                        }
                        self.found.push(Hint {
                            after: name.span,
                            label,
                        });
                    }
                }
            }
            Some(ty) if !matches!(ty.kind, ast::TypeKind::Domain { .. }) => {
                let domains: Option<Vec<_>> = names
                    .iter()
                    .flat_map(|name| {
                        self.facts
                            .values
                            .get(&name.span)
                            .map_or(&[][..], Vec::as_slice)
                    })
                    .map(|fact| fact.domain.clone())
                    .collect();
                if let Some(domains) = domains
                    && let Some(first) = domains.first()
                    && domains.iter().all(|domain| domain == first)
                    && names
                        .iter()
                        .all(|name| self.facts.values.contains_key(&name.span))
                {
                    self.found.push(Hint {
                        after: ty.span,
                        label: format!("@{first}"),
                    });
                }
            }
            Some(_) => {}
        }
    }

    /// The one fact every elaboration records at `span`, if they agree.
    fn agreed(&self, span: Span) -> Option<Fact> {
        let facts = self.facts.values.get(&span)?;
        let first = facts.first()?;
        let same = |fact: &Fact| {
            fact.ty == first.ty
                && fact.domain == first.domain
                && fact.width == first.width
                && fact.value == first.value
        };
        facts.iter().all(same).then(|| first.clone())
    }

    fn expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Path(_)
            | ExprKind::Int(_)
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::Dontcare => {}
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            ExprKind::Cast { value, .. } | ExprKind::Field { value, .. } => self.expr(value),
            ExprKind::Call { callee, arguments } => {
                self.expr(callee);
                for argument in arguments {
                    self.expr(&argument.value);
                }
            }
            ExprKind::Generic { target, .. } => self.expr(target),
            ExprKind::Index { value, index } => {
                self.expr(value);
                self.expr(index);
            }
            ExprKind::Slice { value, high, low } => {
                self.expr(value);
                self.expr(high);
                self.expr(low);
            }
            ExprKind::Parenthesized(inner) => self.expr(inner),
            ExprKind::Tuple(elements) | ExprKind::Array(elements) => {
                for element in elements {
                    self.expr(element);
                }
            }
            ExprKind::ArrayRepeat { value, length } => {
                self.expr(value);
                self.expr(length);
            }
            ExprKind::Struct { fields, .. } => {
                for field in fields {
                    self.expr(&field.value);
                }
            }
            ExprKind::Block(block) | ExprKind::Comb(block) => self.block(block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.expr(condition);
                self.block(then_branch);
                if let Some(otherwise) = else_branch {
                    self.expr(otherwise);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&arm.body);
                }
            }
        }
    }
}

/// Whether a type's name states its width: `bool`, `u<8>`, `s<8>`, `Index<10>`.
fn states_width(ty: &str) -> bool {
    ty == "bool"
        || ["u<", "s<", "Index<"]
            .iter()
            .any(|form| ty.starts_with(form))
}

fn bits(width: u32) -> String {
    match width {
        1 => "1 bit".to_owned(),
        width => format!("{width} bits"),
    }
}
