//! Signature help, document highlight, rename, symbols and inlay hints.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use crate::source::Span;

use lsp_server::Connection;
use lsp_types::Url;

use super::super::Server;
use super::super::analysis::{Analysis, Root};
use super::super::features;
use super::super::hints;
use super::super::rename;
use super::super::signature::{self, Help};
use super::super::symbols::{self, Outline};
use super::super::text::Encoding;
use super::{CLIENT, Fixture, find, open, position_after, request, scratch, stop, write};

const DESIGN: &str = "\
/// Counts enabled cycles.
module Counter<const W: uint>(
    /// Counts when set.
    en: bool,
    clear: bool,
) -> (count: u<W>, wrap: bool) {
    reg c: u<W> = 0;
    c.next = if clear { 0 } else if en { c +% 1 } else { c };
    count = c;
    wrap = c == 0;
}

extern module Pll(clk: clock @Sys, en: bool) -> (locked: bool);

fn twice(x: u<8>, y: u<8>) -> u<9> {
    x + y
}

#[top]
module Top(a: bool, b: u<8>) -> (y: u<9>, z: bool) {
    let ctr = Counter::<4>(en: a, clear: false);
    let pll = Pll(a);
    y = twice(b, b);
    z = ctr.wrap & pll.locked;
}
";

/// The signature help in `current` with the cursor at its `|`.
fn help_at(fixture: &Fixture, current: &str) -> Option<Help> {
    let cursor = current.find('|').expect("a cursor");
    let current = current.replacen('|', "", 1);
    signature::help(
        fixture.model(),
        fixture.source,
        &fixture.text,
        &current,
        cursor,
    )
}

/// The help's label with the active parameter in brackets.
fn shown(help: &Help) -> String {
    let mut label = help.label.clone();
    if let Some((start, end, _)) = help.active.and_then(|active| help.parameters.get(active)) {
        label.insert(*end, ']');
        label.insert(*start, '[');
    }
    label
}

/// The text of `DESIGN` with `written` replaced by `typed`, which holds the cursor.
fn typing(written: &str, typed: &str) -> String {
    assert!(DESIGN.contains(written), "{written}");
    DESIGN.replacen(written, typed, 1)
}

#[test]
fn signature_help_shows_the_header_and_the_argument_at_the_cursor() {
    let fixture = Fixture::new(DESIGN);
    let help = help_at(&fixture, &typing("en: a, clear", "en: a, |clear")).unwrap();
    assert_eq!(
        shown(&help),
        "module Counter<const W: uint>(en: bool, [clear: bool]) -> (count: u<W>, wrap: bool)"
    );
    assert_eq!(
        help.documentation.as_deref(),
        Some("Counts enabled cycles.")
    );
    assert_eq!(help.parameters[0].2.as_deref(), Some("Counts when set."));

    // Named arguments: the one the argument names, else the first not written.
    let help = help_at(&fixture, &typing("en: a, clear", "en: a|, clear")).unwrap();
    assert_eq!(help.active, Some(0));
    let help = help_at(
        &fixture,
        &typing("(en: a, clear: false)", "(clear: false, |)"),
    )
    .unwrap();
    assert_eq!(help.active, Some(0));
    let help = help_at(&fixture, &typing("(en: a, clear: false)", "(|)")).unwrap();
    assert_eq!(help.active, Some(0));

    // Positional arguments of a function, inside a nested expression.
    let help = help_at(&fixture, &typing("twice(b, b)", "twice(b, (b + |)")).unwrap();
    assert_eq!(shown(&help), "fn twice(x: u<8>, [y: u<8>]) -> u<9>");

    // Generic arguments that are generic types themselves, inside another call.
    let typed = typing(
        "y = twice(b, b);",
        "y = twice(b, Counter::<[u<4>; 2], s<3>>(en: a, |",
    );
    let help = help_at(&fixture, &typed).unwrap();
    assert_eq!(
        shown(&help),
        "module Counter<const W: uint>(en: bool, [clear: bool]) -> (count: u<W>, wrap: bool)"
    );

    // An extern module's clock takes no argument.
    let help = help_at(&fixture, &typing("Pll(a)", "Pll(|a)")).unwrap();
    assert_eq!(
        shown(&help),
        "extern module Pll(clk: clock @Sys, [en: bool]) -> (locked: bool)"
    );
}

