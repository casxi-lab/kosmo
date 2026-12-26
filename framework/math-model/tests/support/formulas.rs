//! Every small formula as a line of text, and as the keys that type it with
//! fractions and superscripts.

use kosmo_math_model::{EditBuffer, Rejected};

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
    formulas(levels, false)
}

/// The same formulas, with the keys that type them in two dimensions as their
/// lines, where `>` is the right arrow key. Each division becomes a fraction,
/// which takes in the brackets of its numerator, and each power a superscript.
/// Both are single operands, and no slot needs brackets.
pub fn keys_of_formulas(levels: usize) -> Vec<Typed> {
    formulas(levels, true)
}

/// A line in which `keys` were typed, with `>` for the right arrow key.
pub fn typed(keys: &str) -> Result<EditBuffer, Rejected> {
    let mut line = EditBuffer::new();
    for key in keys.chars() {
        match key {
            '>' => line.move_right(),
            key => line.type_char(key)?,
        }
    }
    Ok(line)
}

fn formulas(levels: usize, with_templates: bool) -> Vec<Typed> {
    let leaf = |line: &str, means: &str| Typed {
        line: line.to_owned(),
        means: means.to_owned(),
        binds: Binds::One,
    };
    let mut all = vec![leaf("1", "2"), leaf("x", "x")];
    if levels == 1 {
        return all;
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
    let operands = formulas(levels - 1, with_templates);
    all.extend(operands.iter().map(|operand| Typed {
        line: format!("-{}", operand.beside(Binds::Negation)),
        means: format!("(neg {})", operand.means),
        binds: Binds::Negation,
    }));
    for (sign, binds, left_needs, right_needs) in signs {
        all.extend(operands.iter().flat_map(|left| {
            operands.iter().map(move |right| {
                let (line, binds) = match sign {
                    "/" if with_templates => {
                        (format!("({})/{}>", left.line, right.line), Binds::One)
                    }
                    "^" if with_templates => {
                        let base = left.beside(Binds::One);
                        (format!("{base}^{}>", right.line), Binds::One)
                    }
                    _ => (
                        left.beside(left_needs) + sign + &right.beside(right_needs),
                        binds,
                    ),
                };
                Typed {
                    line,
                    means: format!("({sign} {} {})", left.means, right.means),
                    binds,
                }
            })
        }));
    }
    all
}
