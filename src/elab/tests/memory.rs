use std::path::Path;
use std::{env, fs};

use super::*;
use crate::compile::{compile_in, first_error};
use crate::elab::error::TypeWidth;
use crate::elab::error::{InitFileProblem, Limit, MemorySize, Valueless};
use crate::ir::{ReadDuringWrite, ReadKind};
use crate::sim::{Observation, SimError, Simulator, Value};

/// A module with inputs `we`, `wa`, `wd` and `ra`, output `y: u<8>`, and `body`.
fn program(body: &str) -> String {
    format!(
        "module M(we: in bool, wa: in u<2>, wd: in u<8>, ra: in u<2>) -> (y: out u<8>) {{ {body} }}"
    )
}

/// `y` before each of the edges, with the inputs of each step held for its edge.
fn run(source: &str, steps: &[[u64; 4]]) -> Vec<Value> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains().first().copied();
    steps
        .iter()
        .map(|&[we, wa, wd, ra]| {
            simulator.set("we", Bits::from_u64(we, 1)).unwrap();
            simulator.set("wa", Bits::from_u64(wa, 2)).unwrap();
            simulator.set("wd", Bits::from_u64(wd, 8)).unwrap();
            simulator.set("ra", Bits::from_u64(ra, 2)).unwrap();
            let y = simulator.peek("y").unwrap();
            if let Some(domain) = domain {
                simulator.step(domain).unwrap();
            }
            y
        })
        .collect()
}

fn defined(value: u64) -> Value {
    Value::defined(Bits::from_u64(value, 8))
}

