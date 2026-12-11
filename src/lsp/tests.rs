use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::source::{SourceId, Span};

use super::Server;
use super::analysis::{Analysis, Model, Root};
use super::features;
use super::text::{Edit, Encoding, difference};

use lsp_server::{Connection, Message, Notification, Request, RequestId};
use lsp_types::{NumberOrString, Position, PublishDiagnosticsParams, Url};

/// The analysis of `text` as the one-file program `/virtual/main.wire`.
struct Fixture {
    analysis: Analysis,
    text: String,
    source: SourceId,
}

impl Fixture {
    fn new(text: &str) -> Self {
        let path = PathBuf::from("/virtual/main.wire");
        let open = HashMap::from([(path.clone(), text.to_owned())]);
        let analysis = Analysis::new(Root::File(path.clone()), &open);
        let source = analysis.ids[&path];
        Self {
            analysis,
            text: text.to_owned(),
            source,
        }
    }

    fn model(&self) -> &Model {
        self.analysis
            .model
            .as_ref()
            .expect("the program parses and resolves")
    }

    /// The offset of the `nth` occurrence of `needle`, from 0.
    fn find(&self, needle: &str, nth: usize) -> u32 {
        find(&self.text, needle, nth)
    }

    fn written(&self, span: Span) -> &str {
        &self.text[span.start as usize..span.end as usize]
    }

    /// The line of the declaration the `nth` `needle` refers to.
    fn definition(&self, needle: &str, nth: usize) -> String {
        let span = features::definition(self.model(), self.source, self.find(needle, nth))
            .unwrap_or_else(|| panic!("`{needle}` #{nth} has a definition"));
        assert_eq!(span.source, self.source);
        line_of(&self.text, span.start).to_owned()
    }

    fn hover(&self, needle: &str, nth: usize) -> String {
        features::hover(self.model(), self.source, self.find(needle, nth))
            .unwrap_or_else(|| panic!("`{needle}` #{nth} has a hover"))
            .1
    }

    /// The labels completion offers in `current`, the text being edited,
    /// with the cursor at the end of the `nth` `needle` in it.
    fn complete(&self, current: &str, needle: &str, nth: usize) -> Vec<String> {
        let cursor = find(current, needle, nth) as usize + needle.len();
        self.complete_at(current, cursor, true)
            .into_iter()
            .map(|completion| completion.label)
            .collect()
    }

    /// The completions in `current` with the cursor at `cursor`.
    fn complete_at(
        &self,
        current: &str,
        cursor: usize,
        snippets: bool,
    ) -> Vec<features::Completion> {
        let offset = Edit::new(&self.text, current).to_old(cursor as u32);
        let (start, context) = features::context(current, cursor);
        features::complete(
            self.model(),
            self.source,
            offset,
            current,
            start,
            &context,
            snippets,
        )
    }
}

fn find(text: &str, needle: &str, nth: usize) -> u32 {
    text.match_indices(needle)
        .nth(nth)
        .unwrap_or_else(|| panic!("`{needle}` occurs {} times", nth + 1))
        .0 as u32
}

fn line_of(text: &str, offset: u32) -> &str {
    let start = text[..offset as usize].rfind('\n').map_or(0, |at| at + 1);
    let end = text[offset as usize..]
        .find('\n')
        .map_or(text.len(), |at| offset as usize + at);
    text[start..end].trim()
}

const COUNTERS: &str = "\
const LIMIT: u<4> = 9;

/// Counts enabled cycles.
module Counter<const W: uint>(en: in bool) -> (count: out u<W>, wrap: out bool) {
    /// The count so far.
    reg c: u<W> = 0;
    c.next = if en { c +% 1 } else { c };
    count = c;
    wrap = en && c == 3;
}

#[top]
module Top(go: in bool) -> (small: out u<4>, big: out u<8>) {
    let a = Counter::<4>(en: go);
    let b = Counter::<8>(en: a.wrap);
    small = if go { a.count } else { LIMIT };
    big = b.count;
}
";

#[test]
fn definitions_follow_the_scopes() {
    let fixture = Fixture::new(COUNTERS);
    assert!(fixture.analysis.diagnostics.is_empty());
    assert_eq!(fixture.definition("c.next", 0), "reg c: u<W> = 0;");
    assert_eq!(
        fixture.definition("en {", 0),
        "module Counter<const W: uint>(en: in bool) -> (count: out u<W>, wrap: out bool) {"
    );
    assert_eq!(
        fixture.definition("W> = 0", 0),
        fixture.definition("en {", 0)
    );
    assert_eq!(
        fixture.definition("Counter::<4>", 0),
        fixture.definition("en {", 0)
    );
    assert_eq!(fixture.definition("LIMIT }", 0), "const LIMIT: u<4> = 9;");
    assert_eq!(
        fixture.definition("a.wrap", 0),
        "let a = Counter::<4>(en: go);"
    );

    let named = features::definition(fixture.model(), fixture.source, fixture.find("en: go", 0));
    assert_eq!(fixture.written(named.unwrap()), "en");
    assert_eq!(named.unwrap().start, fixture.find("en: in", 0));
}

