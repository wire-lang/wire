use super::*;
use crate::sim::Simulator;

/// The outputs before each of `cycles` active edges, inputs held at `inputs`.
fn run(source: &str, inputs: &[u64], cycles: usize) -> Vec<Vec<u64>> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    (0..cycles)
        .map(|_| step_u64(&mut simulator, inputs))
        .collect()
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

#[test]
fn next_reads_the_final_next_value_anywhere() {
    let module = "module M() -> (now: out u<4>, soon: out u<4>) {
        reg c: u<4> = 0;
        c.next = c +% 1;
        now = c;
        soon = c.next;
    }";
    assert_eq!(run(module, &[], 3), [[0, 1], [1, 2], [2, 3]]);

    let held = "module M(en: in bool) -> (soon: out u<4>) {
        reg c: u<4> = 5;
        comb { if en { c.next = 9; } }
        soon = c.next;
    }";
    assert_eq!(run(held, &[0], 1), [[5]]);
    assert_eq!(run(held, &[1], 1), [[9]]);

    let read_first = "module M() -> (soon: out u<4>) {
        reg c: u<4> = 0;
        soon = c.next;
        c.next = 7;
    }";
    assert_eq!(run(read_first, &[], 1), [[7]]);

    let looped = "module M() -> (y: out u<4>) { reg c: u<4> = 0; c.next = c.next +% 1; y = c; }";
    assert!(matches!(
        lower_error(looped),
        ElabErrorKind::CombinationalLoop { .. }
    ));
}

#[test]
fn next_parts_are_driven_one_at_a_time() {
    let module = "module M(a: in bool, b: in u<4>) -> (y: out [bool; 2], s: out u<4>) {
        reg r: [bool; 2] = [false, true];
        reg p: (u<4>, u<4>) = (1, 2);
        r.next[0] = a;
        p.next.1 = b;
        y = r;
        s = p.0 +% p.1;
    }";
    assert_eq!(run(module, &[1, 4], 3), [[2, 3], [3, 5], [3, 5]]);

    let twice = "module M(a: in bool) -> (y: out [bool; 2]) {
        reg r: [bool; 2] = [false, false];
        r.next[0] = a;
        r.next[0] = a;
        y = r;
    }";
    assert_eq!(
        lower_error(twice),
        ElabErrorKind::MultipleDrivers(Symbol::from("r.next[0]"))
    );

    let whole_after_part = "module M(a: in bool) -> (y: out [bool; 2]) {
        reg r: [bool; 2] = [false, false];
        r.next[0] = a;
        r.next = [a, a];
        y = r;
    }";
    assert!(matches!(
        lower_error(whole_after_part),
        ElabErrorKind::MultipleDrivers(_)
    ));

    let bit = "module M(a: in bool) -> (y: out u<2>) { reg r: u<2> = 0; r.next[0] = a; y = r; }";
    assert_eq!(
        lower_error(bit),
        ElabErrorKind::NotAssignable(Symbol::from("r.next[0]"))
    );
    assert_eq!(error_text(bit), "r.next[0]");
}
