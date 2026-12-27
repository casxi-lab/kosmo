//! The presentation trees of a result.

use super::number;
use super::{
    Bounds, DisplayBlock, DisplayBlockError, Node, NodeKind, Opened, PresentationTree, Shortened,
};
use crate::display::{Content, DisplayItem, MAX_DISPLAY_BYTES, ValueKind, beginning, parts_of};
use crate::number_format::{DecimalNumber, NumberFormat};
use crate::{Fragment, Origin};

/// What a [`ResultPart`] says about the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ResultRole {
    /// It is the value, of this kind.
    Value(ValueKind),
    /// It is the condition under which the value holds.
    Condition,
    /// It is the assumptions that the value was computed under.
    Assumptions,
}

/// A value, its condition or its assumptions in two dimensions: the display
/// text as a block and the tree that is made of it. The origins of the tree
/// are about this block alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultPart {
    role: ResultRole,
    block: DisplayBlock,
    tree: PresentationTree,
    cut_from: Option<usize>,
    number: Option<DecimalNumber>,
}

impl ResultPart {
    /// What the part says about the result.
    pub const fn role(&self) -> ResultRole {
        self.role
    }

    /// The characters of the part: only the beginning of its text when
    /// [`ResultPart::cut_from`] says so. [`Content::copied_text`] gives the
    /// whole texts of all parts together.
    pub const fn block(&self) -> &DisplayBlock {
        &self.block
    }

    /// The tree of the part.
    pub const fn tree(&self) -> &PresentationTree {
        &self.tree
    }

    /// The number that the tree shows in another notation than the exact text,
    /// which [`ResultPart::block`] has, or `None` when the tree shows that text. The
    /// tree of a [rounded](DecimalNumber::is_rounded) number starts with ≈, and
    /// whoever writes the part as text has to say that it is rounded.
    pub const fn number(&self) -> Option<&DecimalNumber> {
        self.number.as_ref()
    }

    /// The length of the whole text in bytes when the block holds only its
    /// beginning, which whoever shows the part has to say.
    pub const fn cut_from(&self) -> Option<usize> {
        self.cut_from
    }

    /// The part with the beginning of `text` within `bound` bytes.
    fn new(role: ResultRole, text: &str, bound: usize) -> Result<ResultPart, DisplayBlockError> {
        let shown = beginning(text, bound);
        let block = DisplayBlock::new(shown)?;
        let items = block.items();
        let cut_from = (shown.len() < text.len()).then_some(text.len());
        let tree = match role {
            // The beginning of a formula can be another formula.
            _ if cut_from.is_some() => PresentationTree::of_text(&items),
            ResultRole::Value(kind) => match kind.start() {
                Some(start) => PresentationTree::of_line(&items, start),
                None => PresentationTree::of_text(&items),
            },
            ResultRole::Condition => PresentationTree::of_condition(&items),
            ResultRole::Assumptions => of_assumptions(&block),
        };
        Ok(ResultPart {
            role,
            block,
            tree,
            cut_from,
            number: None,
        })
    }

    /// The part with the number that its text is, if it is one, in `format`.
    fn written(mut self, format: NumberFormat) -> ResultPart {
        let Some(number) = number_of(self.role, self.block.text(), self.cut_from, format) else {
            return self;
        };
        let whole = Fragment::between(
            self.block.items().block(),
            0,
            self.block.items().items().len(),
        );
        if let Some(tree) = number::tree_of(&number, Origin::Fragment(whole)) {
            self.tree = tree;
            self.number = Some(number);
        }
        self
    }
}