#[test]
fn field_reads_go_to_the_port_of_the_instance() {
    let fixture = Fixture::new(COUNTERS);
    let read = |needle| {
        let at = fixture.find(needle, 0) + 2;
        features::definition(fixture.model(), fixture.source, at).map(|span| span.start)
    };
    assert_eq!(read("a.wrap"), Some(fixture.find("wrap: out", 0)));
    assert_eq!(read("b.count"), Some(fixture.find("count: out", 0)));
}

#[test]
fn references_list_every_use() {
    let fixture = Fixture::new(COUNTERS);
    let uses = |with_declaration| {
        features::references(
            fixture.model(),
            fixture.source,
            fixture.find("c +%", 0),
            with_declaration,
        )
        .into_iter()
        .map(|span| span.start)
        .collect::<Vec<_>>()
    };
    let declaration = fixture.find("c: u<W>", 0);
    let all = uses(true);
    assert_eq!(all.len(), 6);
    assert_eq!(all[0], declaration);
    assert_eq!(uses(false).len(), 5);

    let ports = features::references(
        fixture.model(),
        fixture.source,
        fixture.find("count: out", 0),
        true,
    );
    // The declaration, `count = c`, and the reads `a.count` and `b.count`.
    assert_eq!(ports.len(), 4);
}

#[test]
fn hover_shows_each_instance_and_the_docs() {
    let fixture = Fixture::new(COUNTERS);
    assert_eq!(
        fixture.hover("c.next", 0),
        "```wire\n\
         reg c\n\
         Counter::<4>: u<4> @Sys  // 4 bits\n\
         Counter::<8>: u<8> @Sys  // 8 bits\n\
         ```\n\
         \n---\n\nThe count so far.\n"
    );
    assert_eq!(
        fixture.hover("LIMIT }", 0),
        "```wire\nconst LIMIT: u<4> = 9\n```\n4 bits\n"
    );
    assert_eq!(
        fixture.hover("go)", 0),
        "```wire\ninput go: bool @Sys\n```\n1 bit\n"
    );
    assert_eq!(
        fixture.hover("a = ", 0),
        "```wire\ninstance a: Counter::<4>\n```\n"
    );
    assert_eq!(
        fixture.hover("Counter::<8>", 0),
        "```wire\n\
         module Counter<const W: uint>(en: in bool) -> (count: out u<W>, wrap: out bool)\n\
         ```\n\
         \n---\n\nCounts enabled cycles.\n"
    );
}

#[test]
fn hover_shows_the_written_type_where_nothing_elaborates() {
    let fixture = Fixture::new(
        "\
module Unused<T>(x: in T) -> (y: out T) {
    let z: T = x;
    y = z;
}

#[top]
module Top(a: in bool) -> (b: out bool) {
    b = a;
}
",
    );
    assert!(fixture.analysis.diagnostics.is_empty());
    assert_eq!(fixture.hover("z;", 0), "```wire\nlet z: T\n```\n");
    assert_eq!(
        fixture.definition("x;", 0),
        "module Unused<T>(x: in T) -> (y: out T) {"
    );
}

#[test]
fn ordered_bodies_see_names_from_their_declaration_on() {
    let fixture = Fixture::new(
        "\
fn twice(v: u<8>) -> u<8> {
    let v = v +% v;
    v
}

module Top(a: in u<8>) -> (b: out u<8>) {
    b = twice(a);
}
",
    );
    assert_eq!(fixture.definition("v +%", 0), "fn twice(v: u<8>) -> u<8> {");
    assert_eq!(fixture.definition("v\n}", 0), "let v = v +% v;");
    assert_eq!(
        fixture.hover("v +%", 0),
        "```wire\nparam v: u<8> @Sys\n```\n8 bits\n"
    );
}

#[test]
fn match_arms_bind_names_but_not_constants() {
    let fixture = Fixture::new(
        "\
const ZERO: u<2> = 0;

module Top(a: in u<2>) -> (b: out u<2>) {
    b = match a {
        ZERO => 1,
        other => other,
    };
}
",
    );
    assert_eq!(fixture.definition("ZERO =>", 0), "const ZERO: u<2> = 0;");
    assert_eq!(fixture.definition("other,", 0), "other => other,");
}

#[test]
fn completion_offers_names_members_and_inputs() {
    let fixture = Fixture::new(COUNTERS);

    let names = fixture.complete(COUNTERS, "big = b", 0);
    for name in [
        "b", "go", "a", "small", "Counter", "Top", "LIMIT", "std", "delay",
    ] {
        assert!(names.contains(&name.to_owned()), "{name} in {names:?}");
    }
    assert!(!names.contains(&"c".to_owned()));
    assert!(!names.contains(&"module".to_owned()));

    let typing = COUNTERS.replace("small = if go { a.count }", "small = if go { a. }");
    let members = fixture.complete(&typing, "{ a.", 0);
    assert_eq!(members, ["en", "count", "wrap"]);

    let typing = COUNTERS.replace("c.next = if", "c.ne = if");
    let methods = fixture.complete(&typing, "c.ne", 0);
    assert!(methods.contains(&"next".to_owned()), "{methods:?}");
    assert!(methods.contains(&"trunc".to_owned()));

    let typing = COUNTERS.replace("let b = Counter::<8>(en: a.wrap);", "let b = Counter::<8>(");
    let inputs = fixture.complete(&typing, "Counter::<8>(", 0);
    assert_eq!(inputs[0], "en:");

    let typing = COUNTERS.replace("big = b.count;", "big = std::;");
    let packages = fixture.complete(&typing, "std::", 0);
    assert!(packages.contains(&"math".to_owned()), "{packages:?}");
}