/// `run` from step `from` on, where every value must be defined.
fn run_defined(source: &str, steps: &[[u64; 4]], from: usize) -> Vec<u64> {
    run(source, steps)
        .into_iter()
        .skip(from)
        .map(|value| {
            assert!(value.is_defined(), "{value:?}");
            value.bits.to_u32().unwrap().into()
        })
        .collect()
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// A fresh directory for files a test reads.
fn scratch(name: &str) -> std::path::PathBuf {
    let directory = env::temp_dir().join(format!("wire-memory-{}-{name}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    directory
}

#[test]
fn sync_reads_arrive_a_cycle_later() {
    let source = program("mem m: [u<8>; 4] = [10, 20, 30, 40]; y = m.read(ra);");
    let ram = run(&source, &[[0, 0, 0, 2], [0, 0, 0, 3], [0, 0, 0, 0]]);
    assert_eq!(ram, [Value::poison(8), defined(30), defined(40)]);
}

#[test]
fn async_reads_are_combinational() {
    let source = program("#[read(async)] mem m: [u<8>; 4] = [10, 20, 30, 40]; y = m.read(ra);");
    assert_eq!(
        run_defined(&source, &[[0, 0, 0, 2], [0, 0, 0, 3]], 0),
        [30, 40]
    );

    let design = lower_source(&source).unwrap();
    assert!(
        design.top().needs.is_empty(),
        "a memory with only async reads and no writes has no clock"
    );
}

#[test]
fn read_during_write_follows_the_policy() {
    // Write 99 to word 1 while reading it, then read it again.
    let steps = [[1, 1, 99, 1], [0, 0, 0, 1], [0, 0, 0, 1]];
    let old = program("mem m: [u<8>; 4] = [10, 20, 30, 40]; m.write(wa, wd); y = m.read(ra);");
    assert_eq!(run_defined(&old, &steps, 1), [20, 99]);

    let new = program(
        "#[read_during_write(new)] mem m: [u<8>; 4] = [10, 20, 30, 40];
        m.write(wa, wd); y = m.read(ra);",
    );
    assert_eq!(run_defined(&new, &steps, 1), [99, 99]);

    let ports = lower_source(&new).unwrap();
    let kinds: Vec<ReadKind> = ports
        .top()
        .nodes
        .iter()
        .filter_map(|node| match node.kind {
            NodeKind::MemRead { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, [ReadKind::Sync(ReadDuringWrite::New)]);
}

#[test]
fn module_level_writes_happen_every_cycle() {
    let source = program("#[read(async)] mem m: [u<8>; 4]; m.write(wa, wd); y = m.read(ra);");
    let values = run(&source, &[[0, 2, 7, 2], [0, 3, 8, 2], [0, 0, 0, 3]]);
    assert_eq!(values, [Value::poison(8), defined(7), defined(8)]);
}

#[test]
fn comb_writes_happen_on_the_paths_that_run_them() {
    let source = program(
        "#[read(async)] mem m: [u<8>; 4] = [0, 0, 0, 0];
        comb {
            if we {
                if wd > 100 { m.write(wa, 100); } else { m.write(wa, wd); }
            }
        }
        y = m.read(ra);",
    );
    let steps = [
        [1, 1, 5, 1],
        [0, 1, 9, 1],
        [1, 2, 200, 1],
        [0, 0, 0, 2],
        [0, 0, 0, 2],
    ];
    assert_eq!(run_defined(&source, &steps, 0), [0, 5, 5, 100, 100]);
}

#[test]
fn match_arms_and_loop_iterations_are_ports() {
    let arms = program(
        "#[read(async)] mem m: [u<8>; 4] = [0, 0, 0, 0];
        comb {
            match wa {
                0 => { m.write(0, wd); }
                1 => {}
                _ => { m.write(3, wd); }
            }
        }
        y = m.read(ra);",
    );
    let steps = [[0, 0, 4, 0], [0, 1, 5, 0], [0, 2, 6, 3], [0, 0, 0, 3]];
    assert_eq!(run_defined(&arms, &steps, 0), [0, 4, 0, 6]);

    let iterations = program(
        "#[read(async)] mem m: [u<8>; 4] = [0, 0, 0, 0];
        comb { for i in 0..4 { if wa == i { m.write(i, wd +% i); } } }
        y = m.read(ra);",
    );
    let design = lower_source(&iterations).unwrap();
    assert_eq!(design.top().memories[0].writes.len(), 4);
    let steps = [[0, 2, 10, 0], [0, 0, 0, 2]];
    assert_eq!(run_defined(&iterations, &steps, 0), [0, 12]);
}

#[test]
fn write_conflicts_poison_the_word() {
    let source = program(
        "#[read(async)] mem m: [u<8>; 4] = [1, 2, 3, 4];
        m.write(wa, wd);
        comb { if we { m.write(0, 9); } }
        y = m.read(ra);",
    );
    let steps = [[1, 0, 5, 0], [0, 0, 0, 0], [0, 1, 6, 1], [0, 0, 7, 1]];
    let values = run(&source, &steps);
    assert_eq!(
        values,
        [defined(1), Value::poison(8), defined(2), defined(6)]
    );
}

/// What stops `source` within three edges with the inputs `[we, wa, wd, ra]`
/// held, and the text its span covers.
fn observation(source: &str, [we, wa, wd, ra]: [u64; 4]) -> Option<(Observation, &str)> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    for (name, value, width) in [("we", we, 1), ("wa", wa, 2), ("wd", wd, 8), ("ra", ra, 2)] {
        simulator.set(name, Bits::from_u64(value, width)).unwrap();
    }
    let domain = design.top().clocked_domains()[0];
    for _ in 0..3 {
        if let Err(SimError::PoisonObserved { what, span, .. }) = simulator.step(domain) {
            return Some((what, &source[span.start as usize..span.end as usize]));
        }
    }
    None
}

#[test]
fn poison_at_memory_ports_is_observed() {
    // `r` holds poison: it has no reset value and is never written.
    let address = program(
        "reg r: u<2>; r.next = r; #[read(async)] mem m: [u<8>; 4] = [1, 2, 3, 4];
        comb { if we { m.write(r, wd); } }
        y = m.read(ra);",
    );
    assert_eq!(observation(&address, [0, 0, 0, 2]), None);
    assert_eq!(
        observation(&address, [1, 0, 0, 2]),
        Some((Observation::WriteAddress, "m.write(r, wd)"))
    );

    // The enable's poison comes from the condition the write runs under.
    let enable = program(
        "reg r: bool; r.next = r; #[read(async)] mem m: [u<8>; 4] = [1, 2, 3, 4];
        comb { if r { m.write(wa, wd); } }
        y = m.read(ra);",
    );
    assert_eq!(
        observation(&enable, [0, 0, 0, 2]),
        Some((Observation::WriteEnable, "m.write(wa, wd)"))
    );

    // A read address is not observed. Its poison is, where a write uses it.
    for kind in ["sync", "async"] {
        let read = program(&format!(
            "reg r: u<2>; r.next = r; #[read({kind})] mem m: [u<8>; 4] = [1, 2, 3, 4];
            y = m.read(r);"
        ));
        assert_eq!(observation(&read, [0, 0, 0, 0]), None, "{kind}");
    }

    let used = program(
        "reg r: u<2>; r.next = r; #[read(async)] mem m: [u<2>; 4] = [1, 2, 3, 0];
        mem n: [u<8>; 4] = [1, 2, 3, 4];
        comb { if we { n.write(m.read(r), wd); } }
        y = n.read(ra);",
    );
    assert_eq!(observation(&used, [0, 0, 0, 0]), None);
    assert_eq!(
        observation(&used, [1, 0, 0, 0]),
        Some((Observation::WriteAddress, "n.write(m.read(r), wd)"))
    );
}

#[test]
fn a_sync_read_of_a_poisoned_address_is_poison_until_a_defined_one_is_sampled() {
    // `r` is poison at the first edge and holds `ra` from then on.
    let source =
        program("reg r: u<2>; r.next = ra; mem m: [u<8>; 4] = [1, 2, 3, 4]; y = m.read(r);");
    let values = run(&source, &[[0, 0, 0, 2]; 4]);
    assert_eq!(
        values,
        [Value::poison(8), Value::poison(8), defined(3), defined(3)]
    );

    // With a defined address at the first edge, only the first cycle is poison.
    let source = program("mem m: [u<8>; 4] = [1, 2, 3, 4]; y = m.read(ra);");
    let values = run(&source, &[[0, 0, 0, 2]; 3]);
    assert_eq!(values, [Value::poison(8), defined(3), defined(3)]);
}

/// `source` in domain `D`, whose reset `rst` is asserted for one edge with
/// the inputs `[we, wa, wd, ra]`: `y` afterwards for each of `reads`.
fn after_reset(body: &str, [we, wa, wd, ra]: [u64; 4], reads: &[u64]) -> Vec<Value> {
    let source = format!(
        "domain D {{ clock: clk, reset: rst sync high }}
        module M(we: in bool, wa: in u<2>, wd: in u<8>, ra: in u<2>) -> (y: out u<8>) @D {{ {body} }}"
    );
    let design = lower_source(&source).unwrap();
    let mut simulator = Simulator::new(&design);
    for (name, value, width) in [("we", we, 1), ("wa", wa, 2), ("wd", wd, 8), ("ra", ra, 2)] {
        simulator.set(name, Bits::from_u64(value, width)).unwrap();
    }
    simulator
        .reset(design.top().clocked_domains()[0], 1)
        .unwrap();
    reads
        .iter()
        .map(|&address| {
            simulator.set("ra", Bits::from_u64(address, 2)).unwrap();
            simulator.peek("y").unwrap()
        })
        .collect()
}

#[test]
fn poisoned_ports_in_reset_poison_what_they_may_write() {
    let address = "reg r: u<2>; r.next = r; #[read(async)] mem m: [u<8>; 4] = [1, 2, 3, 4];
        comb { if we { m.write(r, wd); } }
        y = m.read(ra);";
    assert_eq!(
        after_reset(address, [0, 0, 0, 0], &[1, 2]),
        [defined(2), defined(3)]
    );
    assert_eq!(
        after_reset(address, [1, 0, 0, 0], &[1, 2]),
        [Value::poison(8), Value::poison(8)]
    );

    let enable = "reg r: bool; r.next = r; #[read(async)] mem m: [u<8>; 4] = [1, 2, 3, 4];
        comb { if r { m.write(wa, wd); } }
        y = m.read(ra);";
    assert_eq!(
        after_reset(enable, [0, 1, 0, 0], &[1, 2]),
        [Value::poison(8), defined(3)]
    );

    let read = "reg r: u<2>; r.next = r; mem m: [u<8>; 4] = [1, 2, 3, 4]; y = m.read(r);";
    assert_eq!(after_reset(read, [0, 0, 0, 0], &[0]), [Value::poison(8)]);
}

#[test]
fn words_without_contents_start_as_poison() {
    let source = program("#[read(async)] mem m: [u<8>; 4]; y = m.read(ra);");
    assert_eq!(run(&source, &[[0, 0, 0, 1]]), [Value::poison(8)]);
}

#[test]
fn contents_come_from_constants() {
    let constant = "const TABLE: [u<8>; 4] = [5, 6, 7, 8];
        module M(ra: in u<2>) -> (y: out u<8>) { #[read(async)] mem m: [u<8>; 4] = TABLE; y = m.read(ra); }";
    assert_eq!(simulate(constant, &[3]), [8]);

    let computed = "module M(ra: in u<2>) -> (y: out u<8>) {
        #[read(async)] mem m: [u<8>; 4] = [1; 4] ++ [];
        y = m.read(ra);
    }";
    assert_eq!(simulate(computed, &[2]), [1]);

    let structs = "struct P { hi: u<4>, lo: u<4> }
        module M(ra: in u<2>) -> (y: out u<8>) {
            #[read(async)] mem m: [P; 2] = [P { hi: 1, lo: 2 }, P { hi: 3, lo: 4 }];
            y = m.read(1).bits();
        }";
    assert_eq!(simulate(structs, &[0]), [0x34]);

    let short = "module M() -> (y: out u<8>) { #[read(async)] mem m: [u<8>; 4] = [1, 2, 3]; y = m.read(0); }";
    assert!(matches!(
        lower_error(short),
        ElabErrorKind::TypeMismatch { .. }
    ));
}

#[test]
fn contents_ignore_init_unknown_and_reset() {
    let source = "domain Cold { clock: clk, reset: rst sync high, init: unknown }
        module M(we: in bool, a: in u<2>) -> (y: out u<8>) @Cold {
            mem m: [u<8>; 4] = [10, 20, 30, 40];
            comb { if we { m.write(a, 99); } }
            y = m.read(a);
        }";
    let design = lower_source(source).unwrap();
    let cold = design.top().clocked_domains()[0];
    let mut simulator = Simulator::new(&design);
    simulator.set("a", Bits::from_u64(1, 2)).unwrap();
    assert_eq!(simulator.peek("y").unwrap(), Value::poison(8));

    simulator.step(cold).unwrap();
    assert_eq!(simulator.peek("y").unwrap(), defined(20));

    simulator.set("we", Bits::from_bool(true)).unwrap();
    simulator.step(cold).unwrap();
    simulator.set("we", Bits::from_bool(false)).unwrap();
    simulator.reset(cold, 2).unwrap();
    assert_eq!(
        simulator.peek("y").unwrap(),
        defined(99),
        "reset changes neither the word nor the sync read"
    );
}

#[test]
fn init_files_hold_one_word_per_line() {
    let directory = scratch("words");
    fs::write(
        directory.join("words.hex"),
        "// header\n1f\n\n  a_0  // ten times sixteen\nFF\n",
    )
    .unwrap();
    let source = "module M(ra: in u<2>) -> (y: out u<8>) {
        #[read(async), init_file(\"words.hex\")] mem m: [u<8>; 4];
        y = m.read(ra);
    }";
    let design = compile_in(SourceId::new(0), source, &directory).unwrap();
    let memory = &design.top().memories[0];
    let words: Vec<u32> = memory
        .init
        .iter()
        .map(|word| word.to_u32().unwrap())
        .collect();
    assert_eq!(words, [0x1f, 0xa0, 0xff], "the last word stays poison");

    let mut simulator = Simulator::new(&design);
    simulator.set("ra", Bits::from_u64(3, 2)).unwrap();
    assert_eq!(simulator.peek("y").unwrap(), Value::poison(8));

    // An absolute path ignores the directory.
    let absolute = directory.join("words.hex");
    let source = format!(
        "module M() -> (y: out u<8>) {{
            #[read(async), init_file(\"{}\")] mem m: [u<8>; 4];
            y = m.read(1);
        }}",
        absolute.display()
    );
    let design = compile_in(SourceId::new(0), &source, Path::new("elsewhere")).unwrap();
    assert_eq!(design.top().memories[0].init.len(), 3);
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn init_file_errors() {
    let directory = scratch("errors");
    fs::write(directory.join("bad.hex"), "12\nxyz\n").unwrap();
    fs::write(directory.join("long.hex"), "1\n2\n3\n").unwrap();
    fs::write(directory.join("wide.hex"), "1\n100\n").unwrap();

    let error = |file: &str, contents: &str| {
        let source = format!(
            "module M() -> (y: out u<8>) {{
                #[read(async), init_file({file})] mem m: [u<8>; 2]{contents};
                y = m.read(0);
            }}"
        );
        match compile_in(SourceId::new(0), &source, &directory).map_err(first_error) {
            Err(CompileError::Elab(error)) => {
                let text = source[error.span.start as usize..error.span.end as usize].to_owned();
                (error.kind, text)
            }
            other => panic!("{file} should fail: {other:?}"),
        }
    };

    let (kind, text) = error("\"missing.hex\"", "");
    assert!(
        matches!(
            kind,
            ElabErrorKind::InvalidInitFile(ref problem) if matches!(**problem, InitFileProblem::Unreadable { .. })
        ),
        "{kind:?}"
    );
    assert_eq!(text, "init_file(\"missing.hex\")");

    assert_eq!(
        error("\"bad.hex\"", "").0,
        ElabErrorKind::InvalidInitFile(Box::new(InitFileProblem::Malformed {
            path: "bad.hex".to_owned(),
            line: 2
        }))
    );
    assert_eq!(
        error("\"long.hex\"", "").0,
        ElabErrorKind::InvalidInitFile(Box::new(InitFileProblem::TooManyWords {
            path: "long.hex".to_owned(),
            depth: 2
        }))
    );
    assert_eq!(
        error("\"wide.hex\"", "").0,
        ElabErrorKind::ValueOutOfRange { ty: Ty::U(8) }
    );
    assert_eq!(
        error("\"long.hex\"", " = [1, 2]"),
        (
            ElabErrorKind::InvalidInitFile(Box::new(InitFileProblem::Twice)),
            "init_file(\"long.hex\")".to_owned()
        )
    );
    assert!(matches!(
        error("3", "").0,
        ElabErrorKind::ComptimeTypeMismatch(_)
    ));
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn addresses_follow_the_index_rules() {
    let index = "module M(i: in Index<5>, d: in u<4>) -> (y: out u<4>) {
        #[read(async)] mem m: [u<4>; 5]; m.write(i, d); y = m.read(4);
    }";
    let design = lower_source(index).unwrap();
    let address = design.top().memories[0].writes[0].address;
    assert_eq!(design.top().node(address).width, 3);

    let narrow = "module M(a: in u<2>) -> (y: out u<4>) { #[read(async)] mem m: [u<4>; 5] = [1, 2, 3, 4, 5]; y = m.read(a); }";
    assert_eq!(simulate(narrow, &[3]), [4]);

    let wide = "module M(a: in u<3>) -> (y: out u<4>) { mem m: [u<4>; 5]; y = m.read(a); }";
    assert_eq!(error_text(wide), "a");
    assert!(matches!(
        lower_error(wide),
        ElabErrorKind::InvalidIndexType { width: 5, .. }
    ));

    let outside = "module M() -> (y: out u<4>) { mem m: [u<4>; 5]; y = m.read(5); }";
    assert_eq!(error_text(outside), "5");
    assert!(matches!(
        lower_error(outside),
        ElabErrorKind::IndexOutOfRange { index: 5, .. }
    ));

    let single =
        "module M(d: in u<4>) -> (y: out u<4>) { mem m: [u<4>; 1]; m.write(0, d); y = m.read(0); }";
    let design = lower_source(single).unwrap();
    assert_eq!(design.top().memories[0].address_width(), 1);
}

