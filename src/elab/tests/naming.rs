use super::*;
use crate::verilog::emit_verilog;

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The labels of `source`'s error, each as the source text it points at.
fn labels(source: &str) -> Vec<(&str, String)> {
    let error = lower_source(source).unwrap_err();
    error
        .labels
        .into_iter()
        .map(|(span, label)| (&source[span.start as usize..span.end as usize], label))
        .collect()
}

/// The Verilog of `source`'s top module.
fn top_verilog(source: &str) -> String {
    let design = lower_source(source).unwrap();
    let top = design.top().name.clone();
    let modules = emit_verilog(&design);
    let (_, text) = modules.into_iter().find(|(name, _)| *name == top).unwrap();
    text
}

fn duplicate_name(name: &str) -> ElabErrorKind {
    ElabErrorKind::DuplicateName(Symbol::from(name))
}

fn invalid_name() -> ElabErrorKind {
    ElabErrorKind::InvalidAttributeArguments {
        name: Symbol::from("name"),
        expected: "one name, a `str`",
    }
}

const INNER: &str = "
    module Inner(x: in u<4>) -> (y: out u<4>) {
        reg acc: u<4> = 0;
        acc.next = acc +% x;
        y = acc;
    }";

#[test]
fn pinned_names_replace_source_names_in_the_netlist() {
    let source = format!(
        "{INNER}
        #[top]
        module Top(a: in u<4>, sel: in u<2>) -> (b: out u<4>) {{
            #[name(\"u_inner\")] let i = Inner(a);
            #[name(\"total_q\")] reg total: u<4> = 0;
            #[name(\"sum\")] let s = i +% total;
            #[name(\"store\")] mem m: [u<4>; 4] = [1, 2, 3, 4];
            total.next = s;
            b = m.read(sel) ^ s;
        }}"
    );
    let design = lower_source(&source).unwrap();
    let top = design.top();

    let pinned: Vec<&str> = top
        .nodes
        .iter()
        .filter(|node| node.pinned)
        .map(|node| node.name.as_ref().unwrap().as_str())
        .collect();
    assert_eq!(pinned, ["total_q", "sum"]);

    assert!(top.instances[0].pinned);
    assert_eq!(top.instances[0].name.as_ref().unwrap().as_str(), "u_inner");
    assert!(top.memories[0].pinned);
    assert_eq!(top.memories[0].name.as_str(), "store");

    let text = top_verilog(&source);
    assert!(text.contains("Inner u_inner ("), "{text}");
    assert!(text.contains("reg [3:0] total_q;"), "{text}");
    assert!(text.contains("wire [3:0] sum = "), "{text}");
    assert!(text.contains("reg [3:0] store [0:3];"), "{text}");
}

#[test]
fn a_source_name_equal_to_a_pinned_name_takes_a_suffix() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>, c: out u<4>) {
            #[name(\"sum\")] let total = a +% 1;
            let sum = a +% 2;
            b = total;
            c = sum;
        }";
    let text = top_verilog(source);
    assert!(text.contains("wire [3:0] sum = "), "{text}");
    assert!(text.contains("wire [3:0] sum_1 = "), "{text}");
}

#[test]
fn a_pinned_keyword_is_escaped() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>) {
            #[name(\"wire\")] let w = a +% 1;
            b = w;
        }";
    let text = top_verilog(source);
    assert!(text.contains("wire [3:0] \\wire = "), "{text}");
}

#[test]
fn a_pinned_reserved_name_is_reserved() {
    for (statement, name) in [
        (r#"#[name("super")] let w = a;"#, "super"),
        (
            r#"#[name("process")] reg w: bool = false; w.next = a;"#,
            "process",
        ),
        (
            r#"#[name("mailbox")] mem w: [bool; 2]; w.write(0, a);"#,
            "mailbox",
        ),
        (r#"#[name("randomize")] let w = Inner(a);"#, "randomize"),
    ] {
        let source = format!(
            "module Inner(x: in bool) -> (y: out bool) {{ y = x; }}
            #[top] module Top(a: in bool) -> (b: out bool) {{ {statement} b = a; }}"
        );
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::ReservedName(Symbol::from(name)),
            "{statement}"
        );
        assert_eq!(error_text(&source), format!("\"{name}\""));
    }
}

#[test]
fn randomize_is_escaped() {
    let source = "#[params(randomize = 1)] extern module Ip(x: in bool) -> (y: out bool);
        #[top] module Top(x: in bool) -> (b: out bool) { b = Ip(x); }";
    let text = top_verilog(source);
    assert!(text.contains("Ip #(.\\randomize (1)) "), "{text}");
}

#[test]
fn names_are_pinned_in_generate_branches_and_single_iterations() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>, c: out u<4>) {
            const ON: bool = true;
            if ON {
                #[name(\"chosen\")] let x = a +% 1;
                b = x;
            }
            for i in 0..1 {
                #[name(\"looped\")] reg r: u<4> = 0;
                r.next = a;
                c = r;
            }
        }";
    let text = top_verilog(source);
    assert!(text.contains("wire [3:0] chosen = "), "{text}");
    assert!(text.contains("reg [3:0] looped;"), "{text}");
}

#[test]
fn two_pins_of_one_name_are_duplicates() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>) {
            #[name(\"x\")] let p = a +% 1;
            #[name(\"x\")] let q = p +% 1;
            b = q;
        }";
    assert_eq!(lower_error(source), duplicate_name("x"));
    assert_eq!(error_text(source), "\"x\"");
    assert_eq!(labels(source)[0].1, "first defined here");
}

