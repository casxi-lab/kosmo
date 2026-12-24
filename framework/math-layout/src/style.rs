//! The style of a node, and how nodes nest.

use kosmo_math_model::presentation::NodeKind;

/// The deepest script level, whose size deeper scripts keep.
const LAST_LEVEL: u8 = 2;

/// How the parts of a node are sized and placed. A child gets its style from
/// its parent alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Style {
    /// Whether fractions and gaps are the small ones of formulas in a line,
    /// not those of a formula that stands alone.
    pub(crate) compact: bool,
    /// Whether superscripts are raised less.
    pub(crate) cramped: bool,
    /// The script level, which gives the size.
    pub(crate) level: u8,
}

impl Style {
    /// The style of a whole formula.
    pub(crate) const FORMULA: Style = Style {
        compact: false,
        cramped: false,
        level: 0,
    };

    /// The style of the child `slot`, counted in the order of
    /// [`NodeKind::children`], of a node of `kind` that has this style.
    pub(crate) fn of_child(self, kind: &NodeKind, slot: usize) -> Style {
        match (kind, slot) {
            (NodeKind::Fraction { .. }, 0) => self.smaller(self.compact.into(), false),
            (NodeKind::Fraction { .. }, _) => self.smaller(self.compact.into(), true),
            (NodeKind::Superscript { .. }, 1) | (NodeKind::SubSuperscript { .. }, 2) => {
                self.smaller(1, false)
            }
            (NodeKind::Subscript { .. } | NodeKind::SubSuperscript { .. }, 1) => {
                self.smaller(1, true)
            }
            (NodeKind::NthRoot { .. }, 0) => self.smaller(2, true),
            (NodeKind::SquareRoot(_) | NodeKind::NthRoot { .. }, _) => Style {
                cramped: true,
                ..self
            },
            (NodeKind::Table(_) | NodeKind::ConditionList(_), _) => Style {
                compact: true,
                ..self
            },
            // A row keeps the style, and so do the base of a script and what
            // an error mark is around.
            _ => self,
        }
    }

    /// The compact style `levels` script levels deeper, cramped if this one
    /// is or `cramped`.
    fn smaller(self, levels: u8, cramped: bool) -> Style {
        Style {
            compact: true,
            cramped: self.cramped || cramped,
            level: (self.level + levels).min(LAST_LEVEL),
        }
    }
}

/// How many levels deeper than a node of `kind` its child `slot` nests: one
/// in a fraction, a root and a script, none in a row and in the base of a
/// script.
pub(crate) fn nested(kind: &NodeKind, slot: usize) -> usize {
    let deeper = match kind {
        NodeKind::Fraction { .. } | NodeKind::SquareRoot(_) | NodeKind::NthRoot { .. } => true,
        NodeKind::Superscript { .. }
        | NodeKind::Subscript { .. }
        | NodeKind::SubSuperscript { .. } => slot > 0,
        _ => false,
    };
    deeper.into()
}
