//! The entries of the panels: what each says, what it stands for, and which of
//! them match a query.

use kosmo_controls::PaletteOption;
use kosmo_math_model::{EditBuffer, Insertion, TemplateKind};
use kosmo_ui::{Catalog, Font, L10nError, Locale, MessageId};

use super::message_of_rejection;
use crate::catalog::{CONSTANTS, FUNCTIONS, OPERATIONS};

/// What an entry of a panel stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelChoice {
    /// This goes into the formula: `EditBuffer::insert`.
    Insert(Insertion),
    /// The operation with this name.
    Operation(&'static str),
}

/// An entry of a panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelEntry {
    choice: PanelChoice,
    /// The first line, which names the entry.
    title: String,
    /// The font of the title: that of what is typed for a signature.
    font: Font,
    /// The lines below the title.
    details: Vec<String>,
    reason: Option<String>,
    /// What a query is compared with, in lower case.
    searched: Searched,
}

/// What a query is compared with, from what counts most to what counts least.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Searched {
    name: String,
    written: String,
    explanation: String,
}

impl Searched {
    fn new(name: &str, written: &str, explanation: &str) -> Searched {
        Searched {
            name: name.to_lowercase(),
            written: written.to_lowercase(),
            explanation: explanation.to_lowercase(),
        }
    }

    /// How well the word `word` of a query matches, the best with 0, if it does.
    fn rank(&self, word: &str) -> Option<u8> {
        if self.name == word {
            Some(0)
        } else if self.name.starts_with(word) {
            Some(1)
        } else if self.name.contains(word) {
            Some(2)
        } else if self.written.contains(word) {
            Some(3)
        } else {
            begins_a_word(&self.explanation, word).then_some(4)
        }
    }

    /// How well `query`, in lower case, matches, if it does. Each word has to
    /// match, and the one that matches worst counts. A query of several words can
    /// also be the name or a part of it.
    fn rank_all(&self, query: &str) -> Option<u8> {
        // `sin(x)` is a call of `sin`, whatever its parameter is called.
        let called = |word: &str| match word.split_once('(') {
            Some((name, _)) if !name.is_empty() => self.rank(name),
            _ => self.rank(word),
        };
        let ranks: Option<Vec<u8>> = query.split_whitespace().map(called).collect();
        let worst = ranks?.into_iter().max().unwrap_or(0);
        let whole = self.rank(query.trim());
        Some(whole.map_or(worst, |whole| whole.min(worst)))
    }
}

/// Whether `word` stands in `text` where a word begins.
fn begins_a_word(text: &str, word: &str) -> bool {
    text.match_indices(word)
        .any(|(at, _)| !text[..at].ends_with(char::is_alphanumeric))
}

impl PanelEntry {
    /// What the entry stands for.
    pub const fn choice(&self) -> PanelChoice {
        self.choice
    }

    /// The first line of the entry, which names it: the name of a template, or
    /// how a function, a constant or an operation is written.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Why the entry cannot be chosen, if it cannot.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// The option that shows the entry in a list.
    pub(super) fn option(&self) -> PaletteOption {
        PaletteOption::new(self.title.as_str())
            .font(self.font)
            .details(self.details.clone())
            .disabled(self.reason.is_some())
            .reason(self.reason.clone())
    }
}

/// The numbers of the `entries` that match `query`, the best ones first.
pub(super) fn matching(entries: &[PanelEntry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let ranked = entries.iter().enumerate();
    let mut found: Vec<(u8, usize)> = ranked
        .filter_map(|(number, entry)| Some((entry.searched.rank_all(&query)?, number)))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, number)| number).collect()
}

/// The texts from which the entries of a panel are made, and the formula into
/// which they go.
struct Maker<'a> {
    messages: Catalog,
    texts: Catalog,
    line: Option<&'a EditBuffer>,
}

impl Maker<'_> {
    fn new(locale: Locale, line: Option<&EditBuffer>) -> Result<Maker<'_>, L10nError> {
        Ok(Maker {
            messages: Catalog::builtin(locale)?,
            texts: Catalog::functions(locale)?,
            line,
        })
    }

    /// The text of the kind `kind` about `name`.
    fn text(&self, kind: &str, name: &str) -> Result<String, L10nError> {
        let key = format!("{kind}.{name}");
        match self.texts.text(&key) {
            Some(text) => Ok(text.to_owned()),
            None => Err(L10nError::MissingKey { key }),
        }
    }

    /// Why `insertion` cannot go into the formula, if it cannot. A copy of the
    /// formula tells.
    fn reason(&self, insertion: Insertion) -> Result<Option<String>, L10nError> {
        let message = match self.line {
            None => MessageId::ReasonNoFormula,
            Some(line) => match line.clone().insert(insertion) {
                Ok(()) => return Ok(None),
                Err(rejected) => message_of_rejection(rejected),
            },
        };
        self.messages.format(message, &[]).map(Some)
    }

    /// The entry that inserts `insertion`.
    fn inserts(
        &self,
        insertion: Insertion,
        title: String,
        font: Font,
        details: Vec<String>,
        searched: Searched,
    ) -> Result<PanelEntry, L10nError> {
        Ok(PanelEntry {
            choice: PanelChoice::Insert(insertion),
            title,
            font,
            details,
            reason: self.reason(insertion)?,
            searched,
        })
    }
}

