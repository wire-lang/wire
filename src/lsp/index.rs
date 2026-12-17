//! The declarations of a program and the names that refer to them, found
//! on the syntax tree with the scoping rules of the language, so that they
//! cover code that no instance elaborates. Items, imports and paths are
//! resolved through the `Resolver`.

use std::collections::{HashMap, HashSet};

use crate::ast::{
    self, Block, Expr, ExprKind, GenericArg, Item, ItemKind, Pattern, PatternKind, Stmt, StmtKind,
    Type, TypeKind, UseTree, UseTreeKind,
};
use crate::lexer::Symbol;
use crate::resolve::{FileId, ItemId, Program, Resolver, Target};
use crate::source::{SourceId, SourceMap, Span};
use crate::spool::TopRequest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Module,
    ExternModule,
    Pipeline,
    Function,
    Struct,
    Enum,
    Interface,
    Domain,
    Const,
    TypeAlias,
    Variant,
    Field,
    Input,
    Output,
    Inout,
    InterfacePort,
    TypeParam,
    ConstParam,
    DomainParam,
    Param,
    Let,
    Reg,
    Mem,
    Instance,
    LoopVariable,
    Binding,
    Package,
}

impl Kind {
    /// How hover names the kind.
    pub fn describe(self) -> &'static str {
        match self {
            Kind::Module => "module",
            Kind::ExternModule => "extern module",
            Kind::Pipeline => "pipeline",
            Kind::Function => "function",
            Kind::Struct => "struct",
            Kind::Enum => "enum",
            Kind::Interface => "interface",
            Kind::Domain => "domain",
            Kind::Const => "constant",
            Kind::TypeAlias => "type alias",
            Kind::Variant => "variant",
            Kind::Field => "field",
            Kind::Input => "input",
            Kind::Output => "output",
            Kind::Inout => "inout port",
            Kind::InterfacePort => "interface field",
            Kind::TypeParam => "type parameter",
            Kind::ConstParam => "const parameter",
            Kind::DomainParam => "domain parameter",
            Kind::Param => "parameter",
            Kind::Let => "let",
            Kind::Reg => "register",
            Kind::Mem => "memory",
            Kind::Instance => "instance",
            Kind::LoopVariable => "loop variable",
            Kind::Binding => "binding",
            Kind::Package => "package",
        }
    }

    /// Whether the kind names hardware or a comptime value whose type hover shows.
    pub fn has_value(self) -> bool {
        matches!(
            self,
            Kind::Input
                | Kind::Output
                | Kind::Inout
                | Kind::Let
                | Kind::Reg
                | Kind::Mem
                | Kind::Instance
                | Kind::Param
                | Kind::Binding
                | Kind::Field
                | Kind::InterfacePort
        )
    }
}

#[derive(Debug, Clone)]
pub struct Declaration {
    pub name: Symbol,
    pub kind: Kind,
    /// The span of its name, which identifies it.
    pub span: Span,
    pub docs: Option<Box<str>>,
    /// The declaration as written: a signature, or a name and its type.
    pub detail: String,
    /// Its type as written, if it has one.
    pub ty: Option<String>,
    /// The fields of a struct or variant, the variants of an enum, the
    /// ports of a module or interface, the parameters of a function or
    /// pipeline, by name.
    pub members: Vec<(Symbol, Span)>,
    /// For a name whose written type names a struct, enum or interface, or
    /// that a module instance is bound to: where that item is named.
    pub item: Option<Span>,
    /// For a name whose written type is an array: where the struct, enum or
    /// interface of its innermost element is named.
    pub element: Option<Span>,
}

/// What an instantiation or a call shows of its callee: its header on one
/// line, and the parameters that take an argument, each by its
/// declaration and its byte range in `label`.
#[derive(Debug, Clone)]
pub struct Signature {
    pub label: String,
    pub parameters: Vec<(Span, usize, usize)>,
}

/// A field read: `base.name`.
#[derive(Debug, Clone)]
pub struct Access {
    pub field: Span,
    pub name: Symbol,
    pub base: Base,
}

#[derive(Debug, Clone)]
pub enum Base {
    /// A name, by its declaration.
    Declaration(Span),
    /// Another field read, by its field's span.
    Field(Span),
    /// An element of an array value, read through any number of indices.
    Element(Box<Base>),
    Other,
}

/// A built-in name the index found: a method's, as in `x.trunc()`, or a type's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Method(&'static str),
    Type(&'static str),
}

/// The built-in methods, `next` and the fields of a domain, which are read
/// as fields.
pub const BUILTIN_METHODS: [&str; 21] = [
    "trunc",
    "sign_extend",
    "bits",
    "signed",
    "from_bits",
    "reinterpret",
    "to_index",
    "sat_add",
    "sat_sub",
    "sat_mul",
    "any",
    "all",
    "parity",
    "reverse",
    "read",
    "write",
    "len",
    "next",
    "has_reset",
    "async_reset",
    "in_reset",
];

/// The names in `BUILTIN_METHODS` that are read as fields, not called.
const BUILTIN_FIELDS: [&str; 4] = ["next", "has_reset", "async_reset", "in_reset"];

pub const BUILTIN_TYPES: [&str; 9] = [
    "bool", "u", "s", "Index", "uint", "int", "str", "clock", "reset",
];

/// What a one-word type names.
enum TypeName {
    Builtin(&'static str),
    Declared(Span),
}

/// A scope of local names.
#[derive(Debug, Clone)]
pub struct Scope {
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
    pub parent: Option<usize>,
    /// Each name, its declaration, and the offset from which it is visible.
    pub names: Vec<(Symbol, Span, u32)>,
}

#[derive(Debug, Default)]
pub struct Index {
    pub declarations: HashMap<Span, Declaration>,
    /// Each name and the declaration it refers to, by source, in order. A
    /// declaration's name refers to itself.
    occurrences: HashMap<SourceId, Vec<(Span, Span)>>,
    pub accesses: Vec<Access>,
    /// Each built-in method's or type's name, by source, in order.
    builtins: HashMap<SourceId, Vec<(Span, Builtin)>>,
    pub scopes: Vec<Scope>,
    /// The program file of each source.
    pub files: HashMap<SourceId, FileId>,
    /// The field each field written alone in a struct pattern, as `a` in
    /// `S { a }`, uses, by the span of the binding it declares.
    pub shorthands: HashMap<Span, Span>,
    /// The names at the root of an assignment's target.
    pub writes: HashSet<Span>,
    /// The name after `as` of each `use` with an alias, and the
    /// declaration of what it imports.
    pub aliases: Vec<(Span, Span)>,
    /// The signature of each module, extern module, function and pipeline,
    /// by its name's span.
    pub signatures: HashMap<Span, Signature>,
}

impl Index {
    /// The program's declarations and references.
    pub fn new(
        program: &Program,
        resolver: &Resolver,
        sources: &SourceMap,
        tops: &[&TopRequest],
    ) -> Self {
        let mut index = Index::default();
        for (number, file) in program.files.iter().enumerate() {
            index
                .files
                .insert(file.ast.span.source, FileId(number as u32));
        }
        for (number, file) in program.files.iter().enumerate() {
            let mut walker = Walker::new(&mut index, program, resolver, sources, number);
            for item in &file.ast.items {
                walker.declare_item(item);
            }
        }
        for (number, file) in program.files.iter().enumerate() {
            let mut walker = Walker::new(&mut index, program, resolver, sources, number);
            for item in &file.ast.items {
                walker.walk_item(item);
            }
        }
        if !program.files.is_empty() {
            let mut walker = Walker::new(&mut index, program, resolver, sources, 0);
            for top in tops {
                walker.walk_top(top);
            }
        }
        index.sort();
        index
    }

