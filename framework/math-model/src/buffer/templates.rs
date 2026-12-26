//! Editing in two dimensions: how templates are put in, how a closing bracket
//! leaves a slot and how a template is taken apart.

use std::ops::Range;

use super::{Edge, EditBuffer, Rejected, in_character_set, tree_of};
use crate::linear_text::brackets_pair;
use crate::parse::{is_blank, parse};
use crate::structure::{Content, Item, NodeId, Position};
use crate::template::TemplateKind;
use crate::tree::{Items, OpKind, Start};

impl EditBuffer {
    /// Types a character at the cursor as a formula is edited in two
    /// dimensions: like [`insert_char`](EditBuffer::insert_char), except that
    ///
    /// - `/` puts the operand before the cursor, without the brackets around
    ///   the whole of it, into the numerator of a fraction, or makes an empty
    ///   fraction when there is none, and `^` adds a superscript;
    /// - with a selection, `/` puts what is selected into the numerator, and
    ///   `^` makes it the base, in brackets when it would not be the base as it
    ///   is;
    /// - `)` and `,` leave the slot at whose end they are typed, when no bracket
    ///   in it is open and one to the left of its template is, or of a template
    ///   around that, as long as each template on the way out is the last item
    ///   of the slot around it.
    ///
    /// The cursor goes to the first slot without content.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn type_char(&mut self, c: char) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        if !in_character_set(c) {
            return Err(Rejected::Character(c));
        }
        if let Some(kind) = TemplateKind::with_key(c) {
            return self.put_template(kind, !kind.has_base());
        }
        if matches!(c, ')' | ',')
            && self.anchor.is_none()
            && let Some(after) = self.place_that_takes_a_closing_sign()
        {
            let content = self.structure.content();
            let mut items = content.block(after.block).unwrap_or_default().to_vec();
            items.insert(after.index.min(items.len()), Item::Char(c));
            let mut structure = self.structure.clone();
            structure.set_block(after.block, items);
            return self.commit(
                structure,
                Position {
                    index: after.index + 1,
                    ..after
                },
            );
        }
        self.replace_selection(&[Item::Char(c)])
    }

    /// Inserts a template of `kind` at the cursor. What is selected goes into
    /// its first slot or becomes the base of a superscript, as when its key is
    /// typed; what stands before the cursor stays where it is. The cursor goes
    /// to the first slot without content.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn insert_template(&mut self, kind: TemplateKind) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        self.put_template(kind, false)
    }

    /// Puts in a template of `kind` for the selection. Without one it goes to
    /// the cursor, in place of the operand before it if `takes_operand` says so
    /// and there is one.
    fn put_template(&mut self, kind: TemplateKind, takes_operand: bool) -> Result<(), Rejected> {
        let at = self.cursor.index;
        let whole = |start: usize, end: usize| Operand {
            covered: start..end,
            content: start..end,
        };
        let Operand { covered, content } = match self.selected() {
            Some((start, end)) => whole(start, end),
            None if takes_operand => self
                .operand_before_the_cursor()
                .unwrap_or_else(|| whole(at, at)),
            None => whole(at, at),
        };
        let mut items = self.block().to_vec();
        let mut structure = self.structure.clone();
        let template = structure.add_template(kind);
        let slots = structure.content().slots(template).to_vec();
        let item = Item::Template(template, kind);
        if kind.has_base() {
            items.insert(covered.end.min(items.len()), item);
            structure.set_block(self.cursor.block, items.clone());
            if !covered.is_empty()
                && !is_base(structure.content(), self.cursor.block, template, &covered)
            {
                items.insert(covered.end, Item::Char(')'));
                items.insert(covered.start, Item::Char('('));
            }
        } else {
            if let Some(&first) = slots.first() {
                let content = items.get(content).unwrap_or_default().to_vec();
                structure.set_block(first, content);
            }
            items.splice(covered, [item]);
        }
        structure.set_block(self.cursor.block, items);
        let content = structure.content();
        let empty = slots
            .iter()
            .find(|&&slot| content.block(slot).is_none_or(is_blank));
        let cursor = empty
            .or(slots.first())
            .map_or(self.cursor, |&slot| content.end(slot));
        self.commit(structure, cursor)
    }

    /// The operand that ends before the cursor, apart from spaces.
    fn operand_before_the_cursor(&self) -> Option<Operand> {
        let before = self.block().get(..self.cursor.index)?;
        let last = before.iter().rposition(|&item| item != Item::Char(' '))?;
        // Read without the call around them, arguments that are not finished
        // miss no comparison and no further argument.
        let start = after_the_last_open_bracket(before);
        let part = before.get(start..=last)?;
        let content = self.structure.content();
        let part_of_the_block = Items::of(content, self.cursor.block, part);
        let tree = parse(&part_of_the_block, Start::Input);
        let operand = tree.last_operand()?;
        let range = tree.range(operand)?.range();
        // A character that cannot be read stands behind the operand.
        if range.end != part.len() {
            return None;
        }
        let content = match (tree.kind(operand), tree.brackets(operand)) {
            (OpKind::Group, Some(brackets)) => {
                brackets.left.end()..brackets.right.map_or(range.end, |right| right.start())
            }
            _ => range.clone(),
        };
        Some(Operand {
            covered: start + range.start..self.cursor.index,
            content: start + content.start..start + content.end,
        })
    }

    /// Where a right bracket or a comma goes that is typed at the end of a
    /// slot, where it would be invalid: behind the nearest template around the
    /// cursor that has an open bracket to its left. A template that is not the
    /// last item of the slot around it is as far as this looks.
    fn place_that_takes_a_closing_sign(&self) -> Option<Position> {
        let content = self.structure.content();
        if self.cursor.index < self.block().len() || first_open_bracket(self.block()).is_some() {
            return None;
        }
        let mut slot = self.cursor.block;
        loop {
            let (template, _) = content.around(slot)?;
            let items = content.block(template.block)?;
            if first_open_bracket(items).is_some_and(|open| open < template.index) {
                return Some(Position {
                    index: template.index + 1,
                    ..template
                });
            }
            if template.index + 1 < items.len() {
                return None;
            }
            slot = template.block;
        }
    }

    /// Takes the template around the cursor apart, which stands at `edge` of a
    /// slot. In the root block it changes nothing.
    pub(super) fn take_apart(&mut self, edge: Edge) -> Result<(), Rejected> {
        let content = self.structure.content();
        let Some((place, slot)) = content.around(self.cursor.block) else {
            return Ok(());
        };
        let outer = content.block(place.block).unwrap_or_default();
        let Some(&Item::Template(template, kind)) = outer.get(place.index) else {
            return Ok(());
        };
        let slots: Vec<&[Item]> = content
            .slots(template)
            .iter()
            .map(|&slot| content.block(slot).unwrap_or_default())
            .collect();
        let filled: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter(|(_, items)| !is_blank(items))
            .map(|(slot, _)| slot)
            .collect();
        if !slots.iter().all(|items| brackets_pair(items)) {
            return Err(Rejected::UnpairedBracket);
        }
        let (written, given_back) = match *filled {
            [] => (Written::default(), None),
            [only] if kind.gives_back(only) => {
                (Written::of_slot(kind, &slots, only), Some((template, only)))
            }
            _ => (Written::linear_text(content, template, kind, &slots), None),
        };
        let (from, to) = written
            .slots
            .get(slot)
            .map_or((0, 0), |slot| (slot.start, slot.end));
        let cursor = match edge {
            Edge::Start => from,
            Edge::End => to,
        };
        let before = tree_of(content, place.block, outer);
        let mut items = outer.to_vec();
        items.splice(place.index..=place.index, written.items.iter().copied());
        let mut index = place.index + cursor;
        let as_it_is = tree_of(content, place.block, &items);
        if !filled.is_empty() && !before.reads_as(&as_it_is, given_back) {
            // The brackets hold the base of a superscript too.
            let node = before.template_node(template);
            let start = node
                .and_then(|node| before.range(node))
                .map_or(place.index, |range| range.start());
            items.insert(place.index + written.items.len(), Item::Char(')'));
            items.insert(start, Item::Char('('));
            index += 1;
        }
        let mut structure = self.structure.clone();
        structure.set_block(place.block, items);
        self.commit(structure, Position { index, ..place })
    }
}

