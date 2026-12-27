//! What is left out of the long formulas of a result: what the reader opened,
//! which place is selected, and the text beside each mark.

use kosmo_math_model::display::DisplayItem;
use kosmo_math_model::number_format::NumberFormat;
use kosmo_math_model::presentation::{
    Elided, Omission, OmissionId, Opened, ResultRole, Shortened, shorten_value,
};
use kosmo_ui::{Catalog, MessageId};

use crate::reading::is_value;

/// What a reader does with the places where parts of a result are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OmissionStep {
    /// Selects the next place in reading order, after the last one the first,
    /// or the first when none is selected.
    Next,
    /// Selects the place before, before the first one the last, or the last
    /// when none is selected.
    Previous,
    /// Shows more at the selected place, or at the first when none is selected.
    /// The place stays selected. When nothing is left out there any more, the
    /// next one after it is, and behind the last one the smallest part around what
    /// it left out. A selected part that is no place stays selected while it is
    /// shown. A place where [no more fits] stays as it is.
    ///
    /// [no more fits]: Omission::is_full
    More,
    /// Takes the last [`OmissionStep::More`] back and selects its place, unless a
    /// part that is no place is selected.
    Less,
}

/// Which places in the long formulas of a result a reader opened, and which one is
/// selected. A [`ResultReading`](crate::ResultReading) holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Omissions {
    opened: Opened,
    selected: Option<OmissionId>,
}

impl Omissions {
    /// Nothing is opened, and no place is selected.
    pub(crate) const fn new() -> Omissions {
        Omissions {
            opened: Opened::new(),
            selected: None,
        }
    }

    /// The places where parts of the value of `item` in `format` are left out, in
    /// reading order. There are none when its lines are shown as text.
    pub(crate) fn of(&self, item: &DisplayItem, format: NumberFormat) -> Vec<Omission> {
        let value = self.shortened(item, format);
        value.map_or_else(Vec::new, |(_, value)| value.omissions().to_vec())
    }

    /// The selected place, if there is one.
    pub(crate) const fn selected(&self) -> Option<OmissionId> {
        self.selected
    }

    /// Selects `place`, or none.
    pub(crate) const fn select(&mut self, place: Option<OmissionId>) {
        self.selected = place;
    }

    /// Does `step` in the result `item` in `format`, and tells whether there was a
    /// place for it.
    pub(crate) fn step(
        &mut self,
        item: &DisplayItem,
        format: NumberFormat,
        step: OmissionStep,
    ) -> bool {
        let places = self.of(item, format);
        let ids: Vec<OmissionId> = places.iter().map(Omission::id).collect();
        let at = |id| ids.iter().position(|other| *other == id);
        let selected = self.selected.and_then(at);
        self.selected = match step {
            OmissionStep::Next => {
                let next = selected.map_or(0, |at| at + 1);
                let Some(id) = ids.get(next).or(ids.first()) else {
                    return false;
                };
                Some(*id)
            }
            OmissionStep::Previous => {
                let before = selected.and_then(|at| ids.get(at.checked_sub(1)?));
                let Some(id) = before.or(ids.last()) else {
                    return false;
                };
                Some(*id)
            }
            OmissionStep::More => {
                // The place is open as far as this knows, but the view, which has
                // no room for that, still draws its mark. No more fits there.
                if self.selected.is_some() && selected.is_none() {
                    return true;
                }
                let at = selected.unwrap_or(0);
                let Some(place) = places.get(at) else {
                    return false;
                };
                if !place.is_full() {
                    self.opened.open(place.id());
                }
                // A sum shows more on both sides of its mark, and what it shows
                // can have places of its own in front of this one. When this one
                // is gone, the places in front of it are the same as before.
                let places = self.of(item, format);
                let same = places.iter().find(|next| next.id() == place.id());
                same.or(places.get(at)).map(Omission::id)
            }
            OmissionStep::Less => {
                let Some(place) = self.opened.close() else {
                    return false;
                };
                Some(place)
            }
        };
        true
    }

    /// The places that are opened.
    pub(crate) const fn opened(&self) -> &Opened {
        &self.opened
    }

    /// The role of the value of `item`, and the value in `format` with parts of what
    /// is long left out, or `None` when it has no formula within the bounds.
    pub(crate) fn shortened(
        &self,
        item: &DisplayItem,
        format: NumberFormat,
    ) -> Option<(ResultRole, Shortened)> {
        let parts = item.parts_in(format).ok()?;
        let role = parts.iter().find(|part| is_value(part))?.role();
        Some((role, shorten_value(&parts, &self.opened)?))
    }
}

/// How much is left out at `omission`, in the language of `catalog`: `31 terms`,
/// or `31 more terms do not fit` where a step that shows more is not applied.
/// It stands behind the mark, as [`Shortened::with_notes`] puts it.
///
/// [`Shortened::with_notes`]: kosmo_math_model::presentation::Shortened::with_notes
pub fn note_of(omission: &Omission, catalog: &Catalog) -> String {
    let count = omission.count();
    let id = match (omission.what(), omission.is_full()) {
        (Elided::Terms, false) => MessageId::MathOmittedTerms,
        (Elided::Terms, true) => MessageId::MathFullTerms,
        (Elided::Factors, false) => MessageId::MathOmittedFactors,
        (Elided::Factors, true) => MessageId::MathFullFactors,
        (Elided::Digits, false) => MessageId::MathOmittedDigits,
        (Elided::Digits, true) => MessageId::MathFullDigits,
        (Elided::Levels, false) => MessageId::MathOmittedLevels,
        (Elided::Levels, true) => MessageId::MathFullLevels,
        // Parts that have no word yet.
        _ => return count.to_string(),
    };
    // A count is at most that of the bytes of a display text.
    let number = u64::try_from(count).unwrap_or(u64::MAX);
    let note = catalog.format_count(id, ("count", number), &[]);
    // A catalog has all messages, so there is always a note.
    note.unwrap_or_else(|_| count.to_string())
}

#[cfg(test)]
mod tests {
    use kosmo_math_model::presentation::{Bounds, Opened, PresentationTree};
    use kosmo_math_model::{EditBuffer, Start};
    use kosmo_ui::Locale;

    use super::*;

    /// The notes of the formula `line` in the language `locale`.
    fn notes(line: &str, locale: Locale) -> Vec<String> {
        let mut buffer = EditBuffer::new();
        buffer.insert_text(line).unwrap();
        let snapshot = buffer.snapshot();
        let tree = PresentationTree::of_line(&snapshot.content(), Start::Input);
        let short = tree.shortened(&Opened::new(), Bounds::SHOWN).unwrap();
        let catalog = Catalog::builtin(locale).unwrap();
        let notes = short.omissions().iter();
        notes.map(|omission| note_of(omission, &catalog)).collect()
    }

    #[test]
    fn a_note_has_the_number_and_the_word_for_the_parts() {
        let sum = ["x"; 41].join("+");
        let product = ["x"; 30].join("*");
        let nested = "(".repeat(17) + "x" + &")".repeat(17);
        for (line, en, de) in [
            (sum, "31 terms", "31 Summanden"),
            (product, "20 factors", "20 Faktoren"),
            ("1".repeat(60), "40 digits", "40 Ziffern"),
            (nested, "9 levels", "9 Ebenen"),
        ] {
            assert_eq!(notes(&line, Locale::En), [en]);
            assert_eq!(notes(&line, Locale::De), [de]);
        }
    }
}
