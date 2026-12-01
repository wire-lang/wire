//! The package tree, `use` resolution and item lookup.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use crate::ast::{self, Ident, ItemKind, UseTree, UseTreeKind, Visibility};
use crate::elab::{
    ElabError, ElabErrorKind, ImportProblem, check_built_in, duplicate, error, unsupported,
};
use crate::lexer::Symbol;
use crate::source::Span;

/// The parsed files of a spool.
pub struct Program {
    /// The root package's file first, if there is one.
    pub files: Vec<ProgramFile>,
}

pub struct ProgramFile {
    /// The package's path from the root package: empty for the root package.
    pub package: Vec<Symbol>,
    pub ast: ast::SourceFile,
    /// The directory paths in the file are relative to.
    pub directory: PathBuf,
}

/// An index into `Program::files`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PackageId(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ItemId(u32);

/// What a name or path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    Item(ItemId),
    Package(PackageId),
}

/// An item of the program, or one the compiler provides.
#[derive(Debug, Clone)]
pub struct ItemInfo {
    /// The item's path from the root package, which no other item has:
    /// `Name` in the root package, `a::b::Name` in package `a::b`.
    pub key: Symbol,
    pub name: Symbol,
    /// Where the item is declared, or `None` for one the compiler provides.
    pub at: Option<(FileId, usize, Span)>,
    pub public: bool,
}

impl ItemInfo {
    /// The file and the index of its item, for one declared in the program.
    pub fn declared(&self) -> Option<(FileId, usize)> {
        self.at.map(|(file, index, _)| (file, index))
    }
}

/// The items the compiler provides, in the package `std`.
const BUILT_IN: [&str; 1] = ["Sys"];

/// The names every file imports from `std`.
const PRELUDE: [&str; 1] = ["Sys"];

const ROOT: PackageId = PackageId(0);
const STD: PackageId = PackageId(1);

struct Package {
    path: Vec<Symbol>,
    file: Option<FileId>,
    children: BTreeMap<Symbol, PackageId>,
    items: HashMap<Symbol, ItemId>,
    /// The names its file binds with `use p;` and `use p as n;`.
    imports: HashMap<Symbol, Import>,
    globs: Vec<Glob>,
}

struct Import {
    path: Vec<Ident>,
    /// The name it binds, as written.
    name: Ident,
    public: bool,
    /// What it names, once resolved.
    target: Option<Target>,
}

struct Glob {
    prefix: Vec<Ident>,
    span: Span,
    public: bool,
    /// The package it imports from, once resolved.
    package: Option<PackageId>,
}

/// What one pass over the pending imports did.
struct Pass {
    progress: bool,
    pending: bool,
    /// The first import that failed.
    failure: Option<ElabError>,
}

/// What looking up a name finds.
enum Lookup {
    Found(Target),
    /// Two glob imports, at these spans, provide different items.
    Ambiguous(Span, Span),
    /// An item that is not visible where it is named.
    Private(ItemId),
    Missing,
    /// It depends on an import not resolved yet.
    Blocked,
    /// A name in `std` that the standard library will provide.
    Std,
}

/// A path's target, and the segments after it, which name a variant or
/// a function of the item it names.
pub struct Resolved<'p> {
    pub target: Target,
    pub rest: &'p [Ident],
}

/// The packages of a program, its items, and each file's scope.
pub struct Resolver {
    packages: Vec<Package>,
    items: Vec<ItemInfo>,
    /// The package of each file.
    files: Vec<PackageId>,
    keys: HashMap<Symbol, ItemId>,
    /// Whether glob imports not resolved yet provide no names, rather than
    /// block the lookups that search them.
    settled: Cell<bool>,
}