impl DisplayItem {
    /// What the item shows in two dimensions: a part for a value, then one
    /// for its condition and one for its assumptions, each only when the
    /// value has them, as [`DisplayItem::lines`] has a line for each. An item
    /// that is no value has no parts, and its lines show it.
    ///
    /// - A value of a kind that is [read back](ValueKind::start) is read from
    ///   the start symbol of its kind. Every other value is one
    ///   [`NodeKind::Text`], also when its text happens to be a formula: it
    ///   would no longer say what it is.
    /// - The conditions that an outermost `and` joins are a
    ///   [`NodeKind::ConditionList`], and so are several assumptions, each of
    ///   which is a [`NodeKind::Text`].
    /// - A part holds the same text as its line: all parts together have at
    ///   most [`MAX_DISPLAY_BYTES`] bytes. One that is cut is a
    ///   [`NodeKind::Text`], as is one that [`PresentationTree::of_line`]
    ///   gives up.
    ///
    /// A control character in what a part holds is an error, and the lines
    /// show the item alone. An item that is read from an output line has
    /// none.
    ///
    /// The value is as its exact text has it. [`DisplayItem::parts_in`] writes a
    /// number in another notation.
    ///
    /// ```
    /// use kosmo_math_model::display::{Answer, Content, DisplayItem, ValueKind};
    /// use kosmo_math_model::presentation::{NodeKind, ResultRole};
    /// use kosmo_math_model::version::Versions;
    ///
    /// let item = DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Answer(Answer {
    ///         kind: ValueKind::FunctionValue,
    ///         text: "log(x) + log(y)".to_string(),
    ///         condition: Some("and(x != 0, y != 0)".to_string()),
    ///         assumptions: None,
    ///     }),
    /// };
    /// let parts = item.parts()?;
    /// let roles: Vec<ResultRole> = parts.iter().map(|part| part.role()).collect();
    /// assert_eq!(
    ///     roles,
    ///     [ResultRole::Value(ValueKind::FunctionValue), ResultRole::Condition]
    /// );
    /// let NodeKind::ConditionList(conditions) = parts[1].tree().root().kind() else {
    ///     unreachable!("two conditions");
    /// };
    /// assert_eq!(conditions.len(), 2);
    /// # Ok::<(), kosmo_math_model::presentation::DisplayBlockError>(())
    /// ```
    pub fn parts(&self) -> Result<Vec<ResultPart>, DisplayBlockError> {
        self.parts_in(NumberFormat::default())
    }

    /// The parts of [`DisplayItem::parts`] with a value that is a number in
    /// `format`.
    ///
    /// Only the tree of the value can be another one, when its kind is
    /// [read back](ValueKind::is_input) and its whole text is an integer or a
    /// fraction that [`NumberFormat::write`] writes in another way. One node of
    /// that tree then has the origin of the whole text, the one that shows the
    /// number, and what is in it has none. A rounded number stands after ≈,
    /// which has no origin either. The coefficients of a formula, conditions and
    /// all other values stay as they are, and so does the text of every part:
    /// what is copied is the exact number.
    ///
    /// The places that are [opened](crate::presentation::Opened) in a long value
    /// are those of one tree. Whoever changes the format closes them when the tree
    /// is another one.
    ///
    /// ```
    /// use kosmo_math_model::display::{Content, DisplayItem};
    /// use kosmo_math_model::number_format::{Digits, NumberFormat, NumberNotation};
    /// use kosmo_math_model::version::Versions;
    ///
    /// let item = DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Value("1/3".to_string()),
    /// };
    /// let format = NumberFormat {
    ///     notation: NumberNotation::Decimal,
    ///     digits: Digits::new(6).unwrap_or_default(),
    /// };
    /// let parts = item.parts_in(format)?;
    /// assert_eq!(parts[0].tree().linear_text(), "~ 0.333333");
    /// let number = parts[0].number();
    /// assert!(number.is_some_and(|it| it.is_rounded() && it.linear_text() == "0.333333"));
    /// assert_eq!(parts[0].block().text(), "1/3");
    /// # Ok::<(), kosmo_math_model::presentation::DisplayBlockError>(())
    /// ```
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::parts` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn parts_in(&self, format: NumberFormat) -> Result<Vec<ResultPart>, DisplayBlockError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::parts");
        let texts = self.texts();
        let lengths: Vec<usize> = texts.iter().map(|(_, text)| text.len()).collect();
        let bounds = parts_of(MAX_DISPLAY_BYTES, &lengths);
        let parts = texts.into_iter().zip(bounds);
        parts
            .map(|((role, text), bound)| Ok(ResultPart::new(role, text, bound)?.written(format)))
            .collect()
    }

    /// The number that [`DisplayItem::parts_in`] shows for the value in `format`, or
    /// `None` when it shows the exact text or the item is no value. Whoever writes the
    /// value as text writes this number, and says that it is rounded when
    /// [it is](DecimalNumber::is_rounded).
    ///
    /// ```
    /// use kosmo_math_model::display::{Content, DisplayItem};
    /// use kosmo_math_model::number_format::{NumberFormat, NumberNotation};
    /// use kosmo_math_model::version::Versions;
    ///
    /// let item = |text: &str| DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Value(text.to_string()),
    /// };
    /// let decimal = NumberFormat { notation: NumberNotation::Decimal, ..NumberFormat::DEFAULT };
    /// let number = item("5/4").number_in(decimal);
    /// assert!(number.is_some_and(|it| it.linear_text() == "1.25" && !it.is_rounded()));
    /// assert_eq!(item("5/4").number_in(NumberFormat::DEFAULT), None);
    /// assert_eq!(item("5/4 + x").number_in(decimal), None);
    /// ```
    pub fn number_in(&self, format: NumberFormat) -> Option<DecimalNumber> {
        let texts = self.texts();
        let lengths: Vec<usize> = texts.iter().map(|(_, text)| text.len()).collect();
        let bound = *parts_of(MAX_DISPLAY_BYTES, &lengths).first()?;
        let (role, text) = *texts.first()?;
        let cut_from = (text.len() > bound).then_some(text.len());
        number_of(role, text, cut_from, format)
    }

