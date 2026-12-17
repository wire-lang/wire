//! Completion that adds a `use`, and code actions.

use std::collections::HashMap;
use std::path::PathBuf;

use super::super::actions::{self, Action};
use super::super::analysis::{Analysis, Root};
use super::super::completion::{self, Completion};
use super::{scratch, write};

const ALU: &str = "\
/// An operation.
pub enum Op { Add, Sub, Neg(u<8>), Load { a: u<8> } }
pub const W: uint = 8;
pub module Inv(a: bool, b: bool) -> (y: bool) { y = a & b; }
pub extern module Pll(clk: clock @Sys, en: bool) -> (locked: bool);
";

const BLOCKS: &str = "pub struct Op { x: bool }\n";

/// The analysis of a spool whose `src/root.wire` is `root`, with the
/// packages `alu` and `blocks` and the files `more`, and the path of `root`.
fn spool(name: &str, root: &str, more: &[(&str, &str)]) -> (Analysis, PathBuf) {
    let directory = scratch(name);
    let mut files = vec![
        ("wire.toml", "[spool]\nname = \"chip\"\n"),
        ("src/root.wire", root),
        ("src/alu.wire", ALU),
        ("src/blocks.wire", BLOCKS),
    ];
    files.extend(more);
    write(&directory, &files);
    let analysis = Analysis::new(Root::Spool(directory.clone()), &HashMap::new());
    assert!(analysis.model.is_some(), "{:?}", analysis.diagnostics);
    (analysis, directory.join("src/root.wire"))
}

/// The completions at the `|` in `typed`, which replaces the first
/// `written` in the text of `path`, and that text after the edit.
fn complete(
    analysis: &Analysis,
    path: &PathBuf,
    written: &str,
    typed: &str,
) -> (Vec<Completion>, String) {
    let source = analysis.ids[path];
    let analyzed = &analysis.sources.file(source).text;
    let (before, after) = typed.split_once('|').expect("a cursor");
    let current = analyzed.replacen(written, &format!("{before}{after}"), 1);
    let cursor = analyzed.find(written).expect("the written text") + before.len();
    let model = analysis.model.as_ref().unwrap();
    let found = completion::complete(model, source, analyzed, &current, cursor, true).found;
    (found, current)
}

/// The details of the completions labelled `label` that add a `use`.
fn imported(found: &[Completion], label: &str) -> Vec<String> {
    found
        .iter()
        .filter(|completion| completion.label == label && completion.import.is_some())
        .map(|completion| completion.detail.clone().unwrap_or_default())
        .collect()
}

/// `current` with the `use` that the completion with detail `path` adds.
fn with_import(found: &[Completion], current: &str, path: &str) -> String {
    let import = found
        .iter()
        .find_map(|completion| {
            completion
                .import
                .as_ref()
                .filter(|import| import.path == path)
        })
        .unwrap_or_else(|| panic!("`{path}` is offered"));
    let mut text = current.to_owned();
    text.insert_str(import.at, &import.text);
    text
}

#[test]
fn completion_offers_items_of_other_packages_and_adds_the_use() {
    let root = "\
use std::cdc::Sync2;

#[top]
module Top(x: bool) -> (y: bool) {
    y = x;
}
";
    let (analysis, path) = spool("import-completion", root, &[]);
    let (found, current) = complete(&analysis, &path, "    y = x;", "    let v = |\n    y = x;");
    assert_eq!(imported(&found, "Op"), ["alu::Op", "blocks::Op"]);
    assert_eq!(imported(&found, "W"), ["alu::W"]);
    assert_eq!(imported(&found, "Fifo"), ["std::stream::Fifo"]);
    assert!(imported(&found, "Sync2").is_empty());
    assert!(imported(&found, "Top").is_empty());
    assert!(imported(&found, "Stream").is_empty());

    // Names in scope come first, then the items to import, then keywords.
    let ranks: Vec<u8> = found.iter().map(|completion| completion.rank).collect();
    assert!(ranks.is_sorted());
    let op = found
        .iter()
        .find(|completion| completion.detail.as_deref() == Some("alu::Op"));
    assert_eq!(op.unwrap().documentation.as_deref(), Some("An operation."));

    assert!(
        with_import(&found, &current, "alu::Op")
            .starts_with("use alu::Op;\nuse std::cdc::Sync2;\n\n#[top]")
    );
    assert!(
        with_import(&found, &current, "std::stream::Fifo")
            .starts_with("use std::cdc::Sync2;\nuse std::stream::Fifo;\n\n#[top]")
    );

    let (found, _) = complete(&analysis, &path, "(x: bool)", "(x: |)");
    assert_eq!(imported(&found, "Op"), ["alu::Op", "blocks::Op"]);
    assert_eq!(imported(&found, "Stream"), ["std::stream::Stream"]);
    assert!(imported(&found, "W").is_empty());
}