    fn sort(&mut self) {
        for list in self.occurrences.values_mut() {
            list.sort_by_key(|(at, _)| (at.start, at.end));
            list.dedup_by_key(|(at, _)| (at.start, at.end));
        }
        for list in self.builtins.values_mut() {
            list.sort_by_key(|(at, _)| (at.start, at.end));
            list.dedup_by_key(|(at, _)| (at.start, at.end));
        }
    }

    fn builtin(&mut self, at: Span, builtin: Builtin) {
        self.builtins
            .entry(at.source)
            .or_default()
            .push((at, builtin));
    }

    /// The built-in method or type whose name is at `offset`, and the name's span.
    pub fn builtin_at(&self, source: SourceId, offset: u32) -> Option<(Span, Builtin)> {
        let list = self.builtins.get(&source)?;
        let end = list.partition_point(|(at, _)| at.start <= offset);
        let &(at, builtin) = list[..end].last()?;
        (offset <= at.end).then_some((at, builtin))
    }

    /// Records that the name at `at` refers to `declaration`.
    pub fn refer(&mut self, at: Span, declaration: Span) {
        self.occurrences
            .entry(at.source)
            .or_default()
            .push((at, declaration));
    }

    /// Adds references found after `new`, keeping the order.
    pub fn refer_all(&mut self, references: Vec<(Span, Span)>) {
        for (at, declaration) in references {
            self.refer(at, declaration);
        }
        self.sort();
    }

    /// The name at `offset` in `source` and the declaration it refers to.
    pub fn at(&self, source: SourceId, offset: u32) -> Option<(Span, Span)> {
        let list = self.occurrences.get(&source)?;
        // Names do not overlap, so only the last one that starts at or
        // before `offset` can contain it.
        let end = list.partition_point(|(at, _)| at.start <= offset);
        let &(at, declaration) = list[..end].last()?;
        (offset <= at.end).then_some((at, declaration))
    }

    /// Each name and the declaration it refers to, in no order.
    pub fn occurrences(&self) -> impl Iterator<Item = (Span, Span)> + '_ {
        self.occurrences.values().flatten().copied()
    }

    /// Every name that refers to `declaration`, in source order.
    pub fn references(&self, declaration: Span) -> Vec<Span> {
        let mut found: Vec<Span> = self
            .occurrences
            .values()
            .flatten()
            .filter(|(_, to)| *to == declaration)
            .map(|(at, _)| *at)
            .chain(
                self.shorthands
                    .iter()
                    .filter(|(_, field)| **field == declaration)
                    .map(|(at, _)| *at),
            )
            .collect();
        found.sort_by_key(|at| (at.source.std_index(), at.source, at.start));
        found.dedup();
        found
    }

    /// The innermost scope of `source` around `offset`.
    pub fn scope_at(&self, source: SourceId, offset: u32) -> Option<usize> {
        self.scopes
            .iter()
            .enumerate()
            .filter(|(_, scope)| {
                scope.source == source && scope.start <= offset && offset <= scope.end
            })
            .min_by_key(|(_, scope)| scope.end - scope.start)
            .map(|(number, _)| number)
    }

    /// The local names visible at `offset` from scope `scope`, innermost first.
    pub fn visible(&self, mut scope: Option<usize>, offset: u32) -> Vec<(Symbol, Span)> {
        let mut names: Vec<(Symbol, Span)> = Vec::new();
        while let Some(current) = scope {
            let record = &self.scopes[current];
            for (name, declaration, from) in record.names.iter().rev() {
                if *from <= offset && names.iter().all(|(seen, _)| seen != name) {
                    names.push((name.clone(), *declaration));
                }
            }
            scope = record.parent;
        }
        names
    }

    /// The member `name` of the item named at `item`. A module whose
    /// single output is an interface has that interface's fields too,
    /// after its ports.
    pub fn member(&self, item: Span, name: &Symbol) -> Option<Span> {
        let declaration = self.declarations.get(&item)?;
        let own = declaration
            .members
            .iter()
            .find(|(member, _)| member == name)
            .map(|&(_, span)| span);
        own.or_else(|| self.member(self.single_interface(declaration)?, name))
    }

    /// Where the interface of `module`'s single output is named, if it has
    /// exactly one output and that is an interface.
    pub fn single_interface(&self, module: &Declaration) -> Option<Span> {
        if !matches!(module.kind, Kind::Module | Kind::ExternModule) {
            return None;
        }
        let mut outputs = module
            .members
            .iter()
            .filter_map(|(_, port)| self.declarations.get(port))
            .filter(|port| port.kind == Kind::Output);
        let (Some(output), None) = (outputs.next(), outputs.next()) else {
            return None;
        };
        let item = output.item?;
        (self.declarations.get(&item)?.kind == Kind::Interface).then_some(item)
    }
}

/// Walks one file of the program.
struct Walker<'i, 'p> {
    index: &'i mut Index,
    program: &'p Program,
    resolver: &'p Resolver,
    sources: &'p SourceMap,
    file: FileId,
    source: SourceId,
    /// The open scopes, innermost last.
    stack: Vec<usize>,
}

/// Where a block is: names declared in a block of a module body are
/// visible in all of it, those of other blocks from their declaration on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Unordered,
    Ordered,
}

/// How a pattern treats a single-segment path.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Binds {
    /// `let`: always binds.
    Always,
    /// A `match` arm: binds unless it names a constant.
    UnlessConstant,
    /// An alternative of `|`: never binds.
    Never,
}

impl<'i, 'p> Walker<'i, 'p> {
    fn new(
        index: &'i mut Index,
        program: &'p Program,
        resolver: &'p Resolver,
        sources: &'p SourceMap,
        file: usize,
    ) -> Self {
        let source = program.files[file].ast.span.source;
        Self {
            index,
            program,
            resolver,
            sources,
            file: FileId(file as u32),
            source,
            stack: Vec::new(),
        }
    }

