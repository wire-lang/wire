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
    for (source, text, message) in [
        (
            "module T(a: in bool) -> (y: out bool) { y = std::cdc::Sync2(a); }",
            "cdc",
            "the standard library package `std::cdc`",
        ),
        (
            "use std::fsm::Mealy;\nmodule T(a: in bool) -> (y: out bool) { y = a; }",
            "fsm",
            "the standard library package `std::fsm`",
        ),
        (
            "use std::stream::*;\nmodule T(a: in bool) -> (y: out bool) { y = a; }",
            "stream",
            "the standard library package `std::stream`",
        ),
        (
            "module T(a: in bool) -> (y: out bool) { y = std::reset::Synchronizer(a); }",
            "reset",
            "the standard library package `std::reset`",
        ),
    ] {
        assert_eq!(lower_error(source), ElabErrorKind::Unsupported(message));
        assert_eq!(error_text(source), text);
    }

    // Any other name `std` lacks is unknown.
    let unknown = "module T(a: in bool) -> (y: out bool) { y = std::other::X(a); }";
    assert_eq!(
        lower_error(unknown),
        ElabErrorKind::UnknownName(Symbol::from("other"))
    );
}