/// An operand that a new template takes in.
struct Operand {
    /// The items that the template replaces.
    covered: Range<usize>,
    /// The items that go into its first slot.
    content: Range<usize>,
}

/// What takes the place of a template.
#[derive(Default)]
struct Written {
    items: Vec<Item>,
    /// Where the content of each slot stands in the items.
    slots: Vec<Range<usize>>,
}

impl Written {
    /// The content of `only`, the one slot that has any. The other slots stand
    /// before or after it as the cursor visits them.
    fn of_slot(kind: TemplateKind, slots: &[&[Item]], only: usize) -> Written {
        let items = slots.get(only).copied().unwrap_or_default().to_vec();
        let turn = |slot| kind.reading_order().iter().position(|&other| other == slot);
        let slots = (0..slots.len()).map(|slot| match turn(slot).cmp(&turn(only)) {
            core::cmp::Ordering::Less => 0..0,
            core::cmp::Ordering::Equal => 0..items.len(),
            core::cmp::Ordering::Greater => items.len()..items.len(),
        });
        Written {
            slots: slots.collect(),
            items,
        }
    }

    /// The linear text of the template with the templates in its slots left as
    /// they are, and brackets around the slots that need them.
    fn linear_text(
        content: &Content,
        template: NodeId,
        kind: TemplateKind,
        slots: &[&[Item]],
    ) -> Written {
        let mut written = Written::default();
        let form = kind.linear_form();
        let blocks = content.slots(template);
        for (slot, (&items, &block)) in slots.iter().zip(blocks).enumerate() {
            // Spaces alone are no content.
            let items = if is_blank(items) { &[] } else { items };
            let sign = form.before(slot, items).chars();
            written.items.extend(sign.map(Item::Char));
            let brackets = tree_of(content, block, items).needs_brackets_in(kind);
            if brackets {
                written.items.push(Item::Char('('));
            }
            let start = written.items.len();
            written.items.extend_from_slice(items);
            written.slots.push(start..written.items.len());
            if brackets {
                written.items.push(Item::Char(')'));
            }
        }
        written.items.extend(form.end().chars().map(Item::Char));
        written
    }
}