#[test]
fn signature_help_needs_the_arguments_of_a_call() {
    let fixture = Fixture::new(DESIGN);
    for (written, typed) in [
        // A declaration's own ports.
        ("(a: bool, b: u<8>)", "(a: bool, |b: u<8>)"),
        // A block inside the arguments.
        ("twice(b, b)", "twice(if a { | } else { b }, b)"),
        // Generic arguments.
        ("Counter::<4>", "Counter::<|4>"),
        // A comment.
        ("twice(b, b);", "twice(b, b); // |"),
    ] {
        let current = typing(written, typed);
        assert_eq!(help_at(&fixture, &current), None, "{typed}");
    }

    // Text that no longer parses still has its arguments.
    let help = help_at(&fixture, &typing("y = twice(b, b);", "y = twice(b, |")).unwrap();
    assert_eq!(help.active, Some(1));
}

#[test]
fn an_argument_that_fills_no_parameter_has_none_active() {
    let fixture = Fixture::new(DESIGN);
    for (written, typed) in [
        ("twice(b, b)", "twice(b, b, |)"),
        ("(en: a, clear: false)", "(en: a, clr: |)"),
    ] {
        let help = help_at(&fixture, &typing(written, typed)).unwrap();
        assert_eq!(help.active, None, "{typed}");
    }

    let mut result = serde_json::json!({
        "signatures": [{ "label": "fn f(x: bool)", "parameters": [{ "label": [5, 12] }], "activeParameter": 1 }],
        "activeSignature": 0,
        "activeParameter": 1,
    });
    super::super::no_active_parameter(&mut result);
    assert_eq!(
        result["signatures"][0]["activeParameter"],
        serde_json::Value::Null
    );
    assert_eq!(result["activeParameter"], serde_json::Value::Null);
    let mut result = serde_json::json!({
        "signatures": [{ "label": "fn f(x: bool)", "parameters": [{ "label": [5, 12] }], "activeParameter": 0 }],
        "activeParameter": 0,
    });
    super::super::no_active_parameter(&mut result);
    assert_eq!(result["activeParameter"], 0);
}

#[test]
fn highlights_mark_the_declaration_and_assignments_as_writes() {
    let fixture = Fixture::new(DESIGN);
    let offset = find(DESIGN, "c +% 1", 0);
    let found: Vec<(String, bool)> = features::highlights(fixture.model(), fixture.source, offset)
        .into_iter()
        .map(|(span, write)| (super::line_of(DESIGN, span.start).to_owned(), write))
        .collect();
    let next = "c.next = if clear { 0 } else if en { c +% 1 } else { c };";
    assert_eq!(
        found,
        [
            ("reg c: u<W> = 0;".to_owned(), true),
            (next.to_owned(), true),
            (next.to_owned(), false),
            (next.to_owned(), false),
            ("count = c;".to_owned(), false),
            ("wrap = c == 0;".to_owned(), false),
        ]
    );
}

#[test]
fn shorthand_fields_of_patterns_are_uses_of_the_field() {
    let text = "\
struct Pair { a: u<4>, b: u<4> }

#[top]
module Top(p: Pair) -> (y: u<4>) {
    let Pair { a, b: _ } = p;
    y = a;
}
";
    let fixture = Fixture::new(text);
    let field = find(text, "a: u<4>", 0);
    let uses: Vec<&str> = features::references(fixture.model(), fixture.source, field + 1, true)
        .into_iter()
        .map(|span| super::line_of(text, span.start))
        .collect();
    assert_eq!(
        uses,
        [
            "struct Pair { a: u<4>, b: u<4> }",
            "let Pair { a, b: _ } = p;"
        ]
    );
}

