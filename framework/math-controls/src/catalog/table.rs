//! The functions, the constants and the operations of kalyx 0.2.0.
//!
//! `tests/catalog.rs` of `kosmo-math-kalyx` compiles this file too and compares
//! the names, the parameters and the operands of each row with the locked kalyx,
//! which `kosmo-math-controls` does not reach. So this file uses no crate and no
//! other module, and it stays at this path. No test can tell whether the domain of
//! a row or the names of the parameters of a function are the right ones.
//!
//! Each row has the name of a domain, and with the key `domain.` and that name
//! `Catalog::functions` of `kosmo-ui` says where the function or the operation
//! is defined. The explanation of a row has the key `function.`, `constant.` or
//! `operation.` and the name of the row.

/// A function, or another head of a call that stands in a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Function {
    /// The name that is typed.
    pub name: &'static str,
    /// The names of its parameters in their order.
    pub parameters: &'static [&'static str],
    /// Whether the last parameter can come again.
    pub repeats: bool,
    /// The name of its domain.
    pub domain: &'static str,
}

/// A name with a fixed value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Constant {
    /// The name that is typed.
    pub name: &'static str,
    /// The name of its domain, which says what kind of number it is.
    pub domain: &'static str,
}

/// How many operands with one role an operation takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// Exactly one.
    One,
    /// One or none.
    Optional,
    /// Any number, also none.
    Any,
    /// One or more.
    Several,
}

/// An operation, which works on a whole line. Its name is not part of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Operation {
    /// The name of the operation.
    pub name: &'static str,
    /// Whether it works in a variable.
    pub variable: bool,
    /// Whether it reads its input.
    pub input: bool,
    /// The roles of its other operands.
    pub operands: &'static [(&'static str, Presence)],
    /// The name of its domain.
    pub domain: &'static str,
    /// What is typed in the terminal to run it, if the terminal can.
    pub terminal: Option<&'static str>,
}

use Presence::{Any, One, Optional, Several};

const fn function(
    name: &'static str,
    parameters: &'static [&'static str],
    domain: &'static str,
) -> Function {
    Function {
        name,
        parameters,
        repeats: false,
        domain,
    }
}

/// An operation that reads only its input.
const fn plain(name: &'static str, domain: &'static str) -> Operation {
    Operation {
        name,
        variable: false,
        input: true,
        operands: &[],
        domain,
        terminal: None,
    }
}

/// An operation that reads its input in a variable.
const fn within(name: &'static str, domain: &'static str) -> Operation {
    Operation {
        variable: true,
        ..plain(name, domain)
    }
}

impl Operation {
    const fn with(self, operands: &'static [(&'static str, Presence)]) -> Operation {
        Operation { operands, ..self }
    }

    const fn typed(self, terminal: &'static str) -> Operation {
        Operation {
            terminal: Some(terminal),
            ..self
        }
    }
}

/// The eleven functions, and then the other heads of calls.
pub const FUNCTIONS: [Function; 16] = [
    function("sin", &["z"], "every_number"),
    function("cos", &["z"], "every_number"),
    function("tan", &["z"], "tangent"),
    function("asin", &["x"], "unit_interval"),
    function("acos", &["x"], "unit_interval"),
    function("atan", &["x"], "real_number"),
    function("exp", &["z"], "every_number"),
    function("log", &["z"], "nonzero_number"),
    function("sqrt", &["z"], "every_number"),
    function("abs", &["z"], "every_number"),
    function("rootn", &["x", "n"], "degree"),
    function("root", &["polynomial", "index"], "root"),
    function("croot", &["polynomial", "index"], "complex_root"),
    function("piecewise", &["condition", "value", "otherwise"], "cases"),
    function(
        "derivative",
        &["expression", "variable", "order"],
        "derivative",
    ),
    Function {
        repeats: true,
        ..function(
            "substitute",
            &["expression", "name = value"],
            "substitution",
        )
    },
];

/// The constants.
pub const CONSTANTS: [Constant; 2] = [
    Constant {
        name: "pi",
        domain: "real_constant",
    },
    Constant {
        name: "i",
        domain: "imaginary_constant",
    },
];

