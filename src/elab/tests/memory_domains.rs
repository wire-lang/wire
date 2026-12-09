use super::*;
use crate::elab::error::DomainClash;
use crate::ir::{ReadDuringWrite, ReadKind};
use crate::sim::{Simulator, Value};

const RD: &str = "domain Rd { clock: rclk, period_ps: 15_000 }";

/// A module with a memory `m` in `Sys` written at `wa`, `ra` an address in
/// `Rd`, `attributes` on the memory and `body` after it.
fn program(crossing: bool, attributes: &str, body: &str) -> String {
    let crossing = if crossing { "#[crossing]" } else { "" };
    format!(
        "{RD} {crossing}
        module M(we: in bool, wa: in u<2>, wd: in u<8>, ra: in u<2> @Rd, sa: in u<2>)
            -> (y: out u<8> @Rd) {{
            {attributes}
            mem m: [u<8>; 4];
            comb {{ if we {{ m.write(wa, wd); }} }}
            {body}
        }}"
    )
}

/// The text under the span of the error lowering `source` gives.
fn error_text(source: &str) -> String {
    let span = lower_source(source).expect_err("source should fail").span;
    source[span.start as usize..span.end as usize].to_owned()
}

fn domain(design: &Design, name: &str) -> DomainId {
    let index = design
        .domains
        .iter()
        .position(|domain| domain.name.as_str() == name);
    DomainId(index.expect("a domain of that name") as u32)
}

/// The read node of the top module.
fn read(design: &Design) -> &Node {
    let reads = design.top().nodes.iter();
    let mut reads = reads.filter(|node| matches!(node.kind, NodeKind::MemRead { .. }));
    reads.next().expect("a read")
}

#[test]
fn a_sync_read_is_in_its_addresses_domain() {
    let design = lower_source(&program(true, "", "y = m.read(ra);")).unwrap();
    let rd = domain(&design, "Rd");
    assert_eq!(read(&design).domain, Some(rd));
    assert_eq!(design.top().clocked_domains(), [SYS, rd]);
}

#[test]
fn an_async_read_is_a_value_of_its_addresses_domain() {
    let design = lower_source(&program(true, "#[read(async)]", "y = m.read(ra);")).unwrap();
    let rd = domain(&design, "Rd");
    assert_eq!(read(&design).domain, Some(rd));
    // An async read samples nothing, so it puts no domain in use.
    assert_eq!(design.top().clocked_domains(), [SYS]);
}

#[test]
fn a_read_in_another_domain_has_no_read_during_write() {
    let source = program(true, "#[read_during_write(new)]", "y = m.read(ra);");
    let design = lower_source(&source).unwrap();
    assert!(matches!(
        read(&design).kind,
        NodeKind::MemRead {
            kind: ReadKind::Sync(ReadDuringWrite::Old),
            ..
        }
    ));

    let same = program(
        true,
        "#[read_during_write(new)]",
        "reg r: u<8> @Rd = 0; r.next = 0; y = r; let x = m.read(sa);",
    );
    let design = lower_source(&same).unwrap();
    assert!(matches!(
        read(&design).kind,
        NodeKind::MemRead {
            kind: ReadKind::Sync(ReadDuringWrite::New),
            ..
        }
    ));
}

#[test]
fn a_read_with_a_constant_address_is_in_the_memorys_domain() {
    let source = program(true, "", "y = m.read(1);");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch(DomainClash::Driver { .. })
    ));
    assert_eq!(error_text(&source), "y");
}

#[test]
fn only_crossing_modules_read_from_another_domain() {
    let source = program(false, "", "y = m.read(ra);");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch(DomainClash::Driver { .. })
    ));
    assert_eq!(error_text(&source), "m.read(ra)");
}

#[test]
fn a_read_in_another_domain_is_not_in_the_memorys() {
    let source = program(
        true,
        "#[read(async)]",
        "reg r: u<8> = 0; r.next = m.read(ra) +% wd; y = 0;",
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch(DomainClash::Operands(..))
    ));
    assert_eq!(error_text(&source), "m.read(ra)");
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.labels[0].1, "the address is in domain `Rd`");
    assert_eq!(error.labels[1].1, "the read is used in domain `Sys` here");
}

#[test]
fn writes_stay_in_the_memorys_domain() {
    let rd = "module M(we: in bool, wa: in u<2>, wd: in u<8> @Rd) -> (y: out u<8>) {
        mem m: [u<8>; 4];
        comb { if we { m.write(wa, wd); } }
        y = m.read(wa);
    }";
    let source = format!("{RD} #[crossing] {rd}");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch(DomainClash::Driver { .. })
    ));
    assert_eq!(error_text(&source), "m.write(wa, wd)");

    let enable = format!(
        "{RD} #[crossing] {}",
        rd.replace("wd: in u<8> @Rd", "wd: in u<8>")
            .replace("we: in bool", "we: in bool @Rd")
    );
    assert!(matches!(
        lower_error(&enable),
        ElabErrorKind::DomainMismatch(DomainClash::Driver { .. })
    ));
}

