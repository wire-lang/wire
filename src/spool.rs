//! Spools: `wire.toml`, finding the sources under `src/`, and the
//! package each file is.

use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use toml::de::{DeTable, DeValue};

use crate::lexer::{Symbol, Token, lex};
use crate::source::{SourceId, SourceMap, Span, Spanned};

/// The file that marks a spool's directory.
pub const MANIFEST: &str = "wire.toml";

/// Names no declaration, package or spool may have.
pub const RESERVED_NAMES: [&str; 3] = ["std", "this", "root"];

/// The sources of a spool, or of a single file compiled without one.
#[derive(Debug)]
pub struct Spool {
    /// `None` for a single file.
    pub manifest: Option<Manifest>,
    /// The root package's file first, then the others in the order of their paths.
    pub files: Vec<SpoolFile>,
}

/// What `wire.toml` says.
#[derive(Debug)]
pub struct Manifest {
    #[cfg_attr(not(test), allow(dead_code))]
    pub name: Symbol,
    /// The path `top` holds, with the span of its value.
    pub top: Option<Spanned<Vec<Symbol>>>,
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
    let path = directory.join(MANIFEST);
    let manifest_source = sources.add(path.display().to_string(), read(&path)?);
    let manifest = manifest(manifest_source, &sources.file(manifest_source).text)?;

    let mut found = Vec::new();
    let root = directory.join("src");
    if root.is_dir() {
        collect(&root, &mut Vec::new(), &mut HashMap::new(), &mut found)?;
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
        files,
    })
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
    let identifier = match lex(SourceId::new(0), text) {
        Ok(tokens) => match tokens.as_slice() {
            [token, end] if end.value == Token::Eof => match &token.value {
                Token::Ident(_) => token.span.start == 0 && token.span.end as usize == text.len(),
                _ if text == "_" => false,
                _ => return Some("is a keyword"),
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
    for (key, value) in table.get_ref() {
        match (key.get_ref().as_ref(), value.get_ref()) {
            ("spool", DeValue::Table(settings)) => spool = Some(settings),
            ("spool", _) => {
                return Err(invalid("`spool` is not a table".to_owned(), value.span()));
            }
            (other, _) => {
                return Err(invalid(format!("unknown table `{other}`"), key.span()));
            }
        }
    }
    let Some(spool) = spool else {
        return Err(invalid("missing table `[spool]`".to_owned(), 0..0));
    };

    let mut name = None;
    let mut top = None;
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
            "top" => {
                let segments: Option<Vec<Symbol>> = text
                    .split("::")
                    .map(|segment| match name_problem(segment) {
                        None => Some(Symbol::from(segment)),
                        Some(_) => None,
                    })
                    .collect();
                let Some(segments) = segments else {
                    let message = format!("`{text}` is not a path to a module");
                    return Err(invalid(message, value.span()));
                };
                top = Some(Spanned {
                    value: segments,
                    span: span(value.span()),
                });
            }
            other => return Err(invalid(format!("unknown key `{other}`"), key.span())),
        }
    }

    let Some(name) = name else {
        let header = table
            .get_ref()
            .keys()
            .find(|key| key.get_ref() == "spool")
            .map_or(0..0, |key| key.span());
        return Err(invalid("missing key `name`".to_owned(), header));
    };
    Ok(Manifest { name, top })
}

/// What `wire new` and `wire init` write.
pub mod scaffold {
    use std::collections::HashSet;
    use std::path::Component;

    use super::*;

    const ROOT: &str = "\
#[top]
module Top(en: in bool) -> (count: out u<8>) {
    reg c: u<8> = 0;
    c.next = if en { c +% 1 } else { c };
    count = c;
}
";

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
        match parsed(text) {
            Err(SpoolError::Invalid { message, .. }) => message,
            other => panic!("expected `InvalidSpool`, got {other:?}"),
        }
    }

    #[test]
    fn reads_the_name_and_top() {
        let manifest = parsed("[spool]\nname = \"blinky\"\ntop = \"a::Top\"\n").unwrap();
        assert_eq!(manifest.name, Symbol::from("blinky"));
        let top = manifest.top.unwrap();
        assert_eq!(top.value, vec![Symbol::from("a"), Symbol::from("Top")]);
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
        assert_eq!(
            invalid("[spool]\nname = \"x\"\ntop = \"a::\"\n"),
            "`a::` is not a path to a module"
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
        assert_eq!(name_problem("root"), Some("is reserved"));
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
                "[spool]\nname = \"chip\"\ntop = \"core::Top\"\n",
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
        let top = spool.manifest.unwrap().top.unwrap().value;
        assert_eq!(top, [Symbol::from("core"), Symbol::from("Top")]);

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
        scaffold::init(&fresh, None).unwrap();
        assert!(fresh.join("src/root.wire").is_file());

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