#[test]
fn a_pin_in_a_loop_of_several_iterations_is_a_duplicate() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>) {
            for i in 0..2 {
                #[name(\"r\")] reg q: u<4> = 0;
                q.next = a;
            }
            b = a;
        }";
    assert_eq!(lower_error(source), duplicate_name("r"));
    assert_eq!(error_text(source), "\"r\"");
    assert_eq!(
        labels(source),
        [(
            "q",
            "declared once in each iteration of the enclosing `for`".to_string()
        )]
    );
}

#[test]
fn a_pin_may_not_take_a_port_name() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>) {
            #[name(\"b\")] let x = a +% 1;
            b = x;
        }";
    assert_eq!(lower_error(source), duplicate_name("b"));
    assert_eq!(error_text(source), "\"b\"");
    assert_eq!(labels(source), [("b", "a port is named `b`".to_string())]);

    let flattened = "interface Pair { lo: bool, hi: bool }
        module Top(p: in Pair) -> (b: out bool) {
            #[name(\"p_lo\")] let x = p.lo;
            b = x;
        }";
    assert_eq!(lower_error(flattened), duplicate_name("p_lo"));
}

#[test]
fn a_pin_may_not_take_a_clock_or_reset_name() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>) {
            #[name(\"rst\")] reg r: u<4> = 0;
            r.next = a;
            b = r;
        }";
    assert_eq!(lower_error(source), duplicate_name("rst"));
    assert_eq!(error_text(source), "\"rst\"");
    let (_, label) = &labels(source)[0];
    assert_eq!(label, "the reset of domain `Sys` is named `rst`");
}

#[test]
fn a_pinned_instance_name_may_not_be_declared_inside_its_module() {
    let source = format!(
        "{INNER}
        #[top]
        module Top(a: in u<4>) -> (b: out u<4>) {{
            #[name(\"acc\")] let i = Inner(a);
            b = i;
        }}"
    );
    assert_eq!(lower_error(&source), duplicate_name("acc"));
    assert_eq!(error_text(&source), "\"acc\"");
    assert_eq!(
        labels(&source),
        [(
            "Inner(a)",
            "the instance's module declares `acc`".to_string()
        )]
    );
}

#[test]
fn temporaries_avoid_pinned_instance_names() {
    let source = format!(
        "{INNER}
        #[top]
        module Top(a: in u<4>) -> (b: out u<4>) {{
            #[name(\"_t1\")] let i = Inner(a);
            b = i;
        }}"
    );
    let design = lower_source(&source).unwrap();
    let modules = emit_verilog(&design);
    let inner = &modules
        .iter()
        .find(|(name, _)| name.as_str() == "Inner")
        .unwrap()
        .1;
    assert!(!inner.contains(" _t1 "), "{inner}");
}

#[test]
fn a_pinned_name_is_a_verilog_identifier() {
    for name in ["\"1x\"", "\"a b\"", "5", "\"\""] {
        let source = format!(
            "module Top(a: in u<4>) -> (b: out u<4>) {{
                #[name({name})] let x = a;
                b = x;
            }}"
        );
        assert_eq!(lower_error(&source), invalid_name(), "{name}");
    }
    let dollar = "module Top(a: in u<4>) -> (b: out u<4>) {
            #[name(\"x$1\")] let x = a;
            b = x;
        }";
    assert!(lower_source(dollar).is_ok());
}

#[test]
fn a_destructuring_let_cannot_be_pinned() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>) {
            #[name(\"pair\")] let (x, y) = (a, a);
            b = x +% y;
        }";
    assert_eq!(lower_error(source), invalid_name());
    assert_eq!(error_text(source), "name(\"pair\")");
    assert_eq!(
        labels(source),
        [("(x, y)", "this `let` declares several signals".to_string())]
    );
}

#[test]
fn name_is_defined_only_on_module_body_declarations() {
    let unknown = |body: &str| {
        let source = format!("module Top(a: in u<4>) -> (b: out u<4>) {{ {body} }}");
        lower_error(&source)
    };
    let name = ElabErrorKind::UnknownName(Symbol::from("name"));
    assert_eq!(unknown("#[name(\"k\")] const K: uint = 1; b = a;"), name);
    assert_eq!(unknown("#[name(\"k\")] b = a;"), name);
    assert_eq!(unknown("#[name(\"k\")] assert a == a; b = a;"), name);
    assert_eq!(unknown("comb { #[name(\"k\")] let k = a; b = k; }"), name);
    assert_eq!(
        unknown("#[bogus] let k = a; b = k;"),
        ElabErrorKind::UnknownName(Symbol::from("bogus"))
    );
}

#[test]
fn name_is_given_once() {
    let source = "module Top(a: in u<4>) -> (b: out u<4>) {
            #[name(\"p\"), name(\"q\")] let x = a;
            b = x;
        }";
    assert_eq!(lower_error(source), duplicate_name("name"));

    let memory = "module Top(a: in u<2>) -> (b: out u<4>) {
            #[name(\"p\"), read(async), name(\"q\")] mem m: [u<4>; 4] = [1, 2, 3, 4];
            b = m.read(a);
        }";
    assert_eq!(lower_error(memory), duplicate_name("name"));
}

#[test]
fn messages_name_pinned_declarations_as_written() {
    let source = "module Top(a: in u<2>) -> (b: out u<4>) {
            #[name(\"store\")] mem m: [u<4>; 4] = [1, 2, 3, 4];
            b = m;
        }";
    let error = lower_source(source).unwrap_err().rendered();
    assert_eq!(
        error.message,
        "`m` is a memory; read it with `m.read(address)`"
    );
}
