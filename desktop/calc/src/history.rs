//! The history as the window shows it: the list, which lays out only the
//! entries in view, and an entry, whose formulas are set in two dimensions.

use core::cell::OnceCell;
use std::sync::Arc;

use kosmo_sdk::kosmo_controls::{Label, ListState, ScrollStep, State};
use kosmo_sdk::kosmo_jobs::JobBackend;
use kosmo_sdk::kosmo_math_controls::{DrawBounds, Edit, MathView, say_rounded};
use kosmo_sdk::kosmo_math_kalyx::input_start;
use kosmo_sdk::kosmo_math_model::Origin;
use kosmo_sdk::kosmo_math_model::display::{Content, DisplayItem, Freshness};
use kosmo_sdk::kosmo_math_model::number_format::NumberFormat;
use kosmo_sdk::kosmo_math_model::presentation::{
    self, NodeKind, Operator, PresentationTree, ResultPart, ResultRole, Symbol, TooDeep,
};
use kosmo_sdk::kosmo_platform::accesskit::{self, Role};
use kosmo_sdk::kosmo_scratchpad::{Entry, GroupId};
use kosmo_sdk::kosmo_types::{Fx, Point, Rect};
use kosmo_sdk::kosmo_ui::{
    Binding, ColorToken, Command, Context, Control, DEFAULT_SCROLL_LINE_STEP,
    DEFAULT_SCROLL_PAGE_STEP, DrawContext, Grid, Handling, INSERT_TEXT, Key, Kind, ListAnchor,
    ListPlace, Locale, MOVE_DOWN, MOVE_UP, MessageId, Node, Phase, SCROLL_DOWN, SCROLL_PAGE_DOWN,
    SCROLL_PAGE_UP, SCROLL_UP, ScrollList, SizeToken, Space, View,
};

use crate::app::{Action, Calculator, HistoryMove, Operation, texts};
use crate::entry::{self, MAX_ENTRY_COMMANDS, MAX_ENTRY_ITEMS};
use crate::part::Part;
use crate::{DELETE_ENTRY, HISTORY_ENTRY_BINDINGS, HISTORY_NAME, REUSE_INPUT, REUSE_RESULT};

/// The most characters of the name of an operation above its formula.
const MOST_OF_OPERATION: usize = 40;

/// The most characters of the conditions of a value below the input line.
const MOST_LEFT_OUT: usize = 40;

/// The most that the formula of an entry draws, and the most that its value
/// does. A line of text in the place of the value has as many characters.
const MOST_OF_FORMULA: DrawBounds = DrawBounds {
    commands: 32,
    items: 280,
};

/// The most that the condition of a value and its assumptions draw together.
const MOST_OF_CONDITIONS: DrawBounds = DrawBounds {
    commands: 16,
    items: 170,
};

/// The items and commands that an entry draws besides what is in its lines: the
/// ground and the frame of the selected one, and the groups and clips around
/// each line and the entry.
const REST_OF_ENTRY: [usize; 2] = [38, 20];

const _: () = {
    let [items, commands] = REST_OF_ENTRY;
    let formulas = 2 * MOST_OF_FORMULA.items + MOST_OF_CONDITIONS.items;
    assert!(MOST_OF_OPERATION + formulas + items <= MAX_ENTRY_ITEMS);
    let formulas = 2 * MOST_OF_FORMULA.commands + MOST_OF_CONDITIONS.commands;
    assert!(formulas + commands <= MAX_ENTRY_COMMANDS);
};

/// What the window shows of an entry of the history. It is made once for each
/// state of the entry, each language and each format of numbers, not in every round.
#[derive(Clone, Debug)]
pub(crate) struct ShownEntry {
    id: GroupId,
    /// Whether the job of the entry had ended. How it ended never changes.
    has_ended: bool,
    locale: Locale,
    /// How a value that is a number is written.
    format: NumberFormat,
    name: Arc<str>,
    lines: Vec<Line>,
    /// Which of the lines is the formula. Those after it are its value or how it ended.
    formula: usize,
}

/// A line of an entry.
#[derive(Clone, Debug)]
enum Line {
    /// The formula, the value, or its conditions.
    Formula(MathView),
    /// Something that is no formula, in this color, and whether it is cut.
    Text(String, ColorToken, bool),
}

impl Line {
    /// The line `text` within `most` characters, in the color `color`.
    fn text(text: &str, most: usize, color: ColorToken) -> Line {
        let is_cut = text.chars().nth(most).is_some();
        Line::Text(within(text, most), color, is_cut)
    }
}