#[test]
fn a_file_without_a_use_gets_one_before_its_first_item() {
    let root = "\
// The chip.

/// The top.
#[top]
module Top(x: bool) -> (y: bool) {
    y = x;
}
";
    let (analysis, path) = spool("import-first", root, &[]);
    let (found, current) = complete(&analysis, &path, "    y = x;", "    let v = |\n    y = x;");
    assert!(
        with_import(&found, &current, "alu::W")
            .starts_with("// The chip.\n\nuse alu::W;\n\n/// The top.\n#[top]\n")
    );
}

#[test]
fn import_paths_go_around_names_the_file_binds() {
    let root = "\
pub const LIMIT: uint = 3;

#[top]
module Top(x: bool) -> (y: bool) {
    y = x;
}
";
    let other = "\
use blocks as alu;

pub module Other(x: bool) -> (y: bool) {
    y = x;
}
";
    let (analysis, _) = spool("import-paths", root, &[("src/other.wire", other)]);
    let path = analysis
        .ids
        .keys()
        .find(|path| path.ends_with("src/other.wire"))
        .unwrap()
        .clone();
    let (found, current) = complete(&analysis, &path, "    y = x;", "    let v = |\n    y = x;");
    assert_eq!(imported(&found, "Op"), ["blocks::Op", "root::alu::Op"]);
    assert_eq!(imported(&found, "LIMIT"), ["root::LIMIT"]);
    assert!(
        with_import(&found, &current, "root::LIMIT")
            .starts_with("use blocks as alu;\nuse root::LIMIT;\n\npub module")
    );
}

/// The quick fixes of `root.wire` in `analysis` for the range from the
/// start of the `nth` `needle` to its end.
fn fixes(analysis: &Analysis, path: &PathBuf, needle: &str, nth: usize) -> Vec<Action> {
    let source = analysis.ids[path];
    let text = &analysis.sources.file(source).text;
    let start = text.match_indices(needle).nth(nth).expect("the needle").0 as u32;
    let model = analysis.model.as_ref().unwrap();
    actions::actions(
        model,
        &analysis.diagnostics,
        source,
        text,
        start,
        start + needle.len() as u32,
    )
}

/// The text of `path` with `action` applied.
fn applied(analysis: &Analysis, path: &PathBuf, action: &Action) -> String {
    let mut text = analysis.sources.file(analysis.ids[path]).text.clone();
    let mut edits = action.edits.clone();
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.0));
    for (start, end, inserted) in edits {
        text.replace_range(start..end, &inserted);
    }
    text
}

/// The code of the diagnostic `action` fixes.
fn fixed_code<'a>(analysis: &'a Analysis, action: &Action) -> Option<&'a str> {
    action.fixes.map(|number| analysis.diagnostics[number].code)
}

#[test]
fn an_unknown_name_is_imported() {
    let root = "\
#[top]
module Top(x: bool) -> (y: u<8>) {
    y = W;
}
";
    let (analysis, path) = spool("action-import", root, &[]);
    let found = fixes(&analysis, &path, "W", 0);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Import `alu::W`");
    assert_eq!(fixed_code(&analysis, &found[0]), Some("UnknownName"));
    assert!(applied(&analysis, &path, &found[0]).starts_with("use alu::W;\n\n#[top]"));
}

#[test]
fn unused_imports_are_removed() {
    let root = "\
use alu::{Op, W};
use std::cdc::*;
use blocks::Op as Thing;
use std::{fsm::{Mealy}, reduce::tree};

#[top]
module Top(op: Op) -> (y: bool) {
    y = op == Op::Add;
}

module Spare<const N: uint>() -> (y: u<8>) {
    y = tree();
}
";
    let (analysis, path) = spool("action-remove", root, &[]);
    let remove = |needle: &str| {
        let found = fixes(&analysis, &path, needle, 0);
        assert_eq!(found.len(), 1, "{needle}: {found:?}");
        assert_eq!(found[0].title, "Remove unused import");
        assert_eq!(fixed_code(&analysis, &found[0]), Some("UnusedImport"));
        applied(&analysis, &path, &found[0])
    };
    assert!(remove("W}").starts_with("use alu::{Op};\nuse std::cdc::*;\n"));
    assert!(remove("std::cdc::*").starts_with("use alu::{Op, W};\nuse blocks::Op as Thing;\n"));
    assert!(remove("blocks::Op as Thing").contains("use std::cdc::*;\nuse std::{fsm"));
    assert!(remove("Mealy").contains("use std::{reduce::tree};\n"));
}