/// The text of the fixture after renaming the `nth` `needle` to `new`, or
/// the error rename gives.
fn renamed(fixture: &Fixture, needle: &str, nth: usize, new: &str) -> Result<String, String> {
    let offset = fixture.find(needle, nth);
    let path = PathBuf::from("/virtual/main.wire");
    let open = HashMap::from([(path.clone(), fixture.text.clone())]);
    let analysis = &fixture.analysis;
    let edits = rename::edits(analysis, fixture.source, offset, new)?;
    rename::check(analysis, &Root::File(path), &open, &edits)?;
    Ok(applied(&fixture.text, &edits))
}

fn applied(text: &str, edits: &[(Span, String)]) -> String {
    let mut text = text.to_owned();
    for (span, replacement) in edits.iter().rev() {
        text.replace_range(span.start as usize..span.end as usize, replacement);
    }
    text
}

#[test]
fn rename_renames_the_declaration_and_its_uses() {
    let fixture = Fixture::new(DESIGN);
    let expected = DESIGN
        .replace("reg c:", "reg n:")
        .replace(
            "c.next = if clear { 0 } else if en { c +% 1 } else { c };",
            "n.next = if clear { 0 } else if en { n +% 1 } else { n };",
        )
        .replace("count = c;", "count = n;")
        .replace("wrap = c == 0;", "wrap = n == 0;");
    assert_eq!(renamed(&fixture, "c +% 1", 0, "n").unwrap(), expected);

    // A port: the named argument and the field read follow.
    let expected = DESIGN
        .replace("    wrap: bool) {", "    done: bool) {")
        .replace(
            "-> (count: u<W>, wrap: bool)",
            "-> (count: u<W>, done: bool)",
        )
        .replace("wrap = c == 0;", "done = c == 0;")
        .replace("ctr.wrap", "ctr.done");
    assert_eq!(
        renamed(&fixture, "wrap: bool", 0, "done").unwrap(),
        expected
    );
    let expected = DESIGN
        .replace("    en: bool,\n", "    enable: bool,\n")
        .replace("else if en {", "else if enable {")
        .replace("(en: a,", "(enable: a,");
    assert_eq!(
        renamed(&fixture, "en: bool", 0, "enable").unwrap(),
        expected
    );
}

#[test]
fn rename_refuses_what_would_change_the_program() {
    let fixture = Fixture::new(DESIGN);
    let refused = |needle: &str, new: &str| renamed(&fixture, needle, 0, new).unwrap_err();

    assert_eq!(refused("c +% 1", "reg"), "`reg` is a keyword");
    assert_eq!(refused("c +% 1", "1c"), "`1c` is not an identifier");
    assert_eq!(
        refused("c +% 1", "clear"),
        "the rename would make an error: `clear` is defined more than once at main.wire:7:9"
    );
    assert_eq!(
        refused("x + y", "y"),
        "the rename would make an error: `y` is defined more than once at main.wire:15:19"
    );

    // A local that shadows a name another name refers to.
    let text = "fn bump(x: u<8>) -> u<8> {\n    let t = x +% 1;\n    t +% x\n}\n";
    let shadowing = Fixture::new(text);
    assert_eq!(
        renamed(&shadowing, "t =", 0, "x").unwrap_err(),
        "after the rename, `x` at main.wire:3:10 would refer to another declaration"
    );
    assert_eq!(refused("+% 1", "n"), "there is no name here to rename");
}

#[test]
fn rename_writes_out_shorthand_fields() {
    let text = "\
struct Pair { a: u<4>, b: u<4> }

#[top]
module Top(p: Pair) -> (y: u<4>) {
    let Pair { a, b: _ } = p;
    y = a;
}
";
    let fixture = Fixture::new(text);
    assert_eq!(
        renamed(&fixture, "a: u<4>", 0, "x").unwrap(),
        text.replace("{ a: u<4>", "{ x: u<4>")
            .replace("Pair { a, b", "Pair { x: a, b")
    );
    assert_eq!(
        renamed(&fixture, "a, b: _", 0, "v").unwrap(),
        text.replace("Pair { a, b", "Pair { a: v, b")
            .replace("y = a;", "y = v;")
    );
}

