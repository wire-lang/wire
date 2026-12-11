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

/// The `UnreachableArm` warnings of `source`, which has no errors, in order
/// of position: the text each one's span covers, its
/// message, and the text its label covers.
fn unreachable(source: &str) -> Vec<(String, String, Option<String>)> {
    let checked = check(source);
    assert!(checked.errors.is_empty(), "{:?}", checked.errors);
    let text = |span: Span| source[span.start as usize..span.end as usize].to_owned();
    let mut warnings = checked.warnings;
    warnings.sort_by_key(|warning| warning.span.start);
    warnings
        .into_iter()
        .filter(|warning| <&str>::from(warning.kind) == "UnreachableArm")
        .map(|warning| {
            let label = warning.labels.first().map(|(span, label)| {
                assert_eq!(label, "already matched here");
                text(*span)
            });
            (text(warning.span), warning.message, label)
        })
        .collect()
}

/// A module whose output is a `match` on its `u<3>` input `f` with `arms`.
fn on_f(arms: &str) -> String {
    format!(
        "#[top] module Top(f: in u<3>, a: in u<8>, b: in u<8>, g: in bool) -> (y: out u<8>) {{
    y = match f {{ {arms} }};
}}"
    )
}

fn warning(span: &str, message: &str, label: Option<&str>) -> (String, String, Option<String>) {
    (
        span.to_owned(),
        message.to_owned(),
        label.map(str::to_owned),
    )
}

const BY: &str = "no value reaches this arm";
const TOGETHER: &str = "earlier arms match every value of this arm";
const EMPTY: &str = "this pattern matches no value";
const ALTERNATIVE: &str = "no value reaches this alternative";

#[test]
fn a_pattern_written_twice_is_reported_with_the_arm_that_covers_it() {
    let source = on_f("0b000 => a, 0b001 => b, 0b000 => a ^ b, _ => 0,");
    let found = unreachable(&source);
    assert_eq!(found, [warning("0b000", BY, Some("0b000"))]);

    let mut checked = check(&source);
    checked
        .warnings
        .retain(|warning| <&str>::from(warning.kind) == "UnreachableArm");
    let first = source.find("0b000").unwrap();
    let second = source.rfind("0b000").unwrap();
    assert_eq!(checked.warnings[0].span.start as usize, second);
    assert_eq!(checked.warnings[0].labels[0].0.start as usize, first);
}

#[test]
fn an_arm_after_one_that_takes_every_value_is_reported() {
    assert_eq!(
        unreachable(&on_f("0 => a, _ => b, 1 => 0, 2..4 => 1,")),
        [warning("1", BY, Some("_")), warning("2..4", BY, Some("_")),]
    );
    assert_eq!(
        unreachable(&on_f("0 => a, other => other as u<8>, _ => b,")),
        [warning("_", BY, Some("other"))]
    );
}

#[test]
fn every_arm_of_a_match_that_needs_them_all_is_reachable() {
    assert_eq!(unreachable(&on_f("0 => a, 1 | 2 => b, 3..8 => 0,")), []);
    assert_eq!(unreachable(&on_f("0b0?? => a, 0b1?0 => b, _ => 0,")), []);
}

#[test]
fn an_earlier_arm_with_a_guard_covers_nothing() {
    assert_eq!(
        unreachable(&on_f("0 if g => a, 0 => b, _ if g => 1, _ => 0,")),
        []
    );
}

#[test]
fn an_arm_with_a_guard_is_reported_like_any_other() {
    assert_eq!(
        unreachable(&on_f("0 => a, 0 if g => b, _ => 0,")),
        [warning("0", BY, Some("0"))]
    );
}

#[test]
fn ranges_and_bit_patterns_are_compared_by_their_values() {
    assert_eq!(
        unreachable(&on_f("0..4 => a, 2 => b, _ => 0,")),
        [warning("2", BY, Some("0..4"))]
    );
    assert_eq!(
        unreachable(&on_f("0b1?? => a, 5..=6 => b, _ => 0,")),
        [warning("5..=6", BY, Some("0b1??"))]
    );
    assert_eq!(
        unreachable(&on_f("0 => a, 1 => b, 0..2 => 1, _ => 0,")),
        [warning("0..2", TOGETHER, None)]
    );
    assert_eq!(
        unreachable(&on_f("0..4 => a, 4..8 => b, _ => 0,")),
        [warning("_", TOGETHER, None)]
    );
}