#[test]
fn completion_after_an_enum_offers_its_variants() {
    let text = "\
enum Op { Add, Sub }

module Top(a: in bool) -> (b: out Op) {
    b = if a { Op::Add } else { Op::Sub };
}
";
    let fixture = Fixture::new(text);
    let typing = text.replace("Op::Sub", "Op::");
    let variants = fixture.complete(&typing, "Op::", 1);
    assert_eq!(variants, ["Add", "Sub"]);
}

const PLACES: &str = "\
struct Pair {
    a: u<8>,
}

fn twice(x: u<8>) -> u<9> {
    x + x
}

#[top]
module Top(go: in bool) -> (count: out u<8>) {
    reg c: u<8> = 0;
    c.next = c;
    comb {
        count = c;
    }
    let y = go;
    let p = Pair { a: c };
    match 1 {
        1 => {}
        _ => {}
    }
}
";

/// The snippets completion offers in `PLACES` with `typed` in place of the
/// first `written`. The cursor is at the `|` in `typed`.
fn snippets_at(fixture: &Fixture, written: &str, typed: &str) -> Vec<String> {
    let (before, after) = typed.split_once('|').expect("a cursor");
    let typing = PLACES.replacen(written, &format!("{before}{after}"), 1);
    let cursor = find(PLACES, written, 0) as usize + before.len();
    fixture
        .complete_at(&typing, cursor, true)
        .into_iter()
        .filter(|completion| completion.kind == features::Completed::Snippet)
        .map(|completion| completion.label)
        .collect()
}

#[test]
fn snippets_are_offered_where_items_and_statements_start() {
    let fixture = Fixture::new(PLACES);
    let items = [
        "module",
        "top",
        "test",
        "extern",
        "domain",
        "struct",
        "enum",
        "interface",
        "fn",
        "pipeline",
    ];
    let end = PLACES.trim_end();
    assert_eq!(snippets_at(&fixture, end, &format!("{end}\nmo|")), items);
    assert_eq!(
        snippets_at(&fixture, end, &format!("{end}\n// note\n#[top]\nmo|")),
        items
    );
    assert_eq!(
        snippets_at(&fixture, "struct Pair", "mo|\nstruct Pair"),
        items
    );

    let public: Vec<&str> = items
        .into_iter()
        .filter(|name| !matches!(*name, "top" | "test"))
        .collect();
    assert_eq!(
        snippets_at(&fixture, end, &format!("{end}\npub mo|")),
        public
    );
    assert_eq!(
        snippets_at(&fixture, end, &format!("{end}\n#[top]\npub /* note */ mo|")),
        public
    );
    assert!(snippets_at(&fixture, end, &format!("{end}\npub pub mo|")).is_empty());
    assert!(snippets_at(&fixture, "let y = go;", "let y = go;\n    pub re|").is_empty());
    assert!(snippets_at(&fixture, "c.next = c;", "c.next = pub m|").is_empty());

    assert_eq!(
        snippets_at(&fixture, "let y = go;", "let y = go;\n    re|"),
        ["reg", "comb", "match", "for"]
    );
    assert_eq!(
        snippets_at(&fixture, "count = c;", "count = c;\n        fo|"),
        ["match", "for"]
    );
    assert_eq!(
        snippets_at(&fixture, "    x + x", "    m|\n    x + x"),
        ["match", "for"]
    );

    assert!(snippets_at(&fixture, "c.next = c;", "c.next = m|").is_empty());
    assert!(snippets_at(&fixture, "    a: u<8>,", "    m|").is_empty());
    assert!(snippets_at(&fixture, "go: in bool", "go: in bool, m|").is_empty());
    assert!(snippets_at(&fixture, "let y = go;", "let y = go\n    re|").is_empty());
    assert!(snippets_at(&fixture, "#[top]", "#[top]\n// m|").is_empty());
    assert!(snippets_at(&fixture, end, &format!("{end}\n// mo|")).is_empty());
    assert!(snippets_at(&fixture, "match 1 {", "match 1 {\n        f|").is_empty());
    assert!(snippets_at(&fixture, "= Pair {", "= Pair {\n        f|").is_empty());
    assert_eq!(
        snippets_at(&fixture, "1 => {", "1 => {\n            f|"),
        ["reg", "comb", "match", "for"]
    );
}

