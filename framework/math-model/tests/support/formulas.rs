//! Every small formula as a line of text, and as the keys that type it with
//! templates.

use kosmo_math_model::{EditBuffer, Rejected, TemplateKind};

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

/// How many there are when a square root and an absolute value count too, which
/// have one operand, and an nth root and a piecewise value with the condition
/// `x>0`, which have two: 2 leaves, 36 operands for each of the 3 signs and
/// functions of one, and 36 times 36 pairs for each of the 7 of two.
pub const FORMULAS_WITH_FUNCTIONS: usize = 9_182;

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
    formulas(levels, Notation::Line)
}

/// The formulas of at most `levels` levels in which a square root, an nth root,
/// an absolute value and a piecewise value add a level to the deepest of their
/// operands too, as lines of text.
pub fn formulas_with_functions(levels: usize) -> Vec<Typed> {
    formulas(levels, Notation::LineWithFunctions)
}

/// The same formulas, with the keys that type them in two dimensions as their
/// lines: see [`typed`]. Each division becomes a fraction, which takes in the
/// brackets of its numerator, each power a superscript and each function its
/// template. All of them are single operands, and no slot needs brackets.
pub fn keys_of_formulas(levels: usize) -> Vec<Typed> {
    formulas(levels, Notation::Keys)
}

/// A line in which `keys` were typed, with `←` and `→` for the arrow keys, and
/// `S`, `N`, `A` and `P` for what inserts a square root, an nth root, an
/// absolute value and a piecewise value.
pub fn typed(keys: &str) -> Result<EditBuffer, Rejected> {
    let mut line = EditBuffer::new();
    for key in keys.chars() {
        match key {
            '←' => line.move_left(),
            '→' => line.move_right(),
            'S' => line.insert_template(TemplateKind::SquareRoot)?,
            'N' => line.insert_template(TemplateKind::NthRoot)?,
            'A' => line.insert_template(TemplateKind::Absolute)?,
            'P' => line.insert_template(TemplateKind::Piecewise)?,
            key => line.type_char(key)?,
        }
    }
    Ok(line)
}

/// How a formula is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Notation {
    /// As a line of text, without functions.
    Line,
    LineWithFunctions,
    /// As the keys that type it with templates.
    Keys,
}

fn formulas(levels: usize, notation: Notation) -> Vec<Typed> {
    let with_templates = notation == Notation::Keys;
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
    let operands = formulas(levels - 1, notation);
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
                        (format!("({})/{}→", left.line, right.line), Binds::One)
                    }
                    "^" if with_templates => {
                        let base = left.beside(Binds::One);
                        (format!("{base}^{}→", right.line), Binds::One)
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
    if notation == Notation::Line {
        return all;
    }
    let function = |line: String, means: String| Typed {
        line,
        means,
        binds: Binds::One,
    };
    for (name, key) in [("sqrt", 'S'), ("abs", 'A')] {
        all.extend(operands.iter().map(|Typed { line, means, .. }| {
            let written = if with_templates {
                format!("{key}{line}→")
            } else {
                format!("{name}({line})")
            };
            function(written, format!("({name} {means})"))
        }));
    }
    for one in &operands {
        all.extend(operands.iter().flat_map(|two| {
            // The cursor starts in the radicand, which the degree is before,
            // and in the condition, which the first value is before.
            let (root, cases) = if with_templates {
                (
                    format!("N←{}→{}→", two.line, one.line),
                    format!("P←{}→x>0→{}→", one.line, two.line),
                )
            } else {
                (
                    format!("rootn({}, {})", one.line, two.line),
                    format!("piecewise(x>0, {}, {})", one.line, two.line),
                )
            };
            let (first, second) = (&one.means, &two.means);
            [
                function(root, format!("(rootn {first} {second})")),
                function(cases, format!("(piecewise (> x 2) {first} {second})")),
            ]
        }));
    }
    all
}