impl Resolver {
    /// Builds the package tree and resolves every `use`.
    pub fn new(program: &Program) -> Result<Self, ElabError> {
        let mut resolver = Self {
            packages: Vec::new(),
            items: Vec::new(),
            files: Vec::new(),
            keys: HashMap::new(),
            settled: Cell::new(false),
        };
        resolver.add_package(Vec::new());
        let std = resolver.add_package(vec![Symbol::from("std")]);
        for name in BUILT_IN {
            let id = ItemId(resolver.items.len() as u32);
            resolver.items.push(ItemInfo {
                key: Symbol::from(name),
                name: Symbol::from(name),
                at: None,
                public: true,
            });
            resolver.packages[std.0 as usize]
                .items
                .insert(Symbol::from(name), id);
            resolver.keys.insert(Symbol::from(name), id);
        }

        for (index, file) in program.files.iter().enumerate() {
            let id = FileId(index as u32);
            let package = resolver.package_at(&file.package);
            resolver.packages[package.0 as usize].file = Some(id);
            resolver.files.push(package);
            resolver.declare_items(id, package, &file.ast)?;
        }
        resolver.check_packages_against_items(program)?;
        for (index, file) in program.files.iter().enumerate() {
            let package = resolver.files[index];
            for item in &file.ast.items {
                if let ItemKind::Use(tree) = &item.kind {
                    let public = matches!(item.visibility, Visibility::Public(_));
                    resolver.declare_imports(package, tree, &mut Vec::new(), public)?;
                }
            }
        }
        resolver.resolve_imports()?;
        resolver.check_imports_against_packages(program)?;
        Ok(resolver)
    }

    pub fn item(&self, id: ItemId) -> &ItemInfo {
        &self.items[id.0 as usize]
    }