    fn text(&self, span: Span) -> &'p str {
        let text = &self.sources.file(span.source).text;
        text.get(span.start as usize..span.end as usize)
            .unwrap_or_default()
    }

    /// The text from the last `keyword` before `name` to `end`.
    fn keyword_text(&self, item: Span, keyword: &str, end: u32) -> String {
        let before = self.text(Span::new(item.source, item.start, end));
        let start = before.rfind(keyword).unwrap_or(0);
        before[start..].trim_end().to_owned()
    }

    fn declare(&mut self, declaration: Declaration) {
        let span = declaration.span;
        self.index.refer(span, span);
        self.index.declarations.insert(span, declaration);
    }

    fn simple(&self, name: &ast::Ident, kind: Kind, detail: String) -> Declaration {
        Declaration {
            name: name.value.clone(),
            kind,
            span: name.span,
            docs: None,
            detail,
            ty: None,
            members: Vec::new(),
            item: None,
            element: None,
        }
    }

    // Declarations of items and their parts.

    fn declare_item(&mut self, item: &Item) {
        let header_start = match item.visibility {
            ast::Visibility::Public(span) => Some(span.start),
            ast::Visibility::Private => None,
        };
        let header = |walker: &Self, keyword: &str, name: &ast::Ident, end: u32| match header_start
        {
            Some(start) => walker
                .text(Span::new(item.span.source, start, end))
                .trim_end()
                .to_owned(),
            None => walker.keyword_text(
                Span::new(item.span.source, item.span.start, name.span.start),
                keyword,
                end,
            ),
        };
        let truncated = |text: String| -> String {
            let lines: Vec<&str> = text.lines().collect();
            match lines.len() > 20 {
                true => format!("{}\n...", lines[..20].join("\n")),
                false => text,
            }
        };

        let (name, kind, detail, members) = match &item.kind {
            ItemKind::Use(_) => return,
            ItemKind::Const(constant) => {
                let detail = header(self, "const", &constant.name, item.span.end);
                (&constant.name, Kind::Const, truncated(detail), Vec::new())
            }
            ItemKind::TypeAlias(alias) => {
                self.declare_generics(&alias.generics);
                let detail = header(self, "type", &alias.name, item.span.end);
                (&alias.name, Kind::TypeAlias, truncated(detail), Vec::new())
            }
            ItemKind::Domain(domain) => {
                let detail = header(self, "domain", &domain.name, item.span.end);
                (&domain.name, Kind::Domain, truncated(detail), Vec::new())
            }
            ItemKind::Struct(definition) => {
                self.declare_generics(&definition.generics);
                let members = self.declare_fields(&definition.fields);
                let detail = header(self, "struct", &definition.name, item.span.end);
                (&definition.name, Kind::Struct, truncated(detail), members)
            }
            ItemKind::Enum(definition) => {
                self.declare_generics(&definition.generics);
                let mut members = Vec::new();
                for variant in &definition.variants {
                    let fields = match &variant.fields {
                        ast::VariantFields::Struct(fields) => self.declare_fields(fields),
                        _ => Vec::new(),
                    };
                    let detail = self
                        .text(Span::new(
                            variant.span.source,
                            variant.name.span.start,
                            variant.span.end,
                        ))
                        .to_owned();
                    let mut declaration = self.simple(&variant.name, Kind::Variant, detail);
                    declaration.docs = variant.docs.clone();
                    declaration.members = fields;
                    members.push((variant.name.value.clone(), variant.name.span));
                    self.declare(declaration);
                }
                let detail = header(self, "enum", &definition.name, item.span.end);
                (&definition.name, Kind::Enum, truncated(detail), members)
            }
            ItemKind::Interface(definition) => {
                self.declare_generics(&definition.generics);
                let members = self.declare_ports(&definition.ports, Kind::InterfacePort);
                let detail = header(self, "interface", &definition.name, item.span.end);
                (
                    &definition.name,
                    Kind::Interface,
                    truncated(detail),
                    members,
                )
            }
            ItemKind::Module(module) => {
                let signature = &module.signature;
                self.sign_module("module", signature, false);
                self.declare_generics(&signature.generics);
                let mut members = self.declare_ports(&signature.inputs, Kind::Input);
                members.extend(self.declare_ports(&signature.outputs, Kind::Output));
                let detail = header(self, "module", &signature.name, module.body.span.start);
                (&signature.name, Kind::Module, detail, members)
            }
            ItemKind::ExternModule(signature) => {
                self.sign_module("extern module", signature, true);
                self.declare_generics(&signature.generics);
                let mut members = self.declare_ports(&signature.inputs, Kind::Input);
                members.extend(self.declare_ports(&signature.outputs, Kind::Output));
                let detail = header(self, "extern", &signature.name, item.span.end);
                (
                    &signature.name,
                    Kind::ExternModule,
                    truncated(detail),
                    members,
                )
            }
            ItemKind::Pipeline(pipeline) => {
                let mut signature = self.sign("pipeline", &pipeline.name, &pipeline.generics);
                self.sign_params(&mut signature, &pipeline.parameters);
                signature.push(" -> ");
                signature.push(&collapse(self.text(pipeline.return_type.span)));
                signature.push(" latency ");
                signature.push(&collapse(self.text(pipeline.latency.span)));
                if let Some(domain) = &pipeline.domain {
                    signature.push(&format!(" @{}", domain.value));
                }
                self.index.signatures.insert(pipeline.name.span, signature);
                self.declare_generics(&pipeline.generics);
                let members = self.declare_params(&pipeline.parameters);
                let detail = header(self, "pipeline", &pipeline.name, pipeline.body.span.start);
                (&pipeline.name, Kind::Pipeline, detail, members)
            }
            ItemKind::Function(function) => {
                let mut signature = self.sign("fn", &function.name, &function.generics);
                self.sign_params(&mut signature, &function.parameters);
                if let Some(ty) = &function.return_type {
                    signature.push(" -> ");
                    signature.push(&collapse(self.text(ty.span)));
                }
                self.index.signatures.insert(function.name.span, signature);
                self.declare_generics(&function.generics);
                let members = self.declare_params(&function.parameters);
                let detail = header(self, "fn", &function.name, function.body.span.start);
                (&function.name, Kind::Function, detail, members)
            }
        };
        let mut declaration = self.simple(name, kind, detail);
        declaration.docs = item.docs.clone();
        declaration.members = members;
        if let ItemKind::Const(constant) = &item.kind {
            declaration.ty = constant.ty.as_ref().map(|ty| self.text(ty.span).to_owned());
        }
        self.declare(declaration);
    }

    /// A signature's label up to its parameters: `module Name<const W: uint>`.
    fn sign(&self, keyword: &str, name: &ast::Ident, generics: &[ast::GenericParam]) -> Signature {
        let mut signature = Signature {
            label: format!("{keyword} {}", name.value),
            parameters: Vec::new(),
        };
        if !generics.is_empty() {
            let generics: Vec<String> = generics
                .iter()
                .map(|generic| collapse(self.text(generic.span)))
                .collect();
            signature.push(&format!("<{}>", generics.join(", ")));
        }
        signature
    }

    /// The parameters of a function or pipeline, in parentheses.
    fn sign_params(&self, signature: &mut Signature, params: &[ast::Param]) {
        signature.push("(");
        for (number, param) in params.iter().enumerate() {
            if number > 0 {
                signature.push(", ");
            }
            signature.parameter(param.name.span, &collapse(self.text(param.span)));
        }
        signature.push(")");
    }

    /// The signature of a module or an extern module, whose `clock` and
    /// `reset` inputs take no argument.
    fn sign_module(&mut self, keyword: &str, module: &ast::ModuleSignature, external: bool) {
        let mut signature = self.sign(keyword, &module.name, &module.generics);
        let port_text = |port: &ast::Port| {
            collapse(self.text(Span::new(
                port.span.source,
                port.name.span.start,
                port.span.end,
            )))
        };
        signature.push("(");
        for (number, port) in module.inputs.iter().enumerate() {
            if number > 0 {
                signature.push(", ");
            }
            match external && clock_or_reset(&port.ty.kind) {
                true => signature.push(&port_text(port)),
                false => signature.parameter(port.name.span, &port_text(port)),
            }
        }
        signature.push(") -> (");
        let outputs: Vec<String> = module.outputs.iter().map(port_text).collect();
        signature.push(&outputs.join(", "));
        signature.push(")");
        if let Some(domain) = &module.domain {
            signature.push(&format!(" @{}", domain.value));
        }
        self.index.signatures.insert(module.name.span, signature);
    }

    fn declare_fields(&mut self, fields: &[ast::FieldDecl]) -> Vec<(Symbol, Span)> {
        let mut members = Vec::new();
        for field in fields {
            let detail = self
                .text(Span::new(
                    field.span.source,
                    field.name.span.start,
                    field.span.end,
                ))
                .to_owned();
            let mut declaration = self.simple(&field.name, Kind::Field, detail);
            declaration.docs = field.docs.clone();
            declaration.ty = Some(self.text(field.ty.span).to_owned());
            members.push((field.name.value.clone(), field.name.span));
            self.declare(declaration);
        }
        members
    }

    fn declare_ports(&mut self, ports: &[ast::Port], default: Kind) -> Vec<(Symbol, Span)> {
        let mut members = Vec::new();
        for port in ports {
            let kind = match port.direction.as_ref().map(|direction| direction.value) {
                Some(ast::Direction::Inout) => Kind::Inout,
                Some(ast::Direction::In) if default != Kind::InterfacePort => Kind::Input,
                Some(ast::Direction::Out) if default != Kind::InterfacePort => Kind::Output,
                _ => default,
            };
            let detail = self
                .text(Span::new(
                    port.span.source,
                    port.name.span.start,
                    port.span.end,
                ))
                .to_owned();
            let mut declaration = self.simple(&port.name, kind, detail);
            declaration.docs = port.docs.clone();
            declaration.ty = Some(self.text(port.ty.span).to_owned());
            members.push((port.name.value.clone(), port.name.span));
            self.declare(declaration);
        }
        members
    }

    fn declare_params(&mut self, params: &[ast::Param]) -> Vec<(Symbol, Span)> {
        let mut members = Vec::new();
        for param in params {
            let detail = self.text(param.span).to_owned();
            let mut declaration = self.simple(&param.name, Kind::Param, detail);
            declaration.docs = param.docs.clone();
            declaration.ty = Some(self.text(param.ty.span).to_owned());
            members.push((param.name.value.clone(), param.name.span));
            self.declare(declaration);
        }
        members
    }

    fn declare_generics(&mut self, generics: &[ast::GenericParam]) {
        for generic in generics {
            let kind = match &generic.kind {
                ast::GenericParamKind::Type { .. } => Kind::TypeParam,
                ast::GenericParamKind::Const { .. } => Kind::ConstParam,
                ast::GenericParamKind::Domain { .. } => Kind::DomainParam,
            };
            let detail = self.text(generic.span).to_owned();
            let mut declaration = self.simple(generic.name(), kind, detail);
            declaration.docs = generic.docs.clone();
            if let ast::GenericParamKind::Const { ty, .. } = &generic.kind {
                declaration.ty = Some(self.text(ty.span).to_owned());
            }
            self.declare(declaration);
        }
    }

    // Scopes.

    fn open(&mut self, start: u32, end: u32) -> usize {
        let number = self.index.scopes.len();
        self.index.scopes.push(Scope {
            source: self.source,
            start,
            end,
            parent: self.stack.last().copied(),
            names: Vec::new(),
        });
        self.stack.push(number);
        number
    }

    fn close(&mut self) {
        self.stack.pop();
    }

    /// Makes `declaration` visible in the innermost scope from `from` on.
    fn bind(&mut self, name: &Symbol, declaration: Span, from: u32) {
        let scope = *self.stack.last().expect("a scope is open");
        self.index.scopes[scope]
            .names
            .push((name.clone(), declaration, from));
    }

    /// The declaration `name` refers to from where it is written: a local,
    /// then a name in the file's scope.
    fn lookup(&mut self, name: &ast::Ident) -> Option<Span> {
        for &scope in self.stack.iter().rev() {
            let found = self.index.scopes[scope]
                .names
                .iter()
                .filter(|(bound, _, from)| *bound == name.value && *from <= name.span.start)
                .max_by_key(|(_, _, from)| *from);
            if let Some(&(_, declaration, _)) = found {
                return Some(declaration);
            }
        }
        let target = self.resolver.find(self.file, &name.value)?;
        self.target_span(target, name)
    }

    /// Records what each segment of `segments`, a path that names a type
    /// or a variant, refers to, and returns what the path names.
    fn resolve_type_path(&mut self, segments: &[ast::Ident]) -> Option<Span> {
        let [name] = segments else {
            return self.resolve_path(segments);
        };
        match self.find_type(name)? {
            TypeName::Declared(declaration) => {
                self.index.refer(name.span, declaration);
                Some(declaration)
            }
            TypeName::Builtin(_) => None,
        }
    }

    /// Records what the one-word type `name` refers to.
    fn refer_type(&mut self, name: &ast::Ident) {
        match self.find_type(name) {
            Some(TypeName::Builtin(ty)) => self.index.builtin(name.span, Builtin::Type(ty)),
            Some(TypeName::Declared(declaration)) => self.index.refer(name.span, declaration),
            None => {}
        }
    }

    /// What the one-word type `name` names: a built-in type, a type
    /// parameter, or a type in the file's scope. Locals and other
    /// parameters are not types, so they do not hide one.
    fn find_type(&mut self, name: &ast::Ident) -> Option<TypeName> {
        if let Some(&ty) = BUILTIN_TYPES.iter().find(|&&ty| name.value.as_str() == ty) {
            return Some(TypeName::Builtin(ty));
        }
        for &scope in self.stack.iter().rev() {
            let found = self.index.scopes[scope]
                .names
                .iter()
                .filter(|(bound, _, from)| *bound == name.value && *from <= name.span.start)
                .max_by_key(|(_, _, from)| *from)
                .map(|&(_, declaration, _)| declaration);
            if let Some(declaration) = found
                && self.kind_of(declaration) == Some(Kind::TypeParam)
            {
                return Some(TypeName::Declared(declaration));
            }
        }
        let target = self.resolver.find(self.file, &name.value)?;
        self.target_span(target, name).map(TypeName::Declared)
    }

    /// Where `target` is declared. A package is declared at the start of its file.
    fn target_span(&mut self, target: Target, name: &ast::Ident) -> Option<Span> {
        match target {
            Target::Item(item) => Some(self.resolver.item(item).at.2),
            Target::Package(package) => {
                let file = self.resolver.package_file(package)?;
                let source = self.program.files[file.0 as usize].ast.span.source;
                let span = Span::new(source, 0, 0);
                if !self.index.declarations.contains_key(&span) {
                    let path = &self.program.files[file.0 as usize].package;
                    let path: Vec<&str> = path.iter().map(Symbol::as_str).collect();
                    let detail = match path.is_empty() {
                        true => "package root".to_owned(),
                        false => format!("package {}", path.join("::")),
                    };
                    self.index.declarations.insert(
                        span,
                        Declaration {
                            name: name.value.clone(),
                            kind: Kind::Package,
                            span,
                            docs: None,
                            detail,
                            ty: None,
                            members: Vec::new(),
                            item: None,
                            element: None,
                        },
                    );
                }
                Some(span)
            }
        }
    }

    /// Records what each segment of `path` refers to, and returns what the
    /// whole path names.
    fn resolve_path(&mut self, segments: &[ast::Ident]) -> Option<Span> {
        if let [name] = segments {
            let found = self.lookup(name);
            if let Some(declaration) = found {
                self.index.refer(name.span, declaration);
            }
            return found;
        }
        let resolved = self.resolver.resolve(self.file, segments).ok()??;
        let consumed = segments.len() - resolved.rest.len();
        for at in 0..consumed {
            let target = match at + 1 == consumed {
                true => resolved.target,
                false => match self.resolver.resolve(self.file, &segments[..=at]) {
                    Ok(Some(prefix)) => prefix.target,
                    _ => continue,
                },
            };
            if let Some(declaration) = self.target_span(target, &segments[at]) {
                self.index.refer(segments[at].span, declaration);
            }
        }
        let mut found = self.target_span(resolved.target, &segments[consumed - 1]);
        for segment in resolved.rest {
            found = found.and_then(|item| self.index.member(item, &segment.value));
            if let Some(member) = found {
                self.index.refer(segment.span, member);
            }
        }
        found
    }

    /// What a path names, without recording it.
    fn peek_path(&mut self, segments: &[ast::Ident]) -> Option<Span> {
        if let [name] = segments {
            return self.lookup(name);
        }
        let resolved = self.resolver.resolve(self.file, segments).ok()??;
        let consumed = segments.len() - resolved.rest.len();
        let mut found = self.target_span(resolved.target, &segments[consumed - 1]);
        for segment in resolved.rest {
            found = found.and_then(|item| self.index.member(item, &segment.value));
        }
        found
    }

    fn kind_of(&self, declaration: Span) -> Option<Kind> {
        self.index
            .declarations
            .get(&declaration)
            .map(|declaration| declaration.kind)
    }

    /// The struct, enum, interface or module a written type names.
    fn type_item(&mut self, ty: &Type) -> Option<Span> {
        let ty = match &ty.kind {
            TypeKind::Domain { ty, .. } => ty,
            _ => ty,
        };
        let TypeKind::Path { path, .. } = &ty.kind else {
            return None;
        };
        let found = match path.as_single() {
            Some(name) => match self.find_type(name)? {
                TypeName::Declared(declaration) => declaration,
                TypeName::Builtin(_) => return None,
            },
            None => self.peek_path(&path.segments)?,
        };
        match self.kind_of(found)? {
            Kind::Struct | Kind::Enum | Kind::Interface => Some(found),
            _ => None,
        }
    }

    // Items.

    fn walk_item(&mut self, item: &Item) {
        let generics: &[ast::GenericParam] = match &item.kind {
            ItemKind::TypeAlias(alias) => &alias.generics,
            ItemKind::Struct(definition) => &definition.generics,
            ItemKind::Enum(definition) => &definition.generics,
            ItemKind::Interface(definition) => &definition.generics,
            ItemKind::Module(module) => &module.signature.generics,
            ItemKind::ExternModule(signature) => &signature.generics,
            ItemKind::Pipeline(pipeline) => &pipeline.generics,
            ItemKind::Function(function) => &function.generics,
            ItemKind::Use(_) | ItemKind::Const(_) | ItemKind::Domain(_) => &[],
        };
        self.open(item.span.start, item.span.end);
        for generic in generics {
            self.bind(&generic.name().value, generic.name().span, item.span.start);
        }
        for generic in generics {
            match &generic.kind {
                ast::GenericParamKind::Type { default, .. } => {
                    if let Some(default) = default {
                        self.walk_type(default);
                    }
                }
                ast::GenericParamKind::Const { ty, default, .. } => {
                    self.walk_type(ty);
                    if let Some(default) = default {
                        self.walk_expr(default, Order::Ordered);
                    }
                }
                ast::GenericParamKind::Domain { .. } => {}
            }
        }
        self.walk_attributes(&item.attributes);

        match &item.kind {
            ItemKind::Use(tree) => self.walk_use(tree, &[]),
            ItemKind::Const(constant) => {
                if let Some(ty) = &constant.ty {
                    self.walk_type(ty);
                    self.set_item(constant.name.span, ty);
                }
                self.walk_expr(&constant.value, Order::Ordered);
            }
            ItemKind::TypeAlias(alias) => self.walk_type(&alias.ty),
            ItemKind::Domain(domain) => {
                for field in &domain.fields {
                    if let ast::DomainFieldKind::Property { value, .. } = &field.kind {
                        self.walk_expr(value, Order::Ordered);
                    }
                }
            }
            ItemKind::Struct(definition) => {
                for field in &definition.fields {
                    self.walk_type(&field.ty);
                    self.set_item(field.name.span, &field.ty);
                }
            }
            ItemKind::Enum(definition) => {
                if let Some(repr) = &definition.repr {
                    self.walk_type(repr);
                }
                for variant in &definition.variants {
                    match &variant.fields {
                        ast::VariantFields::Unit => {}
                        ast::VariantFields::Tuple(types) => {
                            for ty in types {
                                self.walk_type(ty);
                            }
                        }
                        ast::VariantFields::Struct(fields) => {
                            for field in fields {
                                self.walk_type(&field.ty);
                                self.set_item(field.name.span, &field.ty);
                            }
                        }
                    }
                    if let Some(discriminant) = &variant.discriminant {
                        self.walk_expr(discriminant, Order::Ordered);
                    }
                }
            }
            ItemKind::Interface(definition) => self.walk_ports(&definition.ports, false),
            ItemKind::Module(module) => {
                self.walk_signature(&module.signature, true);
                self.walk_block(&module.body, Order::Unordered, &[]);
            }
            ItemKind::ExternModule(signature) => self.walk_signature(signature, false),
            ItemKind::Pipeline(pipeline) => {
                for param in &pipeline.parameters {
                    self.walk_type(&param.ty);
                    self.set_item(param.name.span, &param.ty);
                }
                self.walk_type(&pipeline.return_type);
                self.walk_expr(&pipeline.latency, Order::Ordered);
                if let Some(domain) = &pipeline.domain {
                    self.walk_domain(domain);
                }
                let params: Vec<&ast::Ident> = pipeline
                    .parameters
                    .iter()
                    .map(|param| &param.name)
                    .collect();
                self.walk_block(&pipeline.body, Order::Ordered, &params);
            }
            ItemKind::Function(function) => {
                for param in &function.parameters {
                    self.walk_type(&param.ty);
                    self.set_item(param.name.span, &param.ty);
                }
                if let Some(ty) = &function.return_type {
                    self.walk_type(ty);
                }
                let params: Vec<&ast::Ident> = function
                    .parameters
                    .iter()
                    .map(|param| &param.name)
                    .collect();
                self.walk_block(&function.body, Order::Ordered, &params);
            }
        }
        self.close();
    }

    fn set_item(&mut self, declaration: Span, ty: &Type) {
        let item = self.type_item(ty);
        let element = self.element_item(ty);
        if let Some(declaration) = self.index.declarations.get_mut(&declaration) {
            declaration.item = item;
            declaration.element = element;
        }
    }

    /// The struct, enum or interface of the innermost element of a written
    /// array type.
    fn element_item(&mut self, ty: &Type) -> Option<Span> {
        let mut ty = match &ty.kind {
            TypeKind::Domain { ty, .. } => ty,
            _ => ty,
        };
        if !matches!(ty.kind, TypeKind::Array { .. }) {
            return None;
        }
        while let TypeKind::Array { element, .. } = &ty.kind {
            ty = element;
        }
        self.type_item(ty)
    }

    /// The ports of a module, which its body sees.
    fn walk_signature(&mut self, signature: &ast::ModuleSignature, body: bool) {
        self.walk_ports(&signature.inputs, body);
        self.walk_ports(&signature.outputs, body);
        if let Some(domain) = &signature.domain {
            self.walk_domain(domain);
        }
    }

    /// Walks the arguments of `attributes`. A bare name in `#[verilog]`
    /// names a Verilog attribute, not a declaration.
    fn walk_attributes(&mut self, attributes: &[ast::Attribute]) {
        for attribute in attributes {
            let verilog = attribute
                .path
                .as_single()
                .is_some_and(|name| name.value.as_str() == "verilog");
            for argument in attribute.arguments.iter().flatten() {
                if verilog && argument.name.is_none() {
                    continue;
                }
                self.walk_expr(&argument.value, Order::Ordered);
            }
        }
    }

    fn walk_ports(&mut self, ports: &[ast::Port], visible: bool) {
        for port in ports {
            self.walk_attributes(&port.attributes);
            self.walk_type(&port.ty);
            self.set_item(port.name.span, &port.ty);
            if visible {
                let from = self.index.scopes[*self.stack.last().unwrap()].start;
                self.bind(&port.name.value, port.name.span, from);
            }
        }
    }

    fn walk_domain(&mut self, domain: &ast::Ident) {
        if let Some(declaration) = self.lookup(domain) {
            self.index.refer(domain.span, declaration);
        }
    }

    fn walk_use(&mut self, tree: &UseTree, prefix: &[ast::Ident]) {
        match &tree.kind {
            UseTreeKind::Path { path, alias } => {
                let segments: Vec<ast::Ident> =
                    prefix.iter().chain(&path.segments).cloned().collect();
                self.resolve_use(&segments, prefix.len());
                if let (Some(alias), Some(last)) = (alias, segments.last())
                    && let Ok(Some(resolved)) = self.resolver.resolve(self.file, &segments)
                    && resolved.rest.is_empty()
                    && let Some(declaration) = self.target_span(resolved.target, last)
                {
                    self.index.refer(alias.span, declaration);
                    self.index.aliases.push((alias.span, declaration));
                }
            }
            UseTreeKind::Glob { prefix: path } => {
                let segments: Vec<ast::Ident> =
                    prefix.iter().chain(&path.segments).cloned().collect();
                self.resolve_use(&segments, prefix.len());
            }
            UseTreeKind::List {
                prefix: path,
                items,
            } => {
                let segments: Vec<ast::Ident> =
                    prefix.iter().chain(&path.segments).cloned().collect();
                self.resolve_use(&segments, prefix.len());
                for item in items {
                    self.walk_use(item, &segments);
                }
            }
        }
    }

    /// Records each segment of `segments` from `written` on.
    fn resolve_use(&mut self, segments: &[ast::Ident], written: usize) {
        for at in written..segments.len() {
            let Ok(Some(resolved)) = self.resolver.resolve(self.file, &segments[..=at]) else {
                return;
            };
            if !resolved.rest.is_empty() {
                return;
            }
            if let Some(declaration) = self.target_span(resolved.target, &segments[at]) {
                self.index.refer(segments[at].span, declaration);
            }
        }
    }

    /// Records what the names of a target's `top` refer to, as elaboration
    /// finds them: packages from the root and the item the last of them
    /// declares, whether `pub` or not, or for a lone name not declared in
    /// the root package, the one module of the spool with that name. A
    /// string with an escape sequence gives every part its span, so it
    /// records nothing.
    fn walk_top(&mut self, top: &TopRequest) {
        if top.spans.contains(&top.span) {
            return;
        }
        let Some((name, packages)) = top.path.split_last() else {
            return;
        };
        let mut package = self.resolver.package(&[]);
        for (number, segment) in packages.iter().enumerate() {
            let Some(child) = self.resolver.package(&packages[..=number]) else {
                return;
            };
            let ident = ast::Ident {
                value: segment.clone(),
                span: top.spans[number],
            };
            if let Some(declaration) = self.target_span(Target::Package(child), &ident) {
                self.index.refer(ident.span, declaration);
            }
            package = Some(child);
        }
        let item = match package.and_then(|package| self.resolver.declared(package, name)) {
            Some(item) => Some(item),
            None if packages.is_empty() => self.only_module(name),
            None => None,
        };
        if let (Some(item), Some(&at)) = (item, top.spans.last()) {
            self.index.refer(at, self.resolver.item(item).at.2);
        }
        self.walk_generic_arguments(&top.arguments);
    }

    /// The module of the spool named `name`, if one is: one that is no
    /// test, else a test module.
    fn only_module(&self, name: &Symbol) -> Option<ItemId> {
        let item = |id: ItemId| {
            let (file, index) = self.resolver.item(id).declared();
            &self.program.files[file.0 as usize].ast.items[index]
        };
        let named: Vec<ItemId> = self
            .resolver
            .spool_items()
            .filter(|(id, info)| {
                info.name == *name && matches!(item(*id).kind, ItemKind::Module(_))
            })
            .map(|(id, _)| id)
            .collect();
        let test = |id: &ItemId| {
            item(*id).attributes.iter().any(|attribute| {
                attribute
                    .path
                    .as_single()
                    .is_some_and(|path| path.value.as_str() == "test")
            })
        };
        let eligible: Vec<ItemId> = named.iter().copied().filter(|id| !test(id)).collect();
        match (eligible.as_slice(), named.as_slice()) {
            ([id], _) | ([], [id]) => Some(*id),
            _ => None,
        }
    }

    // Types.

    fn walk_type(&mut self, ty: &Type) {
        match &ty.kind {
            TypeKind::Path { path, arguments } => {
                match path.segments.as_slice() {
                    [name] => self.refer_type(name),
                    segments => {
                        self.resolve_path(segments);
                    }
                }
                self.walk_generic_arguments(arguments);
            }
            TypeKind::Array { element, length } => {
                self.walk_type(element);
                self.walk_expr(length, Order::Ordered);
            }
            TypeKind::Tuple(elements) => {
                for element in elements {
                    self.walk_type(element);
                }
            }
            TypeKind::Flip(inner) => self.walk_type(inner),
            TypeKind::Function { params, returns } => {
                for param in params {
                    self.walk_type(param);
                }
                if let Some(returns) = returns {
                    self.walk_type(returns);
                }
            }
            TypeKind::Domain { ty, domain } => {
                self.walk_type(ty);
                self.walk_domain(domain);
            }
        }
    }

    fn walk_generic_arguments(&mut self, arguments: &[GenericArg]) {
        for argument in arguments {
            match argument {
                // A bare name may be a type or a compile-time value.
                GenericArg::Type(Type {
                    kind: TypeKind::Path { path, arguments },
                    ..
                }) if arguments.is_empty() && path.as_single().is_some() => {
                    let name = path.as_single().expect("one segment");
                    match self.lookup(name) {
                        Some(declaration) => self.index.refer(name.span, declaration),
                        None => self.refer_type(name),
                    }
                }
                GenericArg::Type(ty) => self.walk_type(ty),
                GenericArg::Const(value) => self.walk_expr(value, Order::Ordered),
                GenericArg::Infer(_) => {}
            }
        }
    }

    // Blocks and statements.

    /// Walks `block` in a scope of its own, with `names` visible in all of it.
    fn walk_block(&mut self, block: &Block, order: Order, names: &[&ast::Ident]) {
        self.open(block.span.start, block.span.end);
        for name in names {
            self.bind(&name.value, name.span, block.span.start);
        }
        if order == Order::Unordered {
            for statement in &block.statements {
                self.declare_statement(statement, block.span.start);
            }
        }
        for statement in &block.statements {
            self.walk_statement(statement, order);
            if order == Order::Ordered {
                self.declare_statement(statement, statement.span.end);
            }
        }
        if let Some(tail) = &block.tail {
            self.walk_expr(tail, order);
        }
        self.close();
    }

    /// Declares the names `statement` declares, visible from `from`.
    fn declare_statement(&mut self, statement: &Stmt, from: u32) {
        let (name, kind, end) = match &statement.kind {
            StmtKind::Let { pattern, ty, value } => {
                let mut names = Vec::new();
                bindings(pattern, Binds::Always, &mut |name| names.push(name.clone()));
                let instance = value.as_ref().and_then(|value| self.instance_callee(value));
                let single = matches!(&pattern.kind, PatternKind::Path(_));
                for name in names {
                    let keyword = self.keyword_text(statement.span, "let", pattern.span.end);
                    let detail = match (ty, instance.is_some()) {
                        (Some(ty), _) => {
                            format!("{keyword}: {}", self.text(ty.span))
                        }
                        (None, true) => {
                            let ExprKind::Call { callee, .. } =
                                &value.as_ref().expect("an instance").kind
                            else {
                                unreachable!("an instance is a call")
                            };
                            format!("{keyword} = {}", self.text(callee.span))
                        }
                        (None, false) => keyword,
                    };
                    let kind = match instance {
                        Some(_) => Kind::Instance,
                        None => Kind::Let,
                    };
                    let mut declaration = self.simple(&name, kind, detail);
                    declaration.docs = statement.docs.clone();
                    if single {
                        declaration.ty = ty.as_ref().map(|ty| self.text(ty.span).to_owned());
                        declaration.item = match (instance, ty) {
                            (Some(module), _) => Some(module),
                            (None, Some(ty)) => self.type_item(ty),
                            (None, None) => None,
                        };
                        declaration.element = ty.as_ref().and_then(|ty| self.element_item(ty));
                    }
                    self.bind(&name.value, name.span, from);
                    self.declare(declaration);
                }
                return;
            }
            StmtKind::Reg { name, ty, init } => (name, Kind::Reg, Some((ty, init))),
            StmtKind::Mem { name, ty, init } => (name, Kind::Mem, Some((ty, init))),
            StmtKind::Const(constant) => (&constant.name, Kind::Const, None),
            _ => return,
        };
        let detail = match end {
            Some((ty, init)) => {
                let keyword = match kind {
                    Kind::Reg => "reg",
                    _ => "mem",
                };
                let written = self.keyword_text(statement.span, keyword, ty.span.end);
                match init.as_ref().map(|init| self.text(init.span)) {
                    Some(init) if init.len() <= 40 && !init.contains('\n') => {
                        format!("{written} = {init}")
                    }
                    _ => written,
                }
            }
            None => self.keyword_text(statement.span, "const", statement.span.end),
        };
        let written = match (&statement.kind, end) {
            (_, Some((ty, _))) => Some(ty),
            (StmtKind::Const(constant), None) => constant.ty.as_ref(),
            _ => None,
        };
        let mut declaration = self.simple(name, kind, detail);
        declaration.docs = statement.docs.clone();
        if let Some(ty) = written {
            declaration.ty = Some(self.text(ty.span).to_owned());
            declaration.item = self.type_item(ty);
            declaration.element = self.element_item(ty);
        }
        self.bind(&name.value, name.span, from);
        self.declare(declaration);
    }

    /// The module that `value` instantiates, if it is a call of one.
    fn instance_callee(&mut self, value: &Expr) -> Option<Span> {
        let ExprKind::Call { callee, .. } = &value.kind else {
            return None;
        };
        let callee = self.callee(callee)?;
        match self.kind_of(callee)? {
            Kind::Module | Kind::ExternModule => Some(callee),
            _ => None,
        }
    }

    /// Records the built-in method `callee` names, as in `x.trunc::<4>`.
    /// A field of that name that is only read is no method.
    fn called_method(&mut self, callee: &Expr) {
        let target = match &callee.kind {
            ExprKind::Generic { target, .. } => target,
            _ => callee,
        };
        if let ExprKind::Field { field, .. } = &target.kind
            && let ast::FieldName::Named(name) = &field.value
            && !BUILTIN_FIELDS.contains(&name.as_str())
            && let Some(&method) = BUILTIN_METHODS
                .iter()
                .find(|&&method| name.as_str() == method)
        {
            self.index.builtin(field.span, Builtin::Method(method));
        }
    }

    /// What a callee names: a path, possibly with generic arguments.
    fn callee(&mut self, callee: &Expr) -> Option<Span> {
        match &callee.kind {
            ExprKind::Path(path) => self.peek_path(&path.segments),
            ExprKind::Generic { target, .. } => self.callee(target),
            _ => None,
        }
    }

    fn walk_statement(&mut self, statement: &Stmt, order: Order) {
        self.walk_attributes(&statement.attributes);
        match &statement.kind {
            StmtKind::Empty | StmtKind::Stage => {}
            StmtKind::Let { pattern, ty, value } => {
                if let Some(ty) = ty {
                    self.walk_type(ty);
                }
                if let Some(value) = value {
                    self.walk_expr(value, Order::Ordered);
                }
                self.walk_pattern(pattern, Binds::Always);
            }
            StmtKind::Reg { ty, init, .. } | StmtKind::Mem { ty, init, .. } => {
                self.walk_type(ty);
                if let Some(init) = init {
                    self.walk_expr(init, Order::Ordered);
                }
            }
            StmtKind::Const(constant) => {
                if let Some(ty) = &constant.ty {
                    self.walk_type(ty);
                }
                self.walk_expr(&constant.value, Order::Ordered);
            }
            StmtKind::Assign { target, value } => {
                self.walk_expr(target, Order::Ordered);
                self.walk_expr(value, Order::Ordered);
                if let Some(name) = assigned(target) {
                    self.index.writes.insert(name.span);
                }
            }
            StmtKind::Connect { left, right } => {
                self.walk_expr(left, Order::Ordered);
                self.walk_expr(right, Order::Ordered);
            }
            StmtKind::For {
                variable,
                range,
                body,
            } => {
                self.walk_expr(&range.start, Order::Ordered);
                self.walk_expr(&range.end, Order::Ordered);
                let names: Vec<&ast::Ident> = variable.iter().collect();
                if let Some(variable) = variable {
                    let detail = self.keyword_text(statement.span, "for", range.end.span.end);
                    let declaration = self.simple(variable, Kind::LoopVariable, detail);
                    self.declare(declaration);
                }
                self.walk_block(body, order, &names);
            }
            StmtKind::Assertion { condition, .. } => self.walk_expr(condition, Order::Ordered),
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.walk_expr(value, Order::Ordered);
                }
            }
            StmtKind::Expr(expr) => self.walk_expr(expr, order),
        }
    }

    // Expressions.

    /// Walks `expr`. `order` is that of the blocks it opens when it is a
    /// statement of a module body, `Ordered` anywhere else.
    fn walk_expr(&mut self, expr: &Expr, order: Order) {
        match &expr.kind {
            ExprKind::Path(path) => {
                let found = self.resolve_path(&path.segments);
                if let (None, [_, .., last]) = (found, path.segments.as_slice())
                    && last.value.as_str() == "from_bits"
                {
                    self.index.builtin(last.span, Builtin::Method("from_bits"));
                }
            }
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::String(_) | ExprKind::Dontcare => {}
            ExprKind::Unary { operand, .. } => self.walk_expr(operand, Order::Ordered),
            ExprKind::Binary { left, right, .. } => {
                self.walk_expr(left, Order::Ordered);
                self.walk_expr(right, Order::Ordered);
            }
            ExprKind::Cast { value, ty } => {
                self.walk_expr(value, Order::Ordered);
                self.walk_type(ty);
            }
            ExprKind::Call { callee, arguments } => {
                self.walk_expr(callee, Order::Ordered);
                self.called_method(callee);
                let target = self.callee(callee);
                for argument in arguments {
                    if let Some(name) = &argument.name
                        && let Some(member) =
                            target.and_then(|target| self.index.member(target, &name.value))
                    {
                        self.index.refer(name.span, member);
                    }
                    self.walk_expr(&argument.value, Order::Ordered);
                }
            }
            ExprKind::Generic { target, arguments } => {
                self.walk_expr(target, Order::Ordered);
                self.walk_generic_arguments(arguments);
            }
            ExprKind::Field { value, field } => {
                self.walk_expr(value, Order::Ordered);
                if let ast::FieldName::Named(name) = &field.value {
                    if let Some(&field_name) = BUILTIN_FIELDS
                        .iter()
                        .find(|&&builtin| name.as_str() == builtin)
                    {
                        self.index.builtin(field.span, Builtin::Method(field_name));
                    }
                    let base = self.base(value);
                    self.index.accesses.push(Access {
                        field: field.span,
                        name: name.clone(),
                        base,
                    });
                }
            }
            ExprKind::Index { value, index } => {
                self.walk_expr(value, Order::Ordered);
                self.walk_expr(index, Order::Ordered);
            }
            ExprKind::Slice { value, high, low } => {
                self.walk_expr(value, Order::Ordered);
                self.walk_expr(high, Order::Ordered);
                self.walk_expr(low, Order::Ordered);
            }
            ExprKind::Parenthesized(inner) => self.walk_expr(inner, Order::Ordered),
            ExprKind::Tuple(elements) | ExprKind::Array(elements) => {
                for element in elements {
                    self.walk_expr(element, Order::Ordered);
                }
            }
            ExprKind::ArrayRepeat { value, length } => {
                self.walk_expr(value, Order::Ordered);
                self.walk_expr(length, Order::Ordered);
            }
            ExprKind::Struct { path, fields } => {
                let item = self.resolve_type_path(&path.segments);
                for field in fields {
                    if let Some(member) =
                        item.and_then(|item| self.index.member(item, &field.name.value))
                    {
                        self.index.refer(field.name.span, member);
                    }
                    self.walk_expr(&field.value, Order::Ordered);
                }
            }
            ExprKind::Block(block) => self.walk_block(block, order, &[]),
            ExprKind::Comb(block) => self.walk_block(block, Order::Ordered, &[]),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.walk_expr(condition, Order::Ordered);
                self.walk_block(then_branch, order, &[]);
                if let Some(otherwise) = else_branch {
                    self.walk_expr(otherwise, order);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee, Order::Ordered);
                for arm in arms {
                    self.open(arm.span.start, arm.span.end);
                    let mut names = Vec::new();
                    self.match_bindings(&arm.pattern, &mut names);
                    for name in &names {
                        let declaration = self.simple(name, Kind::Binding, name.value.to_string());
                        self.declare(declaration);
                        self.bind(&name.value, name.span, arm.span.start);
                    }
                    self.walk_pattern(&arm.pattern, Binds::UnlessConstant);
                    if let Some(guard) = &arm.guard {
                        self.walk_expr(guard, Order::Ordered);
                    }
                    self.walk_expr(&arm.body, order);
                    self.close();
                }
            }
        }
    }

    /// What the value of a field read is read from.
    fn base(&mut self, value: &Expr) -> Base {
        match &value.kind {
            ExprKind::Path(path) => match self.peek_path(&path.segments) {
                Some(declaration) => Base::Declaration(declaration),
                None => Base::Other,
            },
            ExprKind::Field { field, .. } => Base::Field(field.span),
            ExprKind::Index { value, .. } => match self.base(value) {
                Base::Other => Base::Other,
                inner => Base::Element(Box::new(inner)),
            },
            ExprKind::Parenthesized(inner) => self.base(inner),
            _ => Base::Other,
        }
    }

    // Patterns.

    /// The names a `match` arm's pattern binds: single-segment paths that
    /// name no constant, outside alternatives.
    fn match_bindings(&mut self, pattern: &Pattern, names: &mut Vec<ast::Ident>) {
        let mut candidates = Vec::new();
        bindings(pattern, Binds::UnlessConstant, &mut |name| {
            candidates.push(name.clone())
        });
        for name in candidates {
            let constant = self
                .lookup(&name)
                .and_then(|declaration| self.kind_of(declaration))
                .is_some_and(|kind| matches!(kind, Kind::Const | Kind::ConstParam));
            if !constant {
                names.push(name);
            }
        }
    }

    /// Records the paths and field names in `pattern` that refer to
    /// declarations. Bindings are declared before.
    fn walk_pattern(&mut self, pattern: &Pattern, binds: Binds) {
        match &pattern.kind {
            PatternKind::Path(path) => match (path.as_single(), binds) {
                (Some(_), Binds::Always) => {}
                (Some(name), Binds::UnlessConstant) => {
                    let found = self.lookup(name);
                    if let Some(declaration) = found
                        && self.kind_of(declaration) != Some(Kind::Binding)
                    {
                        self.index.refer(name.span, declaration);
                    }
                }
                _ => {
                    self.resolve_path(&path.segments);
                }
            },
            PatternKind::TupleStruct { path, elements } => {
                self.resolve_type_path(&path.segments);
                for element in elements {
                    self.walk_pattern(element, binds);
                }
            }
            PatternKind::Struct { path, fields, .. } => {
                let item = self.resolve_type_path(&path.segments);
                for field in fields {
                    match &field.pattern {
                        Some(inner) => {
                            if let Some(member) =
                                item.and_then(|item| self.index.member(item, &field.name.value))
                            {
                                self.index.refer(field.name.span, member);
                            }
                            self.walk_pattern(inner, binds);
                        }
                        None => {
                            let member =
                                item.and_then(|item| self.index.member(item, &field.name.value));
                            match (member, binds) {
                                (Some(member), Binds::Never) => {
                                    self.index.refer(field.name.span, member)
                                }
                                (Some(member), _) => {
                                    self.index.shorthands.insert(field.name.span, member);
                                }
                                (None, _) => {}
                            }
                        }
                    }
                }
            }
            PatternKind::Tuple(elements) => {
                for element in elements {
                    self.walk_pattern(element, binds);
                }
            }
            PatternKind::Or(alternatives) => {
                for alternative in alternatives {
                    self.walk_pattern(alternative, Binds::Never);
                }
            }
            PatternKind::Wildcard
            | PatternKind::Int { .. }
            | PatternKind::BitPattern(_)
            | PatternKind::Bool(_)
            | PatternKind::String(_)
            | PatternKind::Range { .. } => {}
        }
    }
}