#[test]
fn a_pattern_that_matches_no_value_is_reported() {
    assert_eq!(
        unreachable(&on_f("5..3 => a, _ => b,")),
        [warning("5..3", EMPTY, None)]
    );
}

#[test]
fn enum_tuple_and_struct_patterns_are_compared_part_by_part() {
    let source = "enum E { A(u<2>), B, C { x: bool } }
struct P { e: E, n: u<2> }
#[top] module Top(e: in E, p: in P, t: in (bool, u<2>)) -> (x: out u<2>, y: out u<2>, z: out u<2>) {
    x = match e {
        E::A(_) => 0,
        E::A(3) => 1,
        E::C { x: true } => 2,
        E::B => 3,
        E::C { .. } => 0,
        E::B => 1,
    };
    y = match t {
        (true, 0) => 0,
        (_, 0) => 1,
        (false, 0) => 2,
        (true, _) => 3,
        (false, 1..4) => 0,
    };
    z = match p {
        P { e: E::B, .. } => 0,
        P { n: 1, .. } => 1,
        P { e: E::B, n: 1 } => 2,
        P { e: E::A(n), .. } => n,
        _ => 3,
    };
}";
    assert_eq!(
        unreachable(source),
        [
            warning("E::A(3)", BY, Some("E::A(_)")),
            warning("E::B", BY, Some("E::B")),
            warning("(false, 0)", BY, Some("(_, 0)")),
            warning("P { e: E::B, n: 1 }", BY, Some("P { e: E::B, .. }")),
        ]
    );
}

#[test]
fn a_constant_is_compared_by_its_value() {
    let source = format!(
        "const BEQ: u<3> = 0;\nconst BNE: u<3> = 0;\n{}",
        on_f("BEQ => a, BNE => b, _ => 0,")
    );
    assert_eq!(unreachable(&source), [warning("BNE", BY, Some("BEQ"))]);
}

#[test]
fn an_alternative_of_a_reachable_arm_is_reported_on_its_own() {
    assert_eq!(
        unreachable(&on_f("0 | 1 => a, 1 | 2 => b, _ => 0,")),
        [warning("1", ALTERNATIVE, Some("0 | 1"))]
    );
    assert_eq!(
        unreachable(&on_f("0 | 1 | 0 => a, _ => 0,")),
        [warning("0", ALTERNATIVE, Some("0"))]
    );
    assert_eq!(
        unreachable(&on_f("0 => a, 1 => b, 0..2 | 4 => 1, _ => 0,")),
        [warning(
            "0..2",
            "earlier patterns match every value of this alternative",
            None
        )]
    );
    assert_eq!(
        unreachable(&on_f("0 | 1 => a, 5..3 | 2 => b, _ => 0,")),
        [warning("5..3", EMPTY, None)]
    );
}

#[test]
fn an_unreachable_arm_is_reported_once_and_not_by_alternative() {
    assert_eq!(
        unreachable(&on_f("0..4 => a, 1 | 2 => b, _ => 0,")),
        [warning("1 | 2", BY, Some("0..4"))]
    );
    assert_eq!(
        unreachable(&on_f("0 => a, 1 => b, 0 | 1 => 1, _ => 0,")),
        [warning("0 | 1", TOGETHER, None)]
    );
}

#[test]
fn an_alternative_inside_another_pattern_is_not_checked() {
    let source = "#[top] module Top(t: in (bool, u<2>)) -> (y: out u<2>) {
    y = match t { (true, 0) => 0, (true, 0 | 1) => 1, _ => 2, };
}";
    assert_eq!(unreachable(source), []);
}

#[test]
fn a_match_statement_of_a_comb_block_is_checked() {
    let source = "#[top] module Top(f: in u<2>) -> (y: out u<2>) {
    comb { match f { 0 => { y = 1; } 0 => { y = 2; } _ => { y = 3; } } }
}";
    assert_eq!(unreachable(source), [warning("0", BY, Some("0"))]);
}

#[test]
fn a_compile_time_match_is_not_checked() {
    let source = "const N: uint = 2;
#[top] module Top(a: in u<8>) -> (y: out u<8>) {
    y = match N { 2 => a, 2 => 0, _ => 1, _ => 2, };
}";
    assert_eq!(unreachable(source), []);
}

