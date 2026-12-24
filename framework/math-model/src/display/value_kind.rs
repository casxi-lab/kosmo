//! The kinds of value that kalyx 0.2.0 writes.

use crate::Start;

/// The kind of an exact value, as kalyx 0.2.0 names it. It says how the
/// display text of the value is written and whether the text can be read
/// back.
///
/// ```
/// use kosmo_math_model::display::ValueKind;
///
/// let kind = ValueKind::from_name("function-value");
/// assert_eq!(kind, Some(ValueKind::FunctionValue));
/// assert_eq!(ValueKind::FunctionValue.start_symbol(), Some("input"));
///
/// // `(-1 + x)*(1 + x)` also happens to be an expression, but a
/// // factorization is not read back: the text would lose what it is.
/// assert_eq!(ValueKind::Factorization.start_symbol(), None);
/// ```
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueKind {
    /// An expression, the only kind that a `value` line holds. All others
    /// are in `answer` lines.
    Term,
    /// The quotient and the remainder of two polynomials.
    Divrem,
    /// The greatest common divisor of two polynomials with its cofactors.
    Gcdex,
    /// A polynomial as a product of powers without common roots.
    Squarefree,
    /// The real roots of a polynomial with their multiplicities.
    Roots,
    /// The number of real roots.
    RootCount,
    /// An expression with functions, with the condition under which it
    /// equals the input.
    FunctionValue,
    /// A polynomial as a product of irreducible factors.
    Factorization,
    /// A quotient of polynomials as a sum of simple ones.
    PartialFractions,
    /// A quotient of polynomials.
    RationalFunction,
    /// The answer to a question, with its evidence.
    Query,
    /// A ring of polynomials in several variables.
    MultivariateRing,
    /// A polynomial in several variables.
    MultivariatePolynomial,
    /// The quotients and the remainder of a division by several polynomials.
    MultivariateDivision,
    /// A factorization in several variables.
    MultivariateFactorization,
    /// A power series up to an order.
    Series,
    /// A real algebraic number.
    RealAlgebraic,
    /// A complex algebraic number.
    ComplexAlgebraic,
    /// The complex roots of a polynomial with their multiplicities.
    ComplexRoots,
    /// A set of real numbers.
    RealSet,
    /// The solutions of a relation.
    Relation,
    /// A number field.
    NumberField,
    /// An element of a number field.
    FieldElement,
}

impl ValueKind {
    /// Every kind, in the order in which kalyx lists them.
    pub const ALL: [ValueKind; 23] = [
        ValueKind::Term,
        ValueKind::Divrem,
        ValueKind::Gcdex,
        ValueKind::Squarefree,
        ValueKind::Roots,
        ValueKind::RootCount,
        ValueKind::FunctionValue,
        ValueKind::Factorization,
        ValueKind::PartialFractions,
        ValueKind::RationalFunction,
        ValueKind::Query,
        ValueKind::MultivariateRing,
        ValueKind::MultivariatePolynomial,
        ValueKind::MultivariateDivision,
        ValueKind::MultivariateFactorization,
        ValueKind::Series,
        ValueKind::RealAlgebraic,
        ValueKind::ComplexAlgebraic,
        ValueKind::ComplexRoots,
        ValueKind::RealSet,
        ValueKind::Relation,
        ValueKind::NumberField,
        ValueKind::FieldElement,
    ];

    /// The name of the kind, as an output line of kalyx writes it.
    pub const fn name(self) -> &'static str {
        match self {
            ValueKind::Term => "term",
            ValueKind::Divrem => "divrem",
            ValueKind::Gcdex => "gcdex",
            ValueKind::Squarefree => "squarefree",
            ValueKind::Roots => "roots",
            ValueKind::RootCount => "root-count",
            ValueKind::FunctionValue => "function-value",
            ValueKind::Factorization => "factorization",
            ValueKind::PartialFractions => "partial-fractions",
            ValueKind::RationalFunction => "rational-function",
            ValueKind::Query => "query",
            ValueKind::MultivariateRing => "multivariate-ring",
            ValueKind::MultivariatePolynomial => "multivariate-polynomial",
            ValueKind::MultivariateDivision => "multivariate-division",
            ValueKind::MultivariateFactorization => "multivariate-factorization",
            ValueKind::Series => "series",
            ValueKind::RealAlgebraic => "real-algebraic",
            ValueKind::ComplexAlgebraic => "complex-algebraic",
            ValueKind::ComplexRoots => "complex-roots",
            ValueKind::RealSet => "real-set",
            ValueKind::Relation => "relation",
            ValueKind::NumberField => "number-field",
            ValueKind::FieldElement => "field-element",
        }
    }

    /// The kind with the name `name`.
    pub fn from_name(name: &str) -> Option<ValueKind> {
        ValueKind::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The start symbol from which the display text of a value of this kind
    /// is read back as the same value, or `None` for a kind whose text is
    /// only shown and copied. The text of such a kind may happen to be an
    /// expression; the kind decides, not the text.
    pub const fn start(self) -> Option<Start> {
        match self {
            ValueKind::Term
            | ValueKind::FunctionValue
            | ValueKind::RealAlgebraic
            | ValueKind::ComplexAlgebraic => Some(Start::Input),
            ValueKind::RealSet => Some(Start::RealSet),
            ValueKind::NumberField => Some(Start::NumberField),
            ValueKind::FieldElement => Some(Start::FieldElement),
            _ => None,
        }
    }

    /// The name of the start symbol [`start`](ValueKind::start) in the
    /// grammar of kalyx.
    pub const fn start_symbol(self) -> Option<&'static str> {
        match self.start() {
            Some(Start::Input) => Some("input"),
            Some(Start::RealSet) => Some("set_input"),
            Some(Start::NumberField) => Some("field_input"),
            Some(Start::FieldElement) => Some("element_input"),
            _ => None,
        }
    }

    /// Whether the display text of a value of this kind can go into a line
    /// of input: it is read back as an expression.
    pub fn is_input(self) -> bool {
        self.start() == Some(Start::Input)
    }
}