#[test]
fn missing_inputs_are_connected() {
    let root = "\
use alu::{Inv, Pll};

#[top]
module Top(a: bool, x: bool) -> (y: bool, z: bool, w: bool, v: bool) {
    let i = Inv();
    let j = Inv(x);
    let k = Inv(b: x);
    let p = Pll();
    y = i.y;
    z = j.y;
    w = k.y;
    v = p.locked;
}
";
    let (analysis, path) = spool("action-connect", root, &[]);
    let connect = |needle: &str| {
        let found = fixes(&analysis, &path, needle, 0);
        let action = found
            .iter()
            .find(|action| action.title == "Connect missing inputs")
            .unwrap_or_else(|| panic!("{needle}: {found:?}"));
        assert_eq!(fixed_code(&analysis, action), Some("UndrivenSignal"));
        let text = applied(&analysis, &path, action);
        let line = text
            .lines()
            .find(|line| line.contains(needle.split('(').next().unwrap()))
            .unwrap();
        line.trim().to_owned()
    };
    assert_eq!(connect("let i = Inv()"), "let i = Inv(a: a, b: dontcare);");
    assert_eq!(connect("let j = Inv(x)"), "let j = Inv(x, dontcare);");
    assert_eq!(connect("let k = Inv(b: x)"), "let k = Inv(b: x, a: a);");
    assert_eq!(connect("let p = Pll()"), "let p = Pll(en: dontcare);");
    assert!(fixes(&analysis, &path, "y = i.y", 0).is_empty());
}

#[test]
fn missing_arms_are_added() {
    let root = "\
use alu::Op;

#[top]
module Top(op: Op) -> (y: bool, z: bool, w: bool, v: u<2>) {
    y = match op {
        Op::Add => true,
        Op::Neg(0) | Op::Sub => false,
    };
    z = match op {};
    w = match op {
        Op::Add => true
    };
    comb {
        v = 0;
        match op {
            alu::Op::Sub => { v = 1; }
        }
    }
}
";
    let (analysis, path) = spool("action-arms", root, &[]);
    let arms = |needle: &str, nth: usize| {
        let found = fixes(&analysis, &path, needle, nth);
        let action = found
            .iter()
            .find(|action| action.title == "Add missing arms")
            .unwrap_or_else(|| panic!("{needle}: {found:?}"));
        applied(&analysis, &path, action)
    };
    assert!(arms("match op", 0).contains(
        "        Op::Neg(0) | Op::Sub => false,
        Op::Load { .. } => dontcare,
    };"
    ));
    assert!(arms("match op", 1).contains(
        "    z = match op {
        Op::Add => dontcare,
        Op::Sub => dontcare,
        Op::Neg(_) => dontcare,
        Op::Load { .. } => dontcare,
    };"
    ));
    assert!(arms("match op", 2).contains(
        "        Op::Add => true,
        Op::Sub => dontcare,"
    ));
    assert!(arms("match op", 3).contains(
        "            alu::Op::Sub => { v = 1; }
            alu::Op::Add => {}
            alu::Op::Neg(_) => {}
            alu::Op::Load { .. } => {}
        }"
    ));
    // Inside an arm, only the diagnostic of the `match` offers its arms.
    let inside = fixes(&analysis, &path, "Op::Add => true,", 0);
    assert_eq!(inside.len(), 1);
    assert_eq!(
        fixed_code(&analysis, &inside[0]),
        Some("NonExhaustiveMatch")
    );
    let source = analysis.ids[&path];
    let text = &analysis.sources.file(source).text;
    let arm = text.find("alu::Op::Sub").unwrap() as u32;
    let model = analysis.model.as_ref().unwrap();
    assert!(actions::actions(model, &[], source, text, arm, arm).is_empty());
}

#[test]
fn a_match_that_takes_every_value_gets_no_arms() {
    let root = "\
use alu::Op;

#[top]
module Top(op: Op) -> (y: bool) {
    y = match op {
        Op::Add => true,
        other => false,
    };
}
";
    let (analysis, path) = spool("action-no-arms", root, &[]);
    assert!(fixes(&analysis, &path, "match op", 0).is_empty());
}