#[test]
fn memories_in_generate_loops_are_separate() {
    let source = "module M(a: in u<2>) -> (y: out u<8>) {
        for k in 0..2 {
            #[read(async)] mem m: [u<4>; 4] = [k, k + 1, k + 2, k + 3];
            let v = m.read(a);
        }
        y = 0;
    }";
    let design = lower_source(source).unwrap();
    let memories = &design.top().memories;
    assert_eq!(memories.len(), 2);
    let iterations: Vec<&[BigInt]> = memories.iter().map(|m| m.iteration.as_slice()).collect();
    assert_eq!(iterations, [[BigInt::from(0)], [BigInt::from(1)]]);
}

#[test]
fn memories_in_instances_are_flattened() {
    let source = "module Rom(a: in u<2>) -> (y: out u<8>) {
            #[read(async)] mem m: [u<8>; 4] = [3, 5, 7, 9];
            y = m.read(a);
        }
        #[top]
        module Top(a: in u<2>) -> (y: out u<8>, z: out u<8>) {
            y = Rom(a);
            z = Rom(a: 0);
        }";
    assert_eq!(simulate(source, &[2]), [7, 3]);
}

#[test]
fn memories_are_not_values() {
    let read = program("mem m: [u<8>; 4]; y = m;");
    assert_eq!(
        lower_error(&read),
        ElabErrorKind::NotAValue {
            name: Symbol::from("m"),
            what: Valueless::Memory
        }
    );
    assert_eq!(error_text(&read), "m");

    let indexed = program("mem m: [u<8>; 4]; y = m[0];");
    assert!(matches!(
        lower_error(&indexed),
        ElabErrorKind::NotAValue { .. }
    ));

    let write = program("mem m: [u<8>; 4]; y = m.write(0, 1);");
    assert_eq!(
        lower_error(&write),
        ElabErrorKind::NotAValue {
            name: Symbol::from("m"),
            what: Valueless::Write
        }
    );
    assert_eq!(error_text(&write), "m.write(0, 1)");

    let assigned = program("mem m: [u<8>; 4]; m = wd; y = 0;");
    assert_eq!(
        lower_error(&assigned),
        ElabErrorKind::NotAssignable(Symbol::from("m"))
    );

    let value_block = program("mem m: [u<8>; 4]; y = { m.write(0, 1); 3 };");
    assert_eq!(
        lower_error(&value_block),
        ElabErrorKind::NotInValueBlock("write a memory")
    );
    assert_eq!(error_text(&value_block), "m.write(0, 1)");
}

