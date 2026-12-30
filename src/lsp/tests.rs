use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::source::{SourceId, Span};

use super::analysis::{Analysis, Model, Root};
use super::completion::{self, Completed, Completion};
use super::features;
use super::text::{Edit, Encoding, difference};
use super::{Completing, Server};

mod actions;
mod navigation;

use lsp_server::{Connection, Message, Notification, Request, RequestId};
use lsp_types::{NumberOrString, Position, PublishDiagnosticsParams, Uri};

/// A client that expands snippets.
const CLIENT: Completing = Completing {
    snippets: true,
    insert_replace: false,
};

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
    fn complete_at(&self, current: &str, cursor: usize, snippets: bool) -> Vec<Completion> {
        completion::complete(
            self.model(),
            self.source,
            &self.text,
            current,
            cursor,
            snippets,
        )
        .found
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
module Counter<const W: uint>(en: bool) -> (count: u<W>, wrap: bool) {
    /// The count so far.
    reg c: u<W> = 0;
    c.next = if en { c +% 1 } else { c };
    count = c;
    wrap = en && c == 3;
}

#[top]
module Top(go: bool) -> (small: u<4>, big: u<8>) {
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
        "module Counter<const W: uint>(en: bool) -> (count: u<W>, wrap: bool) {"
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
    assert_eq!(named.unwrap().start, fixture.find("en: ", 0));
}

#[test]
fn verilog_attribute_names_are_no_references() {
    let source = "const DEPTH: uint = 4;
#[top]
module Top(keep: u<4>) -> (y: u<4>) {
    #[verilog(keep, depth = DEPTH)]
    reg r: u<4> = 0;
    r.next = keep;
    y = r;
}
";
    let fixture = Fixture::new(source);
    assert!(fixture.analysis.diagnostics.is_empty());
    let uses = |needle| {
        let at = fixture.find(needle, 0);
        features::references(fixture.model(), fixture.source, at, true).len()
    };
    // The port and `r.next = keep`.
    assert_eq!(uses("keep: "), 2);
    // The constant and the attribute's value.
    assert_eq!(uses("DEPTH: "), 2);
}

#[test]
fn field_reads_go_to_the_port_of_the_instance() {
    let fixture = Fixture::new(COUNTERS);
    let read = |needle| {
        let at = fixture.find(needle, 0) + 2;
        features::definition(fixture.model(), fixture.source, at).map(|span| span.start)
    };
    assert_eq!(read("a.wrap"), Some(fixture.find("wrap: ", 0)));
    assert_eq!(read("b.count"), Some(fixture.find("count: ", 0)));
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
        fixture.find("count: ", 0),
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
         module Counter<const W: uint>(en: bool) -> (count: u<W>, wrap: bool)\n\
         ```\n\
         \n---\n\nCounts enabled cycles.\n"
    );
}

#[test]
fn hover_shows_types_in_a_function_nothing_calls() {
    let fixture = Fixture::new(
        "\
fn widen(x: u<4>) -> u<5> {
    let sum = x + x;
    sum
}

module Top(a: u<4>) -> (y: u<4>) @Sys {
    y = a;
}
",
    );
    assert_eq!(
        fixture.hover("sum", 0),
        "```wire\nlet sum: u<5>\n```\n5 bits\n"
    );
}

#[test]
fn hover_shows_the_written_type_where_nothing_elaborates() {
    let fixture = Fixture::new(
        "\
module Unused<T>(x: T) -> (y: T) {
    let z: T = x;
    y = z;
}

#[top]
module Top(a: bool) -> (b: bool) {
    b = a;
}
",
    );
    assert!(fixture.analysis.diagnostics.is_empty());
    assert_eq!(fixture.hover("z;", 0), "```wire\nlet z: T\n```\n");
    assert_eq!(
        fixture.definition("x;", 0),
        "module Unused<T>(x: T) -> (y: T) {"
    );
}

/// The hover text of built-in `name`'s form and description, as in `builtin`.
fn described(form: &str, description: &str) -> String {
    format!("```wire\n{form}\n```\n{description}\n")
}

#[test]
fn hover_on_built_in_methods_shows_the_form_and_each_result() {
    let fixture = Fixture::new(
        "\
enum Op: u<3> { Add = 2, Sub, Neg = 7 }

module Pick<const W: uint>(x: u<W>) -> (y: u<W>, h: u<2>) {
    reg r: u<W> = 0;
    r.next = x;
    y = r.next;
    h = x.trunc::<2>();
}

module Kind<domain D>() -> (k: bool) {
    k = D.has_reset;
}

#[top]
module Top(b: u<3>, a: u<2>, d: u<8>, we: bool)
    -> (op: Op, p: u<2>, q: u<2>, v: u<4>, w: u<8>, m: u<8>, k: bool) {
    op = Op::from_bits(b);
    let one = Pick::<4>(x: 0);
    let two = Pick::<8>(x: 0);
    p = one.h;
    q = two.h;
    v = one.y;
    w = two.y;
    mem ram: [u<8>; 4];
    comb { if we { ram.write(a, d); } }
    m = ram.read(a);
    k = Kind::<Sys>();
}
",
    );
    let errors: Vec<_> = fixture
        .analysis
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.is_error())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");

    let (form, description) = super::builtin::method("trunc");
    assert_eq!(
        fixture.hover("trunc", 0),
        described(form, description) + "\n```wire\nresult: u<2> @Sys\n```\n2 bits\n"
    );
    let (form, description) = super::builtin::method("next");
    assert_eq!(
        fixture.hover("next;", 0),
        described(form, description)
            + "\n```wire\n\
               result\n\
               Pick::<4>: u<4> @Sys  // 4 bits\n\
               Pick::<8>: u<8> @Sys  // 8 bits\n\
               ```\n"
    );
    let (form, description) = super::builtin::method("from_bits");
    assert_eq!(
        fixture.hover("from_bits", 0),
        described(form, description) + "\n```wire\nresult: Op @Sys\n```\n3 bits\n"
    );
    let (form, description) = super::builtin::method("read");
    assert_eq!(
        fixture.hover("read", 0),
        described(form, description) + "\n```wire\nresult: u<8> @Sys\n```\n8 bits\n"
    );
    // A write gives no value.
    let (form, description) = super::builtin::method("write");
    assert_eq!(fixture.hover("write", 0), described(form, description));
    let (form, description) = super::builtin::method("has_reset");
    assert_eq!(
        fixture.hover("has_reset", 0),
        described(form, description) + "\n```wire\nresult: bool\n```\n1 bit\n"
    );
}

#[test]
fn hover_on_in_reset_shows_a_value_of_the_domain() {
    let fixture = Fixture::new(
        "\
#[top]
module Top() -> (y: bool) {
    y = Sys.in_reset;
}
",
    );
    let (form, description) = super::builtin::method("in_reset");
    assert_eq!(
        fixture.hover("in_reset", 0),
        described(form, description) + "\n```wire\nresult: bool @Sys\n```\n1 bit\n"
    );
}

#[test]
fn hover_describes_sign_extend_signed_and_reinterpret() {
    let fixture = Fixture::new(
        "\
#[top]
module Top(a: u<8>) -> (w: u<32>, n: s<8>, e: [u<2>; 4]) {
    w = a.sign_extend();
    n = a.signed();
    e = a.reinterpret();
}
",
    );
    assert!(fixture.analysis.diagnostics.is_empty());

    let (form, description) = super::builtin::method("sign_extend");
    assert_eq!(
        fixture.hover("sign_extend", 0),
        described(form, description) + "\n```wire\nresult: u<32> @Sys\n```\n32 bits\n"
    );
    let (form, description) = super::builtin::method("signed");
    assert_eq!(
        fixture.hover("signed", 0),
        described(form, description) + "\n```wire\nresult: s<8> @Sys\n```\n8 bits\n"
    );
    let (form, description) = super::builtin::method("reinterpret");
    assert_eq!(
        fixture.hover("reinterpret", 0),
        described(form, description) + "\n```wire\nresult: [u<2>; 4] @Sys\n```\n8 bits\n"
    );
}

#[test]
fn a_field_named_like_a_method_hovers_as_the_field() {
    let fixture = Fixture::new(
        "\
struct Packet { bits: u<4> }

#[top]
module Top(p: Packet) -> (y: u<4>) {
    y = p.bits;
}
",
    );
    assert_eq!(
        fixture.hover("bits;", 0),
        "```wire\nfield bits: u<4> @Sys\n```\n4 bits\n"
    );
}

#[test]
fn a_field_read_from_a_call_or_an_element_is_no_built_in_method() {
    let fixture = Fixture::new(
        "\
struct Flags { signed: bool, pad: u<2> }

fn flags(x: u<3>) -> Flags {
    x.reinterpret()
}

#[top]
module Top(a: u<3>, each: [Flags; 2]) -> (y: bool, z: bool) {
    y = flags(a).signed;
    z = each[0].signed;
}
",
    );
    assert!(fixture.analysis.diagnostics.is_empty());

    let offset = fixture.find("signed;", 0);
    assert_eq!(
        features::hover(fixture.model(), fixture.source, offset),
        None
    );

    // An element's field is the struct's field.
    let offset = fixture.find("signed;", 1);
    let (_, text) = features::hover(fixture.model(), fixture.source, offset).unwrap();
    assert_eq!(text, "```wire\nfield signed: bool @Sys\n```\n1 bit\n");
}

#[test]
fn hover_on_built_in_types_shows_each_lowered_type_and_its_range() {
    let fixture = Fixture::new(
        "\
module Wide<const W: uint>(x: u<W>) -> (y: u<W>) {
    y = x;
}

#[top]
module Top(a: s<8>, b: s<70>, c: u<64>, i: Index<5>)
    -> (p: u<4>, q: u<8>, r: bool) {
    const N: uint = 3;
    p = Wide::<4>(x: 0);
    q = Wide::<8>(x: 0);
    r = a == 0 && b == 0 && c == 0 && i == 0;
}
",
    );
    let (form, description) = super::builtin::ty("u");
    assert_eq!(
        fixture.hover("u<W>", 0),
        described(form, description)
            + "\n```wire\n\
               Wide::<4>: u<4>  // 4 bits, 0 … 15\n\
               Wide::<8>: u<8>  // 8 bits, 0 … 255\n\
               ```\n"
    );
    assert_eq!(
        fixture.hover("u<64>", 0),
        described(form, description) + "\n```wire\nu<64>\n```\n64 bits, 0 … 18446744073709551615\n"
    );
    let (form, description) = super::builtin::ty("s");
    assert_eq!(
        fixture.hover("s<8>", 0),
        described(form, description) + "\n```wire\ns<8>\n```\n8 bits, -128 … 127\n"
    );
    assert_eq!(
        fixture.hover("s<70>", 0),
        described(form, description) + "\n```wire\ns<70>\n```\n70 bits, -2^69 … 2^69 - 1\n"
    );
    let (form, description) = super::builtin::ty("Index");
    assert_eq!(
        fixture.hover("Index", 0),
        described(form, description) + "\n```wire\nIndex<5>\n```\n3 bits, 0 … 4\n"
    );
    let (form, description) = super::builtin::ty("bool");
    assert_eq!(
        fixture.hover("bool", 0),
        described(form, description) + "\n```wire\nbool\n```\n1 bit, false … true\n"
    );
    // A compile-time type has no width.
    let (form, description) = super::builtin::ty("uint");
    assert_eq!(fixture.hover("uint = 3", 0), described(form, description));
}

#[test]
fn a_local_does_not_hide_a_built_in_type() {
    let fixture = Fixture::new(
        "\
#[top]
module Top(a: s<8>) -> (y: s<4>) {
    let s = a;
    let t: s<4> = s.trunc();
    y = t;
}
",
    );
    assert!(fixture.analysis.diagnostics.is_empty());
    let (form, description) = super::builtin::ty("s");
    assert_eq!(
        fixture.hover("s<4> =", 0),
        described(form, description) + "\n```wire\ns<4>\n```\n4 bits, -8 … 7\n"
    );
    assert_eq!(
        features::definition(fixture.model(), fixture.source, fixture.find("s<4> =", 0)),
        None
    );
}

#[test]
fn built_in_types_in_a_generic_struct_are_labelled_with_its_instances() {
    let fixture = Fixture::new(
        "\
struct Pair<const W: uint> { a: u<W>, b: bool }

module Make<const W: uint>(x: u<W>) -> (y: Pair<W>) {
    y = Pair { a: x, b: true };
}

#[top]
module Top() -> (p: Pair<4>, q: Pair<8>) {
    p = Make::<4>(x: 0);
    q = Make::<8>(x: 0);
}
",
    );
    let (form, description) = super::builtin::ty("u");
    assert_eq!(
        fixture.hover("u<W>", 0),
        described(form, description)
            + "\n```wire\n\
               Pair<4>: u<4>  // 4 bits, 0 … 15\n\
               Pair<8>: u<8>  // 8 bits, 0 … 255\n\
               ```\n"
    );
}

#[test]
fn locals_do_not_hide_types() {
    let fixture = Fixture::new(
        "\
struct Pair { a: u<4> }

struct Box<const W: uint> { v: u<W> }

module Wide<const W: uint>(x: u<W>) -> (y: u<W>) {
    y = x;
}

#[top]
module Top(x: u<4>) -> (y: u<4>, z: u<4>) {
    let Pair = x;
    let p: Pair = Pair { a: Pair };
    let Pair { a: q } = p;
    y = p.a +% q;
    const N: uint = 4;
    z = Wide::<N>(x: x);
    let b: Box<N> = Box { v: x };
}
",
    );
    let pair = "struct Pair { a: u<4> }";
    assert!(fixture.analysis.diagnostics.iter().all(|d| !d.is_error()));
    assert_eq!(fixture.definition("Pair = Pair", 0), pair);
    assert_eq!(fixture.definition("Pair {", 1), pair);
    assert_eq!(fixture.definition("Pair }", 0), "let Pair = x;");
    assert_eq!(fixture.definition("Pair { a: q", 0), pair);
    assert_eq!(fixture.definition("a: q", 0), pair);
    // A field read follows the type the local is declared with.
    assert_eq!(fixture.definition("a +%", 0), pair);
    // A bare generic argument may name a constant.
    assert_eq!(fixture.definition("N>(", 0), "const N: uint = 4;");
    assert_eq!(fixture.definition("N> =", 0), "const N: uint = 4;");
    assert_eq!(
        fixture.hover("b:", 0),
        "```wire\nlet b: Box<4> @Sys\n```\n4 bits\n"
    );
}

#[test]
fn hover_on_variants_shows_each_enum_and_the_encoding() {
    let fixture = Fixture::new(
        "\
enum Op: u<3> { Add = 2, Sub, Neg = 7 }

#[encoding(one_hot)]
enum State { Idle, Busy, Done }

enum Signed: s<4> { Low = -1, High = 3 }

enum Maybe<T> {
    None,
    /// Holds a value.
    Some(T),
    Pair { a: T, b: bool },
}

enum Unused { A, B = 3 }

enum Open<T> { C(T), D = 3 }

module Wrap<const W: uint>(x: u<W>) -> (y: Maybe<u<W>>) {
    y = if x == 0 { Maybe::None } else { Maybe::Pair { a: x, b: true } };
}

#[top]
module Top(x: u<4>) -> (op: Op, st: State, z: Signed, m: Maybe<u<4>>, n: Maybe<u<8>>) {
    op = Op::Sub;
    st = State::Busy;
    z = Signed::Low;
    m = Wrap::<4>(x: x);
    n = Maybe::Some(0);
}
",
    );
    assert_eq!(
        fixture.hover("Sub;", 0),
        "```wire\nOp::Sub\n```\ntag 3 (0b011): u<3>, 3 bits\n"
    );
    assert_eq!(
        fixture.hover("Busy;", 0),
        "```wire\nState::Busy\n```\ntag 2 (0b010): u<3>, 3 bits\n"
    );
    assert_eq!(
        fixture.hover("Low", 0),
        "```wire\nSigned::Low\n```\ntag -1 (0b1111): s<4>, 4 bits\n"
    );
    assert_eq!(
        fixture.hover("Some", 1),
        "```wire\n\
         variant Some(T)\n\
         Maybe<u<4>>::Some(u<4>)  // tag 1 (0b01): u<2>, 7 bits\n\
         Maybe<u<8>>::Some(u<8>)  // tag 1 (0b01): u<2>, 11 bits\n\
         ```\n\
         \n---\n\nHolds a value.\n"
    );
    assert_eq!(
        fixture.hover("Pair {", 1),
        "```wire\n\
         variant Pair { a: T, b: bool }\n\
         Maybe<u<4>>::Pair { a: u<4>, b: bool }  // tag 2 (0b10): u<2>, 7 bits\n\
         Maybe<u<8>>::Pair { a: u<8>, b: bool }  // tag 2 (0b10): u<2>, 11 bits\n\
         ```\n"
    );
    // An enum without generic parameters is lowered though nothing uses it.
    assert_eq!(
        fixture.hover("B = 3", 0),
        "```wire\nUnused::B\n```\ntag 3 (0b11): u<2>, 2 bits\n"
    );
    assert_eq!(
        fixture.hover("D = 3", 0),
        "```wire\nenum Open<T> {\n    D = 3\n}\n```\n"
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

module Top(a: u<8>) -> (b: u<8>) {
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

module Top(a: u<2>) -> (b: u<2>) {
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

const PLACES: &str = "\
/// The operation.
enum Op { Add, Sub }

struct Pair {
    a: u<8>,
    /// The second.
    b: u<8>,
}

const LIMIT: u<4> = 9;

fn twice(x: u<8>) -> u<9> {
    x + x
}

/// Adds or subtracts.
module Alu(op: Op, x: u<8>) -> (y: u<8>) {
    y = x;
}

pipeline double(v: u<8>) -> u<9> latency 1 {
  stage;
    v + v
}

#[top]
module Top(go: bool) -> (count: u<8>) {
    reg c: u<8> = 0;
    reg op: Op = Op::Add;
    c.next = c;
    op.next = op;
    comb {
        count = c;
    }
    let p = Pair { a: c, b: c };
    let alu = Alu(op: op, x: c);
    match op {
        Op::Add => {}
        _ => {}
    }
}
";

/// The completions at the `|` in `typed`, which replaces the first
/// `written` in `PLACES`.
fn completions_at(fixture: &Fixture, written: &str, typed: &str) -> Vec<Completion> {
    let (before, after) = typed.split_once('|').expect("a cursor");
    let typing = PLACES.replacen(written, &format!("{before}{after}"), 1);
    let cursor = find(PLACES, written, 0) as usize + before.len();
    fixture.complete_at(&typing, cursor, true)
}

/// The labels completion offers at the `|` in `typed`, which replaces the
/// first `written` in `PLACES`.
fn at(fixture: &Fixture, written: &str, typed: &str) -> Vec<String> {
    completions_at(fixture, written, typed)
        .into_iter()
        .map(|completion| completion.label)
        .collect()
}

/// The items, functions and packages of `PLACES`' file scope.
const SCOPE: [&str; 21] = [
    "Alu", "LIMIT", "Op", "Pair", "Sys", "Top", "clog2", "delay", "double", "elapsed", "fell",
    "max", "min", "past", "pow", "pow2", "root", "rose", "stable", "std", "twice",
];

/// The items of `std` that a file of `PLACES` could import and that fit
/// where an expression starts.
const IMPORTABLE: [&str; 15] = [
    "AsyncFifo",
    "Fifo",
    "GrayCount",
    "Mealy",
    "Moore",
    "PulseSync",
    "Skid",
    "Sync2",
    "SyncBits",
    "Synchronizer",
    "chain",
    "expect",
    "popcount",
    "stimuli",
    "tree",
];

/// A whole completion list: `locals`, then the names of `SCOPE`, then the
/// items of `IMPORTABLE`, then `keywords`, each sorted.
fn list(locals: &[&str], keywords: &[&str]) -> Vec<String> {
    list_with(locals, &[], keywords)
}

/// [`list`], with `more` names among those of `SCOPE`.
fn list_with(locals: &[&str], more: &[&str], keywords: &[&str]) -> Vec<String> {
    let mut locals = locals.to_vec();
    locals.sort_unstable();
    let mut keywords = keywords.to_vec();
    keywords.sort_unstable();
    let mut scope = [SCOPE.as_slice(), more].concat();
    scope.sort_unstable();
    [locals, scope, IMPORTABLE.to_vec(), keywords]
        .concat()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

const TOP_LOCALS: [&str; 6] = ["alu", "c", "count", "go", "op", "p"];
const MODULE: [&str; 11] = [
    "let", "reg", "mem", "const", "comb", "if", "match", "for", "assert", "assume", "cover",
];
const BLOCK: [&str; 8] = [
    "let", "const", "if", "match", "for", "assert", "assume", "cover",
];
const EXPRESSION: [&str; 5] = ["if", "match", "true", "false", "dontcare"];
const TYPES: [&str; 13] = [
    "Index", "Op", "Pair", "bool", "clock", "int", "reset", "root", "s", "std", "str", "u", "uint",
];

#[test]
fn items_start_at_the_top_level() {
    let fixture = Fixture::new(PLACES);
    let end = PLACES.trim_end();
    let items = [
        "const",
        "domain",
        "enum",
        "extern",
        "fn",
        "interface",
        "module",
        "pipeline",
        "pub",
        "struct",
        "test",
        "top",
        "type",
        "use",
    ];
    assert_eq!(at(&fixture, end, &format!("{end}\nmo|")), items);
    assert_eq!(
        at(&fixture, end, &format!("{end}\n// note\n#[top]\nmo|")),
        items
    );
    assert_eq!(at(&fixture, "struct Pair", "mo|\nstruct Pair"), items);
    assert_eq!(
        at(&fixture, end, &format!("{end}\n#[top]\npub /* note */ mo|")),
        [
            "const",
            "domain",
            "enum",
            "extern",
            "fn",
            "interface",
            "module",
            "pipeline",
            "struct",
            "type",
            "use"
        ]
    );
    assert_eq!(at(&fixture, end, &format!("{end}\nextern mo|")), ["module"]);
    assert!(at(&fixture, end, &format!("{end}\npub pub mo|")).is_empty());
    assert!(at(&fixture, end, &format!("{end}\n// mo|")).is_empty());
    assert!(at(&fixture, end, &format!("{end}\nmodule |")).is_empty());
}

#[test]
fn statements_start_in_blocks_of_each_kind() {
    let fixture = Fixture::new(PLACES);
    assert_eq!(
        at(&fixture, "    c.next = c;", "    c.next = c;\n    re|"),
        list(&TOP_LOCALS, &MODULE)
    );
    assert_eq!(
        at(&fixture, "Op::Add => {}", "Op::Add => { re| }"),
        list(&TOP_LOCALS, &MODULE)
    );
    assert_eq!(
        at(
            &fixture,
            "    match op {",
            "    if go { re| }\n    match op {"
        ),
        list(&TOP_LOCALS, &MODULE)
    );
    assert_eq!(
        at(
            &fixture,
            "        count = c;",
            "        count = c;\n        fo|"
        ),
        list(&TOP_LOCALS, &BLOCK)
    );
    assert_eq!(
        at(&fixture, "let p = Pair { a: c, b: c };", "let p = { re| };"),
        list(&TOP_LOCALS, &[BLOCK.as_slice(), &["if"]].concat())
    );
    // A function or pipeline body's tail is its value, so `if` comes twice.
    let function = [BLOCK.as_slice(), &["if", "return"]].concat();
    assert_eq!(
        at(&fixture, "    x + x", "    m|\n    x + x"),
        list(&["x"], &function)
    );
    let pipeline = [BLOCK.as_slice(), &["if", "stage"]].concat();
    assert_eq!(
        at(&fixture, "  stage;", "  stage;\n  s|"),
        list(&["v"], &pipeline)
    );
    assert_eq!(
        at(&fixture, "    match op {", "    if go {} |\n    match op {"),
        list(&TOP_LOCALS, &[MODULE.as_slice(), &["else"]].concat())
    );
}

#[test]
fn expressions_types_and_domains_take_their_own_names() {
    let fixture = Fixture::new(PLACES);
    assert_eq!(
        at(&fixture, "c.next = c;", "c.next = |c;"),
        list(&TOP_LOCALS, &EXPRESSION)
    );
    let builtin = [
        "Index", "bool", "clock", "int", "reset", "s", "str", "u", "uint",
    ];
    // A generic argument also takes the interface `std::stream::Stream`.
    let mut generic = list_with(&TOP_LOCALS, &builtin, &EXPRESSION);
    let at_skid = generic.iter().position(|name| name == "Skid").unwrap();
    generic.insert(at_skid + 1, "Stream".to_owned());
    assert_eq!(at(&fixture, "reg c: u<8> = 0;", "let d = Alu::<|"), generic);
    let mut types = TYPES.map(str::to_owned).to_vec();
    types.extend(["Stream", "flip"].map(str::to_owned));
    assert_eq!(at(&fixture, "reg c: u<8> = 0;", "reg c: |"), types);
    let mut input = types.clone();
    input.push("inout".to_owned());
    assert_eq!(at(&fixture, "go: bool", "go: |"), input);
    assert_eq!(at(&fixture, "go: bool", "go: inout |"), types);
    assert_eq!(at(&fixture, "count: u<8>", "count: |"), types);
    let mut field = types.clone();
    field.extend(["in", "out"].map(str::to_owned));
    let alu = "module Alu(op: Op, x: u<8>) -> (y: u<8>) {";
    assert_eq!(at(&fixture, alu, "interface Bus { ready: |"), field);
    assert_eq!(at(&fixture, "reg c: u<8> = 0;", "reg c: u<8> @|"), ["Sys"]);
    assert_eq!(at(&fixture, "-> u<9> latency", "-> u<9> |"), ["latency"]);
    assert_eq!(
        at(&fixture, "reg c: u<8> = 0;", "let x = if go { c } |"),
        ["else"]
    );
}

#[test]
fn names_being_declared_numbers_and_broken_text_get_nothing() {
    let fixture = Fixture::new(PLACES);
    for (written, typed) in [
        ("reg c: u<8> = 0;", "reg |"),
        ("reg c: u<8> = 0;", "for |"),
        ("reg c: u<8> = 0;", "let x = 1|"),
        ("reg c: u<8> = 0;", "let x = c |"),
        ("go: bool", "g|: bool"),
        ("enum Op { Add, Sub }", "enum Op { Add, | }"),
        ("/// The operation.", "use root:|\n/// The operation."),
        ("reg c: u<8> = 0;", "reg c: u<8> = ;\n    re|"),
        ("c.next = c;", "f() = |"),
        ("c.next = c;", "c.next = f().|"),
    ] {
        assert!(
            at(&fixture, written, typed).is_empty(),
            "{typed}: {:?}",
            at(&fixture, written, typed)
        );
    }

    // An error in another item is no matter.
    let broken = PLACES.replace("    x + x\n", "    x + \n");
    let typing = broken.replace("c.next = c;", "c.next = c;\n    re");
    let cursor = find(&typing, "\n    re", 0) as usize + 7;
    let found: Vec<String> = fixture
        .complete_at(&typing, cursor, true)
        .into_iter()
        .map(|completion| completion.label)
        .collect();
    assert_eq!(found, list(&TOP_LOCALS, &MODULE));

    // Nor is an edit in an item before it.
    let renamed = PLACES.replace("module Alu(", "module Alus(");
    let typing = renamed.replace("c.next = c;", "c.next = c;\n    re");
    let cursor = find(&typing, "\n    re", 0) as usize + 7;
    let found: Vec<String> = fixture
        .complete_at(&typing, cursor, true)
        .into_iter()
        .map(|completion| completion.label)
        .collect();
    assert_eq!(found, list(&TOP_LOCALS, &MODULE));
}

#[test]
fn patterns_and_expected_enums_offer_variants_first() {
    let fixture = Fixture::new(PLACES);
    let destructure = ["Pair", "root", "std"];
    assert_eq!(at(&fixture, "reg c: u<8> = 0;", "let |"), destructure);
    assert_eq!(at(&fixture, "reg c: u<8> = 0;", "let (a, |"), destructure);
    assert!(at(&fixture, "reg c: u<8> = 0;", "let Pair { a, | } = p;").is_empty());
    assert_eq!(
        at(&fixture, "Op::Add => {}", "|"),
        ["Op::Add", "Op::Sub", "LIMIT", "Op", "Pair", "root", "std"]
    );
    let mut expected = vec!["Op::Add".to_owned(), "Op::Sub".to_owned()];
    expected.extend(list(&TOP_LOCALS, &EXPRESSION));
    assert_eq!(at(&fixture, "op.next = op;", "op.next = |"), expected);
    assert_eq!(at(&fixture, "op.next = op;", "op = |"), expected);
    assert_eq!(at(&fixture, "c.next = c;", "c.next = if op == |"), expected);
    assert_eq!(
        at(&fixture, "c.next = c;", "c.next = if alu.y != |"),
        list(&TOP_LOCALS, &EXPRESSION)
    );

    let renamed = PLACES.replace(
        "module Alu(op: Op,",
        "use Op as Operation;\nmodule Alu(op: Op,",
    );
    let fixture = Fixture::new(&renamed);
    let typing = renamed.replace("op.next = op;", "op.next = ");
    let cursor = find(&typing, "op.next = ", 0) as usize + 10;
    let found = fixture.complete_at(&typing, cursor, true);
    assert_eq!(found[0].label, "Op::Add");
}

#[test]
fn variants_take_the_name_the_enum_has_in_the_file() {
    let root = scratch("aliased-enum");
    write(
        &root,
        &[
            ("wire.toml", "[spool]\nname = \"chip\"\n"),
            ("src/states.wire", "pub enum State { Idle, Busy }\n"),
            (
                "src/root.wire",
                "use states::State as S;\n\n#[top]\nmodule Top(go: bool) -> (s: S) {\n    reg st: S = S::Idle;\n    st.next = st;\n    s = st;\n}\n",
            ),
        ],
    );
    let path = root.join("src/root.wire");
    let text = fs::read_to_string(&path).unwrap();
    let analysis = Analysis::new(Root::of(&path), &HashMap::new());
    let model = analysis.model.as_ref().expect("the spool resolves");
    let source = analysis.ids[&path];
    let labels = |typed: &str| {
        let (before, after) = typed.split_once('|').expect("a cursor");
        let typing = text.replacen("st.next = st;", &format!("{before}{after}"), 1);
        let cursor = find(&text, "st.next = st;", 0) as usize + before.len();
        completion::complete(model, source, &text, &typing, cursor, true)
            .found
            .into_iter()
            .map(|completion| completion.label)
            .take(2)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels("st.next = |"), ["S::Busy", "S::Idle"]);
    assert_eq!(labels("match st { |"), ["S::Busy", "S::Idle"]);
}

#[test]
fn members_paths_fields_and_inputs() {
    let fixture = Fixture::new(PLACES);
    let assigned = "let p = Pair { a: c, b: c };";
    assert_eq!(at(&fixture, assigned, "let q = p.|"), ["a", "b", "bits"]);
    assert_eq!(
        at(&fixture, assigned, "let q = c.|"),
        [
            "all",
            "any",
            "bits",
            "next",
            "parity",
            "reinterpret",
            "reverse",
            "sat_add",
            "sat_mul",
            "sat_sub",
            "sign_extend",
            "signed",
            "to_index",
            "trunc"
        ]
    );
    assert_eq!(at(&fixture, assigned, "let q = Op::|"), ["Add", "Sub"]);
    assert_eq!(at(&fixture, assigned, "let q = alu.|"), ["op", "x", "y"]);
    assert_eq!(
        at(&fixture, assigned, "let q = std::|"),
        [
            "Sys", "bits", "cdc", "delay", "elapsed", "fell", "fsm", "math", "past", "prelude",
            "reduce", "reset", "rose", "stable", "stream", "test"
        ]
    );

    assert_eq!(at(&fixture, assigned, "let p = Pair { a: c, |"), ["b:"]);
    assert_eq!(at(&fixture, assigned, "let p = Pair { |, b: c };"), ["a:"]);
    assert_eq!(at(&fixture, assigned, "let p = Pair {|"), ["a:", "b:"]);
    assert_eq!(
        at(&fixture, "match op {", "match Pair { |"),
        ["LIMIT", "Op", "Pair", "root", "std"]
    );

    let call = "let alu = Alu(op: op, x: c);";
    let mut inputs = vec!["op:".to_owned()];
    inputs.extend(list(&TOP_LOCALS, &EXPRESSION));
    assert_eq!(at(&fixture, call, "let alu = Alu(x: c, |"), inputs);
    assert_eq!(at(&fixture, call, "let alu = Alu(|, x: c);"), inputs);
    assert_eq!(
        at(&fixture, call, "let alu = twice(|"),
        list(&TOP_LOCALS, &EXPRESSION)
    );

    let generic = "\
module Delay<const N: uint, T>(x: T, en: bool) -> (y: T) {
    y = x;
}

#[top]
module Top(go: bool) -> (y: bool) {
    let d = Delay::<2, bool>(x: go, en: go);
    y = d.y;
}
";
    let fixture = Fixture::new(generic);
    let typing = generic.replace("(x: go, en: go)", "(x: go, ");
    let cursor = find(&typing, "(x: go, ", 0) as usize + 8;
    let found = fixture.complete_at(&typing, cursor, true);
    assert_eq!(found[0].label, "en:");
    assert!(found.iter().all(|completion| completion.label != "x:"));
}

#[test]
fn attributes_offer_what_their_place_defines() {
    let fixture = Fixture::new(PLACES);
    assert_eq!(
        at(&fixture, "#[top]", "#[|"),
        [
            "crossing", "encoding", "formal", "name", "params", "sim", "test", "top", "verilog"
        ]
    );
    assert_eq!(
        at(&fixture, "    reg c", "    #[re|]\n    reg c"),
        [
            "allow",
            "init_file",
            "name",
            "read",
            "read_during_write",
            "reset",
            "trace",
            "verilog"
        ]
    );
    assert_eq!(
        at(&fixture, "(go: bool)", "(#[|] go: bool)"),
        ["allow", "name", "verilog"]
    );
    assert!(at(&fixture, "    a: u<8>,", "    #[|] a: u<8>,").is_empty());

    assert_eq!(
        at(&fixture, "#[top]", "#[test(|"),
        ["cycles =", "reset_cycles ="]
    );
    assert_eq!(
        at(&fixture, "#[top]", "#[test(cycles = 8, |"),
        ["reset_cycles ="]
    );
    assert_eq!(
        at(&fixture, "#[top]", "#[test(|, cycles = 8)]"),
        ["reset_cycles ="]
    );
    assert_eq!(at(&fixture, "#[top]", "#[formal(|"), ["reset_cycles ="]);
    assert_eq!(at(&fixture, "#[top]", "#[encoding(|"), ["gray", "one_hot"]);
    assert_eq!(
        at(&fixture, "    reg c", "    #[read(|)]\n    reg c"),
        ["async", "sync"]
    );
    assert_eq!(
        at(
            &fixture,
            "    reg c",
            "    #[read_during_write(|)]\n    reg c"
        ),
        ["new", "old"]
    );
    assert_eq!(
        at(&fixture, "    reg c", "    #[allow(|)]\n    reg c"),
        ["unused"]
    );
    assert!(at(&fixture, "#[top]", "#[name(|").is_empty());
    assert_eq!(
        at(&fixture, "    reg c", "    #[reset(|)]\n    reg c"),
        list(&TOP_LOCALS, &EXPRESSION)
    );
}

#[test]
fn use_paths_and_lists_offer_package_members() {
    let fixture = Fixture::new(PLACES);
    let first = "/// The operation.";
    let mut scope = SCOPE.to_vec();
    scope.sort_unstable();
    assert_eq!(at(&fixture, first, &format!("use |\n{first}")), scope);
    let library = [
        "Sys", "bits", "cdc", "delay", "elapsed", "fell", "fsm", "math", "past", "prelude",
        "reduce", "reset", "rose", "stable", "stream", "test",
    ];
    assert_eq!(
        at(&fixture, first, &format!("use std::|\n{first}")),
        library
    );
    assert_eq!(
        at(&fixture, first, &format!("use std::{{|\n{first}")),
        library
    );
    assert_eq!(
        at(&fixture, first, &format!("use std::{{math, |}};\n{first}")),
        library
    );
    assert_eq!(
        at(&fixture, first, &format!("use std::{{math::|}};\n{first}")),
        ["clog2", "max", "min", "pow", "pow2"]
    );
}

#[test]
fn keywords_insert_templates_where_the_client_takes_them() {
    let fixture = Fixture::new(PLACES);
    let inserted = |written: &str, typed: &str, label: &str, snippets: bool| {
        let (before, after) = typed.split_once('|').expect("a cursor");
        let typing = PLACES.replacen(written, &format!("{before}{after}"), 1);
        let cursor = find(PLACES, written, 0) as usize + before.len();
        let found = fixture.complete_at(&typing, cursor, snippets);
        let completion = found
            .into_iter()
            .find(|completion| completion.label == label)
            .unwrap_or_else(|| panic!("`{label}` is offered at {typed}"));
        (completion.insert, completion.template, completion.kind)
    };
    let statement = ("c.next = c;", "c.next = c;\n    |");
    let value = ("c.next = c;", "c.next = |");
    let template = |name: &str| {
        completion::TEMPLATES
            .iter()
            .find(|t| t.name == name)
            .unwrap()
            .body
            .to_owned()
    };

    assert_eq!(
        inserted(statement.0, statement.1, "if", true),
        (Some(template("if")), true, Completed::Keyword)
    );
    assert_eq!(
        inserted(value.0, value.1, "if", true),
        (
            Some(completion::IF_ELSE.body.to_owned()),
            true,
            Completed::Keyword
        )
    );
    assert_eq!(
        inserted(value.0, value.1, "if", false),
        (Some("if ".to_owned()), false, Completed::Keyword)
    );
    assert_eq!(
        inserted(value.0, value.1, "true", true),
        (None, false, Completed::Keyword)
    );
    assert_eq!(
        inserted(statement.0, statement.1, "let", true),
        (Some("let ".to_owned()), false, Completed::Keyword)
    );
    assert_eq!(
        inserted("  stage;", "  |", "stage", true),
        (Some("stage;".to_owned()), false, Completed::Keyword)
    );
    let end = PLACES.trim_end();
    assert_eq!(
        inserted(end, &format!("{end}\nextern |"), "module", true),
        (Some("module ".to_owned()), false, Completed::Keyword)
    );
    assert_eq!(
        inserted(
            "    match op {",
            "    if go {} |\n    match op {",
            "else",
            true
        ),
        (Some(template("else")), true, Completed::Keyword)
    );

    // Where a block's tail may be its value, `if` comes with both templates.
    let ifs = |written: &str, typed: &str| {
        let mut found: Vec<String> = completions_at(&fixture, written, typed)
            .into_iter()
            .filter(|completion| completion.label == "if")
            .filter_map(|completion| completion.insert)
            .collect();
        found.sort_unstable();
        found
    };
    let plain = template("if");
    let with_else = completion::IF_ELSE.body.to_owned();
    let mut both = vec![plain.clone(), with_else.clone()];
    both.sort_unstable();
    assert_eq!(ifs(statement.0, statement.1), std::slice::from_ref(&plain));
    assert_eq!(ifs(value.0, value.1), [with_else]);
    assert_eq!(ifs("    x + x\n", "    |\n    x + x\n"), both);
    assert_eq!(ifs("  stage;", "  |"), both);
    assert_eq!(ifs("c.next = c;", "let v = {\n        |"), both);
    assert_eq!(ifs("    x + x\n", "    if true {\n        |"), both);
    assert_eq!(
        ifs("c.next = c;", "if go {\n        |"),
        std::slice::from_ref(&plain)
    );
    assert_eq!(
        ifs("    x + x\n", "    for i in 0..2 {\n        |"),
        std::slice::from_ref(&plain)
    );
    assert_eq!(ifs("        count = c;", "        |"), [plain]);

    let typing = format!("{end}\nmo");
    let found = fixture.complete_at(&typing, typing.len(), false);
    assert!(
        found
            .iter()
            .all(|completion| completion.kind != Completed::Snippet && !completion.template)
    );
    assert!(found.iter().any(|completion| completion.label == "module"));
}

#[test]
fn names_carry_their_documentation() {
    let fixture = Fixture::new(PLACES);
    let found = completions_at(&fixture, "c.next = c;", "c.next = |");
    let docs = |label: &str| {
        found
            .iter()
            .find(|completion| completion.label == label)
            .unwrap()
            .documentation
            .clone()
    };
    assert_eq!(docs("Op").as_deref(), Some("The operation."));
    assert_eq!(docs("Alu").as_deref(), Some("Adds or subtracts."));
    assert_eq!(docs("Pair"), None);

    let fields = completions_at(
        &fixture,
        "let p = Pair { a: c, b: c };",
        "let p = Pair { a: c, |",
    );
    assert_eq!(fields[0].documentation.as_deref(), Some("The second."));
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
fn templates_parse_with_their_defaults() {
    assert_eq!(
        expand("reg ${1:r}: ${2:u<8>} = ${3:0};\n${1:r}.next = ${1:r}$0;"),
        "reg r: u<8> = 0;\nr.next = r;"
    );
    let templates = completion::TEMPLATES
        .iter()
        .chain([&completion::IF_ELSE])
        .chain(&completion::SNIPPETS);
    for template in templates {
        let body = expand(template.body);
        let texts = match template.name {
            "top" | "test" => vec![format!("{body}\n")],
            "reg" | "comb" | "if" | "match" | "for" => {
                vec![format!("module M() {{\n{body}\n}}\n")]
            }
            "else" => vec![format!("module M() {{\nif c {{}} {body}\n}}\n")],
            _ => vec![format!("{body}\n"), format!("pub {body}\n")],
        };
        let texts = match template.detail {
            "if with else" => vec![format!("module M() {{\nlet x = {body};\n}}\n")],
            _ => texts,
        };
        for text in texts {
            let source = SourceId::new(0);
            let tokens = crate::lexer::lex(source, &text)
                .unwrap_or_else(|error| panic!("`{}` lexes: {error:?}\n{text}", template.name));
            crate::parser::parse_source_file(source, tokens)
                .unwrap_or_else(|error| panic!("`{}` parses: {error:?}\n{text}", template.name));
            crate::grammar::record(&text);
        }
    }
}

#[test]
fn each_file_reports_its_first_parse_error() {
    let fixture = Fixture::new("module M(a: bool) -> (b: bool) {\n    b = ;\n    c = ;\n}\n");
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
    let fixture = Fixture::new("#[top]\nmodule Top(a: u<8>, b: u<8>) -> (y: u<8>) { y = a; }\n");
    let diagnostics = &fixture.analysis.diagnostics;
    assert_eq!(diagnostics.len(), 1);
    assert!(!diagnostics[0].is_error());
    assert_eq!(diagnostics[0].code, "UnusedSignal");
    assert_eq!(diagnostics[0].span.start, find(&fixture.text, "b:", 0));
}

#[test]
fn an_unreachable_arm_is_reported_as_a_warning() {
    let fixture = Fixture::new(
        "#[top]\nmodule Top(f: u<2>) -> (y: u<2>) { y = match f { 0 => 1, 0 => 2, _ => 3, }; }\n",
    );
    let diagnostics = &fixture.analysis.diagnostics;
    assert_eq!(diagnostics.len(), 1);
    assert!(!diagnostics[0].is_error());
    assert_eq!(diagnostics[0].code, "UnreachableArm");
    assert_eq!(diagnostics[0].span.start, find(&fixture.text, "0 => 2", 0));
}

#[test]
fn a_diagnostic_found_twice_is_reported_once() {
    let fixture = Fixture::new(
        "\
module Broken(a: bool) -> (b: bool) {
    b = a + 1;
}

#[top]
module Top(a: bool) -> (b: bool) {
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
module Unused(a: bool) -> (b: bool) {
    b = missing;
}

#[top]
module Top(a: bool) -> (b: bool, c: u<4>) {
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
                "use blocks::inv::Inverter;\n\n#[top]\nmodule Top(a: bool) -> (b: bool) {\n    let i = Inverter(x: a);\n    b = i.y;\n}\n",
            ),
        ],
    );
    let unsaved = root.join("src/blocks/inv.wire");
    let open = HashMap::from([(
        unsaved.clone(),
        "pub module Inverter(x: bool) -> (y: bool) {\n    y = !x;\n}\n".to_owned(),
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
            Server::new(&server, Encoding::Utf16, CLIENT)
                .serve()
                .unwrap()
        })
    });
    (client, serving)
}

fn file_uri(path: impl AsRef<Path>) -> Uri {
    super::uri::from_path(path.as_ref()).unwrap()
}

fn open(client: &Connection, uri: &Uri, text: &str) {
    notify(
        client,
        "textDocument/didOpen",
        serde_json::json!({ "textDocument": {
            "uri": uri, "languageId": "wire", "version": 1, "text": text,
        }}),
    );
}

fn change(client: &Connection, uri: &Uri, version: i32, text: &str) {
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
    uri: &Uri,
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
fn paths_survive_as_uris() {
    for path in [
        "/chip/top.wire",
        "/a b/[c]|d^/\u{e9}%20#?.wire",
        "/a:b@c!$&'()*+,;=~.wire",
    ] {
        let uri = file_uri(path);
        assert_eq!(super::uri::to_path(&uri), Some(PathBuf::from(path)));
    }
    let untitled: Uri = "untitled:Untitled-1".parse().unwrap();
    assert_eq!(super::uri::to_path(&untitled), None);
}

#[test]
fn uris_with_unescaped_characters_are_accepted() {
    let mut params = serde_json::json!({
        "rootUri": "file:///a[b]",
        "workspaceFolders": [{ "uri": "file:///a|b", "name": "file:///a[b]" }],
        "textDocument": { "uri": "file:///a%20b/c.wire", "text": "file:///a[b]" },
    });
    super::uri::escape(&mut params);
    assert_eq!(
        params,
        serde_json::json!({
            "rootUri": "file:///a%5Bb%5D",
            "workspaceFolders": [{ "uri": "file:///a%7Cb", "name": "file:///a[b]" }],
            "textDocument": { "uri": "file:///a%20b/c.wire", "text": "file:///a[b]" },
        })
    );

    let text = "#[top]\nmodule Top(a: bool) -> (b: bool) {\n    b = c;\n}\n";
    let raw = "file:///virtual/[\u{e9}] x/top.wire";
    let (client, serving) = serve();
    notify(
        &client,
        "textDocument/didOpen",
        serde_json::json!({ "textDocument": {
            "uri": raw, "languageId": "wire", "version": 1, "text": text,
        }}),
    );
    let (hover, published) = request(
        &client,
        1,
        "textDocument/hover",
        serde_json::json!({
            "textDocument": { "uri": raw },
            "position": position_after(text, "Top(", 0),
        }),
    );
    assert!(!hover.is_null());
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].uri, file_uri("/virtual/[\u{e9}] x/top.wire"));
    assert_eq!(published[0].diagnostics.len(), 1);
    stop(&client, 2, serving);
}

#[test]
fn a_document_that_moves_into_a_spool_leaves_no_diagnostics_behind() {
    let root = scratch("moves");
    let uri = file_uri(root.join("src/root.wire"));
    let broken = "#[top]\nmodule Top(a: bool) -> (b: bool) {\n    b = c;\n}\n";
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
    let narrow = file_uri(root.join("narrow.wire"));
    let wide = file_uri(root.join("wide.wire"));
    let top = |width: u32| {
        format!(
            "#[top]\nmodule Top(a: u<{width}>) -> (b: u<{width}>) {{\n    b = delay::<1>(a);\n}}\n"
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
    let library: Uri = serde_json::from_value(definition["uri"].clone()).unwrap();
    let path = super::uri::to_path(&library).unwrap();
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
                "use util::Inverter;\n\nmodule Top(a: bool) -> (b: bool) {\n    let i = Inverter(x: a);\n    b = i.y;\n}\n",
            ),
            (
                "src/util.wire",
                "pub module Inverter(x: bool) -> (y: bool) {\n    y = !x;\n}\n",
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
        (util, find("pub module Inverter(x: bool) -> (y", "y", 0))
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
                "module Top(a: bool) -> (b: bool) {\n    b = a;\n}\n",
            ),
        ],
    );
    let main = root.join("src/root.wire");
    let open = HashMap::from([(
        main.clone(),
        "module Top(a: bool) -> (b: bool) {\n    b = c;\n}\n".to_owned(),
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
                return (response.response_result.unwrap(), published);
            }
            Message::Notification(notification) => {
                published.push(serde_json::from_value(notification.params).unwrap());
            }
            _ => {}
        }
    }
}

/// Sends a request the server fails, and returns its error's message.
fn request_error(
    client: &Connection,
    id: i32,
    method: &str,
    params: serde_json::Value,
) -> (String, Vec<PublishDiagnosticsParams>) {
    let request = Request::new(RequestId::from(id), method.to_owned(), params);
    client.sender.send(request.into()).unwrap();
    let mut published = Vec::new();
    loop {
        match client.receiver.recv().unwrap() {
            Message::Response(response) if response.id == RequestId::from(id) => {
                return (
                    response.response_result.expect_err("an error").message,
                    published,
                );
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
fn the_server_sends_templates_edits_and_documentation() {
    let (server, client) = Connection::memory();
    let serving = std::thread::spawn(move || {
        let client = Completing {
            snippets: true,
            insert_replace: true,
        };
        crate::compile::on_compiler_thread(|| {
            Server::new(&server, Encoding::Utf16, client)
                .serve()
                .unwrap()
        })
    });
    let uri = file_uri("/virtual/top.wire");
    let typing = PLACES.replace("    c.next = c;", "    c.next = c;\n    re");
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
            "position": position_after(&typing, "c;\n    re", 0),
        }),
    );
    let items = completion.as_array().unwrap();
    let line = position_after(&typing, "c;\n    re", 0)["line"].clone();
    let range = |start: usize, end: usize| {
        serde_json::json!({
            "start": { "line": line, "character": start },
            "end": { "line": line, "character": end },
        })
    };
    let reg = items.iter().find(|item| item["label"] == "reg").unwrap();
    assert_eq!(reg["kind"], 14);
    assert_eq!(reg["insertTextFormat"], 2);
    assert_eq!(reg["insertTextMode"], 2);
    assert_eq!(reg["sortText"], "4reg");
    assert_eq!(reg["textEdit"]["insert"], range(4, 6));
    assert_eq!(reg["textEdit"]["replace"], range(4, 6));
    assert!(
        reg["textEdit"]["newText"]
            .as_str()
            .unwrap()
            .starts_with("reg ${1:r}")
    );
    let op = items.iter().find(|item| item["label"] == "Op").unwrap();
    assert_eq!(op["sortText"], "2Op");
    assert_eq!(op["textEdit"]["newText"], "Op");
    assert_eq!(
        op["documentation"],
        serde_json::json!({ "kind": "markdown", "value": "The operation." })
    );

    let (completion, _) = request(
        &client,
        3,
        "textDocument/completion",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position_after(&typing, "c.ne", 0),
        }),
    );
    let next = completion
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["label"] == "next")
        .unwrap()
        .clone();
    let line = position_after(&typing, "c.ne", 0)["line"].clone();
    let range = |start: usize, end: usize| {
        serde_json::json!({
            "start": { "line": line, "character": start },
            "end": { "line": line, "character": end },
        })
    };
    assert_eq!(next["textEdit"]["insert"], range(6, 8));
    assert_eq!(next["textEdit"]["replace"], range(6, 10));

    request(&client, 4, "shutdown", serde_json::Value::Null);
    notify(&client, "exit", serde_json::Value::Null);
    serving.join().unwrap();
}

#[test]
fn the_server_answers_from_the_last_analysis_that_parsed() {
    let (server, client) = Connection::memory();
    let serving = std::thread::spawn(move || {
        crate::compile::on_compiler_thread(|| {
            Server::new(&server, Encoding::Utf16, CLIENT)
                .serve()
                .unwrap()
        })
    });
    let uri = file_uri("/virtual/top.wire");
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
    assert_eq!(labels, ["count", "en", "wrap"]);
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

#[test]
fn diagnostics_of_the_last_analysis_that_parsed_stay_while_typing() {
    let uri = file_uri("/virtual/typing.wire");
    let parsed = "\
#[top]
module Top(a: bool) -> (b: bool) {
    let spare = a;
    b = a;
}
";
    let (client, serving) = serve();
    let codes = |published: &[PublishDiagnosticsParams]| -> Vec<(String, u32)> {
        let last = published.last().expect("diagnostics are published");
        last.diagnostics
            .iter()
            .map(|diagnostic| {
                let code = match &diagnostic.code {
                    Some(NumberOrString::String(code)) => code.clone(),
                    _ => String::new(),
                };
                (code, diagnostic.range.start.line)
            })
            .collect()
    };

    open(&client, &uri, parsed);
    let (_, published) = hover_at(&client, 1, &uri, position_after(parsed, "b = ", 0));
    assert_eq!(codes(&published), [("UnusedSignal".to_owned(), 2)]);

    // Two lines typed above the warning, and a parse error below it.
    let typing = parsed
        .replace("#[top]\n", "// one\n// two\n#[top]\n")
        .replace("    b = a;\n", "    b = a\n    b = ;\n");
    change(&client, &uri, 2, &typing);
    let (_, published) = hover_at(&client, 2, &uri, position_after(&typing, "b = ", 0));
    let mut found = codes(&published);
    found.sort();
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[1], ("UnusedSignal".to_owned(), 4));
    assert_eq!(published.last().unwrap().diagnostics.len(), 2);

    // The warning's own text edited: it is left out until the file parses.
    let edited = typing.replace("let spare", "let spar");
    change(&client, &uri, 3, &edited);
    let (_, published) = hover_at(&client, 3, &uri, position_after(&edited, "b = ", 0));
    let found = codes(&published);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_ne!(found[0].0, "UnusedSignal");

    stop(&client, 4, serving);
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
        let _ = completion::complete(model, source, text, text, token.span.end as usize, true);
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
fn fields_of_a_single_interface_output_resolve_on_the_instance() {
    let text = "\
interface Stream<T> { valid: out bool, ready: in bool, data: out T }

module Source() -> (out: Stream<u<8>>) {
    out.valid = out.ready;
    out.data = 5;
}

#[top]
module Top(go: bool) -> (y: u<8>, seen: bool) {
    let p = Source();
    p.ready = go;
    y = p.data;
    seen = p.out.valid;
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
    let stream = "interface Stream<T> { valid: out bool, ready: in bool, data: out T }";
    assert_eq!(field("p.ready", 0), format!("{stream} @ ready"));
    assert_eq!(field("p.data", 0), format!("{stream} @ data"));
    assert_eq!(
        field("p.out", 0),
        "module Source() -> (out: Stream<u<8>>) { @ out"
    );

    let typing = text.replacen("y = p.data;", "y = p.", 1);
    let cursor = find(text, "y = p.data;", 0) as usize + "y = p.".len();
    let offered: Vec<String> = fixture
        .complete_at(&typing, cursor, true)
        .into_iter()
        .map(|completion| completion.label)
        .collect();
    assert_eq!(offered, ["data", "out", "ready", "valid"]);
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
        ["data", "ready", "valid"]
    );
}

#[test]
fn domains_and_prelude_names_go_to_the_standard_library() {
    let text = "\
#[top]
module Top(a: u<8> @Sys) -> (b: u<8> @Sys) @Sys {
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
fn edits_map_offsets_around_each_change() {
    let unchanged = Edit::new("abc", "abc");
    assert_eq!((unchanged.to_old(2), unchanged.to_new(2)), (2, Some(2)));

    // Two insertions, with kept lines between them.
    let edit = Edit::new("a\nb\nc\nd\ne\n", "aX\nb\nc\nd\neY\n");
    assert_eq!(edit.to_old(5), 4);
    assert_eq!(edit.to_old(10), 9);
    assert_eq!(edit.to_old(11), 9);
    assert_eq!(edit.to_new(4), Some(5));
    assert_eq!(edit.to_new(9), Some(10));

    let replaced = Edit::new("x\nfoo\ny\nz\n", "x\nbar\ny\nzz\n");
    assert_eq!(replaced.to_new(2), Some(2));
    assert_eq!(replaced.to_new(3), None);
    assert_eq!(replaced.to_new(6), Some(6));
    assert_eq!(replaced.to_old(3), 2);
    assert_eq!(replaced.to_old(8), 8);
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
    let uri = file_uri(root.join("main.wire"));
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

/// The lines of `text` where completion at the end of a name that refers
/// to a declaration does not offer that name.
fn names_not_offered(model: &Model, source: SourceId, text: &str) -> Vec<String> {
    let mut missed = Vec::new();
    for token in crate::lexer::lex(source, text).unwrap() {
        let crate::lexer::Token::Ident(name) = &token.value else {
            continue;
        };
        match features::definition(model, source, token.span.start) {
            Some(declaration) if declaration != token.span => {}
            _ => continue,
        }
        if model
            .index
            .aliases
            .iter()
            .any(|&(alias, _)| alias == token.span)
        {
            continue;
        }
        let found = completion::complete(model, source, text, text, token.span.end as usize, true);
        let offered = found.found.iter().any(|completion| {
            completion.label.trim_end_matches([':', ' ', '=']) == name.as_str()
                || completion.label.ends_with(&format!("::{name}"))
        });
        if !offered {
            missed.push(format!("{name} in `{}`", line_of(text, token.span.start)));
        }
    }
    missed
}

#[test]
fn literals_of_variants_offer_the_unwritten_fields() {
    let text = "\
enum Instr { Alu { rd: u<5>, rs: u<5> }, Imm(u<5>), Nop }

#[top]
module Top(a: u<5>) -> (instr: Instr) {
    instr = Instr::Alu { rd: a, rs: a };
}
";
    let fixture = Fixture::new(text);
    assert_eq!(fixture.complete(text, "Alu { r", 1), ["rd:"]);

    let typing = text.replace("rd: a, rs: a", "");
    let offered = fixture.complete(&typing, "Alu { ", 1);
    assert_eq!(offered, ["rd:", "rs:"]);

    // A variant without named fields has none to offer.
    let typing = text.replace("Alu { rd: a, rs: a }", "Nop { r }");
    assert!(fixture.complete(&typing, "Nop { r", 0).is_empty());
}

#[test]
fn every_name_of_the_corpus_is_offered_where_it_is_written() {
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
    files.sort();
    let mut missed = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        let open = HashMap::from([(path.clone(), text.clone())]);
        let analysis = Analysis::new(Root::File(path.clone()), &open);
        if let Some(model) = &analysis.model {
            missed.extend(names_not_offered(model, analysis.ids[&path], &text));
        }
    }

    let fixture = Fixture::new(COUNTERS);
    for index in 0..crate::stdlib::FILE_COUNT {
        let text = &crate::stdlib::file(index).text;
        let source = SourceId::std_file(index as u32);
        missed.extend(names_not_offered(fixture.model(), source, text));
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn hover_on_a_match_scrutinee_shows_its_declaration() {
    let fixture = Fixture::new(
        "enum Op { Add, Sub }

#[top]
module Top(op: Op) -> (y: bool) {
    y = match op {
        Op::Add => true,
        Op::Sub => false,
    };
}
",
    );
    assert_eq!(fixture.hover("op {", 0), fixture.hover("op: Op", 0));
    let scrutinee = fixture.find("op {", 0);
    assert!(
        fixture
            .model()
            .facts
            .values
            .keys()
            .all(|span| span.start != scrutinee)
    );
}