/// Calls `found` with each name `pattern` may bind: single-segment paths and
/// shorthand struct fields, outside alternatives unless `binds` is `Always`.
fn bindings(pattern: &Pattern, binds: Binds, found: &mut dyn FnMut(&ast::Ident)) {
    match &pattern.kind {
        PatternKind::Path(path) => {
            if let Some(name) = path.as_single()
                && binds != Binds::Never
            {
                found(name);
            }
        }
        PatternKind::TupleStruct { elements, .. } | PatternKind::Tuple(elements) => {
            for element in elements {
                bindings(element, binds, found);
            }
        }
        PatternKind::Struct { fields, .. } => {
            for field in fields {
                match &field.pattern {
                    Some(inner) => bindings(inner, binds, found),
                    None if binds != Binds::Never => found(&field.name),
                    None => {}
                }
            }
        }
        PatternKind::Or(alternatives) => {
            if binds == Binds::Always {
                for alternative in alternatives {
                    bindings(alternative, binds, found);
                }
            }
        }
        PatternKind::Wildcard
        | PatternKind::Int { .. }
        | PatternKind::BitPattern(_)
        | PatternKind::Bool(_)
        | PatternKind::String(_)
        | PatternKind::Range { .. } => {}
    }
}

impl Signature {
    fn push(&mut self, text: &str) {
        self.label.push_str(text);
    }

    fn parameter(&mut self, declaration: Span, text: &str) {
        let start = self.label.len();
        self.label.push_str(text);
        self.parameters.push((declaration, start, self.label.len()));
    }
}

/// `text` with every run of whitespace a single space.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a port's type is `clock` or `reset`, with or without a domain.
pub fn clock_or_reset(ty: &TypeKind) -> bool {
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

/// The name at the root of an assignment's target: `x` in `x.f[i] = ...`.
pub fn assigned(target: &Expr) -> Option<&ast::Ident> {
    match &target.kind {
        ExprKind::Path(path) => path.as_single(),
        ExprKind::Field { value, .. }
        | ExprKind::Index { value, .. }
        | ExprKind::Slice { value, .. } => assigned(value),
        ExprKind::Parenthesized(inner) => assigned(inner),
        _ => None,
    }
}
