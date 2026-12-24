//! Every small formula as a line of text.

/// How tightly the parts of a row hold together, the loosest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Binds {
    Sum,
    Product,
    Negation,
    Power,
    /// One node or one pair.
    One,
}

/// The most levels of the formulas that are gone through one by one.
pub const LEVELS: usize = 3;

/// How many there are with at most [`LEVELS`] levels: 2 leaves, 24 operands of
/// a minus sign, and 24 times 24 pairs for each of the 5 operations.
pub const FORMULAS: usize = 2_906;

/// A line of text with what it means: `(+ x 2)` for `x+1`, since 2 stands for
/// every number.
pub struct Typed {
    pub line: String,
    pub means: String,
    pub binds: Binds,
}

impl Typed {
    /// The line beside something that binds as `least` does, in brackets
    /// where it would be read differently.
    fn beside(&self, least: Binds) -> String {
        if self.binds < least {
            format!("({})", self.line)
        } else {
            self.line.clone()
        }
    }
}

/// The formulas of at most `levels` levels, where 1 and x have one level, a
/// minus sign adds one to its operand and an operation one to the deeper of
/// its two operands.
pub fn typed_formulas(levels: usize) -> Vec<Typed> {
    let leaf = |line: &str, means: &str| Typed {
        line: line.to_owned(),
        means: means.to_owned(),
        binds: Binds::One,
    };
    let mut formulas = vec![leaf("1", "2"), leaf("x", "x")];
    if levels == 1 {
        return formulas;
    }
    // Each sign with how it binds and what its operands need. A minus sign
    // binds looser than `^` and tighter than `*`, and `^` groups to the right.
    let signs = [
        ("+", Binds::Sum, Binds::Sum, Binds::Product),
        ("-", Binds::Sum, Binds::Sum, Binds::Product),
        ("*", Binds::Product, Binds::Product, Binds::Negation),
        ("/", Binds::Product, Binds::Product, Binds::Negation),
        ("^", Binds::Power, Binds::One, Binds::Negation),
    ];
    let operands = typed_formulas(levels - 1);
    formulas.extend(operands.iter().map(|operand| Typed {
        line: format!("-{}", operand.beside(Binds::Negation)),
        means: format!("(neg {})", operand.means),
        binds: Binds::Negation,
    }));
    for (sign, binds, left_needs, right_needs) in signs {
        formulas.extend(operands.iter().flat_map(|left| {
            operands.iter().map(move |right| Typed {
                line: left.beside(left_needs) + sign + &right.beside(right_needs),
                means: format!("({sign} {} {})", left.means, right.means),
                binds,
            })
        }));
    }
    formulas
}
