//! Spools: `wire.toml`, finding the sources under `src/`, and the
//! package each file is.

use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use toml::de::{DeTable, DeValue};

use crate::ast::GenericArg;
use crate::lexer::{Symbol, Token, lex};
use crate::parser::parse_top_path;
use crate::source::{SourceId, SourceMap, Span};

/// The file that marks a spool's directory.
pub const MANIFEST: &str = "wire.toml";

/// Names no declaration, package or spool may have.
pub const RESERVED_NAMES: [&str; 8] = [
    "std",
    "this",
    "root",
    "super",
    "mailbox",
    "process",
    "randomize",
    "semaphore",
];

/// The sources of a spool, or of a single file compiled without one.
#[derive(Debug)]
pub struct Spool {
    /// `None` for a single file.
    pub manifest: Option<Manifest>,
    /// The directory that holds `wire.toml`, or `None` for a single file.
    pub directory: Option<PathBuf>,
    /// The root package's file first, then the others in the order of their paths.
    pub files: Vec<SpoolFile>,
}

/// What `wire.toml` says.
#[derive(Debug)]
pub struct Manifest {
    pub name: Symbol,
    /// In the order of their names.
    pub targets: Vec<Target>,
    /// The target `default` names, which is one of `targets`.
    pub default: Option<String>,
}

/// A `[target.NAME]` table.
#[derive(Debug)]
pub struct Target {
    pub name: String,
    pub top: TopRequest,
    /// The top module's name in the Verilog output, from the key `name`.
    pub top_name: Option<TopName>,
}

/// The name a target's `name` or `--top-name` gives the top module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopName {
    pub name: Symbol,
    /// Where `wire.toml` writes it, or the command line for `--top-name`.
    pub span: Span,
}

impl TopName {
    /// The name `text`, written at `span`, else why the top module cannot
    /// have it.
    pub fn new(text: &str, span: Span) -> Result<Self, String> {
        if !crate::verilog::is_identifier(text) {
            return Err(format!("`{text}` is not a Verilog identifier"));
        }
        if crate::verilog::is_keyword(text) {
            return Err(format!("`{text}` is a Verilog keyword"));
        }
        if RESERVED_NAMES.contains(&text) {
            return Err(format!("`{text}` is a reserved name"));
        }
        Ok(TopName {
            name: Symbol::from(text),
            span,
        })
    }
}

impl Manifest {
    /// The target `name` names, else the one `default` names, else the
    /// only one. `None` for a spool without targets.
    pub fn target(&self, name: Option<&str>) -> Result<Option<&Target>, String> {
        let Some(wanted) = name.or(self.default.as_deref()) else {
            return Ok(self.targets.first());
        };
        let found = self.targets.iter().find(|target| target.name == wanted);
        if let Some(target) = found {
            return Ok(Some(target));
        }
        let names: Vec<String> = self
            .targets
            .iter()
            .map(|target| format!("`{}`", target.name))
            .collect();
        Err(match names.is_empty() {
            true => format!("no target named `{wanted}`: the spool has no targets"),
            false => format!(
                "no target named `{wanted}`: the spool's targets are {}",
                names.join(", ")
            ),
        })
    }
}

/// A top module path, as a target's `top` holds it, and where it is written.
#[derive(Debug, Clone)]
pub struct TopRequest {
    pub path: Vec<Symbol>,
    /// Where each segment of `path` is written.
    pub spans: Vec<Span>,
    pub arguments: Vec<GenericArg>,
    pub span: Span,
}

impl TopRequest {
    /// The top module path `text`, written at `span`. With `offset`, the
    /// text starts at that offset in `span`'s source and each part of it
    /// gets its own span. Without one, every part gets `span`.
    pub fn parse(text: &str, span: Span, offset: Option<u32>) -> Result<Self, String> {
        let invalid = |detail: String| format!("`{text}` is not a top module path: {detail}");
        let mut tokens = lex(span.source, text).map_err(|error| invalid(error.to_string()))?;
        // The lexer skips comments other than doc comments, so text between
        // tokens must be whitespace and no token may be a doc comment.
        let mut end = 0;
        for token in &tokens {
            let gap = &text[end..token.span.start as usize];
            if !gap.trim().is_empty() || matches!(token.value, Token::DocComment(_)) {
                return Err(invalid("it contains a comment".to_owned()));
            }
            end = token.span.end as usize;
        }
        if !text[end..].trim().is_empty() {
            return Err(invalid("it contains a comment".to_owned()));
        }
        for token in &mut tokens {
            token.span = match offset {
                Some(offset) => Span::new(
                    span.source,
                    token.span.start + offset,
                    token.span.end + offset,
                ),
                None => span,
            };
        }
        let (path, arguments) =
            parse_top_path(span.source, tokens).map_err(|error| invalid(error.to_string()))?;
        let spans = path.segments.iter().map(|segment| segment.span).collect();
        let path: Vec<Symbol> = path
            .segments
            .into_iter()
            .map(|segment| match name_problem(segment.value.as_str()) {
                None => Ok(segment.value),
                Some(problem) => Err(invalid(format!("`{}` {problem}", segment.value))),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            path,
            spans,
            arguments,
            span,
        })
    }
}

