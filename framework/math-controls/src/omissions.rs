//! What is shown beside a part of a formula that is left out.

use kosmo_math_model::presentation::{Elided, Omission};
use kosmo_ui::{Catalog, MessageId};

/// How much is left out at `omission`, in the language of `catalog`: `31 terms`.
/// It stands behind the mark, as [`Shortened::with_notes`] puts it.
///
/// [`Shortened::with_notes`]: kosmo_math_model::presentation::Shortened::with_notes
pub fn note_of(omission: &Omission, catalog: &Catalog) -> String {
    let count = omission.count();
    let id = match omission.what() {
        Elided::Terms => MessageId::MathOmittedTerms,
        Elided::Factors => MessageId::MathOmittedFactors,
        Elided::Digits => MessageId::MathOmittedDigits,
        Elided::Levels => MessageId::MathOmittedLevels,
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
