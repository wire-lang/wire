//! One analysis of a program: its sources, its diagnostics and, when every
//! file parses and resolves, its syntax trees, index and elaboration facts.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::compile::{
    CompileError, Source, elaborate, elaborate_tests, parse_file, program as program_of,
};
use crate::diagnostics::Diagnostic;
use crate::elab::ElabError;
use crate::elab::facts::{self, Facts};
use crate::lexer::Symbol;
use crate::resolve::{Program, Resolver};
use crate::source::{SourceId, SourceMap, Span};
use crate::spool::{self, Spool, SpoolError, SpoolFile};

use super::index::Index;

const MANIFEST: &str = "wire.toml";

/// What a program is made of: the spool in a directory, or one file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Root {
    Spool(PathBuf),
    File(PathBuf),
}

impl Root {
    /// The program `path` belongs to: the spool of the nearest directory
    /// above it that contains `wire.toml`, if `path` is under its `src/`,
    /// else the file alone.
    pub fn of(path: &Path) -> Root {
        let spool = path
            .ancestors()
            .skip(1)
            .find(|directory| directory.join(MANIFEST).is_file());
        match spool {
            Some(directory) if path.starts_with(directory.join("src")) => {
                Root::Spool(directory.to_path_buf())
            }
            _ => Root::File(path.to_path_buf()),
        }
    }
}

/// The parts of an analysis in which every file parsed and resolved.
pub struct Model {
    pub program: Program,
    pub resolver: Resolver,
    pub index: Index,
    pub facts: Facts,
}

pub struct Analysis {
    pub root: Root,
    pub sources: SourceMap,
    /// The path of each source but the standard library's.
    pub paths: HashMap<SourceId, PathBuf>,
    pub ids: HashMap<PathBuf, SourceId>,
    /// Each distinct diagnostic, as found.
    pub diagnostics: Vec<Diagnostic>,
    pub model: Option<Model>,
}

impl Analysis {
    /// Analyzes the program of `root`, with the texts in `open` in place of
    /// the files at their paths.
    pub fn new(root: Root, open: &HashMap<PathBuf, String>) -> Analysis {
        let mut sources = SourceMap::default();
        let loaded = match &root {
            Root::Spool(directory) => spool::load_with(directory, &mut sources, open),
            Root::File(path) => load_file(path, &mut sources, open),
        };
        let mut analysis = Analysis {
            root,
            sources,
            paths: HashMap::new(),
            ids: HashMap::new(),
            diagnostics: Vec::new(),
            model: None,
        };
        for id in analysis.sources.ids() {
            let path = PathBuf::from(&analysis.sources.file(id).name);
            analysis.paths.insert(id, path.clone());
            analysis.ids.insert(path, id);
        }

        let spool = match loaded {
            Ok(spool) => spool,
            Err(error) => {
                analysis.report(vec![CompileError::Spool(error)]);
                return analysis;
            }
        };
        let mut files = Vec::new();
        let mut errors = Vec::new();
        for file in &spool.files {
            let source = Source {
                package: file.package.clone(),
                id: file.source,
                text: &analysis.sources.file(file.source).text,
                directory: file.directory.clone(),
                file: Symbol::from(""),
            };
            match parse_file(&source) {
                Ok(parsed) => files.push(parsed),
                Err(error) => errors.push(error),
            }
        }
        if !errors.is_empty() {
            analysis.report(errors);
            return analysis;
        }

        let program = program_of(files);
        let resolver = match Resolver::new(&program) {
            Ok(resolver) => resolver,
            Err(error) => {
                analysis.report(vec![CompileError::Elab(ElabError::rendered(error))]);
                return analysis;
            }
        };
        let (errors, facts) = facts::collect(|| elaborate_all(&spool, &program, &resolver));
        analysis.report(errors);
        let index = Index::new(&program, &resolver, &analysis.sources);
        analysis.model = Some(Model {
            program,
            resolver,
            index,
            facts,
        });
        analysis.resolve_accesses();
        analysis
    }