#[derive(Debug)]
pub struct SpoolFile {
    /// The package's path from the root package: empty for the root package.
    pub package: Vec<Symbol>,
    pub source: SourceId,
    /// The directory the file is in, which the paths it names are relative to.
    pub directory: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpoolError {
    /// A problem without a source location.
    #[error("{0}")]
    Command(String),
    /// `InvalidSpool`, at `span` in `wire.toml`.
    #[error("{message}")]
    Invalid { message: String, span: Span },
}

/// The nearest of `start` and its ancestors that contains `wire.toml`, as a
/// path relative to `start`: empty for `start` itself, else `..` repeated.
pub fn find(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .position(|directory| directory.join(MANIFEST).is_file())
        .map(|depth| (0..depth).map(|_| "..").collect())
}

/// Reads the spool in `directory`: its `wire.toml` and every source under `src/`.
pub fn load(directory: &Path, sources: &mut SourceMap) -> Result<Spool, SpoolError> {
    load_with(directory, sources, &HashMap::new())
}

/// `load`, with the texts in `overlay` in place of the files at their paths.
pub fn load_with(
    directory: &Path,
    sources: &mut SourceMap,
    overlay: &HashMap<PathBuf, String>,
) -> Result<Spool, SpoolError> {
    let read = |path: &Path| match overlay.get(path) {
        Some(text) => Ok(text.clone()),
        None => read(path),
    };
    let path = directory.join(MANIFEST);
    let manifest_source = sources.add(path.display().to_string(), read(&path)?);
    let manifest = manifest(manifest_source, &sources.file(manifest_source).text)?;

    let mut found = Vec::new();
    let root = directory.join("src");
    if root.is_dir() {
        collect(&root, &mut Vec::new(), &mut HashMap::new(), &mut found)?;
    }
    for path in overlay.keys() {
        if found.iter().any(|(_, known)| known == path) {
            continue;
        }
        if let Some(package) = unlisted_package(&root, path)? {
            found.push((package, path.clone()));
        }
    }
    // The root package first, then by path.
    found.sort_by(|(a, _), (b, _)| (!a.is_empty(), a).cmp(&(!b.is_empty(), b)));

    let files = found
        .into_iter()
        .map(|(package, path)| {
            let text = read(&path)?;
            Ok(SpoolFile {
                package,
                source: sources.add(path.display().to_string(), text),
                directory: path.parent().unwrap_or(Path::new("")).to_path_buf(),
            })
        })
        .collect::<Result<_, SpoolError>>()?;

    Ok(Spool {
        manifest: Some(manifest),
        directory: Some(directory.to_path_buf()),
        files,
    })
}

/// The paths of the sources of the spool in `directory`: the root package
/// first, then by package.
pub fn source_paths(directory: &Path) -> Result<Vec<PathBuf>, SpoolError> {
    let mut found = Vec::new();
    let root = directory.join("src");
    if root.is_dir() {
        collect(&root, &mut Vec::new(), &mut HashMap::new(), &mut found)?;
    }
    found.sort_by(|(a, _), (b, _)| (!a.is_empty(), a).cmp(&(!b.is_empty(), b)));
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

/// Reads the `wire.toml` in `directory`.
pub fn read_manifest(directory: &Path) -> Result<Manifest, SpoolError> {
    let mut sources = SourceMap::default();
    let path = directory.join(MANIFEST);
    let source = sources.add(path.display().to_string(), read(&path)?);
    manifest(source, &sources.file(source).text)
}

/// Reads `path` as the root package of a spool without `wire.toml`.
pub fn load_file(path: &Path, sources: &mut SourceMap) -> Result<Spool, SpoolError> {
    let text = read(path)?;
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

fn read(path: &Path) -> Result<String, SpoolError> {
    fs::read_to_string(path)
        .map_err(|error| SpoolError::Command(format!("cannot read `{}`: {error}", path.display())))
}

/// Adds the sources in `directory`, the package `package`, and in the
/// directories below it, to `found`. `src/root.wire` is the root package.
/// `seen` maps each directory read so far, links resolved, to its path in
/// the spool: a directory reached twice through links is an error.
fn collect(
    directory: &Path,
    package: &mut Vec<Symbol>,
    seen: &mut HashMap<PathBuf, PathBuf>,
    found: &mut Vec<(Vec<Symbol>, PathBuf)>,
) -> Result<(), SpoolError> {
    let canonical = fs::canonicalize(directory).map_err(|error| {
        SpoolError::Command(format!("cannot read `{}`: {error}", directory.display()))
    })?;
    if let Some(first) = seen.insert(canonical, directory.to_path_buf()) {
        return Err(SpoolError::Command(format!(
            "`{}` and `{}` are the same directory",
            first.display(),
            directory.display()
        )));
    }

    let entries = fs::read_dir(directory).map_err(|error| {
        SpoolError::Command(format!("cannot read `{}`: {error}", directory.display()))
    })?;
    let mut paths: Vec<PathBuf> = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .map_err(|error| {
            SpoolError::Command(format!("cannot read `{}`: {error}", directory.display()))
        })?;
    paths.sort();

    for path in paths {
        let file_name = path.file_name().and_then(|name| name.to_str());
        if file_name.is_some_and(|name| name.starts_with('.')) {
            continue;
        }
        let is_directory = path.is_dir();
        let stem = match (is_directory, &file_name) {
            (true, _) => file_name,
            (false, Some(name)) => match name.strip_suffix(".wire") {
                Some(stem) => Some(stem),
                None => continue,
            },
            (false, None) => continue,
        };
        if !is_directory && package.is_empty() && stem == Some("root") {
            found.push((Vec::new(), path));
            continue;
        }
        let name = match stem {
            Some(stem) => package_name(stem, &path)?,
            None => return Err(bad_name(&path, "is not an identifier")),
        };

        if is_directory {
            package.push(name);
            collect(&path, package, seen, found)?;
            package.pop();
        } else {
            let mut path_package = package.clone();
            path_package.push(name);
            found.push((path_package, path));
        }
    }
    Ok(())
}

/// The package of `path`, a source under `root` that is not on disk, or
/// `None` if `path` is no such source.
fn unlisted_package(root: &Path, path: &Path) -> Result<Option<Vec<Symbol>>, SpoolError> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Ok(None);
    };
    let Some(parts) = relative
        .iter()
        .map(|part| part.to_str())
        .collect::<Option<Vec<&str>>>()
    else {
        return Ok(None);
    };
    let Some((file, directories)) = parts.split_last() else {
        return Ok(None);
    };
    let Some(stem) = file.strip_suffix(".wire") else {
        return Ok(None);
    };
    if parts.iter().any(|part| part.starts_with('.')) {
        return Ok(None);
    }
    if directories.is_empty() && stem == "root" {
        return Ok(Some(Vec::new()));
    }
    let mut package = Vec::new();
    let mut at = root.to_path_buf();
    for directory in directories {
        at.push(directory);
        package.push(package_name(directory, &at)?);
    }
    package.push(package_name(stem, path)?);
    Ok(Some(package))
}

/// The package name `stem`, the name of the file or directory at `path`.
fn package_name(stem: &str, path: &Path) -> Result<Symbol, SpoolError> {
    match name_problem(stem) {
        Some(problem) => Err(bad_name(path, problem)),
        None => Ok(Symbol::from(stem)),
    }
}

fn bad_name(path: &Path, problem: &str) -> SpoolError {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let stem = name.strip_suffix(".wire").unwrap_or(&name);
    SpoolError::Command(format!(
        "`{}`: `{stem}` {problem}, so it cannot name a package",
        path.display()
    ))
}

/// Why `text` cannot name a package or spool, or `None` if it can: it
/// is an identifier that is neither a keyword nor a reserved name.
pub fn name_problem(text: &str) -> Option<&'static str> {
    let word = text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let identifier = match lex(SourceId::new(0), text) {
        Ok(tokens) => match tokens.as_slice() {
            [token, end] if end.value == Token::Eof => match &token.value {
                Token::Ident(_) => token.span.start == 0 && token.span.end as usize == text.len(),
                _ if word && text != "_" => return Some("is a keyword"),
                _ => false,
            },
            _ => false,
        },
        Err(_) => false,
    };
    if !identifier {
        return Some("is not an identifier");
    }
    if RESERVED_NAMES.contains(&text) {
        return Some("is reserved");
    }
    None
}

