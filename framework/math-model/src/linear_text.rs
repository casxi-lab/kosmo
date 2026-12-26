//! The linear text of a formula: the templates written as characters, with
//! the brackets that this needs.
//!
//! There is one writer for all uses, so what is shown, what is copied and what
//! kalyx reads differ only in the holes and in the digits of numbers that
//! [`Writing`] names. It writes every state, an unfinished or a wrong one too.
//!
//! Brackets are written in two places, judged on the operation tree from the
//! innermost template outwards:
//!
//! - around what a slot holds, when its characters are not a single operand,
//!   or are an exponent with an exponent of their own;
//! - around a whole template, the base of a superscript included, when it
//!   would read differently beside what stands around it: as the base of a
//!   power, as the right operand of `*`, `/` or `^`, under a unary minus, next
//!   to something that its first or last characters would join, or at the start
//!   of a condition when its first characters are the word `true` or `false`
//!   or a call that is a condition, which would be the whole condition.
//!
//! A complete formula reads back from its text as it is. Some formulas that
//! are not complete have no text that does, among them:
//!
//! - one with brackets that do not pair in a slot, whose template gets brackets
//!   in the first place only, or in the line itself, where brackets around a
//!   template can pair with a surplus one;
//! - one with a name directly before a template that is written in brackets:
//!   the two read as a call;
//! - a condition that starts with `true`, `false` or a call that is a
//!   condition, with a superscript on it, when the two are written in
//!   brackets: they are the whole condition only outside of brackets.

mod brackets;
mod read;

use alloc::collections::BTreeMap;
use core::ops::Range;

use crate::parse::{parse, tokens_of};
use crate::structure::{Fragment, Item, NodeId, Place, Position};
use crate::template::LinearForm;
use crate::tree::{Items, Start};
use crate::{Hole, HoleKind, TokenKind};
use brackets::Bracketed;

pub(crate) use brackets::brackets_pair;
pub(crate) use read::with_templates;

/// What stands for a hole in the text that is shown.
const HOLE: char = '\u{25a1}';

/// What a linear text is for, which decides how holes and numbers are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Writing {
    /// For the screen and for screen readers: `□` for each hole, those of an
    /// invalid formula too.
    Shown,
    /// For the clipboard and for text that is not shown as a formula:
    /// nothing for a hole.
    Copied,
    /// For kalyx: nothing for a hole, and a number that starts with a point
    /// gets a `0` before it, and one that ends with a point loses it, so `.5`
    /// is `0.5` and `1.` is `1`.
    Converted,
}

/// What a part of a linear text is.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartKind {
    /// A token of a block.
    Token(TokenKind),
    /// A space of a block.
    Space,
    /// The `□` of a hole.
    Hole(HoleKind),
    /// The sign of a template, such as the `/` of a fraction.
    Sign,
    /// A bracket that the block does not hold.
    Bracket,
}

/// A part of a linear text with the items that it stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPart {
    /// What it is.
    pub kind: PartKind,
    /// Its bytes in the text, never empty.
    pub bytes: Range<usize>,
    /// The items: those of a token or a space, the item of a template for its
    /// sign, and all that the brackets enclose for each of the two. A hole has
    /// none and stands at its place.
    pub items: Fragment,
}

/// The linear text of a formula, from [`linear_text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinearText {
    text: String,
    parts: Vec<TextPart>,
    /// Each position with the byte at which it stands, in the order of the
    /// text. Where several stand at one byte, those of what ends there come
    /// first and those of what starts there last, the innermost at the end.
    places: Vec<(Position, usize)>,
    /// For each slot, the block and the item of its template.
    around: BTreeMap<NodeId, Position>,
    line: Fragment,
}

impl LinearText {
    /// The text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text alone.
    pub fn into_text(self) -> String {
        self.text
    }

    /// The parts, in order. They cover the text without gaps.
    pub fn parts(&self) -> &[TextPart] {
        &self.parts
    }