/// What the window shows of the entries `history`, the newest first. The ones of
/// `before` that are still right stay.
pub(crate) fn shown_entries(
    history: &[Entry],
    locale: Locale,
    format: NumberFormat,
    mut before: Vec<ShownEntry>,
) -> Vec<ShownEntry> {
    let word = OnceCell::new();
    let word = || word.get_or_init(|| approximately(locale)).as_str();
    let shown = history.iter().rev().map(|entry| {
        let has_ended = entry.outcome().is_some();
        let known = before.iter().position(|shown| {
            (shown.id, shown.has_ended) == (entry.id(), has_ended)
                && (shown.locale, shown.format) == (locale, format)
        });
        known.map_or_else(
            || {
                let (lines, formula) = lines_of(entry, locale, format);
                ShownEntry {
                    id: entry.id(),
                    has_ended,
                    locale,
                    format,
                    name: entry::text(entry, format, word()).into(),
                    lines,
                    formula,
                }
            },
            |known| before.swap_remove(known),
        )
    });
    shown.collect()
}

impl ShownEntry {
    /// The identity of the entry.
    pub(crate) const fn id(&self) -> GroupId {
        self.id
    }

    /// The text that names the entry.
    #[cfg(test)]
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the entry shows its value with the conditions, or else its formula, in
    /// part. `laid` says that of the formula in each of its lines, as
    /// [`MathView::is_shortened`] does. `None` when one of them is not laid out.
    pub(crate) fn is_shortened(&self, of_value: bool, laid: &[Option<bool>]) -> Option<bool> {
        let lines = self.lines.iter().enumerate();
        let mut lines = lines.filter(|(at, _)| match of_value {
            true => *at > self.formula,
            false => *at == self.formula,
        });
        lines.try_fold(false, |is_shortened, (at, line)| {
            let own = match line {
                Line::Formula(_) => laid.get(at).copied().flatten()?,
                Line::Text(_, _, is_cut) => *is_cut,
            };
            Some(is_shortened || own)
        })
    }

    /// The control of the entry at `position` in the list, from 0.
    pub(crate) fn view(&self, position: usize, is_selected: bool) -> View<Part> {
        let entry = HistoryEntry {
            id: self.id,
            name: Arc::clone(&self.name),
            position,
            is_selected,
        };
        let lines = self.lines.iter().map(|line| match line {
            Line::Formula(formula) => Part::Math(formula.clone()),
            Line::Text(text, color, _) => {
                // On the ground of what is selected only these two can be read.
                let color = match color {
                    ColorToken::Text | ColorToken::TextSecondary => *color,
                    _ if is_selected => ColorToken::Text,
                    _ => *color,
                };
                Part::Label(Label::new(text.as_str()).color(color))
            }
        });
        let lines = (0..).zip(lines);
        lines.fold(
            View::new(entry_key(self.id), Part::Entry(entry)),
            |view, (key, line)| view.child(View::new(Key::new(key), line)),
        )
    }
}

/// The key of the control of the entry `id` in the list.
pub(crate) const fn entry_key(id: GroupId) -> Key {
    Key::new(id.first().get())
}

/// The word before a rounded number in the language `locale`.
pub(crate) fn approximately(locale: Locale) -> String {
    texts(locale)(MessageId::CalcApproximately, "approximately")
}