/// The settings in `text`, the `wire.toml` in source `source`.
fn manifest(source: SourceId, text: &str) -> Result<Manifest, SpoolError> {
    let span = |range: Range<usize>| Span::new(source, range.start as u32, range.end as u32);
    let invalid = |message: String, range: Range<usize>| SpoolError::Invalid {
        message,
        span: span(range),
    };

    let table = DeTable::parse(text).map_err(|error| {
        let range = error.span().unwrap_or(0..0);
        invalid(error.message().trim_end().to_owned(), range)
    })?;

    let mut spool = None;
    let mut targets = Vec::new();
    for (key, value) in table.get_ref() {
        match (key.get_ref().as_ref(), value.get_ref()) {
            ("spool", DeValue::Table(settings)) => spool = Some((key.span(), settings)),
            ("target", DeValue::Table(tables)) => {
                for (name, value) in tables {
                    targets.push(target(source, text, name, value)?);
                }
            }
            (name @ ("spool" | "target"), _) => {
                return Err(invalid(format!("`{name}` is not a table"), value.span()));
            }
            (other, _) => {
                return Err(invalid(format!("unknown table `{other}`"), key.span()));
            }
        }
    }
    let Some((header, spool)) = spool else {
        return Err(invalid("missing table `[spool]`".to_owned(), 0..0));
    };
    targets.sort_by(|a: &Target, b| a.name.cmp(&b.name));

    let mut name = None;
    let mut default = None;
    for (key, value) in spool {
        let text = match value.get_ref() {
            DeValue::String(text) => text.as_ref(),
            _ => {
                let key = key.get_ref();
                return Err(invalid(format!("`{key}` is not a string"), value.span()));
            }
        };
        match key.get_ref().as_ref() {
            "name" => {
                if text == "std" {
                    let message = "`std` is the standard library's name".to_owned();
                    return Err(invalid(message, value.span()));
                }
                if let Some(problem) = name_problem(text) {
                    return Err(invalid(format!("`{text}` {problem}"), value.span()));
                }
                name = Some(Symbol::from(text));
            }
            "default" => {
                if !targets.iter().any(|target| target.name == text) {
                    let message = format!("no target named `{text}`");
                    return Err(invalid(message, value.span()));
                }
                default = Some(text.to_owned());
            }
            "top" => {
                let message =
                    "unknown key `top`: a top module goes in a `[target.NAME]` table".to_owned();
                return Err(invalid(message, key.span()));
            }
            other => return Err(invalid(format!("unknown key `{other}`"), key.span())),
        }
    }

    let Some(name) = name else {
        return Err(invalid("missing key `name`".to_owned(), header));
    };
    if default.is_none() && targets.len() > 1 {
        let message = "missing key `default`, which the spool needs with several targets";
        return Err(invalid(message.to_owned(), header));
    }
    Ok(Manifest {
        name,
        targets,
        default,
    })
}