#[test]
fn an_arm_some_instance_reaches_is_not_reported() {
    let pick = "module Pick<const LAST: u<2>>(f: in u<2>) -> (y: out u<2>) {
    y = match f { 0 => 1, LAST => 2, _ => 3, };
}";
    let both = format!(
        "{pick}
#[top] module Top(f: in u<2>) -> (y: out u<2>, z: out u<2>) {{
    y = Pick::<0>(f: f);
    z = Pick::<3>(f: f);
}}"
    );
    assert_eq!(unreachable(&both), []);
    let one = format!(
        "{pick}
#[top] module Top(f: in u<2>) -> (y: out u<2>, z: out u<2>) {{
    y = Pick::<0>(f: f);
    z = Pick::<0>(f: !f);
}}"
    );
    assert_eq!(unreachable(&one), [warning("LAST", BY, Some("0"))]);
}

#[test]
fn an_arm_some_iteration_reaches_is_not_reported() {
    let source = "#[top] module Top(f: in u<2>) -> (y: out [u<2>; 2], z: out [u<2>; 2]) {
    for i in 0..2 {
        const I: u<2> = i;
        y[i] = match f { 0 => 1, I => 2, _ => 3, };
        z[i] = match f { 0 => 1, 0 => 2, _ => 3, };
    }
}";
    assert_eq!(unreachable(source), [warning("0", BY, Some("0"))]);
}

#[test]
fn a_function_called_twice_reports_its_arm_once() {
    let source = "fn pick(f: u<2>) -> u<2> {
    match f { 0 => 1, 0 => 2, _ => 3, }
}
#[top] module Top(f: in u<2>, g: in u<2>) -> (y: out u<2>, z: out u<2>) {
    y = pick(f);
    z = pick(g);
}";
    assert_eq!(unreachable(source), [warning("0", BY, Some("0"))]);
}

#[test]
fn a_value_of_an_index_that_does_not_exist_reaches_no_arm() {
    let source = "#[top] module Top(i: in Index<5>) -> (y: out u<2>) {
    y = match i { 0b0?? => 0, 0b100 => 1, 0b1?1 => 2, };
}";
    assert_eq!(unreachable(source), [warning("0b1?1", EMPTY, None)]);
}

/// A source of repeatable pseudo-random numbers.
struct Random(u64);

impl Random {
    /// A number below `bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % bound
    }
}

/// A random pattern of a `u<width>`, and the set of values it matches, one bit per value.
fn integer_pattern(random: &mut Random, width: u32) -> (String, u64) {
    let count = 1u64 << width;
    let set = |matches: &dyn Fn(u64) -> bool| {
        (0..count)
            .filter(|value| matches(*value))
            .fold(0, |set, value| set | 1 << value)
    };
    match random.below(8) {
        0 => ("_".to_owned(), set(&|_| true)),
        1 | 2 => {
            let lo = random.below(count);
            let hi = random.below(count + 1);
            (
                format!("{lo}..{hi}"),
                set(&|value| lo <= value && value < hi),
            )
        }
        3 => {
            let lo = random.below(count);
            let hi = random.below(count);
            (
                format!("{lo}..={hi}"),
                set(&|value| lo <= value && value <= hi),
            )
        }
        4 | 5 => {
            let digits: Vec<u64> = (0..width).map(|_| random.below(3)).collect();
            let text: String = digits
                .iter()
                .map(|digit| ['0', '1', '?'][*digit as usize])
                .collect();
            let matches = |value: u64| {
                digits.iter().enumerate().all(|(index, digit)| {
                    let bit = value >> (width as usize - 1 - index) & 1;
                    *digit == 2 || *digit == bit
                })
            };
            (format!("0b{text}"), set(&matches))
        }
        _ => {
            let literal = random.below(count);
            (literal.to_string(), set(&|value| value == literal))
        }
    }
}

/// A random pattern of a `(u<2>, bool)`, and the set of values it matches:
/// bit `f + 4 * g` for `(f, g)`.
fn tuple_pattern(random: &mut Random) -> (String, u64) {
    if random.below(8) == 0 {
        return ("_".to_owned(), 0xff);
    }
    let (mut first, mut low) = integer_pattern(random, 2);
    if random.below(4) == 0 {
        let (other, set) = integer_pattern(random, 2);
        first = format!("{first} | {other}");
        low |= set;
    }
    let (second, set) = match random.below(3) {
        0 => ("true", low << 4),
        1 => ("false", low),
        _ => ("_", low | low << 4),
    };
    (format!("({first}, {second})"), set)
}

