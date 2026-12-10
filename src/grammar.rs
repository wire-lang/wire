//! The check that the tree-sitter grammar parses every file the compiler
//! parses. Its corpus is the golden corpus, the standard library and its
//! tests, the examples, and the sources the unit tests parse: running the
//! tests with `WIRE_SNIPPETS=DIR` writes each of those to `DIR`.
//!
//! `WIRE_TREE_SITTER` names the grammar's checkout, `../tree-sitter-wire`
//! by default. The check runs its `node_modules/.bin/tree-sitter`, else the
//! `tree-sitter` on `PATH`.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::lexer::lex;
use crate::parser::parse_source_file;
use crate::source::SourceId;

/// The directories of the corpus, relative to the crate.
pub const CORPUS: [&str; 3] = ["tests/golden", "std", "examples"];

/// Writes `text`, a source that parsed, to `WIRE_SNIPPETS` if it is set.
pub fn record(text: &str) {
    let Some(directory) = std::env::var_os("WIRE_SNIPPETS") else {
        return;
    };
    let directory = PathBuf::from(directory);
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let path = directory.join(format!("{:016x}.wire", hasher.finish()));
    fs::create_dir_all(&directory).expect("the snippet directory can be created");
    fs::write(path, text).expect("a snippet can be written");
}

/// Every `.wire` file under `directory`, recursively.
pub fn wire_files(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            wire_files(&path, files);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "wire")
        {
            files.push(path);
        }
    }
}

/// Whether the compiler lexes and parses `text`.
fn parses(text: &str) -> bool {
    let id = SourceId::new(0);
    lex(id, text).is_ok_and(|tokens| parse_source_file(id, tokens).is_ok())
}

#[test]
#[ignore = "needs the tree-sitter CLI and a tree-sitter-wire checkout"]
fn tree_sitter_parses_the_corpus() {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for directory in CORPUS {
        wire_files(&crate_root.join(directory), &mut files);
    }
    if let Some(snippets) = std::env::var_os("WIRE_SNIPPETS") {
        wire_files(Path::new(&snippets), &mut files);
    }
    files.retain(|path| parses(&fs::read_to_string(path).unwrap()));
    files.sort();
    assert!(!files.is_empty(), "the corpus has files");

    let grammar = std::env::var_os("WIRE_TREE_SITTER")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate_root.join("../tree-sitter-wire"));
    let pinned = grammar.join("node_modules/.bin/tree-sitter");
    let cli = match pinned.is_file() {
        true => pinned,
        false => PathBuf::from("tree-sitter"),
    };

    let list = std::env::temp_dir().join(format!("wire-corpus-{}.txt", std::process::id()));
    let paths: Vec<String> = files
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    fs::write(&list, paths.join("\n")).unwrap();
    let output = Command::new(&cli)
        .args(["parse", "--quiet", "--paths"])
        .arg(&list)
        .current_dir(&grammar)
        .output()
        .unwrap_or_else(|error| panic!("cannot run `{}`: {error}", cli.display()));
    fs::remove_file(&list).unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let failures: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("(ERROR") || line.contains("(MISSING"))
        .collect();
    assert!(
        output.status.success() && failures.is_empty(),
        "tree-sitter fails on {} of {} files the compiler parses:\n{}\n{stderr}",
        failures.len(),
        files.len(),
        failures.join("\n"),
    );
}
