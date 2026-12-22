//! Which items the source names where a module is instantiated, read from
//! the syntax tree.

use std::collections::HashSet;

use crate::ast::{self, Block, Expr, ExprKind, ItemKind, Stmt, StmtKind};
use crate::lexer::Symbol;
use crate::resolve::{FileId, Program, Resolver, Target};

/// The keys of the items that another item of the spool's own files names
/// in an expression of its module or pipeline body, or in one of its
/// attributes. A module, pipeline or extern module among them is one that
/// the source instantiates, in a branch that is not taken too.
pub(super) fn instantiated(program: &Program, resolver: &Resolver) -> HashSet<Symbol> {
    let mut found = HashSet::new();
    for (_, info) in resolver.spool_items() {
        let (file, index) = info.declared();
        let item = &program.files[file.0 as usize].ast.items[index];
        let mut walk = Walk {
            resolver,
            file,
            own: &info.key,
            found: &mut found,
        };

        walk.attributes(&item.attributes);
        match &item.kind {
            ItemKind::Module(module) => walk.block(&module.body),
            ItemKind::Pipeline(pipeline) => walk.block(&pipeline.body),
            _ => {}
        }
    }
    found
}

struct Walk<'a> {
    resolver: &'a Resolver,
    /// The file of the item walked.
    file: FileId,
    /// The key of the item walked, which does not count for itself.
    own: &'a Symbol,
    found: &'a mut HashSet<Symbol>,
}

impl Walk<'_> {
    fn path(&mut self, path: &ast::Path) {
        let Ok(Some(resolved)) = self.resolver.resolve(self.file, &path.segments) else {
            return;
        };
        if let Target::Item(item) = resolved.target {
            let key = &self.resolver.item(item).key;
            if key != self.own {
                self.found.insert(key.clone());
            }
        }
    }

    fn attributes(&mut self, attributes: &[ast::Attribute]) {
        let arguments = attributes.iter().flat_map(|attribute| &attribute.arguments);
        for argument in arguments.flatten() {
            self.expr(&argument.value);
        }
    }

    fn block(&mut self, block: &Block) {
        for statement in &block.statements {
            self.statement(statement);
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
    }

    fn statement(&mut self, statement: &Stmt) {
        self.attributes(&statement.attributes);
        match &statement.kind {
            StmtKind::Empty | StmtKind::Stage => {}
            StmtKind::Let { value, .. } => self.exprs(value),
            StmtKind::Reg { init, .. } | StmtKind::Mem { init, .. } => self.exprs(init),
            StmtKind::Const(constant) => self.expr(&constant.value),
            StmtKind::Assign { target, value } => {
                self.expr(target);
                self.expr(value);
            }
            StmtKind::Connect { left, right } => {
                self.expr(left);
                self.expr(right);
            }
            StmtKind::For { range, body, .. } => {
                self.expr(&range.start);
                self.expr(&range.end);
                self.block(body);
            }
            StmtKind::Assertion { condition, .. } => self.expr(condition),
            StmtKind::Return(value) => self.exprs(value),
            StmtKind::Expr(expr) => self.expr(expr),
        }
    }

    fn exprs<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) {
        for expr in exprs {
            self.expr(expr);
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Path(path) => self.path(path),
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::String(_) | ExprKind::Dontcare => {}
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            ExprKind::Cast { value, .. }
            | ExprKind::Field { value, .. }
            | ExprKind::Parenthesized(value) => self.expr(value),
            ExprKind::Call { callee, arguments } => {
                self.expr(callee);
                self.exprs(arguments.iter().map(|argument| &argument.value));
            }
            ExprKind::Generic { target, arguments } => {
                self.expr(target);
                for argument in arguments {
                    if let ast::GenericArg::Const(value) = argument {
                        self.expr(value);
                    }
                }
            }
            ExprKind::Index { value, index } => {
                self.expr(value);
                self.expr(index);
            }
            ExprKind::Slice { value, high, low } => {
                self.expr(value);
                self.expr(high);
                self.expr(low);
            }
            ExprKind::Tuple(elements) | ExprKind::Array(elements) => self.exprs(elements),
            ExprKind::ArrayRepeat { value, length } => {
                self.expr(value);
                self.expr(length);
            }
            ExprKind::Struct { fields, .. } => {
                self.exprs(fields.iter().map(|field| &field.value));
            }
            ExprKind::Block(block) | ExprKind::Comb(block) => self.block(block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.expr(condition);
                self.block(then_branch);
                self.exprs(else_branch.as_deref());
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.exprs(&arm.guard);
                    self.expr(&arm.body);
                }
            }
        }
    }
}