#[test]
fn snippets_need_a_client_that_expands_them() {
    let fixture = Fixture::new(PLACES);
    let typing = format!("{}\nmo", PLACES.trim_end());
    let found = fixture.complete_at(&typing, typing.len(), false);
    assert!(
        found
            .iter()
            .all(|completion| completion.kind != features::Completed::Snippet)
    );
    assert!(found.iter().any(|completion| completion.label == "Top"));
}

/// `body` with each tab stop replaced by its default.
fn expand(body: &str) -> String {
    let mut text = String::new();
    let mut rest = body;
    while let Some(at) = rest.find('$') {
        text.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.strip_prefix('{') {
            Some(inner) => {
                let end = inner.find('}').expect("a placeholder ends");
                let (_, default) = inner[..end].split_once(':').expect("a placeholder");
                text.push_str(default);
                rest = &inner[end + 1..];
            }
            None => rest = rest.trim_start_matches(|c: char| c.is_ascii_digit()),
        }
    }
    text.push_str(rest);
    text
}

#[test]
fn snippets_parse_with_their_defaults() {
    assert_eq!(
        expand("reg ${1:r}: ${2:u<8>} = ${3:0};\n${1:r}.next = ${1:r}$0;"),
        "reg r: u<8> = 0;\nr.next = r;"
    );
    for snippet in &features::SNIPPETS {
        let body = expand(snippet.body);
        let texts = match snippet.place {
            features::Place::Item if body.starts_with('#') => vec![format!("{body}\n")],
            features::Place::Item => vec![format!("{body}\n"), format!("pub {body}\n")],
            features::Place::ModuleBlock | features::Place::Block => {
                vec![format!("module M() {{\n{body}\n}}\n")]
            }
        };
        for text in texts {
            let source = SourceId::new(0);
            let tokens = crate::lexer::lex(source, &text)
                .unwrap_or_else(|error| panic!("`{}` lexes: {error:?}\n{text}", snippet.name));
            crate::parser::parse_source_file(source, tokens)
                .unwrap_or_else(|error| panic!("`{}` parses: {error:?}\n{text}", snippet.name));
            crate::grammar::record(&text);
        }
    }
}

#[test]
fn each_file_reports_its_first_parse_error() {
    let fixture =
        Fixture::new("module M(a: in bool) -> (b: out bool) {\n    b = ;\n    c = ;\n}\n");
    assert!(fixture.analysis.model.is_none());
    let diagnostics = &fixture.analysis.diagnostics;
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].span.start, find(&fixture.text, ";", 0));
}

#[test]
fn errors_without_a_location_go_at_the_start_of_the_file() {
    let fixture = Fixture::new("const X: uint = 1;\n");
    let diagnostics = &fixture.analysis.diagnostics;
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "no module can be the top module");
    assert_eq!(diagnostics[0].span, Span::new(fixture.source, 0, 0));
}

#[test]
fn warnings_are_reported_as_warnings() {
    let fixture =
        Fixture::new("#[top]\nmodule Top(a: in u<8>, b: in u<8>) -> (y: out u<8>) { y = a; }\n");
    let diagnostics = &fixture.analysis.diagnostics;
    assert_eq!(diagnostics.len(), 1);
    assert!(!diagnostics[0].is_error());
    assert_eq!(diagnostics[0].code, "UnusedSignal");
    assert_eq!(diagnostics[0].span.start, find(&fixture.text, "b:", 0));
}

#[test]
fn a_diagnostic_found_twice_is_reported_once() {
    let fixture = Fixture::new(
        "\
module Broken(a: in bool) -> (b: out bool) {
    b = a + 1;
}

#[top]
module Top(a: in bool) -> (b: out bool) {
    let x = Broken(a: a);
    b = x.b;
}

#[test(cycles = 1)]
module Checks() -> () {
    let x = Broken(a: true);
}
",
    );
    assert_eq!(fixture.analysis.diagnostics.len(), 1);
    assert!(fixture.analysis.model.is_some());
}

#[test]
fn every_error_is_reported_including_modules_nothing_instantiates() {
    let fixture = Fixture::new(
        "\
module Unused(a: in bool) -> (b: out bool) {
    b = missing;
}

#[top]
module Top(a: in bool) -> (b: out bool, c: out u<4>) {
    b = a + 1;
    c = 300;
}
",
    );
    let messages: Vec<&str> = fixture
        .analysis
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert!(messages.contains(&"unknown name `missing`"), "{messages:?}");
    assert!(fixture.analysis.model.is_some());
}