#[test]
fn rename_on_an_alias_renames_the_alias() {
    let text = "\
use std::math::clog2 as log2;

#[top]
module Top(a: u<{log2(16)}>) -> (y: u<{log2(16)}>) {
    y = a;
}
";
    let fixture = Fixture::new(text);
    assert_eq!(
        renamed(&fixture, "log2(16)", 1, "lg").unwrap(),
        text.replace("as log2", "as lg").replace("log2(", "lg(")
    );
    assert_eq!(
        renamed(&fixture, "clog2", 0, "lg").unwrap_err(),
        "`clog2` is declared in the standard library"
    );
}

#[test]
fn rename_refuses_a_field_read_from_a_value_of_unknown_type() {
    let text = "\
struct Pair { a: u<4>, b: u<4> }

fn pair(x: u<4>) -> Pair {
    Pair { a: x, b: x }
}

module Unused<T>(x: u<4>) -> (y: u<4>) {
    y = pair(x).a;
}

#[top]
module Top(p: Pair) -> (y: u<4>) {
    y = p.a;
}
";
    let fixture = Fixture::new(text);
    assert_eq!(
        renamed(&fixture, "a: u<4>", 0, "x").unwrap_err(),
        "`.a` at main.wire:8:17 reads a value whose type is not known, so renaming `a` could miss it"
    );
}

#[test]
fn rename_follows_the_top_of_each_target() {
    let directory = scratch("rename-top");
    write(
        &directory,
        &[
            (
                "wire.toml",
                "[spool]\nname = \"chip\"\n\n[target.board]\ntop = \"blocks::Blink\"\n",
            ),
            ("src/root.wire", "use blocks::Blink;\n"),
            (
                "src/blocks.wire",
                "pub module Blink(a: bool) -> (y: bool) { y = a; }\n",
            ),
        ],
    );
    let analysis = Analysis::new(Root::Spool(directory.clone()), &HashMap::new());
    assert!(analysis.model.is_some(), "{:?}", analysis.diagnostics);
    let blocks = directory.join("src/blocks.wire");
    let source = analysis.ids[&blocks];
    let text = &analysis.sources.file(source).text;
    let offset = find(text, "Blink", 0);
    let edits = rename::edits(&analysis, source, offset, "Flash").unwrap();
    rename::check(&analysis, &analysis.root, &HashMap::new(), &edits).unwrap();
    let mut files: Vec<(String, String)> = edits
        .iter()
        .map(|(span, _)| span.source)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|source| {
            let path = &analysis.paths[&source];
            let name = path.strip_prefix(&directory).unwrap().display().to_string();
            let mine: Vec<_> = edits
                .iter()
                .filter(|(span, _)| span.source == source)
                .cloned()
                .collect();
            (name, applied(&analysis.sources.file(source).text, &mine))
        })
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            (
                "src/blocks.wire".to_owned(),
                "pub module Flash(a: bool) -> (y: bool) { y = a; }\n".to_owned()
            ),
            (
                "src/root.wire".to_owned(),
                "use blocks::Flash;\n".to_owned()
            ),
            (
                "wire.toml".to_owned(),
                "[spool]\nname = \"chip\"\n\n[target.board]\ntop = \"blocks::Flash\"\n".to_owned()
            ),
        ]
    );

    let root = analysis.ids[&directory.join("src/root.wire")];
    let package = find(&analysis.sources.file(root).text, "blocks", 0);
    assert_eq!(
        rename::prepare(&analysis, root, package).unwrap_err(),
        "package `blocks` is named by its file, so rename the file"
    );
}

