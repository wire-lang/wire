//! Finds a declared name that is reserved anywhere in an item, on the syntax
//! tree, so declarations that elaboration never reaches are checked too.

use crate::ast::{
    Block, DomainFieldKind, Expr, ExprKind, GenericArg, GenericParam, GenericParamKind, Ident,
    Item, ItemKind, LoopRange, ModuleSignature, Param, Pattern, PatternKind, Port, StmtKind, Type,
    TypeKind, VariantFields,
};
use crate::spool::RESERVED_NAMES;

/// The first name `item` declares that is a reserved name, in source order.
/// An item's own name and the names of imports are checked where they are
/// declared in the package.
pub(super) fn reserved_declaration(item: &Item) -> Option<&Ident> {
    match &item.kind {
        ItemKind::Use(_) => None,
        ItemKind::Const(item) => item.ty.as_ref().and_then(ty).or_else(|| expr(&item.value)),
        ItemKind::TypeAlias(alias) => generics(&alias.generics).or_else(|| ty(&alias.ty)),
        ItemKind::Domain(domain) => domain.fields.iter().find_map(|field| match &field.kind {
            DomainFieldKind::Clock { signal } | DomainFieldKind::Reset { signal, .. } => {
                reserved(signal)
            }
            DomainFieldKind::Property { value, .. } => expr(value),
        }),
        ItemKind::Struct(item) => generics(&item.generics).or_else(|| {
            item.fields
                .iter()
                .find_map(|field| reserved(&field.name).or_else(|| ty(&field.ty)))
        }),
        ItemKind::Enum(item) => generics(&item.generics)
            .or_else(|| item.repr.as_ref().and_then(ty))
            .or_else(|| {
                item.variants.iter().find_map(|variant| {
                    reserved(&variant.name)
                        .or_else(|| match &variant.fields {
                            VariantFields::Unit => None,
                            VariantFields::Tuple(types) => types.iter().find_map(ty),
                            VariantFields::Struct(fields) => fields
                                .iter()
                                .find_map(|field| reserved(&field.name).or_else(|| ty(&field.ty))),
                        })
                        .or_else(|| variant.discriminant.as_ref().and_then(expr))
                })
            }),
        ItemKind::Interface(item) => generics(&item.generics).or_else(|| ports(&item.ports)),
        ItemKind::Module(module) => signature(&module.signature).or_else(|| block(&module.body)),
        ItemKind::ExternModule(extern_module) => signature(extern_module),
        ItemKind::Pipeline(pipeline) => generics(&pipeline.generics)
            .or_else(|| params(&pipeline.parameters))
            .or_else(|| ty(&pipeline.return_type))
            .or_else(|| expr(&pipeline.latency))
            .or_else(|| block(&pipeline.body)),
        ItemKind::Function(function) => generics(&function.generics)
            .or_else(|| params(&function.parameters))
            .or_else(|| function.return_type.as_ref().and_then(ty))
            .or_else(|| block(&function.body)),
    }
}

fn reserved(name: &Ident) -> Option<&Ident> {
    RESERVED_NAMES
        .contains(&name.value.as_str())
        .then_some(name)
}

fn generics(generics: &[GenericParam]) -> Option<&Ident> {
    generics.iter().find_map(|generic| match &generic.kind {
        GenericParamKind::Type { name, default } => {
            reserved(name).or_else(|| default.as_ref().and_then(ty))
        }
        GenericParamKind::Const {
            name,
            ty: bound,
            default,
        } => reserved(name)
            .or_else(|| ty(bound))
            .or_else(|| default.as_ref().and_then(expr)),
        GenericParamKind::Domain { name } => reserved(name),
    })
}

fn signature(signature: &ModuleSignature) -> Option<&Ident> {
    generics(&signature.generics)
        .or_else(|| ports(&signature.inputs))
        .or_else(|| ports(&signature.outputs))
}

fn ports(ports: &[Port]) -> Option<&Ident> {
    ports
        .iter()
        .find_map(|port| reserved(&port.name).or_else(|| ty(&port.ty)))
}

fn params(params: &[Param]) -> Option<&Ident> {
    params
        .iter()
        .find_map(|param| reserved(&param.name).or_else(|| ty(&param.ty)))
}

fn ty(ty: &Type) -> Option<&Ident> {
    match &ty.kind {
        TypeKind::Path { arguments, .. } => generic_arguments(arguments),
        TypeKind::Array { element, length } => self::ty(element).or_else(|| expr(length)),
        TypeKind::Tuple(types) => types.iter().find_map(self::ty),
        TypeKind::Flip(inner) | TypeKind::Domain { ty: inner, .. } => self::ty(inner),
        TypeKind::Function { params, returns } => params
            .iter()
            .find_map(self::ty)
            .or_else(|| returns.as_deref().and_then(self::ty)),
    }
}