    /// The items declared in the program, in file order and then in declaration order.
    pub fn declared_items(&self) -> impl Iterator<Item = (ItemId, &ItemInfo)> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.at.is_some())
            .map(|(index, item)| (ItemId(index as u32), item))
    }

    /// What `name` names in the scope of `file`: one of its items or
    /// imports, a glob import, a package of the root package, or the
    /// prelude. `None` if nothing.
    pub fn lookup(&self, file: FileId, name: &Ident) -> Result<Option<Target>, ElabError> {
        match self.scope_lookup(self.files[file.0 as usize], &name.value) {
            Lookup::Found(target) => Ok(Some(target)),
            Lookup::Missing => Ok(None),
            lookup => Err(self.lookup_error(lookup, name)),
        }
    }

    /// `lookup` without its errors: `None` where looking `name` up fails.
    pub fn find(&self, file: FileId, name: &Symbol) -> Option<Target> {
        match self.scope_lookup(self.files[file.0 as usize], name) {
            Lookup::Found(target) => Some(target),
            _ => None,
        }
    }

    /// The key the resolver holds for the item `key`.
    pub fn key(&self, key: &Symbol) -> Option<&Symbol> {
        self.keys.get(key).map(|&item| &self.item(item).key)
    }

    /// The file that declares the item `key`, or `None` for one the compiler provides.
    pub fn file_of_key(&self, key: &Symbol) -> Option<FileId> {
        let item = *self.keys.get(key)?;
        self.file_of(item)
    }

    /// The item or package `path` names from `file`, and the segments after
    /// the item. A path that starts with neither `root`, `std` nor a name
    /// in the scope is `None`.
    pub fn resolve<'p>(
        &self,
        file: FileId,
        path: &'p [Ident],
    ) -> Result<Option<Resolved<'p>>, ElabError> {
        match self.walk(self.files[file.0 as usize], path) {
            Ok(Some(resolved)) => Ok(Some(resolved)),
            Ok(None) => Ok(None),
            Err((lookup, at)) => Err(self.lookup_error(lookup, &path[at])),
        }
    }

    /// Where `name` is bound in `file` by an item or by `use p;` or
    /// `use p as n;`: `Some(None)` for the name of a built-in item.
    pub fn file_name(&self, file: FileId, name: &Symbol) -> Option<Option<Span>> {
        let scope = &self.packages[self.files[file.0 as usize].0 as usize];
        if let Some(&item) = scope.items.get(name) {
            return Some(Some(self.span(item)));
        }
        if let Some(import) = scope.imports.get(name) {
            return Some(Some(import.name.span));
        }
        BUILT_IN.contains(&name.as_str()).then_some(None)
    }

    /// The file `item` is declared in, or `None` for one the compiler provides.
    pub fn file_of(&self, item: ItemId) -> Option<FileId> {
        self.item(item).at.map(|(file, _, _)| file)
    }

    /// The package `segments` names from the root, if there is one.
    pub fn package(&self, segments: &[Symbol]) -> Option<PackageId> {
        let mut package = ROOT;
        for segment in segments {
            package = *self.packages[package.0 as usize].children.get(segment)?;
        }
        Some(package)
    }

    /// The item `name` declared in `package`, whether visible or not.
    pub fn declared(&self, package: PackageId, name: &Symbol) -> Option<ItemId> {
        self.packages[package.0 as usize].items.get(name).copied()
    }

    fn add_package(&mut self, path: Vec<Symbol>) -> PackageId {
        let id = PackageId(self.packages.len() as u32);
        self.packages.push(Package {
            path,
            file: None,
            children: BTreeMap::new(),
            items: HashMap::new(),
            imports: HashMap::new(),
            globs: Vec::new(),
        });
        id
    }

    /// The package at `path` from the root, created with its parents if missing.
    fn package_at(&mut self, path: &[Symbol]) -> PackageId {
        let mut package = ROOT;
        for (depth, segment) in path.iter().enumerate() {
            package = match self.packages[package.0 as usize].children.get(segment) {
                Some(&child) => child,
                None => {
                    let child = self.add_package(path[..=depth].to_vec());
                    self.packages[package.0 as usize]
                        .children
                        .insert(segment.clone(), child);
                    child
                }
            };
        }
        package
    }

    fn declare_items(
        &mut self,
        file: FileId,
        package: PackageId,
        ast: &ast::SourceFile,
    ) -> Result<(), ElabError> {
        let path = self.packages[package.0 as usize].path.clone();
        for (index, item) in ast.items.iter().enumerate() {
            let Some(name) = item_name(&item.kind) else {
                continue;
            };
            check_built_in(name)?;
            if BUILT_IN.contains(&name.value.as_str()) {
                return Err(built_in(name));
            }
            let declared = &self.packages[package.0 as usize].items;
            if let Some(&first) = declared.get(&name.value) {
                return Err(duplicate(&name.value, self.span(first), name.span));
            }
            let key = path
                .iter()
                .chain(std::iter::once(&name.value))
                .map(Symbol::as_str)
                .collect::<Vec<_>>()
                .join("::");
            let id = ItemId(self.items.len() as u32);
            self.items.push(ItemInfo {
                key: Symbol::from(key.as_str()),
                name: name.value.clone(),
                at: Some((file, index, name.span)),
                public: matches!(item.visibility, Visibility::Public(_)),
            });
            self.packages[package.0 as usize]
                .items
                .insert(name.value.clone(), id);
            self.keys.insert(self.items[id.0 as usize].key.clone(), id);
        }
        Ok(())
    }

    /// `DuplicateName` for an item with the path of a package.
    fn check_packages_against_items(&self, program: &Program) -> Result<(), ElabError> {
        for package in &self.packages {
            for (name, &child) in &package.children {
                let Some(&item) = package.items.get(name) else {
                    continue;
                };
                let child = &self.packages[child.0 as usize];
                let kind = ElabErrorKind::DuplicateName(name.clone());
                let mut duplicate = error(kind, self.span(item));
                if let Some(file) = child.file {
                    let source = program.files[file.0 as usize].ast.span;
                    let label = format!("the package `{}` is this file", child.path_text());
                    duplicate = duplicate.with_label(Span::new(source.source, 0, 0), label);
                }
                return Err(duplicate);
            }
        }
        Ok(())
    }

    /// `DuplicateName` for an import with the path of a package, unless it
    /// names that package.
    fn check_imports_against_packages(&self, program: &Program) -> Result<(), ElabError> {
        for package in &self.packages {
            let mut imports: Vec<&Import> = package.imports.values().collect();
            imports.sort_by_key(|import| import.name.span.start);
            for import in imports {
                let Some(&child) = package.children.get(&import.name.value) else {
                    continue;
                };
                if import.target == Some(Target::Package(child)) {
                    continue;
                }
                let child = &self.packages[child.0 as usize];
                let kind = ElabErrorKind::DuplicateName(import.name.value.clone());
                let mut duplicate = error(kind, import.name.span);
                if let Some(file) = child.file {
                    let source = program.files[file.0 as usize].ast.span;
                    let label = format!("the package `{}` is this file", child.path_text());
                    duplicate = duplicate.with_label(Span::new(source.source, 0, 0), label);
                }
                return Err(duplicate);
            }
        }
        Ok(())
    }

    /// Records the imports of `tree`, whose path continues `prefix`.
    fn declare_imports(
        &mut self,
        package: PackageId,
        tree: &UseTree,
        prefix: &mut Vec<Ident>,
        public: bool,
    ) -> Result<(), ElabError> {
        match &tree.kind {
            UseTreeKind::Path { path, alias } => {
                let mut full = prefix.clone();
                full.extend(path.segments.iter().cloned());
                let name = alias
                    .clone()
                    .unwrap_or_else(|| full.last().expect("a path has a segment").clone());
                check_built_in(&name)?;
                let scope = &self.packages[package.0 as usize];
                let first = match (scope.items.get(&name.value), scope.imports.get(&name.value)) {
                    (Some(&item), _) => Some(self.span(item)),
                    (None, Some(import)) => Some(import.name.span),
                    (None, None) => None,
                };
                if let Some(first) = first {
                    return Err(duplicate(&name.value, first, name.span));
                }
                let import = Import {
                    path: full,
                    name: name.clone(),
                    public,
                    target: None,
                };
                self.packages[package.0 as usize]
                    .imports
                    .insert(name.value.clone(), import);
            }
            UseTreeKind::Glob { prefix: path } => {
                let mut full = prefix.clone();
                full.extend(path.segments.iter().cloned());
                self.packages[package.0 as usize].globs.push(Glob {
                    prefix: full,
                    span: tree.span,
                    public,
                    package: None,
                });
            }
            UseTreeKind::List {
                prefix: path,
                items,
            } => {
                let depth = prefix.len();
                prefix.extend(path.segments.iter().cloned());
                for item in items {
                    self.declare_imports(package, item, prefix, public)?;
                }
                prefix.truncate(depth);
            }
        }
        Ok(())
    }

    /// Resolves every import, those that depend on others after them. When
    /// the pending imports block each other, they are resolved as if the
    /// pending glob imports provided nothing, and checked again once every
    /// import is resolved.
    fn resolve_imports(&mut self) -> Result<(), ElabError> {
        let mut assumed = false;
        loop {
            let pass = self.pass();
            if let Some(failure) = pass.failure {
                return Err(failure);
            }
            if !pass.pending {
                break;
            }
            if pass.progress {
                continue;
            }

            self.settled.set(true);
            let pass = self.pass();
            self.settled.set(false);
            assumed = true;
            if pass.progress {
                continue;
            }
            return Err(pass.failure.unwrap_or_else(|| self.cycle()));
        }
        match assumed {
            true => self.check_imports(),
            false => Ok(()),
        }
    }

    /// Resolves each pending import that can be resolved now.
    fn pass(&mut self) -> Pass {
        let mut pass = Pass {
            progress: false,
            pending: false,
            failure: None,
        };
        for package in 0..self.packages.len() {
            let id = PackageId(package as u32);
            let mut names: Vec<Symbol> = self.packages[package]
                .imports
                .iter()
                .filter(|(_, import)| import.target.is_none())
                .map(|(name, _)| name.clone())
                .collect();
            names.sort_by_key(|name| self.packages[package].imports[name].name.span.start);
            for name in names {
                let import = &self.packages[package].imports[&name];
                match self.resolve_import(id, import) {
                    Ok(Some(target)) => {
                        self.packages[package]
                            .imports
                            .get_mut(&name)
                            .expect("a pending import")
                            .target = Some(target);
                        pass.progress = true;
                    }
                    Ok(None) => pass.pending = true,
                    Err(failure) => {
                        pass.pending = true;
                        pass.failure.get_or_insert(failure);
                    }
                }
            }
            for index in 0..self.packages[package].globs.len() {
                let glob = &self.packages[package].globs[index];
                if glob.package.is_some() {
                    continue;
                }
                match self.resolve_glob(id, glob) {
                    Ok(Some(target)) => {
                        self.packages[package].globs[index].package = Some(target);
                        pass.progress = true;
                    }
                    Ok(None) => pass.pending = true,
                    Err(failure) => {
                        pass.pending = true;
                        pass.failure.get_or_insert(failure);
                    }
                }
            }
        }
        pass
    }

    /// Checks that each import names what it was resolved to, now that
    /// every glob import is resolved. One that doesn't can be resolved only
    /// through itself.
    fn check_imports(&self) -> Result<(), ElabError> {
        for (index, package) in self.packages.iter().enumerate() {
            let id = PackageId(index as u32);
            let mut imports: Vec<&Import> = package.imports.values().collect();
            imports.sort_by_key(|import| import.name.span.start);
            for import in imports {
                if self.resolve_import(id, import)? != import.target {
                    return Err(unresolved(
                        &import.path,
                        ImportProblem::Cycle,
                        import.name.span,
                    ));
                }
            }
            for glob in &package.globs {
                if self.resolve_glob(id, glob)? != glob.package {
                    return Err(unresolved_glob(
                        &glob.prefix,
                        ImportProblem::Cycle,
                        glob.span,
                    ));
                }
            }
        }
        Ok(())
    }

    /// What `import` in `package` names, or `None` if that depends on an
    /// import not resolved yet.
    fn resolve_import(
        &self,
        package: PackageId,
        import: &Import,
    ) -> Result<Option<Target>, ElabError> {
        let resolved = match self.walk(package, &import.path) {
            Ok(Some(resolved)) => resolved,
            Ok(None) => {
                let first = &import.path[0];
                return Err(unresolved(
                    &import.path,
                    ImportProblem::Unknown(first.value.clone()),
                    first.span,
                ));
            }
            Err((Lookup::Blocked, _)) => return Ok(None),
            Err((Lookup::Missing, at)) => {
                let segment = &import.path[at];
                let problem = ImportProblem::Unknown(segment.value.clone());
                return Err(unresolved(&import.path, problem, segment.span));
            }
            Err((lookup, at)) => return Err(self.lookup_error(lookup, &import.path[at])),
        };
        if let Some(segment) = resolved.rest.first() {
            let problem = ImportProblem::NotAnItem(segment.value.clone());
            return Err(unresolved(&import.path, problem, segment.span));
        }
        if let Target::Item(item) = resolved.target
            && import.public
            && !self.item(item).public
        {
            let last = import.path.last().expect("a path has a segment");
            return Err(self.private(item, last.span));
        }
        Ok(Some(resolved.target))
    }

    /// The package `glob` in `package` imports from, or `None` if that
    /// depends on an import not resolved yet.
    fn resolve_glob(
        &self,
        package: PackageId,
        glob: &Glob,
    ) -> Result<Option<PackageId>, ElabError> {
        let last = glob.prefix.last().expect("a glob has a prefix");
        let resolved = match self.walk(package, &glob.prefix) {
            Ok(Some(resolved)) => resolved,
            Ok(None) => {
                let first = &glob.prefix[0];
                let problem = ImportProblem::Unknown(first.value.clone());
                return Err(unresolved_glob(&glob.prefix, problem, first.span));
            }
            Err((Lookup::Blocked, _)) => return Ok(None),
            Err((Lookup::Missing, at)) => {
                let segment = &glob.prefix[at];
                let problem = ImportProblem::Unknown(segment.value.clone());
                return Err(unresolved_glob(&glob.prefix, problem, segment.span));
            }
            Err((lookup, at)) => return Err(self.lookup_error(lookup, &glob.prefix[at])),
        };
        match (resolved.target, resolved.rest) {
            (Target::Package(target), []) => Ok(Some(target)),
            _ => {
                let problem = ImportProblem::NotAPackage(last.value.clone());
                Err(unresolved_glob(&glob.prefix, problem, last.span))
            }
        }
    }

    /// `UnresolvedImport` for the first import still pending, which can be
    /// resolved only through itself.
    fn cycle(&self) -> ElabError {
        let mut pending: Vec<(Option<FileId>, Span, &[Ident], bool)> = Vec::new();
        for package in &self.packages {
            for import in package.imports.values() {
                if import.target.is_none() {
                    pending.push((package.file, import.name.span, &import.path, false));
                }
            }
            for glob in &package.globs {
                if glob.package.is_none() {
                    pending.push((package.file, glob.span, &glob.prefix, true));
                }
            }
        }
        let (_, span, path, glob) = pending
            .into_iter()
            .min_by_key(|(file, span, _, _)| (*file, span.start))
            .expect("an import is pending");
        match glob {
            true => unresolved_glob(path, ImportProblem::Cycle, span),
            false => unresolved(path, ImportProblem::Cycle, span),
        }
    }

    /// What the segments of `path` name, from `package`: the target of
    /// the longest prefix that names packages and then at most one item.
    /// `Ok(None)` if the first segment names nothing. An error is the
    /// failed lookup and the index of its segment.
    fn walk<'p>(
        &self,
        package: PackageId,
        path: &'p [Ident],
    ) -> Result<Option<Resolved<'p>>, (Lookup, usize)> {
        let first = &path[0];
        let mut target = match first.value.as_str() {
            "root" => Target::Package(ROOT),
            "std" => match path.get(1) {
                Some(next) if !BUILT_IN.contains(&next.value.as_str()) => {
                    return Err((Lookup::Std, 1));
                }
                _ => Target::Package(STD),
            },
            _ => match self.scope_lookup(package, &first.value) {
                Lookup::Found(target) => target,
                Lookup::Missing => return Ok(None),
                lookup => return Err((lookup, 0)),
            },
        };
        let mut at = 1;
        while let (Target::Package(current), Some(segment)) = (target, path.get(at)) {
            target = match self.member(current, &segment.value, package, &mut HashSet::new()) {
                Lookup::Found(found) => found,
                lookup => return Err((lookup, at)),
            };
            at += 1;
        }
        Ok(Some(Resolved {
            target,
            rest: &path[at..],
        }))
    }

    /// What `name` names in the scope of the file of `package`: its items
    /// and imports, its glob imports, the root package's packages, then the prelude.
    fn scope_lookup(&self, package: PackageId, name: &Symbol) -> Lookup {
        let scope = &self.packages[package.0 as usize];
        if let Some(&item) = scope.items.get(name) {
            return Lookup::Found(Target::Item(item));
        }
        if let Some(import) = scope.imports.get(name) {
            return match import.target {
                Some(target) => Lookup::Found(target),
                None => Lookup::Blocked,
            };
        }

        let mut found: Option<(Target, Span)> = None;
        for glob in &scope.globs {
            let Some(from) = glob.package else {
                if self.settled.get() {
                    continue;
                }
                return Lookup::Blocked;
            };
            match self.member(from, name, package, &mut HashSet::new()) {
                Lookup::Found(target) => match found {
                    Some((first, span)) if first != target => {
                        return Lookup::Ambiguous(span, glob.span);
                    }
                    Some(_) => {}
                    None => found = Some((target, glob.span)),
                },
                Lookup::Blocked => return Lookup::Blocked,
                ambiguous @ Lookup::Ambiguous(..) => return ambiguous,
                Lookup::Missing | Lookup::Private(_) | Lookup::Std => {}
            }
        }
        if let Some((target, _)) = found {
            return Lookup::Found(target);
        }

        if let Some(&child) = self.packages[ROOT.0 as usize].children.get(name) {
            return Lookup::Found(Target::Package(child));
        }

        match PRELUDE.contains(&name.as_str()) {
            true => self.member(STD, name, package, &mut HashSet::new()),
            false => Lookup::Missing,
        }
    }

    /// What `name` names in `package`, seen from the file of `from`: an
    /// item, a re-export or a package in it. `visited` holds the packages
    /// whose glob re-exports are being searched.
    fn member(
        &self,
        package: PackageId,
        name: &Symbol,
        from: PackageId,
        visited: &mut HashSet<PackageId>,
    ) -> Lookup {
        let inside = package == from;
        let scope = &self.packages[package.0 as usize];
        if let Some(&item) = scope.items.get(name) {
            return match inside || self.item(item).public {
                true => Lookup::Found(Target::Item(item)),
                false => Lookup::Private(item),
            };
        }
        if let Some(&child) = scope.children.get(name) {
            return Lookup::Found(Target::Package(child));
        }
        if let Some(import) = scope.imports.get(name)
            && (inside || import.public)
        {
            return match import.target {
                Some(target) => Lookup::Found(target),
                None => Lookup::Blocked,
            };
        }

        if !visited.insert(package) {
            return Lookup::Missing;
        }
        let mut found: Option<(Target, Span)> = None;
        for glob in scope.globs.iter().filter(|glob| inside || glob.public) {
            let Some(source) = glob.package else {
                if self.settled.get() {
                    continue;
                }
                return Lookup::Blocked;
            };
            match self.member(source, name, from, visited) {
                Lookup::Found(target) => match found {
                    Some((first, span)) if first != target => {
                        return Lookup::Ambiguous(span, glob.span);
                    }
                    Some(_) => {}
                    None => found = Some((target, glob.span)),
                },
                Lookup::Blocked => return Lookup::Blocked,
                ambiguous @ Lookup::Ambiguous(..) => return ambiguous,
                Lookup::Missing | Lookup::Private(_) | Lookup::Std => {}
            }
        }
        match found {
            Some((target, _)) => Lookup::Found(target),
            None => Lookup::Missing,
        }
    }

    /// The error for a failed `lookup` of `name`.
    fn lookup_error(&self, lookup: Lookup, name: &Ident) -> ElabError {
        match lookup {
            Lookup::Ambiguous(first, second) => {
                error(ElabErrorKind::AmbiguousName(name.value.clone()), name.span)
                    .with_label(first, "imported here")
                    .with_label(second, "and here")
            }
            Lookup::Private(item) => self.private(item, name.span),
            Lookup::Missing => error(ElabErrorKind::UnknownName(name.value.clone()), name.span),
            Lookup::Std => unsupported("the standard library", name.span),
            Lookup::Found(_) | Lookup::Blocked => {
                unreachable!("only a failed lookup outside `use` resolution is an error")
            }
        }
    }

    fn private(&self, item: ItemId, span: Span) -> ElabError {
        let info = self.item(item);
        let private = error(ElabErrorKind::PrivateItem(info.name.clone()), span);
        match info.at {
            Some((_, _, defined)) => private.with_label(defined, "defined here without `pub`"),
            None => private,
        }
    }

    fn span(&self, item: ItemId) -> Span {
        self.item(item).at.expect("a declared item").2
    }
}