#[test]
fn a_top_names_a_private_module_or_one_of_any_package() {
    let directory = scratch("rename-private-top");
    let manifest = "[spool]\nname = \"chip\"\ndefault = \"a\"\n\n[target.a]\ntop = \"blocks::Wink\"\n\n[target.b]\ntop = \"Wink\"\n";
    write(
        &directory,
        &[
            ("wire.toml", manifest),
            ("src/root.wire", ""),
            (
                "src/blocks.wire",
                "module Wink(a: bool) -> (y: bool) { y = a; }\n",
            ),
        ],
    );
    let analysis = Analysis::new(Root::Spool(directory.clone()), &HashMap::new());
    assert!(analysis.model.is_some(), "{:?}", analysis.diagnostics);
    let source = analysis.ids[&directory.join("src/blocks.wire")];
    let offset = find(&analysis.sources.file(source).text, "Wink", 0);
    let edits = rename::edits(&analysis, source, offset, "Glow").unwrap();
    rename::check(&analysis, &analysis.root, &HashMap::new(), &edits).unwrap();
    let toml = analysis.ids[&directory.join("wire.toml")];
    let mine: Vec<_> = edits
        .iter()
        .filter(|(span, _)| span.source == toml)
        .cloned()
        .collect();
    assert_eq!(
        applied(&analysis.sources.file(toml).text, &mine),
        manifest.replace("Wink", "Glow")
    );
}

/// Each symbol of `outline` as `kind name: detail`, indented by depth.
fn outlined(outline: &[Outline], depth: usize, lines: &mut Vec<String>) {
    for symbol in outline {
        let detail = symbol
            .detail
            .as_deref()
            .map_or(String::new(), |detail| format!(": {detail}"));
        lines.push(format!(
            "{}{:?} {}{detail}",
            "  ".repeat(depth),
            symbol.kind,
            symbol.name
        ));
        outlined(&symbol.children, depth + 1, lines);
    }
}

#[test]
fn document_symbols_outline_items_members_and_a_module_body() {
    let text = "\
use std::math::clog2;

struct Pair { a: u<4>, b: u<4> }

enum Op { Add, Load { at: u<4> } }

interface Link { valid: out bool, ready: in bool }

#[top]
module Top(p: Pair, go: bool) -> (y: u<4>, link: Link) {
    const N: uint = 2;
    reg r: u<4> = 0;
    r.next = p.a;
    let Pair { a, b: _ } = p;
    for i in 0..N {
        let t = a;
    }
    let ctr = Twice(x: a);
    comb {
        let s = a;
        y = s;
    }
    link.valid = go;
}

module Twice(x: u<4>) -> (y: u<4>) {
    y = x;
}
";
    let fixture = Fixture::new(text);
    let file = &fixture.model().program.files[0];
    let mut lines = Vec::new();
    outlined(
        &symbols::document(&file.ast, &fixture.model().index),
        0,
        &mut lines,
    );
    assert_eq!(
        lines,
        [
            "Struct Pair",
            "  Field a: u<4>",
            "  Field b: u<4>",
            "Enum Op",
            "  Variant Add",
            "  Variant Load",
            "    Field at: u<4>",
            "Interface Link",
            "  InterfacePort valid: bool",
            "  InterfacePort ready: bool",
            "Module Top",
            "  Input p: Pair",
            "  Input go: bool",
            "  Output y: u<4>",
            "  Output link: Link",
            "  Const N: uint",
            "  Reg r: u<4>",
            "  Let a",
            "  Let t",
            "  Instance ctr",
            "  Let s",
            "Module Twice",
            "  Input x: u<4>",
            "  Output y: u<4>",
        ]
    );
}

#[test]
fn workspace_symbols_match_in_order_ignoring_case() {
    assert!(symbols::matches("fifo", "SyncFifo"));
    assert!(symbols::matches("sf", "SyncFifo"));
    assert!(symbols::matches("", "SyncFifo"));
    assert!(!symbols::matches("fs", "SyncFifo"));
}