/// The lines of `entry`: what it computed unless that is a plain evaluation, its
/// formula, and its value with the conditions or, without a value, how it ended. A
/// value that is a number is written in `format`. With them, which one is the formula.
fn lines_of(entry: &Entry, locale: Locale, format: NumberFormat) -> (Vec<Line>, usize) {
    let text = texts(locale);
    let mut lines = Vec::new();
    let operation = Operation::of(entry);
    if operation != Some(Operation::Eval) {
        let name = operation.map_or_else(
            || format!("{} {}", entry.operation().name(), entry.variable()),
            |operation| {
                let (message, english) = operation.label();
                text(message, english)
            },
        );
        let color = ColorToken::TextSecondary;
        lines.push(Line::text(&name, MOST_OF_OPERATION, color));
    }
    let formula_at = lines.len();
    let items = entry.input().content();
    let start = input_start(entry.operation());
    lines.push(PresentationTree::of_structure(&items, start).map_or_else(
        || {
            let written = PresentationTree::of_line(&items, start).linear_text();
            let written = entry::escape(&written);
            Line::text(&written, MOST_OF_FORMULA.items, ColorToken::Text)
        },
        |tree| {
            let name = tree.linear_text();
            formula(tree, name, locale)
        },
    ));
    let item = entry::shown_item(entry);
    let is_equal = matches!(
        operation,
        Some(Operation::Eval | Operation::FactorX | Operation::ExpandX | Operation::Fexpr)
    );
    let value = item
        .as_ref()
        .and_then(|item| value_lines(item, is_equal, locale, format));
    lines.extend(value.unwrap_or_else(|| {
        let color = match item.as_ref().map(|item| &item.content) {
            Some(Content::Error { .. } | Content::ErrorAt { .. } | Content::Unreadable(_)) => {
                ColorToken::Error
            }
            None if entry.outcome().is_none() => ColorToken::TextSecondary,
            None => ColorToken::Error,
            Some(_) => ColorToken::Text,
        };
        let line = |text: &str, most| Line::text(text, most, color);
        // A value that is too deep to be set with its conditions has them too. One
        // that is cut is too long for its line as well, with its head and its end.
        let each = MOST_OF_CONDITIONS.items / 2;
        let details = item
            .iter()
            .flat_map(|item| item.details_within(Freshness::Current, each));
        let (outcome, is_rounded) = entry::outcome(entry, format);
        let mut outcome = entry::escape(&outcome);
        if is_rounded {
            outcome = say_rounded(&outcome, &approximately(locale));
        }
        let first = line(&outcome, MOST_OF_FORMULA.items);
        core::iter::once(first)
            .chain(details.map(|text| line(&entry::escape(&text), each)))
            .collect()
    }));
    (lines, formula_at)
}

/// The line of the formula `tree` with the name `name`.
fn formula(tree: PresentationTree, name: String, locale: Locale) -> Line {
    Line::Formula(MathView::within(tree, name, locale, MOST_OF_FORMULA))
}

/// The lines of the value that `item` has, after the sign `=` when it
/// `is_equal` to the formula above, and of the conditions of the value. A number is
/// written in `format`, and a rounded one stands after ≈ in place of the sign, since it
/// is not equal. `None` for an item that is no value.
fn value_lines(
    item: &DisplayItem,
    is_equal: bool,
    locale: Locale,
    format: NumberFormat,
) -> Option<Vec<Line>> {
    let parts = item.parts_in(format).ok()?;
    let (value, conditions) = parts.split_first()?;
    let tree = value.tree();
    let rounded = value.number().filter(|number| number.is_rounded());
    let is_equal = is_equal && rounded.is_none();
    let sign = if is_equal { "= " } else { "" };
    let name = |text: &str| format!("{sign}{text}");
    let mut lines = vec![match tree.root().kind() {
        // It is no formula, so nothing in it can be left out.
        NodeKind::Text(text) => {
            let text = name(&entry::escape(text));
            Line::text(&text, MOST_OF_FORMULA.items, ColorToken::Text)
        }
        _ => {
            let name = rounded.map_or_else(
                || name(&tree.linear_text()),
                |number| format!("{} {}", approximately(locale), number.linear_text()),
            );
            let tree = if is_equal {
                after_equals(tree).ok()?
            } else {
                tree.clone()
            };
            formula(tree, name, locale)
        }
    }];
    let (conditions, name) = conditions_among(conditions, locale);
    if conditions.is_empty() {
        return Some(lines);
    }
    let rows = conditions.iter().map(|(word, node)| after_word(word, node));
    let rows = rows.collect::<Result<_, _>>().ok()?;
    // A single one is a list too, because no part of a condition is left out.
    let conditions = NodeKind::ConditionList(rows);
    let conditions = presentation::Node::new(conditions, Origin::Frame).ok()?;
    lines.push(Line::Formula(MathView::within(
        PresentationTree::new(conditions),
        name,
        locale,
        MOST_OF_CONDITIONS,
    )));
    Some(lines)
}

/// The conditions and the assumptions of the value that `item` has, in linear
/// text and cut to be named below the input line, or `None` when it has none.
pub(crate) fn conditions_of(item: &DisplayItem, locale: Locale) -> Option<String> {
    let parts = item.parts().ok()?;
    let (_, name) = conditions_among(parts.get(1..)?, locale);
    (!name.is_empty()).then(|| within(&name, MOST_LEFT_OUT))
}

