//! `#[verilog]`: Verilog attributes that the output prints on what they
//! are written on.

use std::collections::HashMap;

use crate::ast::{self, ExprKind};
use crate::ir::{Attribute, Param};
use crate::source::Span;

use super::comptime::Names;
use super::error::{ElabErrorKind, ElabResult, VerilogAttributeProblem, error};
use super::extern_module::{find, param_value};
use super::{duplicate, invalid_attribute_arguments};

/// What `#[verilog]` takes.
const VERILOG_ARGUMENTS: &str = "Verilog attributes, each `name` or `name = value`, where the \
     value is an integer, a `bool`, a string or a constant of a `u`, `s` or `bool` type";

/// Attribute names a synthesis tool reads as other hardware than the
/// netlist, in lowercase: they drop a module's body, make it a library
/// cell or the top, give a register a power-on value, make it
/// combinational, replace a value with a free one, or promise what the
/// netlist does not keep.
const REJECTED: [&str; 16] = [
    "blackbox",
    "whitebox",
    "lib_whitebox",
    "black_box",
    "abc9_box",
    "abc9_flop",
    "abc9_lut",
    "top",
    "init",
    "nosync",
    "anyconst",
    "anyseq",
    "allconst",
    "allseq",
    "no_rw_check",
    "onehot",
];

/// The attributes the `#[verilog]` among `attributes` gives, in the order
/// written, or none without one. Values are evaluated with `names`.
pub(super) fn read(attributes: &[ast::Attribute], names: Names) -> ElabResult<Vec<Attribute>> {
    let Some(attribute) = find(attributes, "verilog") else {
        return Ok(Vec::new());
    };
    let invalid = || invalid_attribute_arguments(attribute, VERILOG_ARGUMENTS);
    let arguments = match attribute.arguments.as_deref() {
        Some(arguments) if !arguments.is_empty() => arguments,
        _ => return Err(invalid()),
    };

    let mut read = Vec::new();
    let mut seen: HashMap<String, Span> = HashMap::new();
    for argument in arguments {
        let (name, value) = match &argument.name {
            Some(name) => (name, Some(&argument.value)),
            None => match &argument.value.kind {
                ExprKind::Path(path) => (path.as_single().ok_or_else(invalid)?, None),
                _ => return Err(invalid()),
            },
        };
        check_name(name)?;
        let folded = name.value.as_str().to_ascii_lowercase();
        if let Some(first) = seen.insert(folded, name.span) {
            return Err(duplicate(&name.value, first, name.span));
        }
        let value = match value {
            Some(expr) => Some(check_value(
                param_value(expr, names).ok_or_else(invalid)??,
                expr,
            )?),
            None => None,
        };
        read.push(Attribute {
            name: name.value.clone(),
            value,
        });
    }
    Ok(read)
}

/// Rejects a string `value` of `expr` that contains `no_rw_check`, which a
/// memory style such as `ram_style` takes as that attribute.
fn check_value(value: Param, expr: &ast::Expr) -> ElabResult<Param> {
    match &value {
        Param::Str(text) if text.to_ascii_lowercase().contains("no_rw_check") => Err(error(
            ElabErrorKind::RejectedVerilogAttribute(VerilogAttributeProblem::RejectedValue),
            expr.span,
        )),
        _ => Ok(value),
    }
}

/// Rejects a name that is a Verilog keyword, or one in `REJECTED`.
fn check_name(name: &ast::Ident) -> ElabResult<()> {
    let text = name.value.as_str();
    let problem = if crate::verilog::is_keyword(text) {
        VerilogAttributeProblem::Keyword(name.value.clone())
    } else if REJECTED.contains(&text.to_ascii_lowercase().as_str()) {
        VerilogAttributeProblem::Rejected(name.value.clone())
    } else {
        return Ok(());
    };
    Err(error(
        ElabErrorKind::RejectedVerilogAttribute(problem),
        name.span,
    ))
}
