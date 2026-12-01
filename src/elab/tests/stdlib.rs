use super::*;
use crate::elab::error::GenericProblem;

/// The text `source` holds under the span of `source`'s error.
fn error_text(source: &str) -> String {
    let span = lower_source(source).expect_err("source should fail").span;
    source[span.start as usize..span.end as usize].to_owned()
}

#[test]
fn the_prelude_names_std_items_in_every_file() {
    let source = "module T(a: in u<8>) -> (
            d: out u<8>, e: out u<8>, w: out u<clog2(5)>, x: out u<std::math::clog2(17)>, m: out u<{max(2, 4)}>
        ) {
            d = delay::<0>(a);
            e = std::delay::<0>(a);
            w = 7;
            x = 31;
            m = pow2(3) + min(2, 7);
        }";
    assert_eq!(simulate(source, &[9]), [9, 9, 7, 31, 10]);
}

#[test]
fn sys_is_the_std_domain() {
    let source = "use std::Sys as Base;
        module T(a: in bool @Base) -> (y: out bool @Sys) { y = a; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.domains.len(), 1);
    assert_eq!(design.domains[0].name.as_str(), "Sys");

    let import = "use std::Sys;
        module T(a: in bool @Sys) -> (y: out bool) { y = a; }";
    lower_source(import).unwrap();
}

#[test]
fn sys_names_only_std_sys() {
    for (source, text) in [
        (
            "domain Sys { clock: c } module T(a: in bool) -> (y: out bool) { y = a; }",
            "Sys",
        ),
        (
            "use std::delay as Sys; module T(a: in bool) -> (y: out bool) { y = a; }",
            "Sys",
        ),
        (
            "fn Sys() -> u<2> { 1 } module T(a: in bool) -> (y: out bool) { y = a; }",
            "Sys",
        ),
    ] {
        let error = lower_source(source).unwrap_err();
        assert_eq!(
            error.kind,
            ElabErrorKind::DuplicateName(Symbol::from("Sys"))
        );
        assert_eq!(error_text(source), text);
        assert_eq!(error.labels[0].1, "`Sys` is the default domain `std::Sys`");
    }
}

#[test]
fn items_hide_prelude_names() {
    let source = "fn max(a: u<8>, b: u<8>) -> u<8> { if a < b { a } else { b } }
        module delay(x: in u<8>) -> (y: out u<8>) { y = x +% 1; }
        #[top]
        module T(a: in u<8>, b: in u<8>) -> (m: out u<8>, d: out u<8>, s: out u<8>) {
            m = max(a, b);
            d = delay(a);
            s = std::delay::<0>(a);
        }";
    assert_eq!(simulate(source, &[3, 5]), [3, 4, 3]);
}

#[test]
fn std_items_follow_visibility() {
    let private = "module T(a: in u<8>) -> (y: out u<8>) {
            y = std::reduce::tree_part([a, a], add, 0, 2);
        }
        fn add(a: u<8>, b: u<8>) -> u<8> { a +% b }";
    assert_eq!(
        lower_error(private),
        ElabErrorKind::PrivateItem(Symbol::from("tree_part"))
    );
    assert_eq!(error_text(private), "tree_part");

    let unknown = "module T(a: in u<8>) -> (y: out u<8>) { y = std::nope(a); }";
    assert_eq!(
        lower_error(unknown),
        ElabErrorKind::UnknownName(Symbol::from("nope"))
    );
    assert_eq!(error_text(unknown), "nope");
}

#[test]
fn a_std_domain_that_nothing_determines_is_an_error() {
    let source = "module T(a: in u<4>) -> (y: out u<4>) {
            let unused: u<4> = std::test::stimuli([1, 2]);
            y = a;
        }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Uninferred(Symbol::from("D")))
    );
    assert_eq!(error_text(source), "std::test::stimuli");
}

#[test]
fn std_modules_take_generated_names() {
    let source = "module T(a: in u<8>) -> (y: out u<8>) { y = past::<2>(a); }";
    let design = lower_source(source).unwrap();
    let names: Vec<&str> = design
        .modules
        .iter()
        .map(|module| module.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["delay__N_2__T_u8__D_Sys", "past__N_2__T_u8__D_Sys", "T"]
    );
}

#[test]
fn reductions_group_as_documented() {
    let source = "fn mix(a: u<16>, b: u<16>) -> u<16> { a *% 3 +% b }
        module T(a: in u<16>) -> (t: out u<16>, c: out u<16>, one: out u<16>) {
            t = std::reduce::tree([a, 2, 3, 4, 5], mix);
            c = std::reduce::chain([a, 2, 3, 4, 5], mix);
            one = std::reduce::chain([a], mix);
        }";
    assert_eq!(simulate(source, &[1]), [71, 179, 1]);
}

#[test]
fn unbuilt_std_packages_are_not_supported() {
    let source = "module T(a: in bool) -> (y: out bool) { y = std::reset::Synchronizer(a); }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::Unsupported("the standard library package `std::reset`")
    );
    assert_eq!(error_text(source), "reset");

    // Any other name `std` lacks is unknown.
    let unknown = "module T(a: in bool) -> (y: out bool) { y = std::other::X(a); }";
    assert_eq!(
        lower_error(unknown),
        ElabErrorKind::UnknownName(Symbol::from("other"))
    );
}

#[test]
fn the_prelude_is_a_package_of_re_exports() {
    let source = "use std::prelude::delay as later;
        module T(a: in u<8>) -> (y: out u<8>, z: out u<8>) {
            y = later::<0>(a);
            z = std::prelude::delay::<0>(a);
        }";
    assert_eq!(simulate(source, &[4]), [4, 4]);
}

/// The message of `source`'s `StaticAssertFailed`.
fn static_assert(source: &str) -> String {
    let error = lower_source(source).unwrap_err();
    assert!(
        matches!(error.kind, ElabErrorKind::StaticAssertFailed { .. }),
        "{error:?}"
    );
    error.to_string()
}

#[test]
fn a_fifo_holds_at_least_one_word() {
    let source = "module T(a: in std::stream::Stream<u<8>>) -> (y: out std::stream::Stream<u<8>>) {
            y <> std::stream::Fifo::<_, 0>(a);
        }";
    assert!(static_assert(source).contains("a `Fifo` holds at least one word"));
}

#[test]
fn an_async_fifo_holds_a_power_of_two_words() {
    for depth in [0, 1, 3, 6] {
        let source = format!(
            "domain F {{ clock: fclk }}
            module T(a: in std::stream::Stream<u<8>>) -> (y: out std::stream::Stream<u<8>> @F) {{
                y <> std::cdc::AsyncFifo::<_, {depth}, Sys, F>(a);
            }}"
        );
        assert!(static_assert(&source).contains("a power of two words, at least 2"));
    }
}

#[test]
fn an_interface_port_resolves_in_its_module_s_file() {
    // `Stream` is not in this file's scope, only in that of `Fifo`.
    let source = "module Src() -> (out: std::stream::Stream<u<8>>) {
            out.valid = true;
            out.data = 5;
        }
        #[top]
        module T() -> (valid: out bool, data: out u<8>) {
            let fifo = std::stream::Fifo::<_, 2>(Src());
            fifo.dst.ready = true;
            valid = fifo.dst.valid;
            data = fifo.dst.data;
        }";
    lower_source(source).unwrap();
}
