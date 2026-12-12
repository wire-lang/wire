use num_bigint::BigInt;

use super::*;

#[test]
fn arrays_put_element_zero_in_the_low_bits() {
    let source = "module M(a: in u<8>, b: in u<8>)
        -> (pair: out [u<8>; 2], same: out [u<4>; 3], flat: out u<16>) {
        pair = [a, b];
        same = [5; 3];
        flat = [a, b].bits();
    }";
    assert_eq!(simulate(source, &[0x12, 0x34]), vec![0x3412, 0x555, 0x3412]);
}

#[test]
fn elements_are_read_by_literal_and_hardware_indices() {
    let source = "module M(table: in [u<8>; 3], at: in Index<3>, low: in u<1>)
        -> (first: out u<8>, picked: out u<8>, either: out u<8>) {
        first = table[0];
        picked = table[at];
        either = table[low];
    }";
    let table = 0x33_22_11;
    let element = |index: u64| (table >> (8 * index)) & 0xFF;
    for at in 0..3 {
        assert_eq!(
            simulate(source, &[table, at, at & 1]),
            vec![0x11, element(at), element(at & 1)],
            "at = {at}"
        );
    }
}

#[test]
fn indexing_scales_by_any_element_width() {
    let source = "module M(table: in [u<3>; 5], at: in Index<5>) -> (picked: out u<3>) {
        picked = table[at];
    }";
    // Elements 2, 3, 4, 5, 6.
    let table: u64 = (0..5).map(|index| (index + 2) << (3 * index)).sum();
    for at in 0..5 {
        assert_eq!(simulate(source, &[table, at]), vec![at + 2], "at = {at}");
    }
}

#[test]
fn nested_arrays_index_twice() {
    let source = "module M(grid: in [[u<4>; 2]; 2], row: in Index<2>, column: in Index<2>)
        -> (cell: out u<4>) {
        cell = grid[row][column];
    }";
    // Row 0 is [0xA, 0xB], row 1 is [0xC, 0xD].
    for (row, column, cell) in [(0, 0, 0xA), (0, 1, 0xB), (1, 0, 0xC), (1, 1, 0xD)] {
        assert_eq!(simulate(source, &[0xDCBA, row, column]), vec![cell]);
    }
}

#[test]
fn arrays_compare_for_equality() {
    let source = "module M(a: in [u<4>; 2], b: in [u<4>; 2]) -> (same: out bool) {
        same = a == b;
    }";
    assert_eq!(simulate(source, &[0x12, 0x12]), vec![1]);
    assert_eq!(simulate(source, &[0x12, 0x21]), vec![0]);
}

#[test]
fn comb_blocks_assign_elements_and_bits() {
    let source = "module M(v: in [u<4>; 3], at: in Index<3>, x: in u<4>, n: in u<4>)
        -> (set: out [u<4>; 3], fixed: out [u<4>; 3], word: out u<8>) {
        comb {
            set = v;
            set[at] = x;
            fixed = v;
            fixed[0] = 0;
            fixed[2] = fixed[0] +% 1;
            word = 0;
            word[7:4] = n;
            word[0] = true;
        }
    }";
    let v = 0x321;
    for at in 0..3 {
        let set = (v & !(0xF << (4 * at))) | (0xA << (4 * at));
        assert_eq!(
            simulate(source, &[v, at, 0xA, 0x5]),
            vec![set, 0x120, 0x51],
            "at = {at}"
        );
    }
}

#[test]
fn array_registers_reset_and_update_elements() {
    let module = lower_source(
        "module Taps(d: in u<4>) -> (taps: out [u<4>; 3]) {
            reg r: [u<4>; 3] = [1, 2, 3];
            taps = r;
            comb {
                r.next[0] = d;
                r.next[1] = r[0];
                r.next[2] = r[1];
            }
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&module);

    assert_eq!(step_u64(&mut simulator, &[4]), vec![0x321]);
    assert_eq!(step_u64(&mut simulator, &[5]), vec![0x214]);
    assert_eq!(step_u64(&mut simulator, &[6]), vec![0x145]);
}

#[test]
fn arrays_can_be_wider_than_64_bits() {
    let module = lower_source(
        "module M(words: in [u<64>; 3], at: in Index<3>) -> (picked: out u<64>) {
            picked = words[at];
        }",
    )
    .unwrap();
    let words = (BigInt::from(3) << 128) | (BigInt::from(2) << 64) | BigInt::from(1);
    let mut simulator = crate::sim::Simulator::new(&module);

    simulator
        .set("words", Bits::from_bigint(&words, 192))
        .unwrap();
    for at in 0..3 {
        simulator.set("at", Bits::from_u64(at, 2)).unwrap();
        assert_eq!(
            simulator.peek("picked").unwrap().bits.to_bigint(false),
            BigInt::from(at + 1),
            "at = {at}"
        );
    }
}