/// The target `[target.NAME]` in `text`, the `wire.toml` in source `source`.
fn target(
    source: SourceId,
    text: &str,
    name: &toml::Spanned<std::borrow::Cow<str>>,
    value: &toml::Spanned<DeValue>,
) -> Result<Target, SpoolError> {
    let span = |range: Range<usize>| Span::new(source, range.start as u32, range.end as u32);
    let invalid = |message: String, range: Range<usize>| SpoolError::Invalid {
        message,
        span: span(range),
    };

    let target_name = name.get_ref().as_ref();
    let valid = !target_name.is_empty()
        && target_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        let message = format!("`{target_name}` is not a target name");
        return Err(invalid(message, name.span()));
    }
    let DeValue::Table(settings) = value.get_ref() else {
        let message = format!("`target.{target_name}` is not a table");
        return Err(invalid(message, value.span()));
    };

    let mut top = None;
    let mut top_name = None;
    for (key, value) in settings {
        match key.get_ref().as_ref() {
            "name" => {
                let DeValue::String(name) = value.get_ref() else {
                    return Err(invalid("`name` is not a string".to_owned(), value.span()));
                };
                let range = value.span();
                let name = TopName::new(name, span(range.clone()))
                    .map_err(|message| invalid(message, range))?;
                top_name = Some(name);
            }
            "top" => {
                let DeValue::String(top_text) = value.get_ref() else {
                    return Err(invalid("`top` is not a string".to_owned(), value.span()));
                };
                // Parts of the string get their own spans unless it has escape sequences.
                let range = value.span();
                let raw = &text[range.clone()];
                let plain = raw.len() == top_text.len() + 2 && raw[1..raw.len() - 1] == **top_text;
                let offset = plain.then_some(range.start as u32 + 1);
                let request = TopRequest::parse(top_text, span(range.clone()), offset)
                    .map_err(|message| invalid(message, range))?;
                top = Some(request);
            }
            other => return Err(invalid(format!("unknown key `{other}`"), key.span())),
        }
    }
    let Some(top) = top else {
        let message = format!("target `{target_name}` has no key `top`");
        return Err(invalid(message, name.span()));
    };
    Ok(Target {
        name: target_name.to_owned(),
        top,
        top_name,
    })
}

/// What `wire new` and `wire init` write.
pub mod scaffold {
    use std::collections::HashSet;
    use std::path::Component;

    use super::*;

    const ROOT: &str = "\
#[top]
module Top(en: bool) -> (count: u<8>) {
    reg c: u<8> = 0;
    c.next = if en { c +% 1 } else { c };
    count = c;
}
";

    /// The `.gitignore` of a new spool.
    const GITIGNORE: &str = "/build/\n";

