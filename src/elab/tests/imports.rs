use super::*;
use crate::compile::{Source, check_sources};

/// What `wire check` warns about imports in the program `files`, each its
/// package's path and its text: each warning's file, the text its span
/// covers, and its message, in order of position.
fn unused_imports(files: &[(&str, &str)]) -> Vec<(usize, String, String)> {
    let sources: Vec<Source> = files
        .iter()
        .enumerate()
        .map(|(index, (package, text))| Source {
            package: package
                .split("::")
                .filter(|segment| !segment.is_empty())
                .map(Symbol::from)
                .collect(),
            id: SourceId::new(index as u32),
            text,
            directory: std::path::PathBuf::new(),
            file: Symbol::from(""),
        })
        .collect();
    let checked = check_sources(&sources, None, None);
    assert!(checked.errors.is_empty(), "{:?}", checked.errors);
    let mut found: Vec<(usize, u32, String, String)> = checked
        .warnings
        .into_iter()
        .filter(|warning| warning.kind == WarningKind::UnusedImport)
        .map(|warning| {
            let span = warning.span;
            let file = (0..files.len())
                .find(|&file| SourceId::new(file as u32) == span.source)
                .expect("a warning in one of the files");
            let text = &files[file].1[span.start as usize..span.end as usize];
            (file, span.start, text.to_owned(), warning.message)
        })
        .collect();
    found.sort();
    found
        .into_iter()
        .map(|(file, _, text, message)| (file, text, message))
        .collect()
}

fn warned(file: usize, text: &str, message: &str) -> (usize, String, String) {
    (file, text.to_owned(), message.to_owned())
}

const ALU: &str = "pub enum Op { Add, Sub }
pub const W: uint = 8;
pub fn twice(x: u<8>) -> u<8> { x +% x }
pub struct Pair { a: u<8>, b: u<8> }";

#[test]
fn imports_no_word_uses_are_reported() {
    let root = "use alu::{Op, W, twice};
use alu::Pair as P;
use std::cdc::*;
use std::fsm::*;

module Top(op: Op) -> (y: bool) {
    y = match op { Op::Add => true, _ => false };
}";
    assert_eq!(
        unused_imports(&[("", root), ("alu", ALU)]),
        [
            warned(0, "W", "import `W` is never used"),
            warned(0, "twice", "import `twice` is never used"),
            warned(0, "alu::Pair as P", "import `P` is never used"),
            warned(0, "std::cdc::*", "glob import `std::cdc::*` is never used"),
            warned(0, "std::fsm::*", "glob import `std::fsm::*` is never used"),
        ]
    );
}

#[test]
fn every_word_uses_an_import() {
    // Words in a generic module nothing elaborates, in an untaken branch
    // and as the first segment of a path all count.
    let root = "use alu::{Op, W, twice};
use alu::Pair;
use std::cdc::*;

#[top]
module Top(op: Op) -> (y: bool) {
    if false {
        let t = twice(1);
    }
    y = op == Op::Sub;
}

module Spare<const N: uint>() -> (y: u<W>) {
    let s = Sync2(x: true);
    let p: Pair = dontcare;
    y = 0;
}";
    assert_eq!(unused_imports(&[("", root), ("alu", ALU)]), []);
}

#[test]
fn some_words_use_no_import() {
    // A field, a member after `.` or `::`, a port's name and a named
    // argument use nothing, and neither does a name in a comment.
    let root = "use alu::{Op, W, twice};
use alu::Pair;

module Inner(Pair: bool) -> (y: bool) { y = true; }

#[top]
module Top(x: bool) -> (y: bool) {
    // twice
    let i = Inner(Pair: x);
    y = i.y;
}

module Spare<const N: uint>() -> (y: u<8>) {
    y = alu::W + std::Op;
}";
    assert_eq!(
        unused_imports(&[("", root), ("alu", ALU)]),
        [
            warned(0, "Op", "import `Op` is never used"),
            warned(0, "W", "import `W` is never used"),
            warned(0, "twice", "import `twice` is never used"),
            warned(0, "alu::Pair", "import `Pair` is never used"),
        ]
    );
}

#[test]
fn a_glob_is_used_only_through_names_nothing_else_binds() {
    // `Op` is bound by the file's own import, so its words use that import
    // and not the glob.
    let root = "use alu::*;
use alu::Op;

module Top(op: Op) -> (y: bool) {
    y = op == Op::Add;
}";
    assert_eq!(
        unused_imports(&[("", root), ("alu", ALU)]),
        [warned(0, "alu::*", "glob import `alu::*` is never used")]
    );
}

#[test]
fn re_exports_and_std_are_never_reported() {
    let root = "pub use alu::Op;
pub use alu::*;
use b::Thing;

module Top(x: bool) -> (y: bool) {
    y = x;
}";
    let b = "pub use alu::W as Thing;";
    assert_eq!(
        unused_imports(&[("", root), ("alu", ALU), ("b", b)]),
        [warned(0, "b::Thing", "import `Thing` is never used")]
    );
}

#[test]
fn an_underscore_does_not_silence_an_import() {
    let root = "use alu::Op as _Op;

module Top(x: bool) -> (y: bool) {
    y = x;
}";
    assert_eq!(
        unused_imports(&[("", root), ("alu", ALU)]),
        [warned(0, "alu::Op as _Op", "import `_Op` is never used")]
    );
}

#[test]
fn list_entries_are_reported_with_their_prefix_as_written() {
    let root = "use std::{cdc::*, fsm::{Mealy, Moore}};

#[top]
module Top(x: bool) -> (y: bool) {
    y = x;
}

module Spare<const N: uint>() -> (y: u<8>) {
    y = Moore();
}";
    assert_eq!(
        unused_imports(&[("", root)]),
        [
            warned(0, "cdc::*", "glob import `std::cdc::*` is never used"),
            warned(0, "Mealy", "import `Mealy` is never used"),
        ]
    );
}

#[test]
fn another_use_uses_an_import() {
    // `use std::fsm;` is used by the path of the next `use`, but
    // `use std::cdc;` is not used by its own path.
    let root = "use std::fsm;
use fsm::Moore;
use std::cdc;

#[top]
module Top(x: bool) -> (y: bool) {
    y = x;
}

module Spare<const N: uint>() -> (y: u<8>) {
    y = Moore();
}";
    assert_eq!(
        unused_imports(&[("", root), ("alu", ALU)]),
        [warned(0, "std::cdc", "import `cdc` is never used")]
    );
}
