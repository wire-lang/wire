use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::grammar::{CORPUS, wire_files};
use crate::lexer::lex;

const ID: SourceId = SourceId::new(0);

fn format(source: &str) -> String {
    match format_source(ID, source) {
        Ok(text) => text,
        Err(error) => panic!("{error} in:\n{source}"),
    }
}

/// Checks that `source` formats to `expected`, and that `expected` is
/// formatted.
#[track_caller]
fn formats(source: &str, expected: &str) {
    assert_eq!(format(source), expected, "formatting:\n{source}");
    assert_eq!(format(expected), expected, "formatting the result again");
}

/// Checks that `source` is formatted.
#[track_caller]
fn kept(source: &str) {
    assert_eq!(format(source), source);
}

/// The syntax tree of `source`, spans aside, with the differences that
/// formatting may make removed: empty statements, the order of imports and
/// trailing whitespace in doc comments.
fn tree(source: &str) -> String {
    let source: String = source
        .split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    let tokens = lex(ID, &source).unwrap();
    let mut file = parse_source_file(ID, tokens).unwrap();
    for item in &mut file.items {
        if let ItemKind::Use(tree) = &mut item.kind {
            sort_use_lists(tree);
        }
    }
    let (mut uses, mut items): (Vec<Item>, Vec<Item>) = file
        .items
        .into_iter()
        .partition(|item| matches!(item.kind, ItemKind::Use(_)));
    uses.sort_by_key(|item| without_spans(&format!("{item:?}")));
    items.extend(uses);

    let empty = "Stmt { docs: None, attributes: [], kind: Empty, span: Span }";
    without_spans(&format!("{items:?}"))
        .replace(&format!("{empty}, "), "")
        .replace(&format!(", {empty}"), "")
        .replace(empty, "")
}

fn sort_use_lists(tree: &mut UseTree) {
    if let UseTreeKind::List { items, .. } = &mut tree.kind {
        items.iter_mut().for_each(sort_use_lists);
        items.sort_by_key(use_text);
    }
}

/// `text` with every `Span { ... }` written as `Span`.
fn without_spans(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("Span { source:") {
        out.push_str(&rest[..start]);
        out.push_str("Span");
        let end = rest[start..].find(" }").unwrap() + start + 2;
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The text of each comment of `source`, as formatting keeps it.
fn comments(source: &str) -> Vec<String> {
    lex_with_comments(ID, source)
        .unwrap()
        .into_iter()
        .filter(|token| matches!(token.value, Token::LineComment | Token::BlockComment))
        .map(|token| comment_text(&source[token.span.start as usize..token.span.end as usize]))
        .collect()
}

/// Checks that formatting `source` keeps its tree and its comments, and
/// that formatting the result changes nothing.
#[track_caller]
fn keeps_meaning(source: &str, name: &str) {
    let formatted = match format_source(ID, source) {
        Ok(text) => text,
        Err(error) => panic!("{name}: {error} in:\n{source}"),
    };
    assert_eq!(tree(&formatted), tree(source), "{name}: the tree changed");
    assert_eq!(
        comments(&formatted),
        comments(source),
        "{name}: the comments changed"
    );
    let again = format_source(ID, &formatted).unwrap();
    if again != formatted {
        let at = again
            .bytes()
            .zip(formatted.bytes())
            .position(|(a, b)| a != b)
            .unwrap_or(again.len().min(formatted.len()));
        let window = |text: &str| {
            let start = text[..at].rfind('\n').map_or(0, |line| line + 1);
            let start = text[..start.saturating_sub(1)]
                .rfind('\n')
                .map_or(0, |line| line + 1);
            text[start..].lines().take(6).collect::<Vec<_>>().join("\n")
        };
        panic!(
            "{name}: formatting again changed it\nonce:\n{}\nagain:\n{}",
            window(&formatted),
            window(&again)
        );
    }
}

fn corpus() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for directory in CORPUS {
        wire_files(&root.join(directory), &mut files);
    }
    files.sort();
    assert!(!files.is_empty(), "the corpus has files");
    files
}

fn parses(source: &str) -> bool {
    lex(ID, source).is_ok_and(|tokens| parse_source_file(ID, tokens).is_ok())
}

#[test]
fn formatting_the_corpus_keeps_its_meaning() {
    for path in corpus() {
        let source = fs::read_to_string(&path).unwrap();
        let name = path.display().to_string();
        match parses(&source) {
            true => keeps_meaning(&source, &name),
            false => assert!(format_source(ID, &source).is_err(), "{name}"),
        }
    }
}

#[test]
fn std_and_the_examples_are_formatted() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    wire_files(&root.join("std"), &mut files);
    wire_files(&root.join("examples"), &mut files);
    let unformatted: Vec<String> = files
        .iter()
        .filter(|path| {
            let source = fs::read_to_string(path).unwrap();
            format(&source) != source
        })
        .map(|path| path.display().to_string())
        .collect();
    assert!(
        unformatted.is_empty(),
        "not formatted, run `wire fmt` on them: {unformatted:?}"
    );
}