/// Each condition and each assumption of `parts`, the parts of a result after its
/// value, with the word before it, and the escaped text of all of them together.
fn conditions_among(
    parts: &[ResultPart],
    locale: Locale,
) -> (Vec<(String, &presentation::Node)>, String) {
    let text = texts(locale);
    let mut conditions = Vec::new();
    let mut name = String::new();
    for part in parts {
        let root = part.tree().root();
        let nodes = match root.kind() {
            NodeKind::ConditionList(nodes) => nodes.as_slice(),
            _ => core::slice::from_ref(root),
        };
        for (at, node) in nodes.iter().enumerate() {
            let word = match part.role() {
                _ if at > 0 => text(MessageId::CalcConditionAnd, "and"),
                ResultRole::Assumptions => text(MessageId::CalcAssuming, "assuming"),
                _ => text(MessageId::CalcConditionIf, "if"),
            };
            let written = PresentationTree::new(node.clone()).linear_text();
            let written = entry::escape(&written);
            let space = if name.is_empty() { "" } else { " " };
            name.push_str(&format!("{space}{word} {written}"));
            conditions.push((word, node));
        }
    }
    (conditions, name)
}

/// The formula `= value`. A line of it can break wherever one of `value` can.
fn after_equals(value: &PresentationTree) -> Result<PresentationTree, TooDeep> {
    let equals = NodeKind::Operator(Operator::infix(Symbol::Equal));
    let equals = presentation::Node::new(equals, Origin::Frame)?;
    let row = NodeKind::Row(vec![equals, value.root().clone()]);
    presentation::Node::new(row, Origin::Frame).map(PresentationTree::new)
}

/// The condition `node` after `word`.
fn after_word(word: &str, node: &presentation::Node) -> Result<presentation::Node, TooDeep> {
    let word = NodeKind::Badge(format!("{word} "));
    let word = presentation::Node::new(word, Origin::Frame)?;
    let row = NodeKind::Row(vec![word, node.clone()]);
    presentation::Node::new(row, Origin::Frame)
}

/// `text` within `most` characters; a longer one ends with ` ...`.
fn within(text: &str, most: usize) -> String {
    const CUT: &str = " ...";
    if text.chars().nth(most).is_none() {
        return text.to_string();
    }
    let kept = most.saturating_sub(CUT.len());
    text.chars().take(kept).chain(CUT.chars()).collect()
}

/// The list of the history: a named scroll list of the entries, which brings
/// the selected one into view.
///
/// While it shows its start, it stays there when an entry comes in, and
/// otherwise the entries in view stay where they are.
#[derive(Clone, Debug)]
pub struct HistoryList {
    count: usize,
    selected: Option<GroupId>,
    steps: Vec<(u64, ScrollStep)>,
}

impl HistoryList {
    /// The list of `count` entries with the selected entry `selected` that applies
    /// those of the numbered `steps` that are new to it.
    pub(crate) fn new(
        count: usize,
        selected: Option<GroupId>,
        steps: impl IntoIterator<Item = (u64, ScrollStep)>,
    ) -> HistoryList {
        HistoryList {
            count,
            selected,
            steps: steps.into_iter().collect(),
        }
    }

    /// The selected entry.
    pub(crate) const fn selected(&self) -> Option<GroupId> {
        self.selected
    }

    /// The place that the list asks for after `steps` from `place`. A step beyond
    /// an end of the history does not add up when the list shows that end.
    fn after(place: ListPlace, steps: impl Iterator<Item = ScrollStep>) -> ListAnchor {
        // The list moves by whole pixels, and a page shows all that comes next.
        let pixels = place.viewport.units().div_euclid(Fx::UNITS_PER_PIXEL);
        let page = Fx::from_pixels(pixels).filter(|page| *page > Fx::ZERO);
        let page = page.unwrap_or(DEFAULT_SCROLL_PAGE_STEP);
        let back = |length: Fx| Fx::ZERO.checked_sub(length).unwrap_or(Fx::ZERO);
        let (mut place, mut moved) = (place, Fx::ZERO);
        for step in steps {
            let length = match step {
                ScrollStep::Start => {
                    let anchor = ListAnchor::default();
                    (place.anchor, place.at_start, place.at_end) = (anchor, true, false);
                    moved = Fx::ZERO;
                    continue;
                }
                ScrollStep::LineUp => back(DEFAULT_SCROLL_LINE_STEP),
                ScrollStep::LineDown => DEFAULT_SCROLL_LINE_STEP,
                ScrollStep::PageUp => back(page),
                ScrollStep::PageDown => page,
            };
            moved = moved.checked_add(length).unwrap_or(moved);
            if place.at_start {
                moved = moved.max(Fx::ZERO);
            }
            if place.at_end {
                moved = moved.min(Fx::ZERO);
            }
        }
        if place.at_start && moved == Fx::ZERO {
            ListAnchor::default()
        } else {
            place.anchor.moved_up(moved)
        }
    }
}