#[test]
fn the_server_answers_code_actions_with_edits() {
    let root = super::scratch("action-server");
    let uri = lsp_types::Url::from_file_path(root.join("main.wire")).unwrap();
    let text = "\
module Inv(a: bool) -> (y: bool) { y = !a; }

#[top]
module Top(a: bool) -> (y: bool) {
    let i = Inv();
    y = i.y;
}
";
    let (client, serving) = super::serve();
    super::open(&client, &uri, text);
    let at = super::position_after(text, "Inv(", 1);
    let ask = |id: i32| {
        super::request(
            &client,
            id,
            "textDocument/codeAction",
            serde_json::json!({
                "textDocument": { "uri": uri },
                "range": { "start": at, "end": at },
                "context": { "diagnostics": [] },
            }),
        )
        .0
    };
    let found = ask(1);
    assert_eq!(found[0]["title"], "Connect missing inputs");
    assert_eq!(found[0]["kind"], "quickfix");
    assert_eq!(found[0]["diagnostics"][0]["code"], "UndrivenSignal");
    let edit = &found[0]["edit"]["changes"][uri.as_str()][0];
    assert_eq!(edit["newText"], "a: a");
    assert_eq!(edit["range"]["start"], at);

    // A completion that imports carries the `use` as an additional edit.
    let typing = text.replace("    y = i.y;", "    let f = Fif\n    y = i.y;");
    super::change(&client, &uri, 2, &typing);
    let (completions, _) = super::request(
        &client,
        2,
        "textDocument/completion",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": super::position_after(&typing, "= Fif", 0),
        }),
    );
    let items = completions.as_array().unwrap();
    let fifo = items.iter().find(|item| item["label"] == "Fifo").unwrap();
    assert_eq!(fifo["detail"], "std::stream::Fifo");
    let added = &fifo["additionalTextEdits"][0];
    assert_eq!(added["newText"], "use std::stream::Fifo;\n\n");
    assert_eq!(
        added["range"]["start"],
        serde_json::json!({ "line": 0, "character": 0 })
    );

    // Text that does not parse gets none.
    assert_eq!(ask(3), serde_json::Value::Null);

    super::stop(&client, 4, serving);
}

#[test]
fn added_arms_keep_the_comma_and_the_comment_of_the_last_arm() {
    let root = "\
use alu::Op;

#[top]
module Top(op: Op, x: bool) -> (y: bool, v: bool) {
    y = match op {
        Op::Add => true, // fast
    };
    comb {
        v = false;
        match op {
            Op::Sub => x
        }
    }
}
";
    let (analysis, path) = spool("action-arms-comma", root, &[]);
    let arms = |nth: usize| {
        let found = fixes(&analysis, &path, "match op", nth);
        let action = found
            .iter()
            .find(|action| action.title == "Add missing arms")
            .unwrap_or_else(|| panic!("{found:?}"));
        applied(&analysis, &path, action)
    };
    assert!(arms(0).contains(
        "        Op::Add => true, // fast
        Op::Sub => dontcare,"
    ));
    assert!(arms(1).contains(
        "            Op::Sub => x,
            Op::Add => {}"
    ));
}

#[test]
fn added_arms_follow_a_comma_after_an_if_arm() {
    let root = "\
use alu::Op;

#[top]
module Top(op: Op, x: bool) -> (y: bool) {
    y = match op {
        Op::Add => if x { true } else { false }
    };
}
";
    let (analysis, path) = spool("action-arms-if", root, &[]);
    let found = fixes(&analysis, &path, "match op", 0);
    let action = found
        .iter()
        .find(|action| action.title == "Add missing arms")
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(applied(&analysis, &path, action).contains(
        "        Op::Add => if x { true } else { false },
        Op::Sub => dontcare,"
    ));
}

#[test]
fn inputs_are_connected_from_inside_a_call_in_the_arguments() {
    let root = "\
use alu::Inv;

fn same(x: bool) -> bool { x }

#[top]
module Top(x: bool) -> (y: bool) {
    let a = Inv(b: same(x));
    y = a.y;
}
";
    let (analysis, path) = spool("action-connect-nested", root, &[]);
    let found = fixes(&analysis, &path, "x))", 0);
    let action = found
        .iter()
        .find(|action| action.title == "Connect missing inputs")
        .unwrap_or_else(|| panic!("{found:?}"));
    // `a` is the instance itself, so the input gets no value.
    assert!(applied(&analysis, &path, action).contains("let a = Inv(b: same(x), a: dontcare);"));
}

#[test]
fn only_a_name_that_starts_a_path_is_imported() {
    let root = "\
use alu::Op;

#[top]
module Top(op: Op) -> (y: bool) {
    y = op == Op::W;
}
";
    let (analysis, path) = spool("action-import-member", root, &[]);
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "UnknownName"),
        "{:?}",
        analysis.diagnostics
    );
    assert!(fixes(&analysis, &path, "W;", 0).is_empty());
}