/// Places in `source` where a comment can go without changing the tokens
/// around it: between two tokens that do not form `>>` or `>=`.
fn comment_places(source: &str) -> Vec<u32> {
    let tokens = lex(ID, source).unwrap();
    tokens
        .windows(2)
        .filter(|pair| {
            let glued = pair[0].span.end == pair[1].span.start
                && pair[0].value == Token::Greater
                && matches!(pair[1].value, Token::Greater | Token::Equal);
            !glued
        })
        .map(|pair| pair[0].span.end)
        .collect()
}

#[test]
fn comments_anywhere_survive_formatting() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        "std/stream.wire",
        "std/fsm.wire",
        "std/math.wire",
        "std/cdc.wire",
        "std/prelude.wire",
        "std/tests/src/machines.wire",
        "examples/demo.wire",
        "tests/golden/match.wire",
        "tests/golden/aggregates.wire",
        "tests/golden/pipeline.wire",
        "tests/golden/extern.wire",
        "tests/golden/generics.wire",
        "tests/golden/functions.wire",
        "tests/golden/memory.wire",
        "tests/golden/assertions.wire",
        "tests/golden/stream.wire",
        "tests/golden/axil_ram/src/root.wire",
    ];
    for file in files {
        let source = fs::read_to_string(root.join(file)).unwrap();
        for (index, at) in comment_places(&source).into_iter().enumerate() {
            let comment = match index % 3 {
                0 => " /* c */ ",
                1 => " // c\n",
                _ => "\n// c\n",
            };
            let at = at as usize;
            let source = format!("{}{comment}{}", &source[..at], &source[at..]);
            keeps_meaning(&source, &format!("{file} with a comment at {at}"));
        }
    }
}

#[test]
fn a_file_that_does_not_parse_is_an_error() {
    assert!(format_source(ID, "module A( {}").is_err());
    assert!(format_source(ID, "/* open").is_err());
}

#[test]
fn an_empty_file_stays_empty() {
    formats("", "");
    formats("\n\n  \n", "");
}

#[test]
fn layout_depends_only_on_the_tree() {
    formats(
        "module   Top ( a : u< 8 >,b:u<8> )->( y :u<8> ) {y=a+%b;}",
        "module Top(a: u<8>, b: u<8>) -> (y: u<8>) {\n    y = a +% b;\n}\n",
    );
    formats(
        "module Top(\n    a: u<8>,\n) {\n}",
        "module Top(a: u<8>) {}\n",
    );
}

#[test]
fn long_lists_break_one_entry_per_line() {
    kept(
        "module Top(\n    first_input: u<8>,\n    second_input: u<8>,\n    third_input: u<8>,\n    fourth_input: u<8>,\n    fifth_input: u<8>,\n) -> (y: u<8>) {\n    y = first_input;\n}\n",
    );
    kept(
        "fn f() -> u<8> {\n    g(\n        first_argument_name_long,\n        second_argument_name_long,\n        third_argument_name_long,\n        fourth_argument_name_long,\n    )\n}\n",
    );
}

#[test]
fn side_by_side_lists_break_in_order() {
    kept(
        "module Top(a: u<8>) -> (\n    first_output: u<8>,\n    second_output: u<8>,\n    third_output: u<8>,\n    fourth_output: u<8>,\n) {}\n",
    );
}