/// A new, empty directory for test `name`.
fn scratch(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("wire-lsp-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    fs::canonicalize(directory).unwrap()
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

#[test]
fn open_documents_are_spool_files_before_they_are_saved() {
    let root = scratch("unsaved");
    write(
        &root,
        &[
            ("wire.toml", "[spool]\nname = \"chip\"\n"),
            (
                "src/root.wire",
                "use blocks::inv::Inverter;\n\n#[top]\nmodule Top(a: in bool) -> (b: out bool) {\n    let i = Inverter(x: a);\n    b = i.y;\n}\n",
            ),
        ],
    );
    let unsaved = root.join("src/blocks/inv.wire");
    let open = HashMap::from([(
        unsaved.clone(),
        "pub module Inverter(x: in bool) -> (y: out bool) {\n    y = !x;\n}\n".to_owned(),
    )]);
    let analysis = Analysis::new(Root::Spool(root.clone()), &open);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert!(analysis.ids.contains_key(&unsaved));
    assert!(analysis.model.is_some());
}

/// Starts a server on its own thread, with a client connected to it.
fn serve() -> (Connection, std::thread::JoinHandle<()>) {
    let (server, client) = Connection::memory();
    let serving = std::thread::spawn(move || {
        crate::compile::on_compiler_thread(|| {
            Server::new(&server, Encoding::Utf16, true).serve().unwrap()
        })
    });
    (client, serving)
}

fn open(client: &Connection, uri: &Url, text: &str) {
    notify(
        client,
        "textDocument/didOpen",
        serde_json::json!({ "textDocument": {
            "uri": uri, "languageId": "wire", "version": 1, "text": text,
        }}),
    );
}

fn change(client: &Connection, uri: &Url, version: i32, text: &str) {
    notify(
        client,
        "textDocument/didChange",
        serde_json::json!({
            "textDocument": { "uri": uri, "version": version },
            "contentChanges": [{ "text": text }],
        }),
    );
}

fn hover_at(
    client: &Connection,
    id: i32,
    uri: &Url,
    position: serde_json::Value,
) -> (String, Vec<PublishDiagnosticsParams>) {
    let (hover, published) = request(
        client,
        id,
        "textDocument/hover",
        serde_json::json!({ "textDocument": { "uri": uri }, "position": position }),
    );
    let text = hover["contents"]["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    (text, published)
}

fn stop(client: &Connection, id: i32, serving: std::thread::JoinHandle<()>) {
    request(client, id, "shutdown", serde_json::Value::Null);
    notify(client, "exit", serde_json::Value::Null);
    serving.join().unwrap();
}

#[test]
fn a_document_that_moves_into_a_spool_leaves_no_diagnostics_behind() {
    let root = scratch("moves");
    let uri = Url::from_file_path(root.join("src/root.wire")).unwrap();
    let broken = "#[top]\nmodule Top(a: in bool) -> (b: out bool) {\n    b = c;\n}\n";
    let (client, serving) = serve();

    open(&client, &uri, broken);
    let (_, published) = hover_at(&client, 1, &uri, position_after(broken, "b = ", 0));
    let alone: Vec<_> = published
        .iter()
        .filter(|params| params.uri == uri)
        .collect();
    assert_eq!(alone.last().unwrap().diagnostics.len(), 1);

    write(&root, &[("wire.toml", "[spool]\nname = \"chip\"\n")]);
    let fixed = broken.replace("b = c;", "b = a;");
    change(&client, &uri, 2, &fixed);
    let (_, published) = hover_at(&client, 2, &uri, position_after(&fixed, "b = ", 0));
    let spooled: Vec<_> = published
        .iter()
        .filter(|params| params.uri == uri)
        .collect();
    assert!(!spooled.is_empty());
    assert!(spooled.last().unwrap().diagnostics.is_empty());

    stop(&client, 3, serving);
}

#[test]
fn requests_in_std_follow_the_program_changed_last() {
    let root = scratch("library");
    let narrow = Url::from_file_path(root.join("narrow.wire")).unwrap();
    let wide = Url::from_file_path(root.join("wide.wire")).unwrap();
    let top = |width: u32| {
        format!(
            "#[top]\nmodule Top(a: in u<{width}>) -> (b: out u<{width}>) {{\n    b = delay::<1>(a);\n}}\n"
        )
    };
    let (client, serving) = serve();
    open(&client, &narrow, &top(8));
    open(&client, &wide, &top(32));

    let (definition, _) = request(
        &client,
        1,
        "textDocument/definition",
        serde_json::json!({
            "textDocument": { "uri": narrow },
            "position": position_after(&top(8), "del", 0),
        }),
    );
    let library: Url = serde_json::from_value(definition["uri"].clone()).unwrap();
    let path = library.to_file_path().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let stages = position_after(&text, "reg sta", 0);

    let (hover, _) = hover_at(&client, 2, &library, stages.clone());
    assert!(hover.contains("u<32>"), "{hover}");
    change(&client, &narrow, 2, &top(8));
    let (hover, _) = hover_at(&client, 3, &library, stages);
    assert!(
        hover.contains("u<8>") && !hover.contains("u<32>"),
        "{hover}"
    );

    stop(&client, 4, serving);
}

#[test]
fn spool_files_resolve_across_packages() {
    let root = scratch("packages");
    write(
        &root,
        &[
            (
                "wire.toml",
                "[spool]\nname = \"chip\"\n[target.chip]\ntop = \"Top\"\n",
            ),
            (
                "src/root.wire",
                "use util::Inverter;\n\nmodule Top(a: in bool) -> (b: out bool) {\n    let i = Inverter(x: a);\n    b = i.y;\n}\n",
            ),
            (
                "src/util.wire",
                "pub module Inverter(x: in bool) -> (y: out bool) {\n    y = !x;\n}\n",
            ),
        ],
    );
    let main = root.join("src/root.wire");
    assert_eq!(Root::of(&main), Root::Spool(root.clone()));
    assert_eq!(
        Root::of(&root.join("other.wire")),
        Root::File(root.join("other.wire"))
    );

    let analysis = Analysis::new(Root::of(&main), &HashMap::new());
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let model = analysis.model.as_ref().unwrap();
    let text = fs::read_to_string(&main).unwrap();
    let source = analysis.ids[&main];
    let util = analysis.ids[&root.join("src/util.wire")];

    let inverter = features::definition(model, source, find(&text, "Inverter(", 0)).unwrap();
    assert_eq!((inverter.source, inverter.start), (util, 11));
    let package = features::definition(model, source, find(&text, "util", 0)).unwrap();
    assert_eq!(package, Span::new(util, 0, 0));
    let port = features::definition(model, source, find(&text, "i.y", 0) + 2).unwrap();
    assert_eq!(
        (port.source, port.start),
        (util, find("pub module Inverter(x: in bool) -> (y", "y", 0))
    );

    let uses = features::references(model, util, 11, true);
    assert_eq!(uses.len(), 3);
}

#[test]
fn open_documents_replace_their_files() {
    let root = scratch("open");
    write(
        &root,
        &[
            ("wire.toml", "[spool]\nname = \"chip\"\n"),
            (
                "src/root.wire",
                "module Top(a: in bool) -> (b: out bool) {\n    b = a;\n}\n",
            ),
        ],
    );
    let main = root.join("src/root.wire");
    let open = HashMap::from([(
        main.clone(),
        "module Top(a: in bool) -> (b: out bool) {\n    b = c;\n}\n".to_owned(),
    )]);
    let analysis = Analysis::new(Root::of(&main), &open);
    assert_eq!(analysis.diagnostics.len(), 1);
    assert_eq!(analysis.diagnostics[0].message, "unknown name `c`");
}

/// Sends `method` with `params` and returns the response, after the
/// diagnostics published before it.
fn request(
    client: &Connection,
    id: i32,
    method: &str,
    params: serde_json::Value,
) -> (serde_json::Value, Vec<PublishDiagnosticsParams>) {
    let request = Request::new(RequestId::from(id), method.to_owned(), params);
    client.sender.send(request.into()).unwrap();
    let mut published = Vec::new();
    loop {
        match client.receiver.recv().unwrap() {
            Message::Response(response) if response.id == RequestId::from(id) => {
                return (response.result.unwrap(), published);
            }
            Message::Notification(notification) => {
                published.push(serde_json::from_value(notification.params).unwrap());
            }
            _ => {}
        }
    }
}

fn notify(client: &Connection, method: &str, params: serde_json::Value) {
    let notification = Notification::new(method.to_owned(), params);
    client.sender.send(notification.into()).unwrap();
}

/// The position of the end of the `nth` `needle` in `text`.
fn position_after(text: &str, needle: &str, nth: usize) -> serde_json::Value {
    let offset = find(text, needle, nth) as usize + needle.len();
    let line = text[..offset].matches('\n').count();
    let column = offset - text[..offset].rfind('\n').map_or(0, |at| at + 1);
    serde_json::json!({ "line": line, "character": column })
}

#[test]
fn the_server_sends_snippets_in_the_snippet_format() {
    let (server, client) = Connection::memory();
    let serving = std::thread::spawn(move || {
        crate::compile::on_compiler_thread(|| {
            Server::new(&server, Encoding::Utf16, true).serve().unwrap()
        })
    });
    let uri = Url::from_file_path("/virtual/top.wire").unwrap();
    let typing = format!("{}\nre", PLACES.trim_end());
    notify(
        &client,
        "textDocument/didOpen",
        serde_json::json!({ "textDocument": {
            "uri": uri, "languageId": "wire", "version": 1, "text": PLACES,
        }}),
    );
    request(
        &client,
        1,
        "textDocument/hover",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position_after(PLACES, "Pai", 0),
        }),
    );
    notify(
        &client,
        "textDocument/didChange",
        serde_json::json!({
            "textDocument": { "uri": uri, "version": 2 },
            "contentChanges": [{ "text": typing }],
        }),
    );
    let (completion, _) = request(
        &client,
        2,
        "textDocument/completion",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position_after(&typing, "\nre", 0),
        }),
    );
    let items = completion.as_array().unwrap();
    let module = items.iter().find(|item| item["label"] == "module").unwrap();
    assert_eq!(module["kind"], 15);
    assert_eq!(module["insertTextFormat"], 2);
    assert_eq!(module["insertTextMode"], 2);
    assert_eq!(module["sortText"], "3module");
    let top = items.iter().find(|item| item["label"] == "Top").unwrap();
    assert_eq!(top["sortText"], "2Top");

    request(&client, 3, "shutdown", serde_json::Value::Null);
    notify(&client, "exit", serde_json::Value::Null);
    serving.join().unwrap();
}

