//! The two-dimensional templates: one row for each kind, with its slots, the
//! key that inserts it, the order in which the cursor visits the slots, what
//! happens to a lone content when it is taken apart, and its linear text.
//!
//! Everything that depends on the kind of a template is read from here, so a
//! new kind is a new variant with its row.

use crate::structure::Item;
use crate::tree::{BinaryOp, OpKind, Start};

/// The kind of a two-dimensional template, and so the number of its slots.
///
/// Kinds are added as variants, never changed.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TemplateKind {
    /// A fraction, with the slots of its numerator and its denominator.
    Fraction,
    /// A superscript, with the slot of its exponent. Its base is no slot but
    /// the operand before it in the same block.
    Superscript,
    /// A square root, with the slot of its radicand.
    SquareRoot,
    /// An nth root, with the slots of its radicand and its degree.
    NthRoot,
    /// An absolute value, with the slot of what stands between its bars.
    Absolute,
    /// A value that depends on a condition, with the slots of the condition,
    /// the value where it holds and the value otherwise.
    Piecewise,
}

/// What a slot of a template is for.
///
/// Roles are added as variants, never changed.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SlotRole {
    /// The numerator of a fraction.
    Numerator,
    /// The denominator of a fraction.
    Denominator,
    /// The exponent of a superscript.
    Exponent,
    /// What a root is of.
    Radicand,
    /// The degree of an nth root.
    Degree,
    /// What stands between the bars of an absolute value.
    Content,
    /// The condition of a piecewise value.
    Condition,
    /// The value of a piecewise value where its condition holds.
    Value,
    /// The value of a piecewise value where its condition does not hold.
    Otherwise,
}

impl SlotRole {
    /// The name of the role in records, which is that of the variant in lower
    /// case, such as `numerator` or `radicand`.
    pub const fn name(self) -> &'static str {
        match self {
            SlotRole::Numerator => "numerator",
            SlotRole::Denominator => "denominator",
            SlotRole::Exponent => "exponent",
            SlotRole::Radicand => "radicand",
            SlotRole::Degree => "degree",
            SlotRole::Content => "content",
            SlotRole::Condition => "condition",
            SlotRole::Value => "value",
            SlotRole::Otherwise => "otherwise",
        }
    }
}

/// The row of a kind.
struct Row {
    /// What each slot is for, in the order of the arguments.
    roles: &'static [SlotRole],
    /// What each slot is read from, in the order of the arguments.
    slots: &'static [Start],
    /// The slots in the order in which the cursor visits them.
    reading_order: &'static [usize],
    key: Option<char>,
    function: Option<&'static str>,
    /// Whether the operand before the template is its base.
    has_base: bool,
    /// For each slot, whether its content goes back to the block around the
    /// template when it is the only one with content.
    gives_back: &'static [bool],
    writing: LinearForm,
    /// The operation that the linear text stands for.
    operation: OpKind,
}

/// The characters between which the slots stand in the linear text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinearForm {
    /// Before the first slot, and after the base where there is one.
    first: &'static str,
    /// Before every other slot.
    next: &'static str,
    /// After the last slot.
    end: &'static str,
}

impl LinearForm {
    /// What is written before the slot `slot`, which holds `content`. A space
    /// that the content starts with takes the place of the one after a comma.
    pub(crate) fn before(self, slot: usize, content: &[Item]) -> &'static str {
        if slot == 0 {
            self.first
        } else if content.first() == Some(&Item::Char(' ')) {
            self.next.trim_end()
        } else {
            self.next
        }
    }

    /// What is written after the last slot.
    pub(crate) const fn end(self) -> &'static str {
        self.end
    }
}

const FRACTION: Row = Row {
    roles: &[SlotRole::Numerator, SlotRole::Denominator],
    slots: &[Start::Input, Start::Input],
    reading_order: &[0, 1],
    key: Some('/'),
    function: None,
    has_base: false,
    gives_back: &[true, true],
    writing: LinearForm {
        first: "",
        next: "/",
        end: "",
    },
    operation: OpKind::Binary(BinaryOp::Divide),
};

const SUPERSCRIPT: Row = Row {
    roles: &[SlotRole::Exponent],
    slots: &[Start::Input],
    reading_order: &[0],
    key: Some('^'),
    function: None,
    has_base: true,
    gives_back: &[false],
    writing: LinearForm {
        first: "^",
        next: "",
        end: "",
    },
    operation: OpKind::Binary(BinaryOp::Power),
};

const SQUARE_ROOT: Row = Row {
    roles: &[SlotRole::Radicand],
    slots: &[Start::Input],
    reading_order: &[0],
    key: None,
    function: Some("sqrt"),
    has_base: false,
    gives_back: &[true],
    writing: LinearForm {
        first: "sqrt(",
        next: ", ",
        end: ")",
    },
    operation: OpKind::Call,
};

