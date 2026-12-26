//! The meter: how much an application keeps between rounds so that it does not
//! have to make it again, and what the user can go back to.
//!
//! There are four [classes](StoreClass). Two are caches, which a round fills
//! again when they are dropped, with the same pixels. The other two hold what
//! the user did, so nothing but their bounds makes them smaller. [`STORES`]
//! lists every place in the source that keeps something of a class, and a test
//! compares it with the source.
//!
//! All bytes are counted from the content, each kind of part with a fixed size
//! that is no smaller than what it takes up. Nothing asks the allocator, so a
//! reading is the same on every machine.

use crate::undo::UndoStack;

/// A class of what is kept between rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StoreClass {
    /// The coverage masks of glyphs.
    Glyphs,
    /// The layout of each surface with its paragraphs and formulas, and the
    /// display list that was drawn last.
    Layouts,
    /// The entries of the history, also the deleted ones that can come back.
    History,
    /// The steps that can be undone or made again.
    Undo,
}

impl StoreClass {
    /// All classes, in the order of a [`Readings`].
    pub const ALL: [StoreClass; 4] = [
        StoreClass::Glyphs,
        StoreClass::Layouts,
        StoreClass::History,
        StoreClass::Undo,
    ];
}

/// How much is kept, with the bounds that hold for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Reading {
    /// The entries: masks, boxes of controls, history entries or steps.
    pub entries: usize,
    /// The bytes that they count together.
    pub bytes: usize,
    /// The most entries that are kept.
    pub most_entries: usize,
    /// The most bytes that are kept. A single entry can be larger than that
    /// where the newest one always stays.
    pub most_bytes: usize,
}

impl Reading {
    /// The reading of the undo and the redo steps of `stack`. A stack without a
    /// byte limit counts no bytes.
    pub fn of_steps<S>(stack: &UndoStack<S>) -> Reading {
        Reading {
            entries: stack.undo_len() + stack.redo_len(),
            bytes: stack.bytes(),
            most_entries: stack.capacity(),
            most_bytes: stack.byte_limit().unwrap_or(0),
        }
    }

    /// The reading of two stores together.
    pub const fn plus(self, other: Reading) -> Reading {
        Reading {
            entries: self.entries + other.entries,
            bytes: self.bytes + other.bytes,
            most_entries: self.most_entries + other.most_entries,
            most_bytes: self.most_bytes + other.most_bytes,
        }
    }
}

/// The readings of all classes, as [`Shell::readings`](crate::Shell::readings)
/// gives them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Readings([Reading; StoreClass::ALL.len()]);

impl Readings {
    /// The readings that `of` gives for each class.
    pub(crate) fn each(of: impl FnMut(StoreClass) -> Reading) -> Readings {
        Readings(StoreClass::ALL.map(of))
    }

    /// The reading of `class`.
    pub const fn of(&self, class: StoreClass) -> Reading {
        let [glyphs, layouts, history, undo] = self.0;
        match class {
            StoreClass::Glyphs => glyphs,
            StoreClass::Layouts => layouts,
            StoreClass::History => history,
            StoreClass::Undo => undo,
        }
    }
}

/// A place in the source that keeps something between rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Store {
    /// The class whose reading counts it.
    pub class: StoreClass,
    /// The type that keeps it.
    pub owner: &'static str,
    /// The source file of the type, from the root of the repository.
    pub file: &'static str,
}

/// Every place in the source that keeps something of a class.
///
/// A new cache gets a line here and is counted in the reading of its class. The
/// source has such a place where the name of a type ends in `Cache`, where a
/// method without arguments gives a [`Reading`] and where a type has an
/// [`UndoStack`]. The text layout library keeps the data of a few fonts of its
/// own, at most 16 of each kind, which it does not show.
pub const STORES: [Store; 5] = [
    Store {
        class: StoreClass::Glyphs,
        owner: "GlyphCache",
        file: "framework/text/src/cache.rs",
    },
    Store {
        class: StoreClass::Layouts,
        owner: "Runtime",
        file: "framework/ui/src/round.rs",
    },
    Store {
        class: StoreClass::History,
        owner: "Scratchpad",
        file: "framework/scratchpad/src/scratchpad.rs",
    },
    Store {
        class: StoreClass::Undo,
        owner: "Scratchpad",
        file: "framework/scratchpad/src/scratchpad.rs",
    },
    Store {
        class: StoreClass::Undo,
        owner: "TextModel",
        file: "framework/ui/src/text_model.rs",
    },
];