/// Whether the base of the superscript `template`, which stands in `block`, is
/// what the items `selected` hold, apart from spaces around it.
fn is_base(content: &Content, block: NodeId, template: NodeId, selected: &Range<usize>) -> bool {
    let items = content.block(block).unwrap_or_default();
    let tree = tree_of(content, block, items);
    let base = tree
        .template_node(template)
        .and_then(|node| tree.range(*tree.children(node).first()?));
    let spaces = |range: Range<usize>| items.get(range).is_some_and(is_blank);
    base.is_some_and(|base| {
        !base.is_empty() && spaces(selected.start..base.start()) && spaces(base.end()..selected.end)
    })
}

/// Where the items start that follow the last left bracket that is not closed
/// among `items`.
fn after_the_last_open_bracket(items: &[Item]) -> usize {
    open_brackets(items).last().map_or(0, |&open| open + 1)
}

/// The first left bracket among `items` that is not closed there.
fn first_open_bracket(items: &[Item]) -> Option<usize> {
    open_brackets(items).first().copied()
}

/// The left brackets among `items` that are not closed there.
fn open_brackets(items: &[Item]) -> Vec<usize> {
    let mut open = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match *item {
            Item::Char('(') => open.push(index),
            Item::Char(')') => {
                open.pop();
            }
            _ => {}
        }
    }
    open
}

#[cfg(test)]
mod tests;