#[test]
fn the_server_answers_from_the_last_analysis_that_parsed() {
    let (server, client) = Connection::memory();
    let serving = std::thread::spawn(move || {
        crate::compile::on_compiler_thread(|| {
            Server::new(&server, Encoding::Utf16, true).serve().unwrap()
        })
    });
    let uri = Url::from_file_path("/virtual/top.wire").unwrap();
    notify(
        &client,
        "textDocument/didOpen",
        serde_json::json!({ "textDocument": {
            "uri": uri, "languageId": "wire", "version": 1, "text": COUNTERS,
        }}),
    );

    let (hover, published) = request(
        &client,
        1,
        "textDocument/hover",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position_after(COUNTERS, "LIM", 1),
        }),
    );
    assert_eq!(published.len(), 0);
    assert_eq!(
        hover["contents"]["value"],
        "```wire\nconst LIMIT: u<4> = 9\n```\n4 bits\n"
    );

    let typing = COUNTERS.replace("small = if go { a.count }", "small = if go { a. }");
    notify(
        &client,
        "textDocument/didChange",
        serde_json::json!({
            "textDocument": { "uri": uri, "version": 2 },
            "contentChanges": [{ "text": typing }],
        }),
    );
    let (completion, published) = request(
        &client,
        2,
        "textDocument/completion",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position_after(&typing, "{ a.", 0),
        }),
    );
    let labels: Vec<&str> = completion
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["en", "count", "wrap"]);
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].uri, uri);
    assert_eq!(published[0].diagnostics.len(), 1);
    assert_eq!(
        published[0].diagnostics[0].range.start,
        Position::new(15, 23)
    );

    let (definition, _) = request(
        &client,
        3,
        "textDocument/definition",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position_after(&typing, "big = b", 0),
        }),
    );
    assert_eq!(
        definition["range"]["start"],
        serde_json::json!({ "line": 14, "character": 8 })
    );

    let unresolved = format!("use missing::Thing;\n{COUNTERS}");
    notify(
        &client,
        "textDocument/didChange",
        serde_json::json!({
            "textDocument": { "uri": uri, "version": 3 },
            "contentChanges": [{ "text": unresolved }],
        }),
    );
    let (hover, published) = request(
        &client,
        6,
        "textDocument/hover",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position_after(&unresolved, "LIM", 1),
        }),
    );
    let code = NumberOrString::String("UnresolvedImport".to_owned());
    assert_eq!(published[0].diagnostics[0].code, Some(code));
    assert_eq!(
        hover["range"]["start"],
        serde_json::json!({ "line": 16, "character": 37 })
    );

    notify(
        &client,
        "textDocument/didChange",
        serde_json::json!({
            "textDocument": { "uri": uri, "version": 4 },
            "contentChanges": [{ "text": COUNTERS }],
        }),
    );
    let (_, published) = request(
        &client,
        4,
        "textDocument/hover",
        serde_json::json!({ "textDocument": { "uri": uri }, "position": { "line": 0, "character": 0 } }),
    );
    assert_eq!(published.len(), 1);
    assert!(published[0].diagnostics.is_empty());

    let (shutdown, _) = request(&client, 5, "shutdown", serde_json::Value::Null);
    assert!(shutdown.is_null());
    notify(&client, "exit", serde_json::Value::Null);
    serving.join().unwrap();
}