    /// The texts of the value, its condition and its assumptions, those that the
    /// item has.
    fn texts(&self) -> Vec<(ResultRole, &str)> {
        let mut texts: Vec<(ResultRole, &str)> = Vec::new();
        match &self.content {
            Content::Value(text) => texts.push((ResultRole::Value(ValueKind::Term), text)),
            Content::Answer(answer) => {
                texts.push((ResultRole::Value(answer.kind), &answer.text));
                let condition = answer.condition.iter();
                texts.extend(condition.map(|text| (ResultRole::Condition, text.as_str())));
                let assumptions = answer.assumptions.iter();
                texts.extend(assumptions.map(|text| (ResultRole::Assumptions, text.as_str())));
            }
            Content::State(_)
            | Content::Error { .. }
            | Content::ErrorAt { .. }
            | Content::Unreadable(_) => {}
        }
        texts
    }
}

/// The number in `format` that the whole text `text` of a part of the role `role`
/// is, or `None` when the part shows its text.
fn number_of(
    role: ResultRole,
    text: &str,
    cut_from: Option<usize>,
    format: NumberFormat,
) -> Option<DecimalNumber> {
    let ResultRole::Value(kind) = role else {
        return None;
    };
    // The beginning of a number is another number, and the text of a kind that is
    // not read back only looks like one.
    if cut_from.is_some() || !kind.is_input() {
        return None;
    }
    format.write(text)
}

/// The value among `parts`, the parts of one result, with parts of what is
/// long left out as [`PresentationTree::shortened`] does it.
///
/// The formulas of all parts together have at most as many nodes as
/// [`Bounds::SHOWN`] allows. A condition and assumptions are never shortened,
/// so their nodes count first. The other two bounds are for the value alone: a
/// condition can have more characters or levels, and whoever draws it finds out.
/// A value that is one [`NodeKind::Text`] is no formula: it stays whole and does
/// not count. `None` when there is no value, or when the formulas are beyond the
/// bounds also with as little of the value as can be shown; the lines of the
/// result then show it.
///
/// With the feature `call-probes`, which only the command line turns on, each
/// call records the call probe `kosmo-math-model::shorten` of `kosmo-testkit`;
/// without it no probe code is compiled.
pub fn shorten_value(parts: &[ResultPart], opened: &Opened) -> Option<Shortened> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-model::shorten");
    let is_text = |part: &ResultPart| matches!(part.tree.root().kind(), NodeKind::Text(_));
    let is_value = |part: &ResultPart| matches!(part.role, ResultRole::Value(_));
    let others = parts
        .iter()
        .filter(|part| !is_value(part) && !is_text(part));
    let others = others.map(|part| part.tree.root().count()).sum();
    let bounds = Bounds {
        nodes: Bounds::SHOWN.nodes.checked_sub(others)?,
        ..Bounds::SHOWN
    };
    let value = parts.iter().find(|part| is_value(part))?;
    if is_text(value) {
        return Some(Shortened::whole(value.tree.clone()));
    }
    value.tree.shortened(opened, bounds)
}

/// What kalyx writes between two assumptions.
const BETWEEN: &str = ", ";

/// The assumptions of `block`, each a text of its own.
fn of_assumptions(block: &DisplayBlock) -> PresentationTree {
    let items = block.items();
    let origin = |start, end| Origin::Fragment(Fragment::between(items.block(), start, end));
    let mut start = 0;
    let mut texts = Vec::new();
    for text in block.text().split(BETWEEN) {
        let end = start + text.chars().count();
        texts.push(Node::text(text.to_owned(), origin(start, end)));
        start = end + BETWEEN.len();
    }
    if texts.len() == 1 {
        return PresentationTree::of_text(&items);
    }
    let list = NodeKind::ConditionList(texts);
    Node::new(list, origin(0, items.items().len()))
        .map_or_else(|_| PresentationTree::of_text(&items), PresentationTree::new)
}

#[cfg(test)]
mod tests;