impl<B: JobBackend> Control<Calculator<B>> for HistoryList {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("history")
    }

    fn layout(&self, state: &State) -> Node<'_> {
        let ListState { place, last_step } = state.list();
        // A new list takes none of the steps from before.
        let steps = self
            .steps
            .iter()
            .filter(|(number, _)| last_step.is_some_and(|last| *number > last));
        let anchor = HistoryList::after(place, steps.map(|&(_, step)| step));
        let list = ScrollList::new(anchor).spacing(Space::Xs);
        Node::ScrollList(list.reveal(self.selected.map(entry_key)))
    }

    fn listed(&self, place: ListPlace, state: &mut State) {
        let last = self.steps.last().map(|(number, _)| *number);
        let last_step = last.or(state.list().last_step).or(Some(0));
        state.set_list(ListState { place, last_step });
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_label(HISTORY_NAME);
        node.set_size_of_set(self.count);
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}

/// An entry of the history: its lines below each other, on the ground of what is
/// selected when it is the selected one.
///
/// It has the focus while it is selected, and hands the keys that move in the
/// history to the calculator, with its identity, and what is typed to the input
/// line.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    id: GroupId,
    name: Arc<str>,
    position: usize,
    is_selected: bool,
}

impl HistoryEntry {
    /// The identity of the entry.
    pub const fn id(&self) -> GroupId {
        self.id
    }
}

impl<B: JobBackend> Control<Calculator<B>> for HistoryEntry {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("history-entry")
    }

    fn bindings(&self) -> &'static [Binding] {
        HISTORY_ENTRY_BINDINGS
    }

    fn handle(
        &self,
        _: Phase,
        command: &Command,
        cx: &mut Context<'_, Calculator<B>, State>,
    ) -> Handling {
        if cx.is_outdated() || !self.is_selected {
            // An earlier key may have moved the selection, and the focus follows
            // it only after the round. Or it has moved the focus here, and the
            // entry is selected and in view only after the round.
            cx.defer();
            return Handling::Unhandled;
        }
        let place = FocusPlace::Entry(self.id);
        if let Command {
            id: INSERT_TEXT,
            text: Some(typed),
        } = *command
        {
            // Typing goes on in the input line, and leaves the selection.
            cx.message(Action::Edit(Edit::TypeChar(typed)));
        } else if let Some(to) = history_move(command) {
            cx.message(Action::History(place, to));
        } else if matches!(command.id, REUSE_RESULT | REUSE_INPUT | DELETE_ENTRY) {
            cx.message(Action::AtEntry(self.id, command.id));
        } else {
            return Handling::Unhandled;
        }
        Handling::Handled
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, Calculator<B>, State>) {
        // What loses the focus changes nothing, because what gets it does.
        if holds {
            cx.message(Action::FocusCame(FocusPlace::Entry(self.id)));
        }
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let lines = Grid::weighted(&[1]).padding(Space::Xs).row_gap(Space::Xs);
        Node::Grid(lines.painted())
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::ListItem);
        node.set_label(&*self.name);
        node.set_position_in_set(self.position);
        node.set_selected(self.is_selected);
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        if self.is_selected {
            let rect = Rect::new(Point::default(), cx.size());
            cx.fill_rect(rect, ColorToken::Selection);
            cx.stroke_rect(rect, SizeToken::BorderWidth, ColorToken::FocusRing);
        }
    }
}

/// A place in the window that the keys go to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FocusPlace {
    /// The input line.
    #[default]
    Line,
    /// The result, of which a part is selected.
    Result,
    /// An entry of the history, which is selected.
    Entry(GroupId),
}

impl FocusPlace {
    /// The entry of the history, if it is one.
    pub const fn entry(self) -> Option<GroupId> {
        match self {
            FocusPlace::Entry(id) => Some(id),
            FocusPlace::Line | FocusPlace::Result => None,
        }
    }
}