/// Asks for a hover, a definition and completions at each identifier of
/// `text`, and checks that each declaration is its own definition and has
/// a hover.
fn query_every_name(model: &Model, source: SourceId, text: &str) {
    for token in crate::lexer::lex(source, text).unwrap() {
        if !matches!(token.value, crate::lexer::Token::Ident(_)) {
            continue;
        }
        let at = token.span.start;
        let _ = features::hover(model, source, at);
        let _ = features::definition(model, source, at);
        let (start, context) = features::context(text, token.span.end as usize);
        let _ = features::complete(model, source, at, text, start, &context, true);
    }
    for declaration in model.index.declarations.values() {
        let span = declaration.span;
        if span.source != source || span.start == span.end {
            continue;
        }
        assert_eq!(features::definition(model, source, span.start), Some(span));
        assert!(features::hover(model, source, span.start).is_some());
    }
}

#[test]
fn every_name_of_the_corpus_answers() {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<PathBuf> = fs::read_dir(crate_root.join("tests/golden"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "wire")
        })
        .collect();
    files.push(crate_root.join("examples/demo.wire"));
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        let open = HashMap::from([(path.clone(), text.clone())]);
        let analysis = Analysis::new(Root::File(path.clone()), &open);
        if let Some(model) = &analysis.model {
            query_every_name(model, analysis.ids[&path], &text);
        }
    }

    let fixture = Fixture::new(COUNTERS);
    for index in 0..crate::stdlib::FILE_COUNT {
        let text = &crate::stdlib::file(index).text;
        query_every_name(fixture.model(), SourceId::std_file(index as u32), text);
    }
}