#[test]
fn bodies_are_one_entry_per_line() {
    formats(
        "struct P { a: u<8>, b: bool }\nenum E: u<2> { A, B = 2 }\ninterface I { v: out bool }\ndomain D { clock: clk, reset: rst high sync, period: 40 }\nstruct Empty {}",
        "struct P {\n    a: u<8>,\n    b: bool,\n}\n\nenum E: u<2> {\n    A,\n    B = 2,\n}\n\ninterface I {\n    v: out bool,\n}\n\ndomain D {\n    clock: clk,\n    reset: rst sync high,\n    period: 40,\n}\n\nstruct Empty {}\n",
    );
    kept("enum Instr {\n    Alu { op: u<2>, rd: u<5> },\n    Imm(u<8>),\n    Nop,\n}\n");
}

#[test]
fn trailing_commas_follow_the_layout() {
    formats("fn f() { g(a, b,); }", "fn f() {\n    g(a, b);\n}\n");
    formats(
        "fn f() { let t = (a,); }",
        "fn f() {\n    let t = (a,);\n}\n",
    );
    formats(
        "fn f() { match x { A => { y }, B => 1 } }",
        "fn f() {\n    match x {\n        A => { y }\n        B => 1,\n    }\n}\n",
    );
    formats(
        "fn f() { match s { P { a, .. } => 1 } }",
        "fn f() {\n    match s {\n        P { a, .. } => 1,\n    }\n}\n",
    );
}

#[test]
fn only_block_and_comb_arms_have_no_comma() {
    formats(
        "fn f() { match x { A => if c { a } else { b } B => match y { _ => 1 } C => comb { z = 1; } } }",
        "fn f() {
    match x {
        A => if c { a } else { b },
        B => match y {
            _ => 1,
        },
        C => comb {
            z = 1;
        }
    }
}
",
    );
}

#[test]
fn inline_comments_stay_before_the_comma() {
    formats(
        "fn f() { let t = g(a /* a */ /* b */ , b /* c */ ,); }",
        "fn f() {\n    let t = g(a /* a */ /* b */, b /* c */);\n}\n",
    );
    formats(
        "fn f() { match x { A => 1 /* a */ , B => { y } /* b */ , C => 2 } }",
        "fn f() {
    match x {
        A => 1 /* a */,
        B => { y } /* b */
        C => 2,
    }
}
",
    );
}

#[test]
fn blocks_that_hold_a_value_stay_on_one_line() {
    kept("fn max(a: u<8>, b: u<8>) -> u<8> {\n    if a > b { a } else { b }\n}\n");
    kept("module Top(en: bool) -> (y: u<8>) {\n    y = if en { 1 } else { 0 };\n}\n");
    formats(
        "module Top(en: bool) -> (y: u<8>) { if en { y = 1; } else { y = 0; } }",
        "module Top(en: bool) -> (y: u<8>) {\n    if en {\n        y = 1;\n    } else {\n        y = 0;\n    }\n}\n",
    );
    formats(
        "fn f() -> u<8> { let x = { let y = 1; y }; x }",
        "fn f() -> u<8> {\n    let x = {\n        let y = 1;\n        y\n    };\n    x\n}\n",
    );
}

#[test]
fn an_if_that_does_not_fit_breaks_every_block() {
    kept(
        "fn f() -> u<8> {\n    if some_long_condition_name {\n        first_long_value_name_here\n    } else {\n        second_long_value_name_here_too\n    }\n}\n",
    );
}

#[test]
fn a_block_like_last_statement_keeps_its_semicolon() {
    formats(
        "fn f() { if a { b(); }; }",
        "fn f() {\n    if a {\n        b();\n    };\n}\n",
    );
    formats(
        "fn f() { if a { b(); }; c(); }",
        "fn f() {\n    if a {\n        b();\n    }\n    c();\n}\n",
    );
}

#[test]
fn empty_statements_go() {
    formats("fn f() { a();; ; }", "fn f() {\n    a();\n}\n");
}

#[test]
fn spacing_follows_the_operators() {
    formats(
        "fn f() { let y = -x [7:0] ++ !b as u<8>; for i in 0 ..= N { g(n : i); } }",
        "fn f() {\n    let y = -x[7:0] ++ !b as u<8>;\n    for i in 0..=N {\n        g(n: i);\n    }\n}\n",
    );
    kept("fn f() {\n    let y = a >> 1 >= b;\n}\n");
    kept("type Wide = u<{ W << 1 }>;\n");
    kept("module Top(x: u<8> @D) -> (y: Stream<u<8>> @D) @D {}\n");
    kept(
        "fn f() {\n    let p = P { a: 1, b: Q {} };\n    let x = Counter::<8>(en);\n    let a = [0; N];\n}\n",
    );
}