/// Where the user is in the window, and what a key means that was pressed before
/// the focus followed.
///
/// The keys of one round are all dispatched with the focus from before the round,
/// but each has to do what it would do in a round of its own. So a key comes
/// with the place where it was pressed and counts there, unless the selection has
/// left that place since: then it counts where the selection is now.
#[derive(Debug, Default)]
pub(crate) struct Selection {
    place: FocusPlace,
    /// The places that the selection left since the focus followed it.
    left: Vec<FocusPlace>,
    /// The first entry in view, unless the list shows its start.
    first: Option<GroupId>,
    /// How far the selected entry reaches above the list and below it.
    beyond: Option<(GroupId, [Fx; 2])>,
}

impl Selection {
    /// Where the user is.
    pub(crate) const fn place(&self) -> FocusPlace {
        self.place
    }

    /// The selected entry of the history.
    pub(crate) const fn entry(&self) -> Option<GroupId> {
        self.place.entry()
    }

    /// The place where a key counts that was pressed at `place`.
    pub(crate) fn at(&self, place: FocusPlace) -> FocusPlace {
        if self.left.contains(&place) {
            self.place
        } else {
            place
        }
    }

    /// Goes to `to` after a key that counted at `from`.
    pub(crate) fn go(&mut self, from: FocusPlace, to: FocusPlace) {
        if from != to && !self.left.contains(&from) {
            self.left.push(from);
        }
        self.place = to;
    }

    /// Goes to the input line, from wherever the selection is.
    pub(crate) fn clear(&mut self) {
        self.go(self.place, FocusPlace::Line);
    }

    /// The focus came to `place`, which is told after all keys of the round. No
    /// earlier key of the round has led away from there: a key that moves the focus
    /// waits for the next round when one before it did something.
    pub(crate) const fn focus_came(&mut self, place: FocusPlace) {
        self.place = place;
    }

    /// The focus is where the selection is.
    pub(crate) fn focus_followed(&mut self) {
        self.left.clear();
    }

    /// The list was laid out at `place`, with the entry `selected` in view.
    /// `history` has its entries.
    pub(crate) fn laid_out(
        &mut self,
        place: &ListPlace,
        selected: Option<GroupId>,
        history: &[Entry],
    ) {
        let first = place.anchor.key.filter(|_| !place.at_start);
        let mut ids = history.iter().map(Entry::id);
        self.first = ids.find(|id| Some(entry_key(*id)) == first);
        self.beyond = selected.zip(place.revealed).map(|(id, (top, height))| {
            let above = Fx::ZERO.checked_sub(top).unwrap_or(Fx::ZERO);
            let bottom = top.checked_add(height).unwrap_or(top);
            let below = bottom.checked_sub(place.viewport).unwrap_or(Fx::ZERO);
            (id, [above.max(Fx::ZERO), below.max(Fx::ZERO)])
        });
    }

    /// The first entry in view of those in `history`.
    pub(crate) fn first_in_view(&self, history: &[Entry]) -> Option<GroupId> {
        let mut ids = history.iter().map(Entry::id);
        ids.find(|id| Some(*id) == self.first)
            .or_else(|| history.last().map(Entry::id))
    }

    /// The step that shows more of the entry `id` before the selection moves on
    /// to the entry that is `to` of it, or `None` when it shows its end there. The
    /// next key in the entry comes after the next layout, because the entry puts
    /// off a key that comes after another one.
    pub(crate) fn step_inside(&self, id: GroupId, to: HistoryMove) -> Option<ScrollStep> {
        let (known, [above, below]) = self.beyond?;
        let (beyond, step) = match to {
            HistoryMove::Newer => (above, ScrollStep::LineUp),
            HistoryMove::Older => (below, ScrollStep::LineDown),
            HistoryMove::Scroll(_) => return None,
        };
        (known == id && beyond > Fx::ZERO).then_some(step)
    }
}

/// How `command` moves in the history, if it does.
pub(crate) fn history_move(command: &Command) -> Option<HistoryMove> {
    Some(match command.id {
        MOVE_UP => HistoryMove::Newer,
        MOVE_DOWN => HistoryMove::Older,
        SCROLL_UP => HistoryMove::Scroll(ScrollStep::LineUp),
        SCROLL_DOWN => HistoryMove::Scroll(ScrollStep::LineDown),
        SCROLL_PAGE_UP => HistoryMove::Scroll(ScrollStep::PageUp),
        SCROLL_PAGE_DOWN => HistoryMove::Scroll(ScrollStep::PageDown),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