    /// Adds the diagnostics of `errors` that differ from those found before.
    /// One without a location goes at the start of `wire.toml`, or of the
    /// file of a program of one file.
    fn report(&mut self, errors: Vec<CompileError>) {
        let fallback = match &self.root {
            Root::Spool(directory) => directory.join(MANIFEST),
            Root::File(path) => path.clone(),
        };
        let fallback = match self.ids.get(&fallback) {
            Some(&id) => id,
            None => {
                let id = self
                    .sources
                    .add(fallback.display().to_string(), String::new());
                self.paths.insert(id, fallback.clone());
                self.ids.insert(fallback, id);
                id
            }
        };
        let mut seen: HashSet<(Span, String)> = self
            .diagnostics
            .iter()
            .map(|diagnostic| (diagnostic.span, diagnostic.message.clone()))
            .collect();
        for error in errors {
            let mut diagnostic = Diagnostic::from(error);
            if diagnostic.span.source == SourceId::COMMAND_LINE {
                diagnostic.span = Span::new(fallback, 0, 0);
            }
            if seen.insert((diagnostic.span, diagnostic.message.clone())) {
                self.diagnostics.push(diagnostic);
            }
        }
    }

    /// Records what each field read refers to, now that elaboration says
    /// what the values read from are.
    fn resolve_accesses(&mut self) {
        let Some(model) = &mut self.model else {
            return;
        };
        let mut members: HashMap<Span, Span> = HashMap::new();
        let mut references = Vec::new();
        for access in &model.index.accesses {
            let item = match access.base {
                super::index::Base::Declaration(declaration) => {
                    item_of(&model.facts, &model.index, declaration, None)
                }
                super::index::Base::Field(field) => item_of(
                    &model.facts,
                    &model.index,
                    field,
                    members.get(&field).copied(),
                ),
                super::index::Base::Other => None,
            };
            if let Some(member) = item.and_then(|item| model.index.member(item, &access.name)) {
                members.insert(access.field, member);
                references.push((access.field, member));
            }
        }
        model.index.refer_all(references);
    }
}

/// The struct, enum, interface or module whose members the value at `at`
/// has: from elaboration, else from the type written at its declaration.
fn item_of(facts: &Facts, index: &Index, at: Span, member: Option<Span>) -> Option<Span> {
    facts_item(facts, at).or_else(|| {
        let declaration = member.unwrap_or(at);
        index.declarations.get(&declaration)?.item
    })
}

fn facts_item(facts: &Facts, at: Span) -> Option<Span> {
    facts.values.get(&at)?.iter().find_map(|fact| fact.item)
}

/// Elaborates each target's top module, or the top module of a spool
/// without targets, and each test module, and returns their errors.
fn elaborate_all(spool: &Spool, program: &Program, resolver: &Resolver) -> Vec<CompileError> {
    let mut errors = Vec::new();
    let targets = spool
        .manifest
        .as_ref()
        .map_or(&[][..], |manifest| &manifest.targets[..]);
    match targets {
        [] => errors.extend(elaborate(program, resolver, None, None).err()),
        targets => {
            for target in targets {
                let name = target.top_name.as_ref();
                errors.extend(elaborate(program, resolver, Some(&target.top), name).err());
            }
        }
    }
    for test in elaborate_tests(program, resolver, "") {
        errors.extend(test.result.err());
    }
    errors
}

/// The program of the single file `path`, compiled as `--file` compiles it.
fn load_file(
    path: &Path,
    sources: &mut SourceMap,
    open: &HashMap<PathBuf, String>,
) -> Result<Spool, SpoolError> {
    let text = match open.get(path) {
        Some(text) => text.clone(),
        None => std::fs::read_to_string(path).map_err(|error| {
            SpoolError::Command(format!("cannot read `{}`: {error}", path.display()))
        })?,
    };
    let file = SpoolFile {
        package: Vec::new(),
        source: sources.add(path.display().to_string(), text),
        directory: path.parent().unwrap_or(Path::new("")).to_path_buf(),
    };
    Ok(Spool {
        manifest: None,
        directory: None,
        files: vec![file],
    })
}