#[test]
fn hardware_statements_stay_where_they_run() {
    for (body, what, text) in [
        (
            "y = { reg r: u<8>; 3 };",
            "declare a register",
            "reg r: u<8>;",
        ),
        (
            "y = { mem m: [u<8>; 4]; 3 };",
            "declare a memory",
            "mem m: [u<8>; 4];",
        ),
        ("y = { comb { } 3 };", "contain a `comb` block", "comb { }"),
    ] {
        let source = program(body);
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::NotInValueBlock(what),
            "{body}"
        );
        assert_eq!(error_text(&source), text);
    }

    for (body, what, text) in [
        (
            "comb { reg r: u<8>; y = 0; }",
            "declare a register",
            "reg r: u<8>;",
        ),
        (
            "comb { mem m: [u<8>; 4]; y = 0; }",
            "declare a memory",
            "mem m: [u<8>; 4];",
        ),
        (
            "comb { comb { } y = 0; }",
            "contain a `comb` block",
            "comb { }",
        ),
        ("comb { y <> wd; }", "connect with `<>`", "y <> wd;"),
    ] {
        let source = program(body);
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::NotInComb(what),
            "{body}"
        );
        assert_eq!(error_text(&source), text);
    }
}

#[test]
fn reads_may_be_statements() {
    for body in [
        "mem m: [u<8>; 4] = [1, 2, 3, 4]; m.read(ra); y = 7;",
        "mem m: [u<8>; 4] = [1, 2, 3, 4]; comb { if we { m.read(ra); } } y = 7;",
        "mem m: [u<8>; 4] = [1, 2, 3, 4]; y = { m.read(ra); 7 };",
    ] {
        let design = lower_source(&program(body)).unwrap();
        let reads = design.top().nodes.iter();
        let reads = reads.filter(|node| matches!(node.kind, NodeKind::MemRead { .. }));
        assert_eq!(reads.count(), 1, "{body}");
        assert_eq!(run_defined(&program(body), &[[0, 0, 0, 1]], 0), [7]);
    }
}