const NTH_ROOT: Row = Row {
    roles: &[SlotRole::Radicand, SlotRole::Degree],
    slots: &[Start::Input, Start::Input],
    // The degree stands to the left of the radicand.
    reading_order: &[1, 0],
    key: None,
    function: Some("rootn"),
    has_base: false,
    gives_back: &[true, true],
    writing: LinearForm {
        first: "rootn(",
        next: ", ",
        end: ")",
    },
    operation: OpKind::Call,
};

const ABSOLUTE: Row = Row {
    roles: &[SlotRole::Content],
    slots: &[Start::Input],
    reading_order: &[0],
    key: None,
    function: Some("abs"),
    has_base: false,
    gives_back: &[true],
    writing: LinearForm {
        first: "abs(",
        next: ", ",
        end: ")",
    },
    operation: OpKind::Call,
};

const PIECEWISE: Row = Row {
    roles: &[SlotRole::Condition, SlotRole::Value, SlotRole::Otherwise],
    slots: &[Start::Condition, Start::Input, Start::Input],
    // Each value stands to the left of its condition.
    reading_order: &[1, 0, 2],
    key: None,
    function: Some("piecewise"),
    has_base: false,
    // A condition alone is no value.
    gives_back: &[false, true, true],
    writing: LinearForm {
        first: "piecewise(",
        next: ", ",
        end: ")",
    },
    operation: OpKind::Call,
};

/// Writes [`TemplateKind::ALL`]. The `match` has no wildcard, so a kind that
/// the list lacks does not compile.
macro_rules! list_the_kinds {
    ($($kind:ident,)*) => {
        impl TemplateKind {
            /// Every kind.
            pub const ALL: &'static [TemplateKind] = &[$(TemplateKind::$kind),*];
        }

        const _: fn(TemplateKind) = |kind| match kind {
            $(TemplateKind::$kind)|* => {}
        };
    };
}

list_the_kinds! {
    Fraction,
    Superscript,
    SquareRoot,
    NthRoot,
    Absolute,
    Piecewise,
}

impl TemplateKind {
    const fn row(self) -> &'static Row {
        match self {
            TemplateKind::Fraction => &FRACTION,
            TemplateKind::Superscript => &SUPERSCRIPT,
            TemplateKind::SquareRoot => &SQUARE_ROOT,
            TemplateKind::NthRoot => &NTH_ROOT,
            TemplateKind::Absolute => &ABSOLUTE,
            TemplateKind::Piecewise => &PIECEWISE,
        }
    }

    /// What each slot is read from, in the order of the arguments, which is
    /// the order in which the slots are kept.
    pub const fn slots(self) -> &'static [Start] {
        self.row().slots
    }

    /// What each slot is for, in the order of the arguments.
    pub const fn roles(self) -> &'static [SlotRole] {
        self.row().roles
    }

    /// The slots, as indices into [`slots`](TemplateKind::slots), in the
    /// order in which the cursor visits them.
    pub const fn reading_order(self) -> &'static [usize] {
        self.row().reading_order
    }

    /// The character whose key inserts the template when a formula is edited
    /// in two dimensions, or `None` when no single key does.
    pub const fn key(self) -> Option<char> {
        self.row().key
    }

    /// The function that the template stands for, by the name that the linear
    /// text has before its slots, or `None` for a template that is written with
    /// a sign.
    pub const fn function(self) -> Option<&'static str> {
        self.row().function
    }

    /// The kind that stands for the operation, given with the name of the
    /// function when it is a call.
    pub(crate) fn of_operation(operation: OpKind, name: Option<&str>) -> Option<TemplateKind> {
        let mut kinds = TemplateKind::ALL.iter().copied();
        kinds.find(|kind| kind.operation() == operation && kind.function() == name)
    }

    /// The kind that `key` inserts.
    pub(crate) fn with_key(key: char) -> Option<TemplateKind> {
        let mut kinds = TemplateKind::ALL.iter().copied();
        kinds.find(|kind| kind.key() == Some(key))
    }

    /// Whether the content of `slot` goes back to the block around the
    /// template when the template is taken apart and no other slot has
    /// content. Otherwise the template becomes the characters of its linear
    /// text.
    pub fn gives_back(self, slot: usize) -> bool {
        self.row().gives_back.get(slot).copied().unwrap_or(false)
    }

    /// Whether the template stands on the operand before it, its base.
    pub const fn has_base(self) -> bool {
        self.row().has_base
    }

    pub(crate) const fn linear_form(self) -> LinearForm {
        self.row().writing
    }

    /// The operation that the template is.
    pub(crate) const fn operation(self) -> OpKind {
        self.row().operation
    }
}

#[cfg(test)]
mod tests;