#[test]
fn a_rom_read_from_another_domain_uses_only_that_domain() {
    let source = format!(
        "{RD} #[crossing]
        module M(ra: in u<2> @Rd) -> (y: out u<8> @Rd) {{
            mem m: [u<8>; 4] = [1, 2, 3, 4];
            y = m.read(ra);
        }}"
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(design.top().clocked_domains(), [domain(&design, "Rd")]);
}

/// A crossing module with two memories of two-element words in `Sys`, both
/// written at `wa` with `mask`. `s` is a sync read of one at `ra`, an
/// address in `Rd`, and `a` a register in `Rd` loading an async read of
/// the other there.
const RACE: &str = "domain Rd { clock: rclk, period_ps: 15_000 }
#[crossing]
module M(we: in bool, wa: in u<2>, wd: in [u<4>; 2], mask: in [bool; 2], ra: in u<2> @Rd)
    -> (s: out [u<4>; 2] @Rd, a: out [u<4>; 2] @Rd) {
    mem m: [[u<4>; 2]; 4] = [[1, 1], [2, 2], [3, 3], [4, 4]];
    #[read(async)]
    mem n: [[u<4>; 2]; 4] = [[1, 1], [2, 2], [3, 3], [4, 4]];
    comb {
        if we {
            m.write(wa, wd, mask);
            n.write(wa, wd, mask);
        }
    }
    s = m.read(ra);
    reg r: [u<4>; 2] @Rd = [0, 0];
    r.next = n.read(ra);
    a = r;
}";

fn value(bits: u64, poison: u64) -> Value {
    Value {
        bits: Bits::from_u64(bits, 8),
        poison: Bits::from_u64(poison, 8),
    }
}

#[test]
fn a_read_racing_a_write_reads_the_written_bits_as_poison() {
    let design = lower_source(RACE).unwrap();
    let rd = domain(&design, "Rd");
    let mut simulator = Simulator::new(&design);
    simulator.set("we", Bits::from_u64(1, 1)).unwrap();
    simulator.set("wa", Bits::from_u64(1, 2)).unwrap();
    simulator.set("wd", Bits::from_u64(0x99, 8)).unwrap();
    simulator.set("mask", Bits::from_u64(0b01, 2)).unwrap();
    simulator.set("ra", Bits::from_u64(1, 2)).unwrap();

    // Both domains have an edge at 0 ps, where element 0 of word 1 is written.
    simulator.step(rd).unwrap();
    assert_eq!(simulator.peek("s").unwrap(), value(0x20, 0x0f));
    assert_eq!(simulator.peek("a").unwrap(), value(0x20, 0x0f));

    // At 15 000 ps only `Rd` has an edge: the word written at 10 000 ps.
    simulator.step(rd).unwrap();
    assert_eq!(simulator.peek("s").unwrap(), value(0x29, 0));
    assert_eq!(simulator.peek("a").unwrap(), value(0x29, 0));

    // At 30 000 ps both have an edge again. Word 2 is not written then.
    simulator.set("ra", Bits::from_u64(2, 2)).unwrap();
    simulator.step(rd).unwrap();
    assert_eq!(simulator.peek("s").unwrap(), value(0x33, 0));
    assert_eq!(simulator.peek("a").unwrap(), value(0x33, 0));
}

#[test]
fn a_read_in_another_domain_samples_at_its_own_edges() {
    let design = lower_source(RACE).unwrap();
    let (sys, rd) = (SYS, domain(&design, "Rd"));
    let mut simulator = Simulator::new(&design);
    simulator.set("we", Bits::from_u64(0, 1)).unwrap();
    simulator.set("wa", Bits::from_u64(0, 2)).unwrap();
    simulator.set("wd", Bits::from_u64(0, 8)).unwrap();
    simulator.set("mask", Bits::from_u64(0, 2)).unwrap();
    simulator.set("ra", Bits::from_u64(3, 2)).unwrap();
    simulator.step(rd).unwrap();
    assert_eq!(simulator.peek("s").unwrap(), value(0x44, 0));

    // A `Sys` edge alone at 10 000 ps does not sample the new address.
    simulator.set("ra", Bits::from_u64(0, 2)).unwrap();
    simulator.step(sys).unwrap();
    assert_eq!(simulator.peek("s").unwrap(), value(0x44, 0));
    simulator.step(rd).unwrap();
    assert_eq!(simulator.peek("s").unwrap(), value(0x11, 0));
}

#[test]
fn a_read_whose_address_depends_on_it_is_in_the_addresses_domain() {
    let source = |address: &str| {
        format!(
            "{RD} #[crossing]
            module M(we: in bool, wa: in u<2>, wd: in u<2>, k: in u<2> @Rd) -> (y: out u<2>) {{
                mem m: [u<2>; 4] = [1, 2, 3, 0];
                comb {{ if we {{ m.write(wa, wd); }} }}
                let r: u<2>;
                r = m.read({address});
                y = 0;
            }}"
        )
    };
    // Every node of the loop is in the memory's domain, the address too.
    let design = lower_source(&source("r +% 1")).unwrap();
    let nodes = &design.top().nodes;
    let address = nodes
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Binary(..)));
    assert_eq!(address.expect("the address").domain, Some(SYS));
    assert_eq!(read(&design).domain, Some(SYS));

    let design = lower_source(&source("r +% k")).unwrap();
    assert_eq!(read(&design).domain, Some(domain(&design, "Rd")));
}
