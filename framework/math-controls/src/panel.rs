//! The panels from which templates, functions and constants are inserted.

mod entries;

pub use entries::{PanelChoice, PanelEntry};

use kosmo_controls::{CommandPalette, Label, PaletteList, PaletteOption, TextEdit, TextInput};
use kosmo_math_model::{EditBuffer, Rejected};
use kosmo_types::{Fx, MonoTime};
use kosmo_ui::{
    Catalog, ColorToken, Command, DEFAULT_SCROLL_LINE_STEP, DISMISS_OVERLAY, Key, L10nError,
    ListPlace, Locale, MAX_LAYOUT_INPUT, MENU_ACTIVATE, MENU_NEXT, MENU_PREV, MessageId,
    SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, TextModel, View,
};

/// How many entries `PageUp` and `PageDown` go over.
const PAGE: usize = 5;

/// The top of an entry that shows its start, and that of one that shows its end:
/// the list keeps to its entries, so this is as far up as the entry goes.
const START: Option<Fx> = Some(Fx::ZERO);
const END: Option<Fx> = Some(Fx::from_units(-MAX_LAYOUT_INPUT.units()));

/// A panel of templates or of functions while it is open: its entries, the query
/// that filters them, and which of them is selected.
///
/// The application holds it in its model and shows its
/// [`view`](InsertPanel::view), a command palette whose list scrolls, on a
/// surface of its own. It gives each [action](PanelAction) to
/// [`apply`](InsertPanel::apply), which says what was chosen, and tells the panel
/// after a layout [where its list is](InsertPanel::laid_out). The panel changes no
/// line itself.
///
/// An entry matches when each word of the query stands in its name or in how it
/// is written, or begins a word of its explanation, whatever the case of the
/// letters. Of a word such as `sin(x)` only what comes before the bracket counts,
/// and of how an operation is written only the names of its operands beside
/// `<input>` and `<variable>`. An entry with the query as its name comes first,
/// then those whose names begin with it, then those with it elsewhere in their
/// names, and then the others; entries alike keep their order. Whenever an entry
/// matches, exactly one is selected.
///
/// ```
/// use kosmo_controls::TextEdit;
/// use kosmo_math_controls::{InsertPanel, PanelAction, PanelChoice, PanelOutcome};
/// use kosmo_math_model::{EditBuffer, Insertion};
/// use kosmo_types::MonoTime;
/// use kosmo_ui::Locale;
///
/// let line = EditBuffer::new();
/// let mut panel = InsertPanel::functions(Locale::En, Some(&line), &[])?;
/// for typed in "sin".chars() {
///     panel.apply(PanelAction::Query(TextEdit::InsertChar(typed)), MonoTime::ZERO);
/// }
/// let outcome = panel.apply(PanelAction::Choose, MonoTime::ZERO);
/// let sine = PanelChoice::Insert(Insertion::Function("sin"));
/// assert_eq!(outcome, Some(PanelOutcome::Chosen(sine)));
/// # Ok::<(), kosmo_ui::L10nError>(())
/// ```
#[derive(Clone, Debug)]
pub struct InsertPanel {
    texts: Texts,
    entries: Vec<PanelEntry>,
    query: TextModel,
    /// The entries that match the query, by their numbers in `entries`.
    matches: Vec<usize>,
    /// The selected entry, by its number in `matches`.
    selected: usize,
    /// How far the top of the selected entry is below that of the list, or `None`
    /// when the list moves no further than it has to.
    top: Option<Fx>,
    /// Where the latest layout put the selected entry: its top, how high it is,
    /// and how high the list is.
    laid_out: Option<(Fx, Fx, Fx)>,
}

/// What a panel says beside its entries.
#[derive(Clone, Debug)]
struct Texts {
    title: String,
    query: String,
    placeholder: String,
    list: String,
    no_matches: String,
}

/// What the keys of a panel ask for.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelAction {
    /// An edit of the query. Those of the clipboard need the application, which
    /// changes the query with [`InsertPanel::edit_query`].
    Query(TextEdit),
    /// Selects the entry above, or the last one from the first. An entry that is
    /// higher than the list first scrolls to its start.
    Previous,
    /// Selects the entry below, or the first one from the last. An entry that is
    /// higher than the list first scrolls to its end.
    Next,
    /// Selects an entry several places above, or the first one, and shows its
    /// start.
    PageUp,
    /// Selects an entry several places below, or the last one, and shows its
    /// start.
    PageDown,
    /// Chooses the selected entry.
    Choose,
    /// Closes the panel without a choice.
    Close,
}

impl PanelAction {
    /// The action that `command` asks for in a panel, if any: a command of the
    /// keys of a palette whose list scrolls, or an edit of the query.
    pub fn of(command: &Command) -> Option<PanelAction> {
        Some(match command.id {
            MENU_PREV => PanelAction::Previous,
            MENU_NEXT => PanelAction::Next,
            SCROLL_PAGE_UP => PanelAction::PageUp,
            SCROLL_PAGE_DOWN => PanelAction::PageDown,
            MENU_ACTIVATE => PanelAction::Choose,
            DISMISS_OVERLAY => PanelAction::Close,
            _ => PanelAction::Query(TextEdit::of(command)?),
        })
    }