#[test]
fn chains_break_before_their_operators() {
    kept(
        "fn f() -> bool {\n    first_condition_name\n        && second_condition_name\n        && third_condition_name\n        && fourth_condition_name_here\n}\n",
    );
}

#[test]
fn types_keep_the_parentheses_they_need() {
    formats("type T = (u<8>);", "type T = u<8>;\n");
    kept("type T = flip (u<8> @D);\n");
    kept("type T = (fn(u<8>) -> u<8>) @D;\n");
    kept("type T = fn(u<8>) -> u<8> @D;\n");
    formats(
        "fn f() { match x { (A) => 1 } }",
        "fn f() {\n    match x {\n        A => 1,\n    }\n}\n",
    );
}

#[test]
fn literals_are_kept_as_written() {
    kept("const A: u<8> = 0xAb_cD;\nconst S: str = \"a\\x41\\n\";\n");
    kept(
        "fn f() {\n    match x {\n        0b1?_0? => 1,\n        -0x1_0..=-1 => 2,\n        _ => t.0,\n    }\n}\n",
    );
}

#[test]
fn declarations_put_docs_then_attributes() {
    formats(
        "///Doc\n///\n///  more   \n#[top] #[a, b(x = 1)] pub module Top() { #[read(sync)] mem m: [u<8>; 4]; }",
        "/// Doc\n///\n///  more\n#[top]\n#[a]\n#[b(x = 1)]\npub module Top() {\n    #[read(sync)]\n    mem m: [u<8>; 4];\n}\n",
    );
    formats(
        "extern module P(\n#[name(\"CLK\")]\nclk: clock,\n/// The lock.\nlocked: bool);",
        "extern module P(\n    #[name(\"CLK\")] clk: clock,\n    /// The lock.\n    locked: bool,\n);\n",
    );
}

#[test]
fn blank_lines_are_kept_once() {
    formats(
        "\n\nconst A: uint = 1;\n\n\n\nconst B: uint = 2;\nconst C: uint = 3;\n\n",
        "const A: uint = 1;\n\nconst B: uint = 2;\nconst C: uint = 3;\n",
    );
    formats(
        "fn f() {\n\n    a();\n\n\n    b();\n\n}",
        "fn f() {\n    a();\n\n    b();\n}\n",
    );
    formats(
        "struct S {\n    a: u<8>,\n\n    b: u<8>,\n}",
        "struct S {\n    a: u<8>,\n\n    b: u<8>,\n}\n",
    );
    formats("fn f() { g(a,\n\n b); }", "fn f() {\n    g(a, b);\n}\n");
}

#[test]
fn comments_stay_where_they_are() {
    kept("// First.\n\n/* Block\n   comment. */\nconst A: uint = 1; // After.\n// Last.\n");
    kept(
        "fn f() {\n    // Before.\n    a(); // After.\n\n    // Alone.\n    b(/* inside */ c);\n    // Closing.\n}\n",
    );
    kept("struct S {\n    a: u<8>, // A.\n    // B next.\n    b: u<8>,\n}\n");
    formats(
        "fn f() { g(a, // A.\n b); }",
        "fn f() {\n    g(\n        a, // A.\n        b,\n    );\n}\n",
    );
    formats(
        "const A: uint = 1;   // Trailing.   \n",
        "const A: uint = 1; // Trailing.\n",
    );
    formats(
        "fn f() -> bool {\n    a // A.\n    && b\n}",
        "fn f() -> bool {\n    a // A.\n        && b\n}\n",
    );
    kept("fn f() { // Opening.\n    a();\n}\n");
}

#[test]
fn imports_are_sorted() {
    formats(
        "use b::{z, a};\nuse a::y;\npub use a::x;\n\nuse c::d;\nuse a::w;\n",
        "pub use a::x;\nuse a::y;\nuse b::{a, z};\n\nuse a::w;\nuse c::d;\n",
    );
    kept("use b::x;\n// Keeps the order.\nuse a::y;\n");
    kept("use b::{\n    z, // Last.\n    a,\n};\n");
}

#[test]
fn a_last_array_argument_breaks_alone() {
    kept(
        "fn f() {\n    expect(Mealy::<_, _, _, step, Light::Red>(go), [\n        false,\n        true,\n        false,\n        true,\n        false,\n        true,\n        false,\n        true,\n        false,\n        true,\n    ]);\n}\n",
    );
    kept(
        "fn f() {\n    let p = make(P {\n        first_field: first_value,\n        second_field: second_value,\n        third_field: third_value,\n    });\n}\n",
    );
}