#[test]
fn fields_of_structs_and_interfaces_resolve() {
    let text = "\
struct Point { x: u<8>, y: u<8> }

interface Stream<T> { valid: out bool, ready: in bool, data: out T }

module Sink(src: Stream<Point>) -> (sum: u<8>) {
    src.ready = true;
    let p: Point = src.data;
    sum = if src.valid { p.x +% src.data.y } else { 0 };
}

#[top]
module Top(src: Stream<Point>) -> (sum: u<8>) {
    let sink = Sink(src: src);
    sum = sink.sum;
    comb {
        let t = sum;
        let t = t +% 1;
        if t == 0 { }
    }
}
";
    let fixture = Fixture::new(text);
    assert!(
        fixture.analysis.diagnostics.is_empty(),
        "{:?}",
        fixture.analysis.diagnostics
    );
    let field = |needle, nth| {
        let at = fixture.find(needle, nth) + needle.find('.').unwrap() as u32 + 1;
        let span = features::definition(fixture.model(), fixture.source, at).unwrap();
        line_of(&fixture.text, span.start).to_owned() + " @ " + fixture.written(span)
    };
    let point = "struct Point { x: u<8>, y: u<8> }";
    let stream = "interface Stream<T> { valid: out bool, ready: in bool, data: out T }";
    assert_eq!(field("p.x", 0), format!("{point} @ x"));
    assert_eq!(field("src.valid", 0), format!("{stream} @ valid"));
    assert_eq!(field("data.y", 0), format!("{point} @ y"));
    assert_eq!(field("src.data.", 0), format!("{stream} @ data"));

    let y = fixture.find("data.y", 0) + 5;
    let (span, hover) = features::hover(fixture.model(), fixture.source, y).unwrap();
    assert_eq!(fixture.written(span), "y");
    assert_eq!(hover, "```wire\nfield y: u<8> @Sys\n```\n8 bits\n");
    assert_eq!(
        fixture.hover("t == 0", 0),
        "```wire\nlet t: u<8> @Sys\n```\n8 bits\n"
    );
    assert_eq!(fixture.definition("t +% 1", 0), "let t = sum;");
    assert_eq!(fixture.definition("t == 0", 0), "let t = t +% 1;");

    let typing = text.replace("p.x +%", "p. +%");
    assert_eq!(fixture.complete(&typing, "p.", 0), ["x", "y", "bits"]);
    let typing = text.replace("src.ready = true", "src. = true");
    assert_eq!(
        fixture.complete(&typing, "src.", 0),
        ["valid", "ready", "data"]
    );
}

#[test]
fn domains_and_prelude_names_go_to_the_standard_library() {
    let text = "\
#[top]
module Top(a: in u<8> @Sys) -> (b: out u<8> @Sys) @Sys {
    b = delay::<1>(a);
}
";
    let fixture = Fixture::new(text);
    assert!(
        fixture.analysis.diagnostics.is_empty(),
        "{:?}",
        fixture.analysis.diagnostics
    );
    for needle in ["Sys", "delay"] {
        let span = features::definition(fixture.model(), fixture.source, fixture.find(needle, 0));
        let span = span.unwrap();
        let index = span
            .source
            .std_index()
            .expect("a file of the standard library");
        let library = &crate::stdlib::file(index).text;
        assert_eq!(&library[span.start as usize..span.end as usize], needle);
    }
}

#[test]
fn differences_fall_on_characters() {
    assert_eq!(difference("abc", "abc"), (3, 3, 3));
    assert_eq!(difference("a  b", "a b"), (2, 3, 2));
    assert_eq!(difference("x\u{e9}y", "x\u{e8}y"), (1, 3, 3));
    assert_eq!(difference("ab", "aXb"), (1, 1, 2));
}

#[test]
fn formatting_replaces_only_what_changes() {
    let root = scratch("formatting");
    let uri = Url::from_file_path(root.join("main.wire")).unwrap();
    let text = "// \u{e9}\u{1f600}\nconst A: uint = 1;\nconst  B: uint =2;\n";
    let (client, serving) = serve();
    open(&client, &uri, text);

    let (edits, _) = request(
        &client,
        1,
        "textDocument/formatting",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "options": { "tabSize": 2, "insertSpaces": false },
        }),
    );
    assert_eq!(
        edits,
        serde_json::json!([{
            "range": {
                "start": { "line": 2, "character": 6 },
                "end": { "line": 2, "character": 16 },
            },
            "newText": "B: uint = ",
        }])
    );

    change(&client, &uri, 2, "const A: uint = 1;\n");
    let (edits, _) = request(
        &client,
        2,
        "textDocument/formatting",
        serde_json::json!({ "textDocument": { "uri": uri }, "options": { "tabSize": 4, "insertSpaces": true } }),
    );
    assert_eq!(edits, serde_json::json!([]));

    change(&client, &uri, 3, "const A: uint = ;\n");
    let (edits, _) = request(
        &client,
        3,
        "textDocument/formatting",
        serde_json::json!({ "textDocument": { "uri": uri }, "options": { "tabSize": 4, "insertSpaces": true } }),
    );
    assert_eq!(edits, serde_json::Value::Null);

    stop(&client, 4, serving);
}