#[test]
fn inlay_hints_show_what_every_elaboration_agrees_on() {
    let text = "\
struct Pixel { r: u<8>, g: u<8>, b: u<8> }

module Widen<const W: uint>(x: u<W>) -> (y: u<{W + 1}>) {
    let wide = x + 1;
    let same: u<{W + 1}> = wide;
    y = same;
}

#[top]
module Top(a: u<8>, p: Pixel) -> (y: u<9>, z: u<5>, q: Pixel) {
    let sum = a + 1;
    let (lo, hi) = (a[3:0], a[7:4]);
    let copy = p;
    let named: u<9> = sum;
    let w = Widen::<8>(a);
    y = named ^ w;
    z = Widen::<4>(lo ^ hi);
    q = copy;
}
";
    let fixture = Fixture::new(text);
    assert!(
        fixture.analysis.diagnostics.is_empty(),
        "{:?}",
        fixture.analysis.diagnostics
    );
    let file = &fixture.model().program.files[0];
    let found: Vec<(String, String)> = hints::hints(&file.ast, &fixture.model().facts)
        .into_iter()
        .map(|hint| (fixture.written(hint.after).to_owned(), hint.label))
        .collect();
    let pairs: Vec<(&str, &str)> = found
        .iter()
        .map(|(after, label)| (after.as_str(), label.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("u<{W + 1}>", "@Sys"),
            ("sum", ": u<9> @Sys"),
            ("lo", ": u<4> @Sys"),
            ("hi", ": u<4> @Sys"),
            ("copy", ": Pixel @Sys, 24 bits"),
            ("u<9>", "@Sys"),
        ]
    );
}