    /// Creates the directory `path` and a spool in it, named `name` or
    /// after the directory. Returns the spool's name.
    pub fn new(path: &Path, name: Option<&str>) -> Result<Symbol, String> {
        let name = spool_name(path, name)?;
        if path.exists() {
            return Err(format!("`{}` already exists", path.display()));
        }
        fs::create_dir_all(path.join("src")).map_err(|error| cannot("create", path, error))?;
        write(&path.join(MANIFEST), &manifest_text(&name))?;
        write(&path.join("src").join("root.wire"), ROOT)?;
        write(&path.join(".gitignore"), GITIGNORE)?;
        Ok(name)
    }

    /// Creates a spool in the directory `path`, creating the directory if
    /// it is missing. Writes no file that exists, and no `src/root.wire` if
    /// `src/` already has a source. Returns the spool's name.
    pub fn init(path: &Path, name: Option<&str>) -> Result<Symbol, String> {
        let name = spool_name(path, name)?;
        let manifest = path.join(MANIFEST);
        if manifest.exists() {
            return Err(format!("`{}` already exists", manifest.display()));
        }
        let src = path.join("src");
        let has_sources = has_source(&src).map_err(|error| cannot("read", &src, error))?;
        fs::create_dir_all(&src).map_err(|error| cannot("create", &src, error))?;
        write(&manifest, &manifest_text(&name))?;
        if !has_sources {
            write(&src.join("root.wire"), ROOT)?;
        }
        let gitignore = path.join(".gitignore");
        if !gitignore.exists() {
            write(&gitignore, GITIGNORE)?;
        }
        Ok(name)
    }

    /// `name`, else the last component of `path`, checked as a spool name.
    fn spool_name(path: &Path, name: Option<&str>) -> Result<Symbol, String> {
        let (text, from_path) = match name {
            Some(name) => (name.to_owned(), false),
            None => {
                let absolute = std::path::absolute(path)
                    .map_err(|error| format!("cannot resolve `{}`: {error}", path.display()))?;
                let last = last_name(&absolute)
                    .ok_or_else(|| format!("`{}` has no name to use", path.display()))?
                    .to_owned();
                (last, true)
            }
        };
        let problem = match text.as_str() {
            "std" => Some("is the standard library's name"),
            _ => name_problem(&text),
        };
        match (problem, from_path) {
            (None, _) => Ok(Symbol::from(text.as_str())),
            (Some(problem), true) => Err(format!(
                "`{text}` {problem}, so it cannot name a spool; use `--name NAME`"
            )),
            (Some(problem), false) => Err(format!("`{text}` {problem}")),
        }
    }

    /// The name of the directory `path` ends in, with `.` and `..` applied.
    fn last_name(path: &Path) -> Option<&str> {
        let mut names = Vec::new();
        for component in path.components() {
            match component {
                Component::Normal(name) => names.push(name),
                Component::ParentDir => {
                    names.pop();
                }
                Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            }
        }
        names.last()?.to_str()
    }

    fn manifest_text(name: &Symbol) -> String {
        format!("[spool]\nname = \"{name}\"\n")
    }

    /// Whether `directory`, or a directory below it, holds a `.wire` file.
    fn has_source(directory: &Path) -> std::io::Result<bool> {
        let mut seen = HashSet::new();
        let mut pending = vec![directory.to_path_buf()];
        while let Some(directory) = pending.pop() {
            if !directory.is_dir() || !seen.insert(fs::canonicalize(&directory)?) {
                continue;
            }
            for entry in fs::read_dir(&directory)? {
                let path = entry?.path();
                let source = path
                    .extension()
                    .is_some_and(|extension| extension == "wire");
                if path.is_file() && source {
                    return Ok(true);
                }
                pending.push(path);
            }
        }
        Ok(false)
    }

    fn write(path: &Path, text: &str) -> Result<(), String> {
        fs::write(path, text).map_err(|error| cannot("write", path, error))
    }