    /// Whether what the action does depends on where the selected entry was laid
    /// out. The control around the palette [puts such a key
    /// off](kosmo_ui::Context::defer) that comes after another one
    /// ([`Context::is_outdated`](kosmo_ui::Context::is_outdated)), so that the panel
    /// learns first [where the list is](InsertPanel::laid_out).
    pub const fn waits(self) -> bool {
        matches!(self, PanelAction::Previous | PanelAction::Next)
    }
}

/// A control in the view of a panel. Each is one of `kosmo-controls`, so that an
/// application which shows a command palette has a place for all of them.
#[derive(Clone, Debug)]
pub enum PanelPart {
    /// The palette around the others.
    Palette(CommandPalette),
    /// The query, which has the focus.
    Query(TextInput),
    /// The list of the entries.
    List(PaletteList),
    /// An entry.
    Option(PaletteOption),
    /// A line of text.
    Label(Label),
}

/// How a panel ends. The application closes its surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelOutcome {
    /// This was chosen.
    Chosen(PanelChoice),
    /// Nothing was chosen.
    Closed,
}

impl InsertPanel {
    /// The panel of templates in the language of `locale`, for the formula `line`
    /// with its cursor and its selection. Without a line the cursor is in no
    /// formula, and nothing can be inserted.
    pub fn templates(locale: Locale, line: Option<&EditBuffer>) -> Result<InsertPanel, L10nError> {
        let entries = entries::templates(locale, line)?;
        InsertPanel::new(locale, MessageId::PanelTemplates, entries)
    }

    /// The panel of functions, constants and operations in the language of
    /// `locale`, for the formula `line` as in
    /// [`templates`](InsertPanel::templates). The application can choose the
    /// operations with the names `operations`; another one runs only in the
    /// terminal or not at all.
    pub fn functions(
        locale: Locale,
        line: Option<&EditBuffer>,
        operations: &[&str],
    ) -> Result<InsertPanel, L10nError> {
        let entries = entries::functions(locale, line, operations)?;
        InsertPanel::new(locale, MessageId::PanelFunctions, entries)
    }

    fn new(
        locale: Locale,
        title: MessageId,
        entries: Vec<PanelEntry>,
    ) -> Result<InsertPanel, L10nError> {
        let messages = Catalog::builtin(locale)?;
        let text = |id| messages.format(id, &[]);
        Ok(InsertPanel {
            texts: Texts {
                title: text(title)?,
                query: text(MessageId::PanelQuery)?,
                placeholder: text(MessageId::PanelQueryPlaceholder)?,
                list: text(MessageId::PanelEntries)?,
                no_matches: text(MessageId::PanelNoMatches)?,
            },
            matches: (0..entries.len()).collect(),
            entries,
            query: TextModel::new(),
            selected: 0,
            top: None,
            laid_out: None,
        })
    }

    /// The query, whose edits have an undo history of their own.
    pub const fn query(&self) -> &TextModel {
        &self.query
    }

    /// Changes the query with `edit`, as pasting into it does. When its text
    /// changes, the first entry that matches is selected.
    pub fn edit_query<T>(&mut self, edit: impl FnOnce(&mut TextModel) -> T) -> T {
        let before = self.query.text().into_owned();
        let result = edit(&mut self.query);
        if self.query.text() != before {
            self.matches = entries::matching(&self.entries, &self.query.text());
            self.select(0, START);
        }
        result
    }

    /// The entries that match the query, in the order in which they are shown.
    pub fn matches(&self) -> impl ExactSizeIterator<Item = &PanelEntry> {
        self.matches.iter().map(|&number| &self.entries[number])
    }

    /// The selected entry, or `None` when no entry matches.
    pub fn selected(&self) -> Option<&PanelEntry> {
        self.matches().nth(self.selected)
    }

    /// Selects the entry `place` of those that match, with its top `top` below
    /// that of the list. Without `top` the list moves no further than it has to, and
    /// an entry that is higher than the list shows the end by which it comes in.
    fn select(&mut self, place: usize, top: Option<Fx>) {
        self.selected = place;
        (self.top, self.laid_out) = (top, None);
    }

    /// Learns where the selected entry is from `list`, the list in the latest
    /// [`view`](InsertPanel::view), and `place`, which its presentation state has
    /// after the layout. Without them, or while the list still shows another entry,
    /// the keys go past the parts of an entry that do not fit into the list.
    pub fn laid_out(&mut self, list: &PaletteList, place: &ListPlace) {
        let shows_it = list.shown() == self.selected_key();
        let revealed = place.revealed.filter(|_| shows_it);
        self.laid_out = revealed.map(|(top, height)| (top, height, place.viewport));
    }