#[test]
fn attribute_arguments_are_checked() {
    for (attributes, name, expected) in [
        ("#[read]", "read", "`sync` or `async`"),
        ("#[read(sync, async)]", "read", "`sync` or `async`"),
        ("#[read(1)]", "read", "`sync` or `async`"),
        (
            "#[read_during_write()]",
            "read_during_write",
            "`old` or `new`",
        ),
        ("#[init_file]", "init_file", "one path, a `str`"),
        (
            "#[init_file(\"a.hex\", \"b.hex\")]",
            "init_file",
            "one path, a `str`",
        ),
    ] {
        let source = program(&format!("{attributes} mem m: [u<8>; 4]; y = 0;"));
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::InvalidAttributeArguments {
                name: Symbol::from(name),
                expected
            },
            "{attributes}"
        );
        assert_eq!(error_text(&source), &attributes[2..attributes.len() - 1]);
    }

    let encoding = "#[encoding] enum E { A, B } module M() -> (y: out bool) { y = E::A == E::B; }";
    let error = lower_source(encoding).unwrap_err();
    assert_eq!(
        error.kind,
        ElabErrorKind::InvalidAttributeArguments {
            name: Symbol::from("encoding"),
            expected: "`one_hot` or `gray`"
        }
    );
    assert_eq!(error.message, "`#[encoding]` takes `one_hot` or `gray`");
}