    /// The byte at which `position` stands in the text: before the holes at
    /// it and before the brackets that open there. `None` when the formula
    /// does not have the position.
    pub fn offset(&self, position: Position) -> Option<usize> {
        let place = self.places.iter().find(|(place, _)| *place == position);
        place.map(|&(_, byte)| byte)
    }

    /// The part of the formula that `bytes` of the text stand for, or `None`
    /// when they run backwards or past the end of the text.
    ///
    /// Bytes that are not empty stand for the items from the part with the
    /// first of them to the part with the last, so a range that starts or ends
    /// inside a part grows to its edge. When the two parts lie in different
    /// blocks, the items are those of the innermost block around both, with
    /// whole templates.
    ///
    /// An empty range stands for the position at its byte. When several stand
    /// there, it is the one directly before what is written next: in `1+2/3`
    /// the start of the numerator at byte 2 and the end of the line at the
    /// end. Inside a part it is the position before the part, and after a hole
    /// the one before the hole.
    pub fn place(&self, bytes: &Range<usize>) -> Option<Place> {
        if bytes.start > bytes.end || bytes.end > self.text.len() {
            return None;
        }
        let first = self
            .parts
            .iter()
            .find(|part| part.bytes.contains(&bytes.start));
        if bytes.is_empty() {
            let byte = first.map_or(bytes.start, |part| part.bytes.start);
            let place = self.places.iter().rfind(|&&(_, at)| at <= byte);
            return place.map(|&(position, _)| Place::Position(position));
        }
        let first = first?;
        let last = self
            .parts
            .iter()
            .find(|part| part.bytes.start < bytes.end && bytes.end <= part.bytes.end)
            .unwrap_or(first);
        Some(Place::Fragment(self.around_both(first.items, last.items)))
    }

    /// The characters of the text that `place` is about, from the first up to
    /// the one after the last, counted from 0. A position gives an empty range
    /// where it stands. `None` for the whole line, and for a place that the
    /// formula does not have. The brackets that the text adds around a template
    /// or a base count when they are around nothing but the items; those around
    /// more than the items and those around what a slot holds do not.
    ///
    /// Items are counted within one block, where a template is one. A reader who
    /// sees the line as characters counts these.
    pub fn characters(&self, place: Place) -> Option<Range<usize>> {
        let count = |byte| Some(self.text.get(..byte)?.chars().count());
        match place {
            Place::Line => None,
            Place::Position(position) => {
                let at = count(self.offset(position)?)?;
                Some(at..at)
            }
            Place::Fragment(fragment) => {
                let block = fragment.block();
                let byte = |index| self.offset(Position { block, index });
                let (mut start, mut end) = (byte(fragment.start())?, byte(fragment.end())?);
                let is_around_more = |part: &&TextPart| {
                    let items = part.items;
                    let is_within =
                        fragment.start() <= items.start() && items.end() <= fragment.end();
                    part.kind == PartKind::Bracket && items.block() == block && !is_within
                };
                // Those that open at the start and those that close at the end.
                for part in self.parts.iter().filter(is_around_more) {
                    if part.bytes.start == start && part.bytes.end <= end {
                        start = part.bytes.end;
                    }
                }
                for part in self.parts.iter().rev().filter(is_around_more) {
                    if part.bytes.end == end && start <= part.bytes.start {
                        end = part.bytes.start;
                    }
                }
                Some(count(start)?..count(end)?)
            }
        }
    }

    /// The items of the innermost block around two fragments that cover both.
    fn around_both(&self, one: Fragment, other: Fragment) -> Fragment {
        let mut outer = Some(one);
        while let Some(one) = outer {
            let mut inner = Some(other);
            while let Some(other) = inner {
                if one.block() == other.block() {
                    let start = one.start().min(other.start());
                    return Fragment::between(one.block(), start, one.end().max(other.end()));
                }
                inner = self.template_around(other);
            }
            outer = self.template_around(one);
        }
        self.line
    }