#[test]
fn an_assertion_message_moves_to_the_next_line_first() {
    kept(
        "fn f() {\n    assert first_condition_name || second_condition_name || third_name,\n        \"a message long enough to need a line of its own\";\n}\n",
    );
}

#[test]
fn lines_end_without_carriage_returns() {
    formats(
        "const A: uint = 1; // A.\r\n\r\nconst B: uint = 2;\r\n",
        "const A: uint = 1; // A.\n\nconst B: uint = 2;\n",
    );
}

#[test]
fn a_comment_after_an_import_keeps_it_in_place() {
    kept("use b::x;\nuse a::y; // About y.\n\nconst A: uint = 1;\n");
}

#[test]
fn comments_between_attributes_stay_between_them() {
    kept("/// Doc.\n// Before.\n#[top]\n// Between.\n#[name(\"x\")]\n// After.\nmodule A() {}\n");
    kept("fn f() {\n    #[a]\n    // After.\n    let x = 1;\n}\n");
    kept("struct S {\n    /// Doc.\n    // Before.\n    #[packed] a: u<8>,\n}\n");
}

#[test]
fn a_comment_before_else_stays_before_it() {
    kept("fn f() {\n    if a {\n        b();\n    } // A.\n    else {\n        d();\n    }\n}\n");
    kept(
        "fn f() {\n    if a {\n        b();\n    }\n    // A.\n    else {\n        d();\n    }\n}\n",
    );
    kept("fn f() {\n    if a {\n        b();\n    } /* A. */ else {\n        d();\n    }\n}\n");
}

#[test]
fn a_value_after_a_comment_goes_one_level_deeper() {
    formats(
        "fn f() { let x = // A.\n 1; y = // B.\n 2; }",
        "fn f() {\n    let x = // A.\n        1;\n    y = // B.\n        2;\n}\n",
    );
    kept("fn f() {\n    y = /* A. */ 1;\n}\n");
}

#[test]
fn items_on_several_lines_are_set_apart() {
    formats(
        "use a::b;\nenum A { X }\nenum B { Y }\n/// W.\nconst W: uint = 8;\n/// D.\n#[x]\nconst D: uint = 4;\n// Leads f.\nfn f() {}\nfn g() { h(); }\n",
        "use a::b;\n\nenum A {\n    X,\n}\n\nenum B {\n    Y,\n}\n\n/// W.\nconst W: uint = 8;\n/// D.\n#[x]\nconst D: uint = 4;\n// Leads f.\nfn f() {}\n\nfn g() {\n    h();\n}\n",
    );
}

#[test]
fn a_comment_before_a_semicolon_stays_before_it() {
    kept("type T = u<8>\n// T.\n;\n");
    kept("fn f() {\n    let x = 1 /* X. */;\n}\n");
}

#[test]
fn long_arrays_break_one_element_per_line() {
    formats(
        "fn f() { let x = [1, 2, 3, 4, 4, 5, 6, 7, 8, 123124, 123414143415135135135, 135135, 135, 135135135135135, 12312312323]; }",
        "fn f() {\n    let x = [\n        1,\n        2,\n        3,\n        4,\n        4,\n        5,\n        6,\n        7,\n        8,\n        123124,\n        123414143415135135135,\n        135135,\n        135,\n        135135135135135,\n        12312312323,\n    ];\n}\n",
    );
    formats(
        "fn f() { let v = [\n1,\n2,\n3]; }",
        "fn f() {\n    let v = [1, 2, 3];\n}\n",
    );
}

#[test]
fn a_first_item_on_several_lines_adds_no_blank_lines() {
    kept("// Header.\nfn f() {\n    g();\n}\n// End.\n");
}

#[test]
fn a_block_comment_after_a_line_comment_starts_at_the_indentation() {
    formats(
        "fn f() {\n    g(a // x\n    /* y */);\n}\n",
        "fn f() {\n    g(\n        a, // x\n        /* y */\n    );\n}\n",
    );
    kept(
        "fn f() {\n    if a {\n        b();\n    } // A.\n    /* B. */ else {\n        c();\n    }\n}\n",
    );
}
