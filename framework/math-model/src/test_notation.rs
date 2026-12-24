//! The notation in which the tests write formulas with templates: `{a|b}` is a
//! fraction, `[a]` a superscript, `@` the cursor and `#` the other end of a
//! selection. Every other character stands for itself.

use core::mem;

use crate::structure::{Content, Item, NodeId, Position, Structure};
use crate::template::TemplateKind;
use crate::tree::Items;

/// The table of the cases of two-dimensional editing.
const TABLE: &str = include_str!("../tests/data/template-cases.tsv");

/// The rows of the table whose action is `action` or starts with it and a
/// space: the case, what stands before, the rest of the action, what comes of
/// it and the outcome.
pub(crate) fn rows(action: &str) -> Vec<[&'static str; 5]> {
    let rows = TABLE.lines().skip(1).map(|row| {
        let cells: Vec<&str> = row.split('\t').collect();
        <[&str; 5]>::try_from(cells).unwrap()
    });
    rows.filter_map(|[case, before, done, after, outcome]| {
        let rest = done.strip_prefix(action)?;
        (rest.is_empty() || rest.starts_with(' ')).then(|| {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            [case, before, rest, after, outcome]
        })
    })
    .collect()
}

/// The formulas that stand before the actions of the table.
pub(crate) fn formulas() -> impl Iterator<Item = &'static str> {
    let rows = TABLE.lines().skip(1);
    rows.map(|row| row.split('\t').nth(1).unwrap())
}

/// The formulas that the actions of the table make. A row whose outcome is a
/// text or that is rejected makes none.
pub(crate) fn results() -> impl Iterator<Item = &'static str> {
    let rows = TABLE.lines().skip(1);
    rows.filter_map(|row| match row.split('\t').collect::<Vec<_>>()[..] {
        [.., after, "edit" | "move" | "none"] => Some(after),
        _ => None,
    })
}

/// Writes out `deep(n)` and `mixed(n)` of the table, with the second argument
/// or the cursor in the innermost place. Every other formula is as it is.
pub(crate) fn expand(formula: &str) -> String {
    let levels = |rest: &str, kinds: &[[&str; 2]]| {
        let rest = rest.strip_suffix(')').unwrap();
        let (count, inside) = rest.split_once(", ").unwrap_or((rest, "@"));
        let kinds = kinds.iter().cycle().take(count.parse().unwrap());
        let open: String = kinds.clone().map(|[open, _]| *open).collect();
        let close: Vec<&str> = kinds.map(|[_, close]| *close).collect();
        let close: String = close.into_iter().rev().collect();
        format!("{open}{inside}{close}")
    };
    if let Some(rest) = formula.strip_prefix("deep(") {
        levels(rest, &[["{", "|}"]])
    } else if let Some(rest) = formula.strip_prefix("mixed(") {
        levels(rest, &[["(", ""], ["-", ""], ["{", "|}"], ["x[", "]"]])
    } else {
        formula.to_owned()
    }
}

/// A formula and the places that are marked in it.
pub(crate) struct Written {
    pub(crate) structure: Structure,
    pub(crate) cursor: Option<Position>,
    /// The other end of the selection, in the block of the cursor.
    pub(crate) anchor: Option<Position>,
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
    let (mut cursor, mut anchor) = (None, None);
    let mut outer = Vec::new();
    let mut block = Block {
        id: NodeId::ROOT,
        items: Vec::new(),
        next: None,
    };
    for c in text.chars() {
        match c {
            '@' | '#' => {
                let place = Some(Position {
                    block: block.id,
                    index: block.items.len(),
                });
                if c == '@' {
                    cursor = place;
                } else {
                    anchor = place;
                }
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
    Written {
        structure,
        cursor,
        anchor,
    }
}

/// Writes a formula with its cursor and, for a selection, the index of its
/// other end in the block of the cursor.
pub(crate) fn write(content: &Content, cursor: Position, anchor: Option<usize>) -> String {
    fn write_block(
        content: &Content,
        block: NodeId,
        marks: (Position, Option<usize>),
        text: &mut String,
    ) {
        let (cursor, anchor) = marks;
        let items = content.block(block).unwrap();
        for index in 0..=items.len() {
            if cursor == (Position { block, index }) {
                text.push('@');
            } else if cursor.block == block && anchor == Some(index) {
                text.push('#');
            }
            match items.get(index) {
                Some(&Item::Char(c)) => text.push(c),
                Some(&Item::Template(template, kind)) => {
                    let (open, close) = match kind {
                        TemplateKind::Fraction => ('{', '}'),
                        TemplateKind::Superscript => ('[', ']'),
                    };
                    for (number, &slot) in content.slots(template).iter().enumerate() {
                        text.push(if number == 0 { open } else { '|' });
                        write_block(content, slot, marks, text);
                    }
                    text.push(close);
                }
                None => {}
            }
        }
    }
    let mut text = String::new();
    write_block(content, NodeId::ROOT, (cursor, anchor), &mut text);
    text
}