    /// The template in whose slot `fragment` lies, as an item of its block.
    fn template_around(&self, fragment: Fragment) -> Option<Fragment> {
        let at = self.around.get(&fragment.block())?;
        Some(Fragment::between(at.block, at.index, at.index + 1))
    }
}

/// Writes the items of a block with the slots of its templates as one line of
/// characters.
///
/// Read from the same start symbol, the text of a complete formula has the
/// operations of the formula, as
/// [`same_operations`](crate::OperationTree::same_operations) compares them.
/// The text of a formula without a template is its characters, with what
/// `writing` adds for holes and numbers.
///
/// ```
/// use kosmo_math_model::{Snapshot, Start, Writing, linear_text};
///
/// let line = Snapshot::read_templates("((x + 1)/2)^x", Start::Input)?.unwrap();
/// // A superscript on a pair of brackets, which hold a fraction.
/// assert_eq!(line.items().len(), 4);
/// let text = linear_text(&line.content(), Start::Input, Writing::Copied);
/// assert_eq!(text.text(), "((x + 1)/2)^x");
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
///
/// With the feature `call-probes`, which only the command line turns on, each
/// call records the call probe `kosmo-math-model::linear_text` of
/// `kosmo-testkit`; without it no probe code is compiled.
pub fn linear_text(items: &Items<'_>, start: Start, writing: Writing) -> LinearText {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-model::linear_text");
    let tree = parse(items, start);
    let mut writer = Writer {
        bracketed: Bracketed::of(items, &tree),
        holes: BTreeMap::new(),
        writing,
        written: LinearText {
            text: String::with_capacity(items.items().len()),
            parts: Vec::new(),
            places: Vec::new(),
            around: BTreeMap::new(),
            line: Fragment::between(items.block(), 0, items.items().len()),
        },
    };
    if writing == Writing::Shown {
        for &hole in tree.holes() {
            writer
                .holes
                .entry(hole.position.block)
                .or_default()
                .push(hole);
        }
    }
    let mut steps = writer.block(items);
    while let Some(step) = steps.pop() {
        match step {
            Step::Block(items) => steps.extend(writer.block(&items)),
            Step::Place(position) => writer.place(position),
            Step::Token(kind, items, chars) => writer.token(kind, items, &chars),
            Step::Mark(kind, items, c) => writer.mark(kind, items, c),
        }
    }
    writer.written
}

/// Something to write. The steps of a block are kept with the first one last.
enum Step<'a> {
    /// What a slot holds.
    Block(Items<'a>),
    /// Notes where a position stands.
    Place(Position),
    /// A token with its characters.
    Token(TokenKind, Fragment, Vec<char>),
    /// One character that is no token.
    Mark(PartKind, Fragment, char),
}

struct Writer {
    bracketed: Bracketed,
    /// The holes of each block that are written, in reading order.
    holes: BTreeMap<NodeId, Vec<Hole>>,
    writing: Writing,
    written: LinearText,
}

