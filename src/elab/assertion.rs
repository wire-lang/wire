//! Assertions, and the settings of test modules.

use crate::ast;
use crate::ir::{self, AssertionKind};
use crate::source::{Span, Spanned};

use super::comptime::{Names, comptime_condition, integer, require};
use super::error::{ElabError, ElabErrorKind, ElabResult, error};
use super::types::Ty;
use super::{Lowerer, invalid_attribute_arguments};

/// How a test module runs: `#[test(cycles = N, reset_cycles = K)]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestSettings {
    /// The edges of the fastest domain to run after reset.
    pub cycles: u64,
    /// The edges of each domain to hold its reset for.
    pub reset_cycles: u64,
}

const TEST_ARGUMENTS: &str = "`cycles = N` with N >= 1, and optionally `reset_cycles = K`";

/// The settings `#[test(...)]` gives, evaluated with `names`.
pub(super) fn test_settings(attribute: &ast::Attribute, names: Names) -> ElabResult<TestSettings> {
    let invalid = || invalid_attribute_arguments(attribute, TEST_ARGUMENTS);
    let Some(arguments) = &attribute.arguments else {
        return Err(invalid());
    };

    let mut cycles = None;
    let mut reset_cycles = None;
    for argument in arguments {
        let Some(name) = &argument.name else {
            return Err(invalid());
        };
        let value = &argument.value;
        let setting = match name.value.as_str() {
            "cycles" => &mut cycles,
            "reset_cycles" => &mut reset_cycles,
            _ => return Err(invalid()),
        };
        if setting.is_some() {
            return Err(invalid());
        }
        let count = integer(require(value, names)?, value)?;
        *setting = Some(u64::try_from(&count).map_err(|_| invalid())?);
    }

    Ok(TestSettings {
        cycles: cycles.filter(|&cycles| cycles >= 1).ok_or_else(invalid)?,
        reset_cycles: reset_cycles.unwrap_or(1),
    })
}

const FORMAL_ARGUMENTS: &str = "`reset_cycles = K`";

/// The reset cycles `#[formal(reset_cycles = K)]` gives, evaluated with `names`.
pub(super) fn formal_reset_cycles(attribute: &ast::Attribute, names: Names) -> ElabResult<u64> {
    let invalid = || invalid_attribute_arguments(attribute, FORMAL_ARGUMENTS);
    let Some([argument]) = attribute.arguments.as_deref() else {
        return Err(invalid());
    };
    if argument
        .name
        .as_ref()
        .is_none_or(|name| name.value.as_str() != "reset_cycles")
    {
        return Err(invalid());
    }
    let value = &argument.value;
    let count = integer(require(value, names)?, value)?;
    u64::try_from(&count).map_err(|_| invalid())
}

pub(super) fn assertion_kind(kind: ast::AssertionKind) -> AssertionKind {
    match kind {
        ast::AssertionKind::Assert => AssertionKind::Assert,
        ast::AssertionKind::Assume => AssertionKind::Assume,
        ast::AssertionKind::Cover => AssertionKind::Cover,
    }
}

/// `StaticAssertFailed` for an `assert` or `assume` whose condition at `span` is false.
pub(super) fn static_failure(
    kind: ast::AssertionKind,
    message: Option<&Spanned<Box<str>>>,
    span: Span,
) -> ElabError {
    let kind = ElabErrorKind::StaticAssertFailed {
        kind: assertion_kind(kind).keyword(),
        message: message.map(|message| message.value.clone()),
    };
    error(kind, span)
}

impl Lowerer<'_, '_> {
    /// `assert`, `assume` or `cover` where the code being lowered runs. A
    /// compile-time `assert` or `assume` is checked now. Anything else is
    /// checked at its domain's edges, in the domain set once domains are unified.
    pub(super) fn lower_assertion(
        &mut self,
        kind: ast::AssertionKind,
        condition: &ast::Expr,
        message: Option<&Spanned<Box<str>>>,
    ) -> ElabResult<()> {
        if kind != ast::AssertionKind::Cover
            && let Some(holds) = comptime_condition(condition, self.names())?
        {
            return match holds {
                true => Ok(()),
                false => Err(static_failure(kind, message, condition.span)),
            };
        }

        let value = self.lower_expr(condition, Some(Ty::Bool))?;
        self.expect_type(value, Ty::Bool, condition.span)?;
        let (condition_node, path) = self.aligned_path(value.node);
        self.assertions.push(ir::Assertion {
            kind: assertion_kind(kind),
            domain: self.domain,
            condition: condition_node,
            message: message.map(|message| message.value.clone()),
            path,
            span: condition.span,
            instances: Vec::new(),
        });
        Ok(())
    }

    /// Sets each assertion's domain: that of its condition or of a node of
    /// its path, else the module default. Node domains must be known.
    pub(super) fn resolve_assertion_domains(&mut self) {
        for assertion in &mut self.assertions {
            let nodes = std::iter::once(assertion.condition)
                .chain(assertion.path.iter().map(|&(node, _)| node));
            let domain = nodes
                .filter_map(|node| self.nodes[node.0 as usize].domain)
                .next();
            assertion.domain = domain.unwrap_or(self.domain);
        }
    }
}
