//! Values of every kind, each with the request for which kalyx 0.2.0 computes
//! it.

use kalyx::command::serialize;
use kalyx::{Request, execute};

use super::{Checked, context, wide};

/// A request of kalyx 0.2.0 by its operation, variable, input and operands,
/// with the kind and the display text of its value.
pub type Computed = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);

/// Two values of each kind that is read back, and one of each other kind.
pub const VALUES: [Computed; 30] = [
    ("term", "simplify", "", "2/6 - 1", &[], "-2/3"),
    (
        "term",
        "simplify",
        "",
        "piecewise(x > 0, x + y, 1)",
        &[],
        "piecewise(x > 0, x + y, 1)",
    ),
    (
        "function-value",
        "fexpr",
        "",
        "log(x) + tan(y)",
        &[],
        "log(x) + tan(y)",
    ),
    (
        "function-value",
        "f-diff",
        "x",
        "tan(x)",
        &[],
        "cos(x)^(-2)",
    ),
    (
        "real-algebraic",
        "alg",
        "",
        "-root(x^2 - 2, 1)",
        &[],
        "root(-2 + x^2, 0)",
    ),
    (
        "real-algebraic",
        "norm2",
        "",
        "croot(-2 + x^3, 1)",
        &[],
        "root(-4 + x^3, 0)",
    ),
    (
        "complex-algebraic",
        "complex",
        "",
        "1 + 2*i",
        &[],
        "croot(5 - 2*x + x^2, 1)",
    ),
    (
        "complex-algebraic",
        "conjugate",
        "",
        "croot(-2 + x^3, 1)",
        &[],
        "croot(-2 + x^3, 0)",
    ),
    (
        "real-set",
        "interval",
        "",
        "Ico(-1/2, root(x^2 - 2, 1))",
        &[],
        "Ico(-1/2, root(-2 + x^2, 1))",
    ),
    (
        "real-set",
        "set-complement",
        "",
        "union(Icc(0, 1), Ioi(root(x^2 - 5, 1)))",
        &[],
        "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))",
    ),
    (
        "number-field",
        "number-field",
        "x",
        "x^2 + 1",
        &[("embedding", "i")],
        "field(1 + x^2, 1)",
    ),
    (
        "number-field",
        "number-field",
        "x",
        "x^3 - 2",
        &[("embedding", "root(x^3 - 2, 0)")],
        "field(-2 + x^3, 2)",
    ),
    (
        "field-element",
        "field-element",
        "",
        "a^-1",
        &[("field", "field(x^2 + 1, 1)")],
        "field_element(field(1 + x^2, 1), -a)",
    ),
    (
        "field-element",
        "field-element",
        "",
        "(a^2 + a + 1)^-1",
        &[("field", "field(x^3 - 2, 2)")],
        "field_element(field(-2 + x^3, 2), -1 + a)",
    ),
    (
        "squarefree",
        "squarefree",
        "x",
        "(2*x + 1)^2*(3*x - 2)^3",
        &[],
        "108*(1/2 + x)^2*(-2/3 + x)^3",
    ),
    (
        "roots",
        "roots",
        "x",
        "x^3 - 2*x",
        &[],
        "root(-2 + x^2, (-2, -1)); multiplicity: 1; 0; multiplicity: 1; root(-2 + x^2, (1, 2)); multiplicity: 1",
    ),
    (
        "root-count",
        "count-roots",
        "x",
        "x^3 - x^2",
        &[],
        "distinct: 2; with multiplicity: 3",
    ),
    (
        "factorization",
        "factor",
        "t",
        "t^4 - 1",
        &[],
        "(-1 + t)*(1 + t)*(1 + t^2)",
    ),
    (
        "partial-fractions",
        "apart",
        "x",
        "(x + 1)/(x - 1)",
        &[],
        "polynomial: 1; terms: (2)/(-1 + x)^1",
    ),
    (
        "rational-function",
        "rat-diff",
        "x",
        "1/(x - 1)",
        &[],
        "(-1)/(1 - 2*x + x^2)",
    ),
    (
        "complex-roots",
        "complex-roots",
        "x",
        "(x^2 + 1)^2",
        &[],
        "croot(1 + x^2, 0); multiplicity: 2; croot(1 + x^2, 1); multiplicity: 2",
    ),
    (
        "relation",
        "ineq",
        "x",
        "and(x > 0, sin(x) > 0)",
        &[],
        "completeness=partial; solutions=union(); domain=reals(); residual=sin(x) > 0",
    ),
    (
        "divrem",
        "divrem",
        "t",
        "t^2",
        &[("divisor", "t + 1")],
        "quotient: -1 + t; remainder: 1",
    ),
    (
        "gcdex",
        "gcdex",
        "x",
        "x^2 - 1",
        &[("right", "x - 1")],
        "left: 0; right: 1; gcd: -1 + x",
    ),
    (
        "query",
        "ask",
        "",
        "-1 - x^2",
        &[("property", "positive"), ("scope", "x: real")],
        "false; evidence: refuted",
    ),
    (
        "multivariate-ring",
        "poly-ring",
        "",
        "",
        &[("variables", "x,y"), ("monomial_order", "grevlex")],
        "Q[x,y]; order: grevlex",
    ),
    (
        "multivariate-polynomial",
        "mpoly",
        "",
        "(x + y)^2",
        &[("variables", "x, y"), ("monomial_order", "lex")],
        "x^2 + 2*x*y + y^2",
    ),
    (
        "multivariate-division",
        "mdiv",
        "",
        "x*y^2 + y^3 + 1",
        &[
            ("variables", "x, y"),
            ("monomial_order", "lex"),
            ("divisor", "x*y - 1"),
            ("divisor", "y^2 - 1"),
        ],
        "quotients: [y; y]; remainder: 2*y + 1",
    ),
    (
        "multivariate-factorization",
        "mfactor",
        "",
        "6*(x + y)^2*(x - y)",
        &[("variables", "x, y"), ("monomial_order", "lex")],
        "ring: Q[x,y]; order: lex; coefficient: 6; factors: (x - y)^1, (x + y)^2",
    ),
    (
        "series",
        "f-series",
        "x",
        "1/sin(x)",
        &[("center", "0"), ("order", "0")],
        "series(x, center: 0, order: 0; coefficients: [-1: 1]; O((x-(0))^0))",
    ),
];

/// The request of `case`.
pub fn request(case: &Computed) -> Request {
    let &(_, operation, variable, input, operands, _) = case;
    operands.iter().fold(
        Request::new(operation, variable, input),
        |request, &(role, text)| request.with_operand(role, text),
    )
}

/// The output line that kalyx 0.2.0 writes for `request`.
pub fn output_of(request: &Request) -> Checked<Vec<u8>> {
    let mut context = context(wide());
    let outcome = execute(request, &mut context);
    Ok(serialize(&outcome, &mut context)?)
}

/// The output line that kalyx 0.2.0 writes for the request of `case`.
pub fn output_line(case: &Computed) -> Checked<Vec<u8>> {
    output_of(&request(case))
}
