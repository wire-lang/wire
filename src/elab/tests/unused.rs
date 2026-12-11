use super::*;
use crate::compile::{Checked, Source, check_sources};

/// What `wire check` finds in the program of the one file `source`.
fn check(source: &str) -> Checked {
    let sources = [Source {
        package: Vec::new(),
        id: SourceId::new(0),
        text: source,
        directory: std::path::PathBuf::new(),
        file: Symbol::from(""),
    }];
    check_sources(&sources, None, None)
}

/// The warnings `wire check` finds in `source`, which has no errors, in
/// order of position: each one's kind and the text its span covers.
fn warnings(source: &str) -> Vec<(&'static str, String)> {
    let checked = check(source);
    assert!(checked.errors.is_empty(), "{:?}", checked.errors);
    let mut warnings = checked.warnings;
    warnings.sort_by_key(|warning| warning.span.start);
    warnings
        .into_iter()
        .map(|warning| {
            let span = warning.span;
            let text = &source[span.start as usize..span.end as usize];
            (warning.kind.into(), text.to_owned())
        })
        .collect()
}

/// The messages of the warnings `wire check` finds in `source`, in order of position.
fn messages(source: &str) -> Vec<String> {
    let mut warnings = check(source).warnings;
    warnings.sort_by_key(|warning| warning.span.start);
    warnings
        .into_iter()
        .map(|warning| warning.message)
        .collect()
}

/// `UnusedSignal` warnings at each of `texts`.
fn unused(texts: &[&str]) -> Vec<(&'static str, String)> {
    texts
        .iter()
        .map(|text| ("UnusedSignal", text.to_string()))
        .collect()
}

#[test]
fn signals_nothing_reads_are_reported() {
    let source = "#[top]
module Top(a: in u<8>, en: in bool) -> (y: out u<4>) {
    let t = a +% 1;
    reg r: u<8> = 0;
    r.next = r +% 1;
    mem ram: [u<8>; 4];
    let slot: u<8>;
    slot = a;
    let (hi, lo) = (a[7:4], a[3:0]);
    y = lo;
}";
    assert_eq!(
        warnings(source),
        unused(&["en", "t", "r", "ram", "slot", "hi"])
    );
    assert_eq!(
        messages(source),
        [
            "input `en` is never read",
            "`t` is never read",
            "`r` is never read",
            "memory `ram` is never read",
            "`slot` is never read",
            "`hi` is never read",
        ]
    );
}