#[test]
fn memory_declarations_are_checked() {
    let scalar = program("mem m: u<8>; y = 0;");
    assert_eq!(
        lower_error(&scalar),
        ElabErrorKind::InvalidMemoryType {
            ty: Ty::U(8),
            masked: false
        }
    );
    assert_eq!(error_text(&scalar), "u<8>");

    let twice = program("mem m: [u<8>; 4]; mem m: [u<8>; 2]; y = 0;");
    assert_eq!(
        lower_error(&twice),
        ElabErrorKind::DuplicateName(Symbol::from("m"))
    );

    let kind = program("#[read(later)] mem m: [u<8>; 4]; y = 0;");
    assert_eq!(
        lower_error(&kind),
        ElabErrorKind::UnknownName(Symbol::from("later"))
    );

    let repeated = program("#[read(sync), read(async)] mem m: [u<8>; 4]; y = 0;");
    assert_eq!(
        lower_error(&repeated),
        ElabErrorKind::DuplicateName(Symbol::from("read"))
    );
    assert_eq!(error_text(&repeated), "read(async)");

    let policy = program("#[read(async), read_during_write(new)] mem m: [u<8>; 4]; y = 0;");
    assert_eq!(
        lower_error(&policy),
        ElabErrorKind::UnknownName(Symbol::from("read_during_write"))
    );

    let elsewhere = program("#[read(sync)] reg r: u<8>; r.next = r; y = r;");
    assert_eq!(
        lower_error(&elsewhere),
        ElabErrorKind::UnknownName(Symbol::from("read"))
    );

    let in_function = "fn f() -> u<8> { mem m: [u<8>; 4]; 0 }
        module M() -> (y: out u<8>) { y = f(); }";
    assert_eq!(
        lower_error(in_function),
        ElabErrorKind::NotInFunction("declare a memory")
    );
}

#[test]
fn memory_calls_are_checked() {
    let other = program("y = wd.read(0);");
    assert_eq!(
        lower_error(&other),
        ElabErrorKind::UnknownName(Symbol::from("read"))
    );
    assert_eq!(error_text(&other), "read");

    let unknown = program("y = q.read(0);");
    assert_eq!(
        lower_error(&unknown),
        ElabErrorKind::UnknownName(Symbol::from("q"))
    );

    let count = program("mem m: [u<8>; 4]; m.write(0); y = 0;");
    assert_eq!(
        lower_error(&count),
        ElabErrorKind::ArgumentCount {
            callee: Symbol::from("write"),
            expected: 2,
            found: 1
        }
    );

    let data = program("mem m: [u<8>; 4]; m.write(0, we); y = 0;");
    assert_eq!(
        lower_error(&data),
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(8),
            actual: Ty::Bool
        }
    );
    assert_eq!(error_text(&data), "we");

    let named = program("mem m: [u<8>; 4]; y = m.read(address: 0);");
    assert_eq!(
        lower_error(&named),
        ElabErrorKind::UnknownName(Symbol::from("address"))
    );
}

