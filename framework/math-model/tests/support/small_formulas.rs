//! Every formula of a bounded size: the two leaves `x` and `2`, a unary minus
//! and the five binary operations, nested up to three deep.

/// The number of these formulas: two leaves, each formula of the depth below
/// with a unary minus, and each pair of those with one of five operations.
pub const FORMULAS: usize = 2 + 24 + 5 * 24 * 24;

/// How tightly the operation of a formula binds, from a sum to a leaf.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Binding {
    Sum,
    Product,
    Minus,
    Power,
    Leaf,
}

/// The characters or the keys of a formula, with brackets only where the
/// grammar needs them.
#[derive(Clone, Debug)]
struct Formula {
    text: String,
    binding: Binding,
}

impl Formula {
    /// The text, in brackets when its operation binds less tightly than
    /// `least`.
    fn within(&self, least: Binding) -> String {
        if self.binding < least {
            format!("({})", self.text)
        } else {
            self.text.clone()
        }
    }

    fn negated(&self) -> Formula {
        Formula {
            text: format!("-{}", self.within(Binding::Minus)),
            binding: Binding::Minus,
        }
    }

    fn joined(&self, sign: char, other: &Formula) -> Formula {
        // The least binding of the left and of the right operand: `+`, `-`,
        // `*` and `/` group from the left, `^` from the right, and a unary
        // minus can follow each of them.
        let (binding, left, right) = match sign {
            '+' | '-' => (Binding::Sum, Binding::Sum, Binding::Product),
            '^' => (Binding::Power, Binding::Leaf, Binding::Minus),
            _ => (Binding::Product, Binding::Product, Binding::Minus),
        };
        Formula {
            text: format!("{}{sign}{}", self.within(left), other.within(right)),
            binding,
        }
    }

    /// As [`joined`](Formula::joined), but typed in two dimensions: a fraction
    /// takes in the brackets of its numerator, no slot needs any, and a
    /// template is a single operand.
    fn typed(&self, sign: char, other: &Formula) -> Formula {
        let text = match sign {
            '/' => format!("({})/{}>", self.text, other.text),
            '^' => format!("{}^{}>", self.within(Binding::Leaf), other.text),
            _ => return self.joined(sign, other),
        };
        Formula {
            text,
            binding: Binding::Leaf,
        }
    }
}

/// The texts of the formulas, in which each division and each power is
/// written as characters.
pub fn small_formulas() -> Vec<String> {
    every_formula(Formula::joined)
}

/// The keys that type the formulas in two dimensions, with `>` for the right
/// arrow key: each division becomes a fraction and each power a superscript,
/// and other brackets stand only where they are needed beside these.
pub fn keys_of_small_formulas() -> Vec<String> {
    every_formula(Formula::typed)
}

fn every_formula(join: fn(&Formula, char, &Formula) -> Formula) -> Vec<String> {
    let leaves = ["x", "2"].map(|leaf| Formula {
        text: leaf.to_string(),
        binding: Binding::Leaf,
    });
    let mut formulas = leaves.to_vec();
    for _ in 0..2 {
        let mut deeper = leaves.to_vec();
        deeper.extend(formulas.iter().map(Formula::negated));
        for sign in ['+', '-', '*', '/', '^'] {
            for left in &formulas {
                deeper.extend(formulas.iter().map(|right| join(left, sign, right)));
            }
        }
        formulas = deeper;
    }
    formulas.into_iter().map(|formula| formula.text).collect()
}