fn generic_arguments(arguments: &[GenericArg]) -> Option<&Ident> {
    arguments.iter().find_map(|argument| match argument {
        GenericArg::Type(argument) => ty(argument),
        GenericArg::Const(argument) => expr(argument),
        GenericArg::Infer(_) => None,
    })
}

fn block(block: &Block) -> Option<&Ident> {
    block
        .statements
        .iter()
        .find_map(|statement| match &statement.kind {
            StmtKind::Empty | StmtKind::Stage => None,
            StmtKind::Let {
                pattern: bound,
                ty: written,
                value,
            } => pattern(bound)
                .or_else(|| written.as_ref().and_then(ty))
                .or_else(|| value.as_ref().and_then(expr)),
            StmtKind::Reg {
                name,
                ty: written,
                init,
            }
            | StmtKind::Mem {
                name,
                ty: written,
                init,
            } => reserved(name)
                .or_else(|| ty(written))
                .or_else(|| init.as_ref().and_then(expr)),
            StmtKind::Const(item) => reserved(&item.name)
                .or_else(|| item.ty.as_ref().and_then(ty))
                .or_else(|| expr(&item.value)),
            StmtKind::Assign {
                target: left,
                value: right,
            }
            | StmtKind::Connect { left, right } => expr(left).or_else(|| expr(right)),
            StmtKind::For {
                variable,
                range: LoopRange { start, end, .. },
                body,
            } => variable
                .as_ref()
                .and_then(reserved)
                .or_else(|| expr(start))
                .or_else(|| expr(end))
                .or_else(|| self::block(body)),
            StmtKind::Assertion { condition, .. } => expr(condition),
            StmtKind::Return(value) => value.as_ref().and_then(expr),
            StmtKind::Expr(value) => expr(value),
        })
        .or_else(|| block.tail.as_deref().and_then(expr))
}

fn expr(expr: &Expr) -> Option<&Ident> {
    match &expr.kind {
        ExprKind::Path(_)
        | ExprKind::Int(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::Dontcare => None,
        ExprKind::Unary { operand, .. } => self::expr(operand),
        ExprKind::Binary { left, right, .. } => self::expr(left).or_else(|| self::expr(right)),
        ExprKind::Cast { value, ty: target } => self::expr(value).or_else(|| ty(target)),
        ExprKind::Call { callee, arguments } => self::expr(callee).or_else(|| {
            arguments
                .iter()
                .find_map(|argument| self::expr(&argument.value))
        }),
        ExprKind::Generic { target, arguments } => {
            self::expr(target).or_else(|| generic_arguments(arguments))
        }
        ExprKind::Field { value, .. } | ExprKind::Parenthesized(value) => self::expr(value),
        ExprKind::Index { value, index } => self::expr(value).or_else(|| self::expr(index)),
        ExprKind::Slice { value, high, low } => self::expr(value)
            .or_else(|| self::expr(high))
            .or_else(|| self::expr(low)),
        ExprKind::Tuple(elements) | ExprKind::Array(elements) => {
            elements.iter().find_map(self::expr)
        }
        ExprKind::ArrayRepeat { value, length } => self::expr(value).or_else(|| self::expr(length)),
        ExprKind::Struct { fields, .. } => fields.iter().find_map(|field| self::expr(&field.value)),
        ExprKind::Block(body) | ExprKind::Comb(body) => block(body),
        ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => self::expr(condition)
            .or_else(|| block(then_branch))
            .or_else(|| else_branch.as_deref().and_then(self::expr)),
        ExprKind::Match { scrutinee, arms } => self::expr(scrutinee).or_else(|| {
            arms.iter().find_map(|arm| {
                pattern(&arm.pattern)
                    .or_else(|| arm.guard.as_ref().and_then(self::expr))
                    .or_else(|| self::expr(&arm.body))
            })
        }),
    }
}

/// A name the pattern binds. A single name may also name a constant or a
/// variant, which is then a reserved declaration of its own.
fn pattern(pattern: &Pattern) -> Option<&Ident> {
    match &pattern.kind {
        PatternKind::Path(path) => path.as_single().and_then(reserved),
        PatternKind::Wildcard
        | PatternKind::Int { .. }
        | PatternKind::BitPattern(_)
        | PatternKind::Bool(_)
        | PatternKind::String(_)
        | PatternKind::Range { .. } => None,
        PatternKind::Tuple(elements)
        | PatternKind::Or(elements)
        | PatternKind::TupleStruct { elements, .. } => elements.iter().find_map(self::pattern),
        PatternKind::Struct { fields, .. } => {
            fields.iter().find_map(|field| match &field.pattern {
                Some(inner) => self::pattern(inner),
                None => reserved(&field.name),
            })
        }
    }
}
