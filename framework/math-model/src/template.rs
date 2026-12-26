//! The two-dimensional templates: one row for each kind, with its slots, the
//! key that inserts it, the order in which the cursor visits the slots, what
//! happens to a lone content when it is taken apart, and its linear text.
//!
//! Everything that depends on the kind of a template is read from here, so a
//! new kind is a new variant with its row.

use crate::tree::{BinaryOp, Start};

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
}

impl SlotRole {
    /// The name of the role in records: `numerator`, `denominator` or
    /// `exponent`.
    pub const fn name(self) -> &'static str {
        match self {
            SlotRole::Numerator => "numerator",
            SlotRole::Denominator => "denominator",
            SlotRole::Exponent => "exponent",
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
    /// For each slot, whether its content goes back to the block around the
    /// template when it is the only one with content.
    gives_back: &'static [bool],
    writing: LinearForm,
    /// The operation that the linear text stands for.
    operation: BinaryOp,
}

/// How a template is written as characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinearForm {
    /// The slots with a sign between them.
    Between(char),
    /// A sign after the base, and the slot after it.
    AfterBase(char),
}

const FRACTION: Row = Row {
    roles: &[SlotRole::Numerator, SlotRole::Denominator],
    slots: &[Start::Input, Start::Input],
    reading_order: &[0, 1],
    key: Some('/'),
    gives_back: &[true, true],
    writing: LinearForm::Between('/'),
    operation: BinaryOp::Divide,
};

const SUPERSCRIPT: Row = Row {
    roles: &[SlotRole::Exponent],
    slots: &[Start::Input],
    reading_order: &[0],
    key: Some('^'),
    gives_back: &[false],
    writing: LinearForm::AfterBase('^'),
    operation: BinaryOp::Power,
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
}

impl TemplateKind {
    const fn row(self) -> &'static Row {
        match self {
            TemplateKind::Fraction => &FRACTION,
            TemplateKind::Superscript => &SUPERSCRIPT,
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
        matches!(self.row().writing, LinearForm::AfterBase(_))
    }

    pub(crate) const fn linear_form(self) -> LinearForm {
        self.row().writing
    }

    pub(crate) const fn operation(self) -> BinaryOp {
        self.row().operation
    }
}

#[cfg(test)]
mod tests;