#[test]
fn ports_are_in_the_memorys_domain() {
    let domains = "domain Fast { clock: fclk, reset: none }";
    let read = format!(
        "{domains}
        module M(a: in u<2> @Fast) -> (y: out u<8>) {{ mem m: [u<8>; 4] = [1, 2, 3, 4]; y = m.read(a); }}"
    );
    assert!(matches!(
        lower_error(&read),
        ElabErrorKind::DomainMismatch(_)
    ));
    assert_eq!(error_text(&read), "m.read(a)");

    let write = format!(
        "{domains}
        #[crossing]
        module M(a: in u<2>, d: in u<8> @Fast) -> (y: out u<8>) {{
            mem m: [u<8>; 4]; m.write(a, d); y = m.read(a);
        }}"
    );
    assert!(matches!(
        lower_error(&write),
        ElabErrorKind::DomainMismatch(_)
    ));
    assert_eq!(error_text(&write), "m.write(a, d)");

    let placed = format!(
        "{domains}
        module M(a: in u<2> @Fast) -> (y: out u<8> @Fast) {{ mem m: [u<8>; 4] @Fast = [1, 2, 3, 4]; y = m.read(a); }}"
    );
    let design = lower_source(&placed).unwrap();
    assert_eq!(
        design.top().clocked_domains(),
        [design.top().memories[0].domain]
    );
    assert!(design.top().reset_domains().is_empty());
}

/// A module whose memory `ram` has type `ty` and contents `init`, written at
/// `wa` when `we` holds and read at `ra` into `y`.
fn deep(ty: &str, init: &str) -> String {
    format!(
        "module M(we: in bool, wa: in u<14>, wd: in u<8>, ra: in u<14>) -> (y: out u<8>) {{
            #[read(async)]
            mem ram: {ty}{init};
            comb {{ if we {{ ram.write(wa, wd); }} }}
            y = ram.read(ra);
        }}"
    )
}

/// `y` after a step with each of `steps`, inputs `[we, wa, wd, ra]`.
fn run_deep(source: &str, steps: &[[u64; 4]]) -> Vec<u64> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains()[0];
    steps
        .iter()
        .map(|&[we, wa, wd, ra]| {
            simulator.set("we", Bits::from_u64(we, 1)).unwrap();
            simulator.set("wa", Bits::from_u64(wa, 14)).unwrap();
            simulator.set("wd", Bits::from_u64(wd, 8)).unwrap();
            simulator.set("ra", Bits::from_u64(ra, 14)).unwrap();
            simulator.step(domain).unwrap();
            simulator.peek("y").unwrap().bits.to_u32().unwrap().into()
        })
        .collect()
}

#[test]
fn a_memory_may_hold_more_bits_than_a_type() {
    let source = deep("[u<8>; 16384]", " = [7; 16384]");
    let steps = [[1, 16383, 0xab, 16383], [0, 0, 0, 100], [0, 0, 0, 16383]];
    assert_eq!(run_deep(&source, &steps), [0xab, 7, 0xab]);

    // A comptime array gives each word.
    let words: Vec<String> = (0..16384).map(|word| (word % 251).to_string()).collect();
    let source = format!(
        "const WORDS = [{}];\n{}",
        words.join(", "),
        deep("[u<8>; 16384]", " = WORDS")
    );
    let steps = [[0, 0, 0, 16383], [0, 0, 0, 251], [0, 0, 0, 300]];
    assert_eq!(run_deep(&source, &steps), [16383 % 251, 0, 49]);
}

#[test]
fn the_largest_memories_lower() {
    for (word, depth, address) in [
        ("u<64>", 1 << 24, 24),
        ("u<65536>", 16384, 14),
        ("bool", 1 << 24, 24),
    ] {
        let source = format!(
            "module M(a: in u<{address}>) -> (y: out {word}) {{
                mem ram: [{word}; {depth}];
                y = ram.read(a);
            }}"
        );
        lower_source(&source).unwrap_or_else(|error| panic!("{word}: {}", error.message));
    }
    // Contents of a million words lower in linear time.
    let source = format!(
        "module M(a: in u<20>) -> (y: out u<8>) {{
            #[read(async)]
            mem ram: [u<8>; {n}] = [5; {n}];
            y = ram.read(a);
        }}",
        n = 1 << 20
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(design.top().memories[0].init.len(), 1 << 20);
}

