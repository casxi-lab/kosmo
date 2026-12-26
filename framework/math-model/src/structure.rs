//! Blocks, items, identities, positions and fragments.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::template::{SlotRole, TemplateKind};
use crate::tree::Start;

/// The identity of a block or a template.
///
/// An editing buffer hands out identities in increasing order and never
/// reuses one; its root block takes the first. Characters have no identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u64);

impl NodeId {
    /// The identity of the root block of every buffer.
    pub(crate) const ROOT: NodeId = NodeId(0);

    /// The identity with the number `raw`, for a tree that is not made from
    /// an editing buffer. A buffer numbers its blocks and templates itself:
    /// an identity made here is one of its own only when the number is.
    pub const fn new(raw: u64) -> NodeId {
        NodeId(raw)
    }

    /// The identity as a number.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// One item of a block.
///
/// One-line input holds characters only. Items are added as variants, never
/// changed.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// A character of the character set.
    Char(char),
    /// A template with its identity and kind. It counts as one item of its
    /// block; its slots are blocks of their own.
    Template(NodeId, TemplateKind),
}

/// A place between the items of a block: `index` runs from 0, before the
/// first item, to the number of items, after the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Position {
    /// The block.
    pub block: NodeId,
    /// The place between its items.
    pub index: usize,
}

/// A half-open range of items of one block. Fragments are copied into other
/// lines and mark the parts of a line that a diagnostic is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fragment {
    block: NodeId,
    start: usize,
    end: usize,
}

impl Fragment {
    /// The items of `block` in `range`, or `None` when the range runs
    /// backwards.
    pub fn new(block: NodeId, range: Range<usize>) -> Option<Fragment> {
        (range.start <= range.end).then_some(Fragment {
            block,
            start: range.start,
            end: range.end,
        })
    }

    /// The items of `block` between two places, in either order.
    pub(crate) fn between(block: NodeId, one: usize, other: usize) -> Fragment {
        Fragment {
            block,
            start: one.min(other),
            end: one.max(other),
        }
    }

    /// The block.
    pub const fn block(self) -> NodeId {
        self.block
    }

    /// The index of the first item.
    pub const fn start(self) -> usize {
        self.start
    }

    /// The index after the last item.
    pub const fn end(self) -> usize {
        self.end
    }

    /// The item range, `start()..end()`.
    pub const fn range(self) -> Range<usize> {
        self.start..self.end
    }

    /// The number of items.
    pub const fn len(self) -> usize {
        self.end - self.start
    }

    /// Whether the fragment holds no item.
    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// Where in a line something lies that is about a part of it, such as an
/// error of a computation.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// The whole line, for an error about no single part of it.
    Line,
    /// The items of a fragment.
    Fragment(Fragment),
    /// The place between two items, such as the end of the line.
    Position(Position),
}

/// A selection: an anchor and an active end in the same block, which are
/// never equal. The cursor is the active end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Selection {
    anchor: Position,
    active: Position,
}

impl Selection {
    pub(crate) const fn new(anchor: Position, active: Position) -> Selection {
        Selection { anchor, active }
    }

    /// The end that stays when the selection is extended.
    pub const fn anchor(self) -> Position {
        self.anchor
    }

    /// The end that moves when the selection is extended; the cursor.
    pub const fn active(self) -> Position {
        self.active
    }

    /// The selected items, from the earlier end to the later one.
    pub fn fragment(self) -> Fragment {
        Fragment::between(self.anchor.block, self.anchor.index, self.active.index)
    }
}

/// Where a slot is: what it is for, and the place of its template.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot {
    /// What the slot is for.
    pub role: SlotRole,
    /// The place before the template, in the block around it.
    pub template: Position,
}

/// The blocks and templates of a formula, keyed by identity. The root block is
/// [`NodeId::ROOT`]; one-line input has only that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Content {
    blocks: BTreeMap<NodeId, Vec<Item>>,
    /// The slots of each template, in the order of the arguments.
    templates: BTreeMap<NodeId, Vec<NodeId>>,
}

impl Content {
    /// A root block with `items`, which are characters.
    pub(crate) fn of_root(items: Vec<Item>) -> Content {
        Content {
            blocks: BTreeMap::from([(NodeId::ROOT, items)]),
            templates: BTreeMap::new(),
        }
    }

    /// The items of the root block.
    pub(crate) fn root_items(&self) -> &[Item] {
        self.block(NodeId::ROOT).unwrap_or_default()
    }

    /// The items of `block`, if the formula has it.
    pub(crate) fn block(&self, block: NodeId) -> Option<&[Item]> {
        self.blocks.get(&block).map(Vec::as_slice)
    }