    fn cannot(action: &str, path: &Path, error: std::io::Error) -> String {
        format!("cannot {action} `{}`: {error}", path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Result<Manifest, SpoolError> {
        manifest(SourceId::new(0), text)
    }

    fn invalid(text: &str) -> String {
        invalid_at(text).0
    }

    /// The message of the `InvalidSpool` that `text` gives, and the text its span covers.
    fn invalid_at(text: &str) -> (String, &str) {
        match parsed(text) {
            Err(SpoolError::Invalid { message, span }) => {
                (message, &text[span.start as usize..span.end as usize])
            }
            other => panic!("expected `InvalidSpool`, got {other:?}"),
        }
    }

    fn names(manifest: &Manifest) -> Vec<&str> {
        manifest
            .targets
            .iter()
            .map(|target| target.name.as_str())
            .collect()
    }

    #[test]
    fn reads_the_name_and_targets() {
        let text = "[spool]
name = \"blinky\"
default = \"board\"

[target.wide]
top = \"a::Core::<32>\"

[target.board]
top = 'Top'
";
        let manifest = parsed(text).unwrap();
        assert_eq!(manifest.name, Symbol::from("blinky"));
        assert_eq!(names(&manifest), ["board", "wide"]);
        assert_eq!(manifest.default.as_deref(), Some("board"));

        let wide = &manifest.targets[1].top;
        assert_eq!(wide.path, [Symbol::from("a"), Symbol::from("Core")]);
        assert_eq!(wide.arguments.len(), 1);
        let span = |span: Span| &text[span.start as usize..span.end as usize];
        assert_eq!(span(wide.span), "\"a::Core::<32>\"");
        let crate::ast::GenericArg::Const(argument) = &wide.arguments[0] else {
            panic!("a constant argument");
        };
        assert_eq!(span(argument.span), "32");
        let board = &manifest.targets[0].top;
        assert_eq!(board.path, [Symbol::from("Top")]);

        // A string with escape sequences gives every part the string's span.
        let escaped = "[spool]\nname = \"x\"\n[target.t]\ntop = \"Core::<\\u0033>\"\n";
        let manifest = parsed(escaped).unwrap();
        let top = &manifest.targets[0].top;
        let crate::ast::GenericArg::Const(argument) = &top.arguments[0] else {
            panic!("a constant argument");
        };
        assert_eq!(argument.span, top.span);
        assert_eq!(
            &escaped[top.span.start as usize..top.span.end as usize],
            "\"Core::<\\u0033>\""
        );

        let none = parsed("[spool]\nname = \"x\"\n").unwrap();
        assert!(none.targets.is_empty());
        assert_eq!(none.default, None);
    }

    #[test]
    fn reads_the_top_module_name() {
        let text = "[spool]\nname = \"x\"\n[target.t]\ntop = \"Core::<4>\"\nname = \"core_4\"\n";
        let manifest = parsed(text).unwrap();
        let given = manifest.targets[0].top_name.as_ref().unwrap();
        assert_eq!(given.name, Symbol::from("core_4"));
        assert_eq!(
            &text[given.span.start as usize..given.span.end as usize],
            "\"core_4\""
        );
        let without = parsed("[spool]\nname = \"x\"\n[target.t]\ntop = \"Core\"\n").unwrap();
        assert_eq!(without.targets[0].top_name, None);

        let target =
            |name: &str| format!("[spool]\nname = \"x\"\n[target.t]\ntop = \"A\"\nname = {name}\n");
        let manifest = parsed(&target("\"_a$b_1\"")).unwrap();
        let given = manifest.targets[0].top_name.as_ref().unwrap();
        assert_eq!(given.name, Symbol::from("_a$b_1"));

        let text = target("\"1x\"");
        let (message, at) = invalid_at(&text);
        assert_eq!(message, "`1x` is not a Verilog identifier");
        assert_eq!(at, "\"1x\"");
        assert_eq!(invalid(&target("\"\"")), "`` is not a Verilog identifier");
        assert_eq!(
            invalid(&target("\"a-b\"")),
            "`a-b` is not a Verilog identifier"
        );
        assert_eq!(
            invalid(&target("\"begin\"")),
            "`begin` is a Verilog keyword"
        );
        assert_eq!(
            invalid(&target("\"logic\"")),
            "`logic` is a Verilog keyword"
        );
        assert_eq!(
            invalid(&target("\"mailbox\"")),
            "`mailbox` is a reserved name"
        );
        assert_eq!(
            invalid(&target("\"process\"")),
            "`process` is a reserved name"
        );
        assert_eq!(invalid(&target("4")), "`name` is not a string");
    }

    #[test]
    fn picks_a_target() {
        let one = parsed("[spool]\nname = \"x\"\n[target.only]\ntop = \"A\"\n").unwrap();
        let picked = |manifest: &Manifest, name| {
            manifest
                .target(name)
                .map(|target| target.map(|target| target.name.clone()))
        };
        assert_eq!(picked(&one, None), Ok(Some("only".to_owned())));
        assert_eq!(picked(&one, Some("only")), Ok(Some("only".to_owned())));
        assert_eq!(
            picked(&one, Some("other")),
            Err("no target named `other`: the spool's targets are `only`".to_owned())
        );

        let two = "[spool]\nname = \"x\"\ndefault = \"b\"\n[target.a]\ntop = \"A\"\n[target.b]\ntop = \"B\"\n";
        let two = parsed(two).unwrap();
        assert_eq!(picked(&two, None), Ok(Some("b".to_owned())));
        assert_eq!(picked(&two, Some("a")), Ok(Some("a".to_owned())));
        assert_eq!(
            picked(&two, Some("c")),
            Err("no target named `c`: the spool's targets are `a`, `b`".to_owned())
        );

        let none = parsed("[spool]\nname = \"x\"\n").unwrap();
        assert_eq!(picked(&none, None), Ok(None));
        assert_eq!(
            picked(&none, Some("a")),
            Err("no target named `a`: the spool has no targets".to_owned())
        );
    }

    #[test]
    fn rejects_invalid_targets() {
        let spool = "[spool]\nname = \"x\"\n";
        let with = |rest: &str| format!("{spool}{rest}");

        let cases = [
            (
                with("[target.\"a b\"]\ntop = \"A\"\n"),
                "`a b` is not a target name",
                "\"a b\"",
            ),
            (
                with("[target.\"\"]\ntop = \"A\"\n"),
                "`` is not a target name",
                "\"\"",
            ),
            (with("[target.a]\n"), "target `a` has no key `top`", "a"),
            (
                with("[target.a]\ntop = \"A\"\nfamily = \"ice40\"\n"),
                "unknown key `family`",
                "family",
            ),
            (with("[target.a]\ntop = 3\n"), "`top` is not a string", "3"),
            (
                format!("target = 3\n{spool}"),
                "`target` is not a table",
                "3",
            ),
            (with("[target]\na = 3\n"), "`target.a` is not a table", "3"),
            (
                with("[target.a]\ntop = \"a::\"\n"),
                "`a::` is not a top module path: expected `<`, found end of file",
                "\"a::\"",
            ),
            (
                "[spool]\nname = \"x\"\ndefault = \"b\"\n[target.a]\ntop = \"A\"\n".to_owned(),
                "no target named `b`",
                "\"b\"",
            ),
            (
                "[spool]\nname = \"x\"\ndefault = \"b\"\n".to_owned(),
                "no target named `b`",
                "\"b\"",
            ),
            (
                with("[target.a]\ntop = \"A\"\n[target.b]\ntop = \"B\"\n"),
                "missing key `default`, which the spool needs with several targets",
                "spool",
            ),
            (
                "[spool]\nname = \"x\"\ntop = \"Top\"\n".to_owned(),
                "unknown key `top`: a top module goes in a `[target.NAME]` table",
                "top",
            ),
        ];
        for (text, message, at) in cases {
            assert_eq!(invalid_at(&text), (message.to_owned(), at), "{text}");
        }

        let named = "[spool]\nname = \"x\"\ndefault = \"top\"\n[target.arty-a7_2]\ntop = \"A\"\n[target.top]\ntop = \"B\"\n";
        assert_eq!(names(&parsed(named).unwrap()), ["arty-a7_2", "top"]);
    }

    #[test]
    fn rejects_invalid_manifests() {
        assert_eq!(invalid("[spool]\n"), "missing key `name`");
        assert_eq!(invalid("name = \"x\"\n"), "unknown table `name`");
        assert_eq!(invalid(""), "missing table `[spool]`");
        assert_eq!(
            invalid("[spool]\nname = \"x\"\nversion = \"1\"\n"),
            "unknown key `version`"
        );
        assert_eq!(invalid("[spool]\nname = 3\n"), "`name` is not a string");
        assert_eq!(
            invalid("[spool]\nname = \"my-chip\"\n"),
            "`my-chip` is not an identifier"
        );
        assert_eq!(
            invalid("[spool]\nname = \"module\"\n"),
            "`module` is a keyword"
        );
        assert_eq!(
            invalid("[spool]\nname = \"std\"\n"),
            "`std` is the standard library's name"
        );
        assert!(!invalid("[spool\n").is_empty());
    }

    #[test]
    fn checks_package_names() {
        assert_eq!(name_problem("alu"), None);
        assert_eq!(name_problem("_x2"), None);
        assert_eq!(name_problem("2x"), Some("is not an identifier"));
        assert_eq!(name_problem("my-file"), Some("is not an identifier"));
        assert_eq!(name_problem("_"), Some("is not an identifier"));
        assert_eq!(name_problem("fn"), Some("is a keyword"));
        assert_eq!(name_problem("/// x"), Some("is not an identifier"));
        assert_eq!(name_problem("5"), Some("is not an identifier"));
        assert_eq!(name_problem("root"), Some("is reserved"));
        assert_eq!(name_problem("semaphore"), Some("is reserved"));
        assert_eq!(name_problem(""), Some("is not an identifier"));
    }

    /// A new, empty directory for test `name`.
    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("wire-spool-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn maps_files_under_src_to_packages() {
        let root = scratch("packages");
        for (path, text) in [
            (
                "wire.toml",
                "[spool]\nname = \"chip\"\n[target.t]\ntop = \"core::Top\"\n",
            ),
            ("src/zeta.wire", ""),
            ("src/root.wire", ""),
            ("src/alu.wire", ""),
            ("src/alu/ops.wire", ""),
            ("src/deep/inner/leaf.wire", ""),
            ("src/notes.txt", ""),
            ("src/.hidden.wire", ""),
            ("src/.cache/x.wire", ""),
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        let mut sources = SourceMap::default();
        let spool = load(&root, &mut sources).unwrap();
        let packages: Vec<String> = spool
            .files
            .iter()
            .map(|file| {
                let path: Vec<&str> = file.package.iter().map(Symbol::as_str).collect();
                path.join("::")
            })
            .collect();
        assert_eq!(
            packages,
            ["", "alu", "alu::ops", "deep::inner::leaf", "zeta"]
        );
        assert_eq!(spool.files[2].directory, root.join("src/alu"));
        assert_eq!(spool.directory.as_deref(), Some(root.as_path()));
        let manifest = spool.manifest.unwrap();
        let top = &manifest.targets[0].top.path;
        assert_eq!(top, &[Symbol::from("core"), Symbol::from("Top")]);

        let nested = root.join("src/alu/ops");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(find(&nested), Some(PathBuf::from("../../..")));
        assert_eq!(find(&root), Some(PathBuf::new()));

        fs::write(root.join("src/my-file.wire"), "").unwrap();
        let mut sources = SourceMap::default();
        match load(&root, &mut sources) {
            Err(SpoolError::Command(message)) => assert!(
                message.ends_with("`my-file` is not an identifier, so it cannot name a package"),
                "{message}"
            ),
            other => panic!("{other:?}"),
        }

        fs::remove_file(root.join("src/my-file.wire")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("..", root.join("src/alu/up")).unwrap();
            let mut sources = SourceMap::default();
            match load(&root, &mut sources) {
                Err(SpoolError::Command(message)) => assert!(
                    message.ends_with(&format!(
                        "`{}` and `{}` are the same directory",
                        root.join("src").display(),
                        root.join("src/alu/up").display()
                    )),
                    "{message}"
                ),
                other => panic!("{other:?}"),
            }
            fs::remove_file(root.join("src/alu/up")).unwrap();
        }

        fs::write(root.join("src/alu/root.wire"), "").unwrap();
        let mut sources = SourceMap::default();
        match load(&root, &mut sources) {
            Err(SpoolError::Command(message)) => assert!(
                message.ends_with("`root` is reserved, so it cannot name a package"),
                "{message}"
            ),
            other => panic!("{other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scaffolds_spools() {
        let root = scratch("scaffold");

        let blinky = root.join("blinky");
        assert_eq!(
            scaffold::new(&blinky, None).unwrap(),
            Symbol::from("blinky")
        );
        let manifest = fs::read_to_string(blinky.join(MANIFEST)).unwrap();
        assert_eq!(manifest, "[spool]\nname = \"blinky\"\n");
        let root_file = fs::read_to_string(blinky.join("src/root.wire")).unwrap();
        crate::compile::compile(SourceId::new(0), &root_file).expect("the starter module compiles");
        let gitignore = fs::read_to_string(blinky.join(".gitignore")).unwrap();
        assert_eq!(gitignore, "/build/\n");
        assert_eq!(
            scaffold::new(&blinky, None).unwrap_err(),
            format!("`{}` already exists", blinky.display())
        );

        let named = root.join("my-dir");
        assert!(
            scaffold::new(&named, None)
                .unwrap_err()
                .ends_with("use `--name NAME`")
        );
        assert_eq!(
            scaffold::new(&named, Some("chip")).unwrap(),
            Symbol::from("chip")
        );

        // `init` keeps the sources that are there and writes no `root.wire`.
        let existing = root.join("existing");
        fs::create_dir_all(existing.join("src/a")).unwrap();
        fs::write(existing.join("src/a/b.wire"), "// mine\n").unwrap();
        assert_eq!(
            scaffold::init(&existing, None).unwrap(),
            Symbol::from("existing")
        );
        assert!(!existing.join("src/root.wire").exists());
        assert!(existing.join(".gitignore").is_file());
        assert_eq!(
            fs::read_to_string(existing.join("src/a/b.wire")).unwrap(),
            "// mine\n"
        );
        assert!(
            scaffold::init(&existing, None)
                .unwrap_err()
                .ends_with("already exists")
        );

        let fresh = root.join("fresh");
        fs::create_dir_all(&fresh).unwrap();
        fs::write(fresh.join(".gitignore"), "/target/\n").unwrap();
        scaffold::init(&fresh, None).unwrap();
        assert!(fresh.join("src/root.wire").is_file());
        let gitignore = fs::read_to_string(fresh.join(".gitignore")).unwrap();
        assert_eq!(gitignore, "/target/\n", "an existing `.gitignore` stays");

        // The name comes from the directory `..` leads to.
        let parent = root.join("parent");
        fs::create_dir_all(parent.join("inner")).unwrap();
        assert_eq!(
            scaffold::init(&parent.join("inner/.."), None).unwrap(),
            Symbol::from("parent")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