impl Writer {
    /// The steps that write `items`, the first one last.
    fn block<'a>(&mut self, items: &Items<'a>) -> Vec<Step<'a>> {
        let block = items.block();
        let part = |start, end| Fragment::between(block, start, end);
        let mut holes = self.holes.remove(&block).unwrap_or_default();
        // The holes come in reading order, and the sort keeps the order of
        // those at one place.
        holes.sort_by_key(|hole| hole.position.index);
        let mut holes = holes.into_iter().peekable();
        let mut tokens = tokens_of(block, items.items()).into_iter().peekable();
        let mut steps = Vec::with_capacity(2 * items.items().len() + 1);
        let mut inside = 0;
        for index in 0..=items.items().len() {
            if index < inside {
                // The token that covers the item notes its places.
                continue;
            }
            steps.push(Step::Place(Position { block, index }));
            let opened = self.bracketed.templates_from(block, index);
            let mut base = Vec::new();
            while let Some(hole) = holes.next_if(|hole| hole.position.index <= index) {
                let step = Step::Mark(PartKind::Hole(hole.kind), part(index, index), HOLE);
                // The missing base of a superscript stands in its brackets.
                if !opened.is_empty() && hole.kind == HoleKind::MissingOperand {
                    base.push(step);
                } else {
                    steps.push(step);
                }
            }
            for &whole in opened {
                steps.push(Step::Mark(PartKind::Bracket, whole, '('));
            }
            steps.append(&mut base);
            match items.items().get(index) {
                None => {}
                Some(Item::Char(' ')) => {
                    steps.push(Step::Mark(PartKind::Space, part(index, index + 1), ' '));
                }
                Some(&Item::Template(template, kind)) => {
                    // The tokenizer gives a template as a token of its own.
                    let _ = tokens.next_if(|token| token.fragment.start() == index);
                    let item = part(index, index + 1);
                    let sign = |sign| Step::Mark(PartKind::Sign, item, sign);
                    if let LinearForm::AfterBase(after) = kind.linear_form() {
                        steps.push(sign(after));
                    }
                    for (count, slot) in items.slots(template).enumerate() {
                        self.written
                            .around
                            .insert(slot.block(), Position { block, index });
                        if let LinearForm::Between(between) = kind.linear_form()
                            && count > 0
                        {
                            steps.push(sign(between));
                        }
                        let content = Fragment::between(slot.block(), 0, slot.items().len());
                        let bracketed = self.bracketed.slot(slot.block());
                        if bracketed {
                            steps.push(Step::Mark(PartKind::Bracket, content, '('));
                        }
                        steps.push(Step::Block(slot));
                        if bracketed {
                            steps.push(Step::Mark(PartKind::Bracket, content, ')'));
                        }
                    }
                    if let Some(whole) = self.bracketed.template(template) {
                        steps.push(Step::Mark(PartKind::Bracket, whole, ')'));
                    }
                }
                Some(Item::Char(_)) => {
                    // Every other character belongs to a token.
                    if let Some(token) = tokens.next_if(|token| token.fragment.start() == index) {
                        let chars = items
                            .items()
                            .get(token.fragment.range())
                            .unwrap_or_default()
                            .iter()
                            .filter_map(|item| match *item {
                                Item::Char(c) => Some(c),
                                Item::Template(..) => None,
                            })
                            .collect();
                        inside = token.fragment.end();
                        steps.push(Step::Token(token.kind, token.fragment, chars));
                    }
                }
            }
        }
        steps.reverse();
        steps
    }

    /// Notes that `position` stands at the end of what is written.
    fn place(&mut self, position: Position) {
        let byte = self.written.text.len();
        self.written.places.push((position, byte));
    }

    fn token(&mut self, kind: TokenKind, items: Fragment, chars: &[char]) {
        let start = self.written.text.len();
        let padded = self.writing == Writing::Converted && kind == TokenKind::Number;
        if padded && chars.first() == Some(&'.') {
            self.written.text.push('0');
        }
        for (index, &c) in chars.iter().enumerate() {
            if index > 0 {
                self.place(Position {
                    block: items.block(),
                    index: items.start() + index,
                });
            }
            let last = index + 1 == chars.len();
            if !(padded && last && c == '.') {
                self.written.text.push(c);
            }
        }
        self.end_part(PartKind::Token(kind), items, start);
    }

    fn mark(&mut self, kind: PartKind, items: Fragment, c: char) {
        let start = self.written.text.len();
        self.written.text.push(c);
        self.end_part(kind, items, start);
    }

    /// Adds the part of `items` that was written from byte `start` on.
    fn end_part(&mut self, kind: PartKind, items: Fragment, start: usize) {
        let bytes = start..self.written.text.len();
        self.written.parts.push(TextPart { kind, bytes, items });
    }
}

#[cfg(test)]
mod tests;