/// The key of the name of a template, and how the template is typed. `None` is
/// for a kind that this crate does not know.
const fn template(kind: TemplateKind) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        TemplateKind::Fraction => ("fraction", "a/b"),
        TemplateKind::Superscript => ("superscript", "x^n"),
        TemplateKind::SquareRoot => ("square_root", "sqrt(x)"),
        TemplateKind::NthRoot => ("nth_root", "rootn(x, n)"),
        TemplateKind::Absolute => ("absolute_value", "abs(x)"),
        TemplateKind::Piecewise => ("piecewise", "piecewise(condition, value, otherwise)"),
        _ => return None,
    })
}

/// The entries of the panel of templates.
pub(super) fn templates(
    locale: Locale,
    line: Option<&EditBuffer>,
) -> Result<Vec<PanelEntry>, L10nError> {
    let maker = Maker::new(locale, line)?;
    let known = TemplateKind::ALL.iter();
    let known = known.filter_map(|&kind| Some((kind, template(kind)?)));
    known
        .map(|(kind, (key, written))| {
            let title = maker.text("template", key)?;
            let searched = Searched::new(&title, written, "");
            let details = vec![written.to_owned()];
            maker.inserts(
                Insertion::Template(kind),
                title,
                Font::Sans,
                details,
                searched,
            )
        })
        .collect()
}

/// The entries of the panel of functions, of which the application can choose
/// the operations with the names `operations`.
pub(super) fn functions(
    locale: Locale,
    line: Option<&EditBuffer>,
    operations: &[&str],
) -> Result<Vec<PanelEntry>, L10nError> {
    let maker = Maker::new(locale, line)?;
    let mut entries = Vec::with_capacity(FUNCTIONS.len() + CONSTANTS.len() + OPERATIONS.len());
    for function in FUNCTIONS {
        let explanation = maker.text("function", function.name)?;
        let signature = function.signature();
        let searched = Searched::new(function.name, &signature, &explanation);
        let details = vec![explanation, maker.text("domain", function.domain)?];
        let insertion = Insertion::Function(function.name);
        entries.push(maker.inserts(insertion, signature, Font::Mono, details, searched)?);
    }
    for constant in CONSTANTS {
        let explanation = maker.text("constant", constant.name)?;
        let searched = Searched::new(constant.name, "", &explanation);
        let details = vec![explanation, maker.text("domain", constant.domain)?];
        let (title, insertion) = (constant.name.to_owned(), Insertion::Name(constant.name));
        entries.push(maker.inserts(insertion, title, Font::Mono, details, searched)?);
    }
    for operation in OPERATIONS {
        let explanation = maker.text("operation", operation.name)?;
        // The names of its variable and of its input are those of all others.
        let roles: Vec<&str> = operation.operands.iter().map(|(role, _)| *role).collect();
        let searched = Searched::new(operation.name, &roles.join(" "), &explanation);
        let mut details = vec![explanation, maker.text("domain", operation.domain)?];
        if let Some(command) = operation.terminal {
            let arguments = [("command", command)];
            let message = MessageId::PanelInTerminal;
            details.push(maker.messages.format(message, &arguments)?);
        }
        let reason = match operation.terminal {
            _ if operations.contains(&operation.name) => None,
            Some(_) => Some(MessageId::ReasonTerminalOnly),
            None => Some(MessageId::ReasonCannotRun),
        };
        let reason = reason.map(|message| maker.messages.format(message, &[]));
        entries.push(PanelEntry {
            choice: PanelChoice::Operation(operation.name),
            title: operation.signature(),
            font: Font::Mono,
            details,
            reason: reason.transpose()?,
            searched,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::Searched;

    #[test]
    fn a_query_is_compared_by_its_words_and_as_a_whole() {
        let searched = Searched::new("Square root", "sqrt(x)", "The principal root");
        for (query, rank) in [
            ("square root", Some(0)),
            (" square root ", Some(0)),
            ("square r", Some(1)),
            ("quare root", Some(2)),
            ("root square", Some(2)),
            ("root sqrt", Some(3)),
            ("root sqrt(y)", Some(3)),
            ("sqrt(", Some(3)),
            ("(x", Some(3)),
            ("(y", None),
            ("root principal", Some(4)),
            ("root cube", None),
            (" ", Some(0)),
        ] {
            assert_eq!(searched.rank_all(query), rank, "{query:?}");
        }
    }
}