#[test]
fn the_server_answers_navigation_requests() {
    let root = scratch("navigation");
    write(
        &root,
        &[
            ("wire.toml", "[spool]\nname = \"chip\"\n"),
            (
                "src/root.wire",
                "use blocks::Blink;\n\n#[top]\nmodule Top(a: bool) -> (y: bool) {\n    let blink = Blink(a);\n    y = blink.y;\n}\n",
            ),
            (
                "src/blocks.wire",
                "pub module Blink(a: bool) -> (y: bool) { y = a; }\n",
            ),
        ],
    );
    let (server, client) = Connection::memory();
    let folders = vec![root.clone()];
    let serving = std::thread::spawn(move || {
        crate::compile::on_compiler_thread(|| {
            let mut server = Server::new(&server, Encoding::Utf16, CLIENT);
            server.folders = folders;
            server.serve().unwrap()
        })
    });

    // Before any document opens, the spool of the workspace folder.
    let (symbols, _) = request(
        &client,
        1,
        "workspace/symbol",
        serde_json::json!({ "query": "blk" }),
    );
    let named: Vec<(String, String)> = symbols
        .as_array()
        .unwrap()
        .iter()
        .map(|symbol| {
            let place = symbol["location"]["uri"]
                .as_str()
                .unwrap()
                .rsplit('/')
                .next()
                .unwrap()
                .to_owned();
            (
                format!(
                    "{}::{}",
                    symbol["containerName"].as_str().unwrap(),
                    symbol["name"].as_str().unwrap()
                ),
                place,
            )
        })
        .collect();
    assert_eq!(
        named,
        [("blocks::Blink".to_owned(), "blocks.wire".to_owned())]
    );

    let uri = Url::from_file_path(root.join("src/root.wire")).unwrap();
    let text = fs::read_to_string(root.join("src/root.wire")).unwrap();
    open(&client, &uri, &text);
    let document = serde_json::json!({ "uri": uri });

    let (help, _) = request(
        &client,
        2,
        "textDocument/signatureHelp",
        serde_json::json!({ "textDocument": document, "position": position_after(&text, "Blink(", 0) }),
    );
    assert_eq!(
        help["signatures"][0]["label"],
        "module Blink(a: bool) -> (y: bool)"
    );
    assert_eq!(
        help["signatures"][0]["parameters"][0]["label"],
        serde_json::json!([13, 20])
    );
    assert_eq!(help["activeParameter"], 0);

    let (prepared, _) = request(
        &client,
        3,
        "textDocument/prepareRename",
        serde_json::json!({ "textDocument": document, "position": position_after(&text, "let bl", 0) }),
    );
    assert_eq!(
        prepared["start"],
        serde_json::json!({ "line": 4, "character": 8 })
    );
    let (renamed, _) = request(
        &client,
        4,
        "textDocument/rename",
        serde_json::json!({ "textDocument": document, "position": position_after(&text, "let bl", 0), "newName": "led" }),
    );
    let edits = renamed["changes"][uri.as_str()].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    assert!(edits.iter().all(|edit| edit["newText"] == "led"));

    let (highlights, _) = request(
        &client,
        5,
        "textDocument/documentHighlight",
        serde_json::json!({ "textDocument": document, "position": position_after(&text, "y = bl", 0) }),
    );
    let kinds: Vec<i64> = highlights
        .as_array()
        .unwrap()
        .iter()
        .map(|found| found["kind"].as_i64().unwrap())
        .collect();
    assert_eq!(kinds, [3, 2]);

    let (outline, _) = request(
        &client,
        6,
        "textDocument/documentSymbol",
        serde_json::json!({ "textDocument": document }),
    );
    assert_eq!(outline[0]["name"], "Top");
    assert_eq!(outline[0]["children"][2]["name"], "blink");

    let (hints, _) = request(
        &client,
        7,
        "textDocument/inlayHint",
        serde_json::json!({ "textDocument": document, "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 9, "character": 0 } } }),
    );
    assert_eq!(hints, serde_json::json!([]));

    let (refused, _) = super::request_error(
        &client,
        8,
        "textDocument/rename",
        serde_json::json!({ "textDocument": document, "position": position_after(&text, "use bl", 0), "newName": "parts" }),
    );
    assert_eq!(
        refused,
        "package `blocks` is named by its file, so rename the file"
    );

    // An argument past the last parameter: the index after it.
    let extra = text.replace("Blink(a)", "Blink(a, a)");
    super::change(&client, &uri, 2, &extra);
    let (help, _) = request(
        &client,
        9,
        "textDocument/signatureHelp",
        serde_json::json!({ "textDocument": document, "position": position_after(&extra, "Blink(a, ", 0) }),
    );
    assert_eq!(help["activeParameter"], 1);
    assert_eq!(help["signatures"][0]["activeParameter"], 1);

    // A spool that has never resolved is read from its files.
    let broken = scratch("navigation-broken");
    write(
        &broken,
        &[
            ("wire.toml", "[spool]\nname = \"lamp\"\n"),
            ("src/root.wire", "module Top(\n"),
            (
                "src/lamp.wire",
                "pub module Lamp(a: bool) -> (y: bool) { y = a; }\n",
            ),
        ],
    );
    let lamp = Url::from_file_path(broken.join("src/root.wire")).unwrap();
    open(&client, &lamp, "module Top(\n");
    let (symbols, _) = request(
        &client,
        10,
        "workspace/symbol",
        serde_json::json!({ "query": "lamp" }),
    );
    let names: Vec<&str> = symbols
        .as_array()
        .unwrap()
        .iter()
        .map(|symbol| symbol["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Lamp"]);
    stop(&client, 11, serving);
}

#[test]
fn hints_in_a_used_module_survive_an_error_in_its_user() {
    let text = "\
module Sum(a: u<8>) -> (y: u<9>) {
    let sum = a + 1;
    y = sum;
}

#[top]
module Top(a: u<8>) -> (y: u<9>) {
    let wide: u<4> = 300;
    y = Sum(a);
}
";
    let fixture = Fixture::new(text);
    assert_eq!(fixture.analysis.diagnostics.len(), 1);
    let file = &fixture.model().program.files[0];
    let found: Vec<(String, String)> = hints::hints(&file.ast, &fixture.model().facts)
        .into_iter()
        .map(|hint| (fixture.written(hint.after).to_owned(), hint.label))
        .collect();
    assert!(
        found.contains(&("sum".to_owned(), ": u<9>".to_owned())),
        "{found:?}"
    );
}