impl Package {
    fn path_text(&self) -> String {
        self.path
            .iter()
            .map(Symbol::as_str)
            .collect::<Vec<_>>()
            .join("::")
    }
}

/// The name an item declares, or `None` for a `use`.
pub fn item_name(kind: &ItemKind) -> Option<&Ident> {
    Some(match kind {
        ItemKind::Use(_) => return None,
        ItemKind::Const(item) => &item.name,
        ItemKind::TypeAlias(item) => &item.name,
        ItemKind::Domain(item) => &item.name,
        ItemKind::Struct(item) => &item.name,
        ItemKind::Enum(item) => &item.name,
        ItemKind::Interface(item) => &item.name,
        ItemKind::Module(item) => &item.signature.name,
        ItemKind::ExternModule(signature) => &signature.name,
        ItemKind::Pipeline(item) => &item.name,
        ItemKind::Function(item) => &item.name,
    })
}

/// `DuplicateName` for a declaration with the name of an item the compiler provides.
pub fn built_in(name: &Ident) -> ElabError {
    error(ElabErrorKind::DuplicateName(name.value.clone()), name.span)
        .with_label(name.span, format!("`{}` is built in", name.value))
}

/// The name of the item `key`: its last segment.
pub fn bare(key: &Symbol) -> &str {
    key.as_str().rsplit("::").next().unwrap_or(key.as_str())
}

/// The segments of `path`, joined with `::`.
pub fn path_text(path: &[Ident]) -> Symbol {
    let text: Vec<&str> = path.iter().map(|segment| segment.value.as_str()).collect();
    Symbol::from(text.join("::").as_str())
}

fn unresolved(path: &[Ident], problem: ImportProblem, span: Span) -> ElabError {
    let kind = ElabErrorKind::UnresolvedImport {
        path: path_text(path),
        problem,
    };
    error(kind, span)
}

fn unresolved_glob(prefix: &[Ident], problem: ImportProblem, span: Span) -> ElabError {
    let kind = ElabErrorKind::UnresolvedImport {
        path: Symbol::from(format!("{}::*", path_text(prefix)).as_str()),
        problem,
    };
    error(kind, span)
}
