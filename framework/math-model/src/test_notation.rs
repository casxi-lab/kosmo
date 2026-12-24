//! The notation in which the tests write formulas with templates: `{a|b}` is a
//! fraction, `[a]` a superscript and `@` the cursor. Every other character
//! stands for itself.

use core::mem;

use crate::structure::{Item, NodeId, Position, Structure};
use crate::template::TemplateKind;
use crate::tree::Items;

/// A formula and the place that is marked in it.
pub(crate) struct Written {
    pub(crate) structure: Structure,
    pub(crate) cursor: Option<Position>,
}

impl Written {
    /// The items of the formula.
    pub(crate) fn items(&self) -> Items<'_> {
        let content = self.structure.content();
        Items::of(content, NodeId::ROOT, content.root_items())
    }
}

/// A block that is being read.
struct Block {
    id: NodeId,
    items: Vec<Item>,
    /// The slot of the same template that follows it.
    next: Option<NodeId>,
}

/// Reads a formula, whose blocks and templates take their identities in
/// reading order.
pub(crate) fn read(text: &str) -> Written {
    let mut structure = Structure::new();
    let mut cursor = None;
    let mut outer = Vec::new();
    let mut block = Block {
        id: NodeId::ROOT,
        items: Vec::new(),
        next: None,
    };
    for c in text.chars() {
        match c {
            '@' => {
                cursor = Some(Position {
                    block: block.id,
                    index: block.items.len(),
                });
            }
            '{' | '[' => {
                let kind = if c == '{' {
                    TemplateKind::Fraction
                } else {
                    TemplateKind::Superscript
                };
                let template = structure.add_template(kind);
                block.items.push(Item::Template(template, kind));
                let slots = structure.content().slots(template);
                let slot = Block {
                    id: slots[0],
                    items: Vec::new(),
                    next: slots.get(1).copied(),
                };
                outer.push(mem::replace(&mut block, slot));
            }
            '|' => {
                let slot = Block {
                    id: block.next.expect("a fraction has two slots"),
                    items: Vec::new(),
                    next: None,
                };
                let before = mem::replace(&mut block, slot);
                structure.set_block(before.id, before.items);
            }
            '}' | ']' => {
                let around = outer.pop().expect("a slot has a block around it");
                let slot = mem::replace(&mut block, around);
                structure.set_block(slot.id, slot.items);
            }
            c => block.items.push(Item::Char(c)),
        }
    }
    assert!(outer.is_empty(), "{text} ends inside a slot");
    structure.set_block(block.id, block.items);
    Written { structure, cursor }
}