#[test]
fn a_memory_holds_at_most_2_to_the_24_words_and_2_to_the_30_bits() {
    for (ty, words, width, message) in [
        (
            "[u<8>; 16777217]",
            BigInt::from(16_777_217),
            8,
            "memory `ram` holds 16777217 words, more than 16777216",
        ),
        (
            "[u<65536>; 16385]",
            BigInt::from(16385),
            65536,
            "memory `ram` holds 1073807360 bits, more than 1073741824",
        ),
        (
            "[u<8>; 1 << 40]",
            BigInt::from(1u64 << 40),
            8,
            "memory `ram` holds 1099511627776 words, more than 16777216",
        ),
    ] {
        let source = deep(ty, "");
        let error = lower_source(&source).unwrap_err();
        let limit = Limit::Memory(Box::new(MemorySize {
            memory: Symbol::from("ram"),
            words,
            width,
        }));
        assert_eq!(error.kind, ElabErrorKind::ElaborationLimit(limit), "{ty}");
        assert_eq!(error_text(&source), ty);
        assert_eq!(error.message, message);
    }

    let empty = deep("[u<8>; 0]", "");
    assert_eq!(lower_error(&empty), ElabErrorKind::EmptyArray);
    assert_eq!(error_text(&empty), "[u<8>; 0]");
}

#[test]
fn a_memory_type_through_an_alias_is_a_type() {
    let source = "type Bytes = [u<8>; 8192];
        module M(a: in u<13>) -> (y: out u<8>) {
            mem ram: Bytes;
            y = ram.read(a);
        }";
    lower_source(source).unwrap();

    let source = format!("type Bytes = [u<8>; 16384];\n{}", deep("Bytes", ""));
    let error = lower_source(&source).unwrap_err();
    assert_eq!(
        error.kind,
        ElabErrorKind::InvalidWidth(Box::new(TypeWidth {
            ty: Symbol::from("[u<8>; 16384]"),
            width: BigInt::from(131_072),
        }))
    );
    assert_eq!(error_text(&source), "[u<8>; 16384]");
    assert_eq!(
        error.message,
        "`[u<8>; 16384]` is 131072 bits wide; a hardware type is at most 65536 bits wide"
    );
}

#[test]
fn memories_of_at_most_32_words_are_traced_unless_trace_says_otherwise() {
    let traced = |declaration: &str| {
        let body = format!("{declaration} y = 0;");
        let source = format!("const DEEP: uint = 64; {}", program(&body));
        let design = lower_source(&source).unwrap();
        design.top().memories[0].traced
    };
    assert!(traced("mem m: [u<8>; 32];"));
    assert!(!traced("mem m: [u<8>; 33];"));
    assert!(traced("#[trace] mem m: [u<8>; 33];"));
    assert!(traced("#[trace(true)] mem m: [u<8>; 33];"));
    assert!(!traced("#[trace(false)] mem m: [u<8>; 4];"));
    assert!(traced("#[trace(DEEP <= 64)] mem m: [u<8>; DEEP];"));
}

#[test]
fn trace_takes_one_comptime_bool() {
    let invalid = ElabErrorKind::InvalidAttributeArguments {
        name: Symbol::from("trace"),
        expected: "one `bool`",
    };
    for (attribute, text) in [
        ("#[trace(true, false)]", "trace(true, false)"),
        ("#[trace(on = true)]", "trace(on = true)"),
    ] {
        let source = program(&format!("{attribute} mem m: [u<8>; 4]; y = 0;"));
        assert_eq!(lower_error(&source), invalid, "{attribute}");
        assert_eq!(error_text(&source), text);
    }

    let integer = program("#[trace(1)] mem m: [u<8>; 4]; y = 0;");
    assert_eq!(lower_error(&integer), ElabErrorKind::IntegerAsBool);
    assert_eq!(error_text(&integer), "1");

    let string = program("#[trace(\"yes\")] mem m: [u<8>; 4]; y = 0;");
    assert!(matches!(
        lower_error(&string),
        ElabErrorKind::ComptimeTypeMismatch(_)
    ));
    assert_eq!(error_text(&string), "\"yes\"");

    let hardware = program("#[trace(we)] mem m: [u<8>; 4]; y = 0;");
    assert_eq!(
        lower_error(&hardware),
        ElabErrorKind::NotComptime(Symbol::from("`we`"))
    );
    assert_eq!(error_text(&hardware), "we");

    let twice = program("#[trace, trace(false)] mem m: [u<8>; 4]; y = 0;");
    assert_eq!(
        lower_error(&twice),
        ElabErrorKind::DuplicateName(Symbol::from("trace"))
    );
    assert_eq!(error_text(&twice), "trace(false)");

    let elsewhere = program("#[trace] reg r: u<8>; r.next = r; y = r;");
    assert_eq!(
        lower_error(&elsewhere),
        ElabErrorKind::UnknownName(Symbol::from("trace"))
    );
}