#[test]
fn reads_lead_to_an_output_an_instance_input_or_an_assertion() {
    let source = "module Inc(x: in u<8>) -> (y: out u<8>) { y = x +% 1; }
#[top]
module Top(a: in u<8>, b: in u<8>, c: in u<8>) -> (y: out u<8>, z: out u<8>) {
    reg count: u<8> = 0;
    count.next = count +% b;
    let checked = c ^ 1;
    assert checked != 0, \"never zero\";
    let i = Inc(x: a);
    y = count;
    z = 0;
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn a_value_read_only_by_what_nothing_reads_is_not_read() {
    let source = "#[top]
module Top(a: in u<8>, ra: in u<2>) -> (y: out u<8>) {
    #[read(async)] mem ram: [u<8>; 4];
    ram.write(ra, a);
    let word = ram.read(ra);
    let doubled = word +% word;
    reg held: u<8> = 0;
    held.next = doubled;
    y = 0;
}";
    assert_eq!(
        warnings(source),
        unused(&["a", "ra", "ram", "word", "doubled", "held"])
    );
}

#[test]
fn a_memory_is_read_when_a_read_of_it_is() {
    let source = "#[top]
module Top(a: in u<8>, wa: in u<2>, ra: in u<2>) -> (y: out u<8>) {
    mem ram: [u<8>; 4];
    ram.write(wa, a);
    y = ram.read(ra);
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn reading_part_of_a_signal_reads_it() {
    let source = "struct Pair { a: u<4>, b: u<4> }
#[top]
module Top(p: in Pair, x: in u<8>) -> (y: out u<4>, z: out bool) {
    y = p.a;
    z = x[0];
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn a_let_driven_one_element_at_a_time_is_read_through_its_elements() {
    let source = "#[top]
module Top(a: in u<8>) -> (y: out u<8>) {
    let v: [u<8>; 2];
    v[0] = a;
    v[1] = a +% 1;
    let w: [u<8>; 2];
    w[0] = a;
    w[1] = a;
    y = v[1];
}";
    assert_eq!(warnings(source), unused(&["w"]));
}

#[test]
fn an_interface_port_or_bundle_is_read_when_one_field_is() {
    let stream = "interface Stream { valid: out bool, ready: in bool, data: out u<8> }";
    let read = format!(
        "{stream}
#[top]
module Top(src: in Stream) -> (y: out bool) {{
    src.ready = true;
    y = src.valid;
}}"
    );
    assert_eq!(warnings(&read), []);
    let unread = format!(
        "{stream}
#[top]
module Top(src: in Stream, dst: out Stream) -> (y: out bool) {{
    src.ready = true;
    dst.valid = false;
    dst.data = 0;
    let s: Stream;
    s.valid = true;
    s.data = 1;
    s.ready = false;
    y = true;
}}"
    );
    // `dst` is an output, whose input field `ready` nothing reads.
    assert_eq!(warnings(&unread), unused(&["src", "dst", "s"]));
    assert_eq!(
        messages(&unread),
        [
            "input `src` is never read",
            "field `ready` of `dst` is never read",
            "`s` is never read",
        ]
    );
}

#[test]
fn an_instance_output_that_nothing_reads_is_not_reported() {
    let source = "module Two(x: in u<8>) -> (a: out u<8>, b: out u<8>) { a = x; b = x +% 1; }
#[top]
module Top(x: in u<8>) -> (y: out u<8>) {
    let t = Two(x: x);
    y = t.a;
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn names_starting_with_an_underscore_and_allow_unused_are_not_reported() {
    let source = "#[top]
module Top(a: in u<8>, _b: in u<8>, #[allow(unused)] c: in u<8>) -> (y: out u<8>) {
    let _t = a +% 1;
    #[allow(unused)] let t = a +% 2;
    #[allow(unused)] reg r: u<8> = 0;
    #[allow(unused)] mem ram: [u<8>; 4];
    comb {
        #[allow(unused)] let local = a;
        let _other = a;
        #[allow(unused)] y = a;
        y = a +% 1;
    }
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn allow_takes_unused() {
    let invalid = |attribute: &str| {
        let source = format!(
            "#[top] module Top(a: in u<8>) -> (y: out u<8>) {{ {attribute} let t = a; y = t; }}"
        );
        lower_error(&source)
    };
    for attribute in ["#[allow(dead)]", "#[allow]", "#[allow(unused, dead)]"] {
        assert!(
            matches!(
                invalid(attribute),
                ElabErrorKind::InvalidAttributeArguments { .. }
            ),
            "{attribute}"
        );
    }
    let source = "#[top] module Top(a: in u<8>) -> (y: out u<8>) {
        comb { #[allow(unused)] if a == 0 { y = 1; } else { y = 2; } }
    }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::UnknownName(Symbol::from("allow"))
    );
}

#[test]
fn a_declaration_any_instance_reads_is_not_reported() {
    let pick = "module Pick<const FIRST: bool>(a: in u<8>, b: in u<8>) -> (y: out u<8>) {
    if FIRST { y = a; } else { y = b; }
}";
    let both = format!(
        "{pick}
#[top]
module Top(a: in u<8>, b: in u<8>) -> (y: out u<8>, z: out u<8>) {{
    y = Pick::<true>(a: a, b: b);
    z = Pick::<false>(a: a, b: b);
}}"
    );
    assert_eq!(warnings(&both), []);
    let one = format!(
        "{pick}
#[top]
module Top(a: in u<8>, b: in u<8>) -> (y: out u<8>, z: out u<8>) {{
    y = Pick::<true>(a: a, b: b);
    z = Pick::<true>(a: b, b: a);
}}"
    );
    let b = one.find("b: in").unwrap();
    assert_eq!(warnings(&one), unused(&["b"]));
    assert_eq!(check(&one).warnings[0].span.start as usize, b);
}

#[test]
fn a_declaration_any_iteration_reads_is_not_reported() {
    let source = "#[top]
module Top(a: in [u<8>; 3]) -> (y: out u<8>) {
    for i in 0..3 {
        let part = a[i];
        if i == 0 { y = part; }
    }
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn tests_and_modules_nothing_instantiates_are_checked() {
    let source = "module Spare(a: in u<8>, b: in u<8>) -> (y: out u<8>) { y = a; }
module Used(a: in u<8>, b: in u<8>) -> (y: out u<8>) { y = a; }
#[top]
module Top(a: in u<8>) -> (y: out u<8>) { y = a; }
#[test(cycles = 1)]
module uses() { let u = Used(a: 1, b: 2); assert u.y == 1, \"one\"; }";
    assert_eq!(warnings(source), unused(&["b", "b"]));
}

#[test]
fn a_module_with_an_error_reports_no_warnings() {
    let source = "#[top]
module Top(a: in u<8>, b: in u<8>) -> (y: out u<8>) {
    let t = a +% 1;
    y = missing;
}";
    let checked = check(source);
    assert_eq!(checked.errors.len(), 1);
    assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
}

#[test]
fn std_is_not_checked() {
    // `Moore` reads its input only through `step`, which ignores it here.
    let source = "use std::fsm::Moore;
fn hold(s: u<8>, x: u<8>) -> u<8> { s }
fn show(s: u<8>) -> u<8> { s }
#[top]
module Top(a: in u<8>) -> (y: out u<8>) { y = Moore::<u<8>, u<8>, u<8>, hold, show, 0>(a); }";
    assert_eq!(warnings(source), []);
}

#[test]
fn comb_locals_nothing_later_reads_are_reported() {
    let source = "#[top]
module Top(a: in u<8>) -> (y: out u<8>) {
    comb {
        let read = a +% 1;
        let unread = a +% 2;
        let assigned: u<8>;
        assigned = a;
        let patched: u<8>;
        patched = a;
        patched[0] = false;
        let (x, z) = (a, a);
        y = read ^ x;
    }
}";
    assert_eq!(
        warnings(source),
        unused(&["unread", "assigned", "patched", "z"])
    );
}

#[test]
fn pipeline_lets_and_parameters_nothing_reads_are_reported() {
    let source = "pipeline p(a: u<8>, b: u<8>) -> u<8> latency 1 {
    let sum = a +% 1;
    let spare = a +% 2;
    stage;
    sum
}
#[top]
module Top(a: in u<8>) -> (y: out u<8>) { y = p(a, a); }";
    assert_eq!(warnings(source), unused(&["b", "spare"]));
    assert_eq!(
        messages(source),
        ["parameter `b` is never read", "`spare` is never read"]
    );
}

#[test]
fn function_lets_are_not_checked() {
    let source = "fn f(x: u<8>) -> u<8> { let t = x +% 1; x }
#[top]
module Top(a: in u<8>) -> (y: out u<8>) { y = f(a); }";
    assert_eq!(warnings(source), []);
}

#[test]
fn an_assignment_replaced_before_any_read_is_reported() {
    let source = "#[top]
module Top(a: in u<8>) -> (y: out u<8>) {
    comb {
        y = a;
        y = a +% 1;
    }
}";
    assert_eq!(
        warnings(source),
        [("UnusedAssignment", "y = a".to_string())]
    );
    let warning = &check(source).warnings[0];
    assert_eq!(warning.message, "value assigned to `y` is never read");
    let (span, label) = &warning.labels[0];
    assert_eq!(
        &source[span.start as usize..span.end as usize],
        "y = a +% 1"
    );
    assert_eq!(label, "replaced here before it is read");
}

#[test]
fn an_assignment_read_on_some_path_is_not_reported() {
    let replaced_on_one_path = "#[top]
module Top(a: in u<8>, c: in bool) -> (y: out u<8>) {
    comb {
        y = a;
        if c { y = a +% 1; }
    }
}";
    assert_eq!(warnings(replaced_on_one_path), []);
    let read_first = "#[top]
module Top(a: in u<8>) -> (y: out u<8>, z: out u<8>) {
    comb {
        y = a;
        z = y;
        y = a +% 1;
    }
}";
    assert_eq!(warnings(read_first), []);
    let replaced_on_both = "#[top]
module Top(a: in u<8>, c: in bool) -> (y: out u<8>) {
    comb {
        y = a;
        if c { y = a +% 1; } else { y = a +% 2; }
    }
}";
    assert_eq!(
        warnings(replaced_on_both),
        [("UnusedAssignment", "y = a".to_string())]
    );
    let in_every_arm = "enum Op { Add, Sub }
#[top]
module Top(a: in u<8>, op: in Op) -> (y: out u<8>) {
    comb {
        y = a;
        match op {
            Op::Add => { y = a +% 1; }
            Op::Sub => { y = a -% 1; }
        }
    }
}";
    assert_eq!(
        warnings(in_every_arm),
        [("UnusedAssignment", "y = a".to_string())]
    );
}

#[test]
fn assigning_part_of_a_target_reads_it() {
    let source = "#[top]
module Top(a: in u<8>) -> (y: out u<8>) {
    comb {
        y = a;
        y[0] = false;
    }
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn a_loop_whose_last_iteration_survives_is_not_reported() {
    let source = "#[top]
module Top(a: in [u<8>; 4]) -> (y: out u<8>) {
    comb {
        for i in 0..4 { y = a[i]; }
    }
}";
    assert_eq!(warnings(source), []);
}

#[test]
fn next_and_locals_are_checked_too() {
    let source = "#[top]
module Top(a: in u<8>) -> (y: out u<8>) {
    reg r: u<8> = 0;
    reg s: u<8> = 0;
    comb {
        let t: u<8>;
        t = a;
        t = a +% 1;
        r.next = t;
        r.next = a;
        s.next = a;
        s.next = s.next +% 1;
    }
    y = r ^ s;
}";
    assert_eq!(
        warnings(source),
        [
            ("UnusedAssignment", "t = a".to_string()),
            ("UnusedAssignment", "r.next = t".to_string()),
        ]
    );
    assert_eq!(
        messages(source),
        [
            "value assigned to `t` is never read",
            "value assigned to `r.next` is never read",
        ]
    );
}

#[test]
fn lets_of_value_blocks_in_a_comb_block_take_allow() {
    let source = |attribute: &str| {
        format!(
            "#[top]
module Top(a: in u<8>) -> (y: out u<8>) {{
    comb {{
        y = {{ {attribute} let t = a +% 1; a }};
    }}
}}"
        )
    };
    assert_eq!(warnings(&source("")), unused(&["t"]));
    assert_eq!(warnings(&source("#[allow(unused)]")), []);
}

#[test]
fn arms_after_one_that_takes_every_value_read_nothing() {
    let source = "enum Op { Add, Sub }
#[top]
module Top(a: in u<8>, op: in Op) -> (y: out u<8>) {
    comb {
        let t = a +% 1;
        y = a;
        match op {
            _ => { y = a +% 2; }
            Op::Add => { y = t; }
        }
    }
}";
    assert_eq!(
        warnings(source),
        [
            // The first arm takes every value, so nothing reads `op`.
            ("UnusedSignal", "op".to_string()),
            ("UnusedSignal", "t".to_string()),
            ("UnusedAssignment", "y = a".to_string()),
            ("UnreachableArm", "Op::Add".to_string()),
        ]
    );
    let warning = &check(source).warnings;
    let replaced = warning
        .iter()
        .filter(|warning| <&str>::from(warning.kind) == "UnusedAssignment")
        .find_map(|warning| warning.labels.first())
        .unwrap()
        .0;
    assert_eq!(
        &source[replaced.start as usize..replaced.end as usize],
        "y = a +% 2"
    );
}

#[test]
fn an_output_interface_port_names_its_input_fields() {
    let source = "interface Chan { valid: out bool, ready: in bool }
interface Pair { req: Chan, resp: Chan }
#[top]
module Top(a: in u<8>, dst: out Pair) -> (y: out u<8>) {
    dst.req.valid = true;
    dst.resp.valid = false;
    y = a;
}";
    assert_eq!(warnings(source), unused(&["dst"]));
    assert_eq!(
        messages(source),
        ["fields `req.ready` and `resp.ready` of `dst` are never read"]
    );
}

#[test]
fn a_value_only_conditions_that_change_nothing_read_has_no_effect() {
    let source = "enum Op { Add, Sub }
#[top]
module Top(a: in u<8>, c: in bool, op: in Op, d: in bool) -> (y: out u<8>, z: out u<8>) {
    let t = if d { a } else { a +% 1 };
    comb {
        y = a;
        if c { y = a; }
        match op {
            Op::Add => { z = a; }
            Op::Sub => { z = a; }
        }
    }
}";
    assert_eq!(warnings(source), unused(&["c", "op", "d", "t"]));
    // `d` chooses a value, but nothing reads that value.
    assert_eq!(
        messages(source),
        [
            "input `c` has no effect",
            "input `op` has no effect",
            "input `d` is never read",
            "`t` is never read",
        ]
    );
    let mut checked = check(source).warnings;
    checked.sort_by_key(|warning| warning.span.start);
    let labels: Vec<(&str, &str)> = checked
        .iter()
        .flat_map(|warning| &warning.labels)
        .map(|(span, label)| {
            (
                &source[span.start as usize..span.end as usize],
                label.as_str(),
            )
        })
        .collect();
    let label = "read here, where every path does the same";
    assert_eq!(labels, [("c", label), ("Op::Add", label)]);
}