/// The operations, in the order of the index of kalyx.
pub const OPERATIONS: [Operation; 65] = [
    plain("eval", "closed").typed("<expression>"),
    within("expand", "polynomial").typed(":expand <variable> <expression>"),
    within("diff", "polynomial").typed(":diff <variable> <expression>"),
    within("divrem", "divisor").with(&[("divisor", One)]),
    within("gcd", "polynomials").with(&[("right", One)]),
    within("gcdex", "polynomials").with(&[("right", One)]),
    within("resultant", "polynomials").with(&[("right", One)]),
    within("discriminant", "polynomial"),
    within("compose", "polynomials").with(&[("inner", One)]),
    within("squarefree", "polynomial"),
    within("roots", "nonzero_polynomial").typed(":roots <variable> <expression>"),
    within("count-roots", "bounds").with(&[("lower", Optional), ("upper", Optional)]),
    within("refine", "width")
        .with(&[("width", One)])
        .typed(":refine <variable> <expression>; <width>"),
    plain("fexpr", "defined_expression")
        .with(&[("scope", Optional)])
        .typed(":fexpr <expression>"),
    plain("simplify", "expression").typed(":simplify <expression>"),
    within("factor", "polynomial").typed(":factor <variable> <expression>"),
    within("apart", "quotient"),
    plain("f-refine", "assumptions").with(&[("scope", Optional)]),
    plain("ask", "property")
        .with(&[("property", One), ("scope", Optional)])
        .typed(":ask <expression>; <property>"),
    plain("f-ask", "property").with(&[("property", One), ("scope", Optional)]),
    Operation {
        input: false,
        ..plain("poly-ring", "ring")
    }
    .with(&[("variables", One), ("monomial_order", One)]),
    plain("mpoly", "multivariate").with(&[("variables", One), ("monomial_order", One)]),
    plain("mdiv", "multivariate_divisors").with(&[
        ("variables", One),
        ("monomial_order", One),
        ("divisor", Any),
    ]),
    plain("mgcd", "multivariate_pair").with(&[
        ("variables", One),
        ("monomial_order", One),
        ("right", One),
    ]),
    plain("mfactor", "multivariate").with(&[("variables", One), ("monomial_order", One)]),
    plain("mp-at", "multivariate_values").with(&[
        ("variables", One),
        ("monomial_order", One),
        ("value", Any),
    ]),
    plain("msubs", "multivariate_bindings").with(&[
        ("variables", One),
        ("monomial_order", One),
        ("binding", Any),
    ]),
    within("mdiff", "multivariate_variable").with(&[("variables", One), ("monomial_order", One)]),
    within("f-diff", "order").with(&[("scope", Optional), ("order", Optional)]),
    within("rat-diff", "quotient"),
    within("f-series", "series").with(&[("scope", Optional), ("center", One), ("order", One)]),
    plain("alg", "real_algebraic"),
    within("alg-root", "real_index").with(&[("index", One)]),
    plain("radical", "real_degree").with(&[("degree", One)]),
    plain("alg-compare", "real_algebraics").with(&[("right", One)]),
    within("minpoly", "real_algebraic"),
    within("alg-at", "real_point").with(&[("point", One)]),
    plain("f-subs", "substitution").with(&[("scope", Optional), ("binding", Any)]),
    plain("subs", "substitution")
        .with(&[("binding", Several)])
        .typed(":subs <expression>; <name> = <value>"),
    within("at", "rational_point")
        .with(&[("point", One)])
        .typed(":at <variable> <expression>; <value>"),
    plain("complex", "algebraic"),
    within("complex-roots", "nonzero_polynomial"),
    within("complex-root", "complex_index").with(&[("index", One)]),
    plain("conjugate", "algebraic"),
    plain("norm2", "algebraic"),
    plain("principal-root", "algebraic_degree").with(&[("degree", One)]),
    within("complex-minpoly", "algebraic"),
    within("complex-at", "complex_point").with(&[("point", One)]),
    plain("complex-equal", "algebraics").with(&[("right", One)]),
    plain("complex-real", "algebraic"),
    plain("complex-imag", "algebraic"),
    within("ineq", "condition").typed(":ineq <variable> <condition>"),
    plain("interval", "one_interval"),
    plain("set", "set"),
    plain("set-union", "sets").with(&[("right", One)]),
    plain("set-intersect", "sets").with(&[("right", One)]),
    plain("set-difference", "sets").with(&[("right", One)]),
    plain("set-complement", "set"),
    plain("contains", "member").with(&[("point", One)]),
    within("rel-and", "conditions").with(&[("right", One)]),
    within("rel-or", "conditions").with(&[("right", One)]),
    within("rel-not", "condition"),
    within("number-field", "number_field").with(&[("embedding", One)]),
    plain("field-element", "field_element").with(&[("field", One)]),
    plain("field-value", "field_element").with(&[("field", One)]),
];