/// Checks random `match`es on a value of `ty`, which has `values` values
/// and whose patterns `pattern` makes, against the arms and alternatives that trying every value finds
/// no value reaches.
fn check_random(ty: &str, values: u32, mut pattern: impl FnMut(&mut Random) -> (String, u64)) {
    let mut random = Random(7);
    for _ in 0..400 {
        let mut source = format!(
            "#[top] module Top(f: in {ty}, h: in bool) -> (y: out bool) {{\n    y = match f {{\n"
        );
        let mut expected = Vec::new();
        // The values the arms without guards so far take.
        let mut taken = 0;
        let arms = 2 + random.below(6);
        for arm in 0..=arms {
            let alternatives: Vec<(String, u64)> = match arm == arms {
                true => vec![("_".to_owned(), (1 << values) - 1)],
                false => (0..1 + random.below(3))
                    .map(|_| pattern(&mut random))
                    .collect(),
            };
            source.push_str("        ");
            let start = source.len();
            let mut reached = Vec::new();
            let mut matched = 0;
            for (index, (text, set)) in alternatives.iter().enumerate() {
                if index > 0 {
                    source.push_str(" | ");
                }
                let at = source.len();
                source.push_str(text);
                reached.push((set & !taken & !matched != 0, at..source.len()));
                matched |= set;
            }
            if reached.iter().all(|(reached, _)| !reached) {
                expected.push(start..source.len());
            } else if alternatives.len() > 1 {
                let unreached = reached.iter().filter(|(reached, _)| !reached);
                expected.extend(unreached.map(|(_, at)| at.clone()));
            }

            if arm < arms && random.below(5) == 0 {
                source.push_str(" if h");
            } else {
                taken |= matched;
            }
            source.push_str(" => h,\n");
        }
        source.push_str("    };\n}");

        let checked = check(&source);
        assert!(checked.errors.is_empty(), "{source}\n{:?}", checked.errors);
        let mut found: Vec<_> = checked
            .warnings
            .iter()
            .filter(|warning| <&str>::from(warning.kind) == "UnreachableArm")
            .map(|warning| warning.span.start as usize..warning.span.end as usize)
            .collect();
        found.sort_by_key(|span| (span.start, span.end));
        expected.sort_by_key(|span| (span.start, span.end));
        assert_eq!(found, expected, "{source}");
    }
}

#[test]
fn random_integer_matches_agree_with_trying_every_value() {
    check_random("u<4>", 16, |random| integer_pattern(random, 4));
}

#[test]
fn random_tuple_matches_agree_with_trying_every_value() {
    check_random("(u<2>, bool)", 8, tuple_pattern);
}

#[test]
fn the_first_alternative_of_an_arm_is_checked_too() {
    assert_eq!(
        unreachable(&on_f("0 => a, 0 | 1 => b, _ => 0,")),
        [warning("0", ALTERNATIVE, Some("0"))]
    );
}

#[test]
fn a_module_with_an_error_gets_no_warning() {
    let source = "#[top] module Top(f: in u<2>) -> (y: out u<2>, z: out u<2>) {
    y = match f { 0 => 1, 0 => 2, _ => 3, };
    z = missing;
}";
    let checked = check(source);
    assert_eq!(checked.errors.len(), 1);
    assert_eq!(checked.warnings, []);
}

#[test]
fn a_match_with_an_arm_per_value_is_checked_within_the_step_limit() {
    let arms: String = (0..1 << 13)
        .map(|value| format!("{value} => a, "))
        .collect();
    let source = format!(
        "#[top] module Top(f: in u<13>, a: in bool) -> (y: out bool) {{ y = match f {{ {arms} 7 => a, }}; }}"
    );
    assert_eq!(unreachable(&source), [warning("7", BY, Some("7"))]);
}

#[test]
fn a_check_that_would_run_out_of_steps_reports_nothing_and_fails_nothing() {
    // 250 random patterns that each fix three of 50 bits, from a fixed seed.
    // Whether a value gets past them all to `_` takes more than the step limit to decide.
    let mut random = Random(7);
    let arms: String = (0..250)
        .map(|_| {
            let mut bits = ['?'; 50];
            let mut fixed = 0;
            while fixed < 3 {
                let bit = random.below(50) as usize;
                if bits[bit] == '?' {
                    bits[bit] = ['0', '1'][random.below(2) as usize];
                    fixed += 1;
                }
            }
            format!("0b{} => a, ", bits.iter().collect::<String>())
        })
        .collect();
    let source = format!(
        "#[top] module Top(f: in u<50>, a: in bool) -> (y: out bool) {{ y = match f {{ {arms} _ => a, _ => a, }}; }}"
    );
    assert_eq!(unreachable(&source), []);
}