#[test]
fn rejects_invalid_arrays_and_element_access() {
    let module = |body: &str| {
        format!(
            "module M(a: in [u<4>; 3], i: in u<2>, n: in u<4>, g: in [[u<4>; 2]; 2])
                -> (y: out [u<4>; 3], e: out u<4>, b: out bool, h: out [[u<4>; 2]; 2]) {{ {body} }}"
        )
    };
    let message = |body: &str| lower_source(&module(body)).unwrap_err().to_string();

    let messages = [
        ("y = 0;", "an integer cannot be a `[u<4>; 3]`"),
        ("e = a[3];", "index 3 is out of range for [u<4>; 3]"),
        (
            "e = a[i];",
            "an index into [u<4>; 3] must be Index<3> or u<M> with 2^M <= 3, found u<2>",
        ),
        ("y = [n, n];", "expected [u<4>; 3], found [u<4>; 2]"),
        (
            "h = [[n, n]];",
            "expected [[u<4>; 2]; 2], found [[u<4>; 2]; 1]",
        ),
        ("b = a < a;", "expected an integer, found [u<4>; 3]"),
        ("y = !a;", "expected an integer, found [u<4>; 3]"),
        ("e = a[3:0];", "expected an integer, found [u<4>; 3]"),
        (
            "e = a ++ n;",
            "`++` takes u or bool operands, found [u<4>; 3]; use `.bits()` first",
        ),
    ];
    for (body, expected) in messages {
        assert_eq!(message(body), expected, "{body}");
    }

    let kinds = [
        (
            "y = [n, true, n];",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(4),
                actual: Ty::Bool,
            },
        ),
        (
            "comb { y[0] = n; }",
            ElabErrorKind::ReadBeforeAssignment(Symbol::from("y")),
        ),
        (
            "y[0] = n;",
            ElabErrorKind::UndrivenSignal(Symbol::from("y[1]")),
        ),
        (
            "e[0] = true;",
            ElabErrorKind::NotAssignable(Symbol::from("e[0]")),
        ),
    ];
    for (body, expected) in kinds {
        let source = module(body);
        assert_eq!(lower_error(&source), expected, "{source}");
    }

    assert_eq!(
        lower_error("module M() -> (y: out [bool; 0]) { }"),
        ElabErrorKind::EmptyArray
    );
}

#[test]
fn each_compilation_names_its_own_array_types() {
    let first = lower_source("module M(a: in [u<8>; 2]) -> (y: out u<8>) { y = a; }")
        .unwrap_err()
        .to_string();
    let second = lower_source("module M(a: in [bool; 5]) -> (y: out u<8>) { y = a; }")
        .unwrap_err()
        .to_string();

    assert_eq!(first, "expected u<8>, found [u<8>; 2]");
    assert_eq!(second, "expected u<8>, found [bool; 5]");
}

#[test]
#[should_panic(expected = "array types only exist during elaboration")]
fn array_types_only_exist_during_elaboration() {
    Ty::array(Ty::Bool, 2);
}

#[test]
fn an_array_repeat_is_one_node() {
    let source = "module M(a: in u<8>, b: in bool) -> (
            words: out [u<8>; 5],
            mask: out u<8>,
            fives: out [u<4>; 3],
            wide: out [u<40>; 3],
            one: out [u<8>; 1],
        ) {
            words = [a; 5];
            mask = [b; 8].bits();
            fives = [5; 3];
            wide = [a ++ a ++ a ++ a ++ a; 3];
            one = [a; 1];
        }";

    let design = lower_source(source).unwrap();
    let count = |matches: fn(&NodeKind) -> bool| {
        design
            .top()
            .nodes
            .iter()
            .filter(|node| matches(&node.kind))
            .count()
    };
    // One per array of two or more elements. The concatenations are those of `++`.
    assert_eq!(count(|kind| matches!(kind, NodeKind::Repeat(_))), 4);
    assert_eq!(count(|kind| matches!(kind, NodeKind::Concat { .. })), 4);

    let mut simulator = crate::sim::Simulator::new(&design);
    simulator.set("a", Bits::from_u64(0xA5, 8)).unwrap();
    simulator.set("b", Bits::from_bool(true)).unwrap();
    let mut peek = |name: &str| simulator.peek(name).unwrap().bits.to_biguint();
    let hex = |text: &str| num_bigint::BigUint::parse_bytes(text.as_bytes(), 16).unwrap();
    assert_eq!(peek("words"), hex("a5a5a5a5a5"));
    assert_eq!(peek("mask"), hex("ff"));
    assert_eq!(peek("fives"), hex("555"));
    assert_eq!(peek("wide"), hex(&"a5".repeat(15)));
    assert_eq!(peek("one"), hex("a5"));
}