    /// The key of the selected entry in the list.
    fn selected_key(&self) -> Option<Key> {
        self.matches.get(self.selected).map(|&number| key(number))
    }

    /// Scrolls through the selected entry by a line, and says whether it does: not
    /// when the entry shows its end in this direction.
    fn scroll_inside(&mut self, is_down: bool) -> bool {
        let Some((top, height, viewport)) = self.laid_out else {
            return false;
        };
        let (top, line) = (top.units(), DEFAULT_SCROLL_LINE_STEP.units());
        let lowest = viewport.units().saturating_sub(height.units());
        let to = if is_down {
            top.saturating_sub(line).max(lowest)
        } else {
            top.saturating_add(line).min(0)
        };
        let moves = if is_down { to < top } else { to > top };
        if moves {
            let to = Fx::from_units(to);
            self.top = Some(to);
            self.laid_out = Some((to, height, viewport));
        }
        moves
    }

    /// Does what `action` asks for at `time`, and says when the panel ends.
    /// Choosing an entry that has a [reason](PanelEntry::reason) does nothing.
    pub fn apply(&mut self, action: PanelAction, time: MonoTime) -> Option<PanelOutcome> {
        let (selected, last) = (self.selected, self.matches.len().saturating_sub(1));
        match action {
            PanelAction::Query(edit) => {
                self.edit_query(|query| edit.apply(query, time));
            }
            PanelAction::Previous if self.scroll_inside(false) => {}
            PanelAction::Next if self.scroll_inside(true) => {}
            PanelAction::Previous if selected == 0 => self.select(last, END),
            PanelAction::Previous => self.select(selected - 1, None),
            PanelAction::Next if selected == last => self.select(0, START),
            PanelAction::Next => self.select(selected + 1, None),
            PanelAction::PageUp => self.select(selected.saturating_sub(PAGE), START),
            PanelAction::PageDown => self.select((selected + PAGE).min(last), START),
            PanelAction::Choose => {
                let entry = self.selected().filter(|entry| entry.reason().is_none())?;
                return Some(PanelOutcome::Chosen(entry.choice()));
            }
            PanelAction::Close => return Some(PanelOutcome::Closed),
        }
        None
    }

    /// The view of the panel, for a surface of its own, whose root is its region
    /// and whose query has the focus. `wrap` puts each control into the
    /// application's.
    ///
    /// Below its title and the query, the list of the entries takes the height
    /// that is left. It keeps the selected entry in view, and lays out and draws
    /// only the entries in view.
    ///
    /// With the feature `call-probes`, which only the command line turns on, each
    /// call records the call probe `kosmo-math-controls::insert_panel` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn view<C>(&self, wrap: impl Fn(PanelPart) -> C) -> View<C> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::insert_panel");
        let part = |key, part| View::new(Key::new(key), wrap(part));
        let label = |key, label| part(key, PanelPart::Label(label));
        let palette = CommandPalette::new(self.texts.title.as_str()).scrolling();
        let query = TextInput::from_model(self.texts.query.as_str(), &self.query)
            .placeholder(self.texts.placeholder.as_str())
            .focused(true);
        let list = PaletteList::new(self.texts.list.as_str())
            .count(self.matches.len())
            .scrolling(self.selected_key(), self.top);
        let mut list = part(2, PanelPart::List(list));
        for (place, &number) in self.matches.iter().enumerate() {
            let option = self.entries[number]
                .option()
                .highlighted(place == self.selected)
                .place(place);
            let labels = [option.title_label()].into_iter();
            let labels = labels.chain(option.detail_labels());
            let labels: Vec<Label> = labels.chain(option.reason_label()).collect();
            let row = View::new(key(number), wrap(PanelPart::Option(option)));
            let lines = (0..).zip(labels);
            list.push(lines.fold(row, |row, (line, text)| row.child(label(line, text))));
        }
        if self.matches.is_empty() {
            let nothing = Label::new(self.texts.no_matches.as_str());
            list.push(label(0, nothing.color(ColorToken::TextSecondary)));
        }
        let title = palette.title_label();
        part(0, PanelPart::Palette(palette))
            .child(label(0, title))
            .child(part(1, PanelPart::Query(query)).focused())
            .child(list)
            .region()
    }
}

/// The key of the entry `number` in the list, which it keeps whatever the query
/// is.
fn key(number: usize) -> Key {
    Key::new(number as u64 + 1)
}

/// The message that says why a formula rejected an edit.
pub const fn message_of_rejection(rejected: Rejected) -> MessageId {
    match rejected {
        Rejected::Character(_) => MessageId::RefusedCharacter,
        Rejected::InsertTooLong => MessageId::RefusedTextTooLong,
        Rejected::TooManyItems => MessageId::RefusedLineTooLong,
        Rejected::TooDeep => MessageId::RefusedTooDeep,
        Rejected::UnpairedBracket => MessageId::RefusedUnpairedBracket,
        _ => MessageId::RefusedOther,
    }
}