    /// The slots of `template` in the order of the arguments; none when the
    /// formula does not have it.
    pub(crate) fn slots(&self, template: NodeId) -> &[NodeId] {
        self.templates.get(&template).map_or(&[], Vec::as_slice)
    }

    /// The place of the template that `slot` belongs to, before its item in
    /// the block around it, with the number of the slot in the order of the
    /// arguments; `None` for the root.
    pub(crate) fn around(&self, slot: NodeId) -> Option<(Position, usize)> {
        let (template, number) = self.templates.iter().find_map(|(&template, slots)| {
            let number = slots.iter().position(|&other| other == slot)?;
            Some((template, number))
        })?;
        let place = self.blocks.iter().find_map(|(&block, items)| {
            let index = items
                .iter()
                .position(|item| matches!(*item, Item::Template(other, _) if other == template))?;
            Some(Position { block, index })
        })?;
        Some((place, number))
    }

    /// What `block` is for and where, or `None` for the root and for a block
    /// that the formula does not have.
    pub(crate) fn slot(&self, block: NodeId) -> Option<Slot> {
        let (template, number) = self.around(block)?;
        match self.block(template.block)?.get(template.index)? {
            Item::Template(_, kind) => Some(Slot {
                role: *kind.roles().get(number)?,
                template,
            }),
            Item::Char(_) => None,
        }
    }

    /// The start symbol that `slot` is read from, or `None` for the root.
    pub(crate) fn start(&self, slot: NodeId) -> Option<Start> {
        let (template, number) = self.around(slot)?;
        match self.block(template.block)?.get(template.index)? {
            Item::Template(_, kind) => kind.slots().get(number).copied(),
            Item::Char(_) => None,
        }
    }

    /// The items of `fragment`, when it lies in this formula.
    pub(crate) fn items_of(&self, fragment: Fragment) -> Option<&[Item]> {
        self.block(fragment.block)?.get(fragment.range())
    }

    /// The number of items in all blocks, in which a template is one.
    pub(crate) fn count(&self) -> usize {
        self.blocks.values().map(Vec::len).sum()
    }

    /// The number of templates in all blocks.
    pub(crate) fn count_templates(&self) -> usize {
        self.templates.len()
    }

    /// What the formula counts as in the limit of a history: 64 bytes, 16 more
    /// for each item and 64 more for each template.
    pub(crate) fn bytes(&self) -> usize {
        64 + 16 * self.count() + 64 * self.count_templates()
    }

    /// Whether the two formulas have the same templates, with the same
    /// identities.
    pub(crate) fn has_the_templates_of(&self, other: &Content) -> bool {
        self.templates == other.templates
    }

    /// The items of every block.
    pub(crate) fn all_items(&self) -> impl Iterator<Item = &Item> {
        self.blocks.values().flatten()
    }
}

/// The content of an editing buffer with the counter of its identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Structure {
    content: Content,
    /// The identity that the next new block or template takes. Identities
    /// are never reused, so clearing the line keeps it.
    next: u64,
}

impl Structure {
    /// An empty root block, which takes the first identity.
    pub(crate) fn new() -> Structure {
        Structure {
            content: Content::of_root(Vec::new()),
            next: NodeId::ROOT.0 + 1,
        }
    }

    pub(crate) const fn root(&self) -> NodeId {
        NodeId::ROOT
    }

    pub(crate) const fn content(&self) -> &Content {
        &self.content
    }

    /// Puts `content` in the place of the present one. The counter stays
    /// above every identity in it.
    pub(crate) fn set_content(&mut self, content: Content) {
        let highest = content
            .blocks
            .keys()
            .chain(content.templates.keys())
            .map(|node| node.0)
            .max();
        self.next = self.next.max(highest.map_or(0, |highest| highest + 1));
        self.content = content;
    }

    /// Replaces the items of `block`. Templates that the items no longer hold
    /// stay until [`prune`](Structure::prune).
    pub(crate) fn set_block(&mut self, block: NodeId, items: Vec<Item>) {
        self.content.blocks.insert(block, items);
    }

    /// Adds a template of `kind` with empty slots, which no block holds yet.
    /// The template takes the first new identity and its slots those after
    /// it, in the order of the arguments.
    pub(crate) fn add_template(&mut self, kind: TemplateKind) -> NodeId {
        let template = self.new_identity();
        let slots: Vec<NodeId> = kind.slots().iter().map(|_| self.new_identity()).collect();
        for &slot in &slots {
            self.set_block(slot, Vec::new());
        }
        self.content.templates.insert(template, slots);
        template
    }

    /// A copy of `items`, which stand in a block of `source`, for a block of
    /// this structure. Templates and their slots are copied with new
    /// identities, handed out in reading order.
    pub(crate) fn copy(&mut self, source: &Content, items: &[Item]) -> Vec<Item> {
        /// A block that is being copied.
        struct Copying<'a> {
            /// The slot that the copy is for; none for `items` themselves.
            slot: Option<NodeId>,
            left: core::slice::Iter<'a, Item>,
            copied: Vec<Item>,
        }
        let mut blocks = Vec::new();
        let mut block = Copying {
            slot: None,
            left: items.iter(),
            copied: Vec::with_capacity(items.len()),
        };
        loop {
            match block.left.next() {
                Some(&Item::Char(c)) => block.copied.push(Item::Char(c)),
                Some(&Item::Template(template, kind)) => {
                    let copy = self.add_template(kind);
                    block.copied.push(Item::Template(copy, kind));
                    blocks.push(block);
                    // The slot that is read first is copied first, so it is
                    // put on the stack last.
                    for &slot in kind.reading_order().iter().rev() {
                        let from = source.slots(template).get(slot);
                        blocks.push(Copying {
                            slot: self.content.slots(copy).get(slot).copied(),
                            left: from
                                .and_then(|&from| source.block(from))
                                .unwrap_or_default()
                                .iter(),
                            copied: Vec::new(),
                        });
                    }
                    let Some(next) = blocks.pop() else {
                        return Vec::new();
                    };
                    block = next;
                }
                None => {
                    if let Some(slot) = block.slot {
                        self.set_block(slot, block.copied);
                    } else if blocks.is_empty() {
                        return block.copied;
                    }
                    let Some(next) = blocks.pop() else {
                        return Vec::new();
                    };
                    block = next;
                }
            }
        }
    }

    /// Removes the blocks and templates that the root no longer holds.
    pub(crate) fn prune(&mut self) {
        let mut kept = Content {
            blocks: BTreeMap::new(),
            templates: BTreeMap::new(),
        };
        let mut left = vec![NodeId::ROOT];
        while let Some(block) = left.pop() {
            let items = self.content.blocks.remove(&block).unwrap_or_default();
            for item in &items {
                if let Item::Template(template, _) = item {
                    let slots = self.content.templates.remove(template).unwrap_or_default();
                    left.extend_from_slice(&slots);
                    kept.templates.insert(*template, slots);
                }
            }
            kept.blocks.insert(block, items);
        }
        self.content = kept;
    }

    fn new_identity(&mut self) -> NodeId {
        let node = NodeId(self.next);
        self.next += 1;
        node
    }

    #[cfg(test)]
    pub(crate) const fn next_identity(&self) -> u64 {
        self.next
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_notation;

    #[test]
    fn the_root_takes_the_first_identity() {
        let structure = Structure::new();
        assert_eq!(structure.root(), NodeId::ROOT);
        assert_eq!(structure.root().get(), 0);
        assert_eq!(structure.next_identity(), 1);
        assert!(structure.content().root_items().is_empty());
    }

    #[test]
    fn a_fragment_never_runs_backwards() {
        let (start, end) = (2, 1);
        assert_eq!(Fragment::new(NodeId::ROOT, start..end), None);
        let fragment = Fragment::new(NodeId::ROOT, 1..3).unwrap();
        assert_eq!(
            (fragment.start(), fragment.end(), fragment.len()),
            (1, 3, 2)
        );
        assert!(!fragment.is_empty());
        assert!(Fragment::new(NodeId::ROOT, 2..2).unwrap().is_empty());
    }

    #[test]
    fn a_selection_normalizes_to_a_fragment() {
        let at = |index| Position {
            block: NodeId::ROOT,
            index,
        };
        let backwards = Selection::new(at(3), at(1));
        assert_eq!(backwards.fragment().range(), 1..3);
        assert_eq!(
            Selection::new(at(1), at(3)).fragment(),
            backwards.fragment()
        );
    }

    #[test]
    fn fragments_outside_the_structure_have_no_items() {
        let mut structure = Structure::new();
        structure.set_block(NodeId::ROOT, vec![Item::Char('1'), Item::Char('2')]);
        let content = structure.content();
        let items = |range| content.items_of(Fragment::new(NodeId::ROOT, range).unwrap());
        assert_eq!(items(0..2), Some(&[Item::Char('1'), Item::Char('2')][..]));
        assert_eq!(items(2..2), Some(&[][..]));
        assert_eq!(items(1..3), None);
        let elsewhere = Fragment::new(NodeId(7), 0..0).unwrap();
        assert_eq!(content.items_of(elsewhere), None);
    }

    /// `1/x^2` in two dimensions: a fraction whose denominator ends with a
    /// superscript.
    fn nested() -> Structure {
        let mut structure = Structure::new();
        let fraction = structure.add_template(TemplateKind::Fraction);
        let [numerator, denominator] = *structure.content().slots(fraction) else {
            panic!("a fraction has two slots");
        };
        structure.set_block(numerator, vec![Item::Char('1')]);
        let power = structure.add_template(TemplateKind::Superscript);
        let exponent = structure.content().slots(power)[0];
        structure.set_block(exponent, vec![Item::Char('2')]);
        let raised = Item::Template(power, TemplateKind::Superscript);
        structure.set_block(denominator, vec![Item::Char('x'), raised]);
        let whole = Item::Template(fraction, TemplateKind::Fraction);
        structure.set_block(NodeId::ROOT, vec![whole]);
        structure
    }

    #[test]
    fn a_template_takes_one_identity_and_one_for_each_slot() {
        let structure = nested();
        assert_eq!(structure.next_identity(), 6);
        assert_eq!(structure.content().slots(NodeId(1)), [NodeId(2), NodeId(3)]);
        assert_eq!(structure.content().slots(NodeId(4)), [NodeId(5)]);
        assert_eq!(structure.content().count(), 5);
        assert_eq!(structure.content().all_items().count(), 5);
    }

    /// An nth root is read degree first, although its radicand is kept first.
    #[test]
    fn a_copied_root_takes_the_identities_of_its_degree_first() {
        let source = crate::test_notation::read("{rootn:x[2]|y[3]}").structure;
        let mut structure = Structure::new();
        let root = structure.copy(source.content(), source.content().root_items());
        assert_eq!(root, [Item::Template(NodeId(1), TemplateKind::NthRoot)]);
        let content = structure.content();
        let [radicand, degree] = *content.slots(NodeId(1)) else {
            panic!("an nth root has two slots");
        };
        assert_eq!((radicand, degree), (NodeId(2), NodeId(3)));
        let power = |id| Item::Template(NodeId(id), TemplateKind::Superscript);
        let expected = [Item::Char('y'), power(4)];
        assert_eq!(content.block(degree), Some(&expected[..]));
        let expected = [Item::Char('x'), power(6)];
        assert_eq!(content.block(radicand), Some(&expected[..]));
    }

    #[test]
    fn a_copy_takes_new_identities_in_reading_order() {
        let source = nested();
        let mut structure = Structure::new();
        let gone = structure.add_template(TemplateKind::Superscript);
        assert_eq!(gone, NodeId(1));
        let twice: Vec<Item> = source.content().root_items().repeat(2);
        let copy = structure.copy(source.content(), &twice);
        let fraction = |id| Item::Template(NodeId(id), TemplateKind::Fraction);
        assert_eq!(copy, [fraction(3), fraction(8)]);
        structure.set_block(NodeId::ROOT, copy);
        structure.prune();
        assert_eq!(structure.next_identity(), 13);
        let content = structure.content();
        assert_eq!(content.count(), 10);
        assert!(content.slots(gone).is_empty());
        for (fraction, power) in [(3, 6), (8, 11)] {
            let [numerator, denominator] = *content.slots(NodeId(fraction)) else {
                panic!("a fraction has two slots");
            };
            assert_eq!(content.block(numerator), Some(&[Item::Char('1')][..]));
            let raised = Item::Template(NodeId(power), TemplateKind::Superscript);
            let expected = [Item::Char('x'), raised];
            assert_eq!(content.block(denominator), Some(&expected[..]));
            let exponent = content.slots(NodeId(power))[0];
            assert_eq!(content.block(exponent), Some(&[Item::Char('2')][..]));
        }
        // With templates in both slots, those of the numerator come first, as
        // in the notation of the tests.
        let source = test_notation::read("{x[2]|y[3]}").structure;
        let mut structure = Structure::new();
        let copy = structure.copy(source.content(), source.content().root_items());
        structure.set_block(NodeId::ROOT, copy);
        assert_eq!(structure, source);
    }

    #[test]
    fn pruning_removes_what_the_root_does_not_hold() {
        let mut structure = nested();
        // Empty slots go too, although they hold no item.
        structure.add_template(TemplateKind::Fraction);
        structure.set_block(NodeId::ROOT, vec![Item::Char('7')]);
        structure.prune();
        assert_eq!(
            *structure.content(),
            Content::of_root(vec![Item::Char('7')])
        );
        assert_eq!(structure.next_identity(), 9);
    }

    #[test]
    fn restored_content_keeps_the_counter_above_its_identities() {
        let content = nested().content().clone();
        let mut structure = Structure::new();
        structure.set_content(content);
        assert_eq!(structure.next_identity(), 6);
        structure.set_content(Content::of_root(Vec::new()));
        assert_eq!(structure.next_identity(), 6);
    }
}
