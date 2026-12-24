//! Reading a line of characters into templates.

use crate::Completeness;
use crate::parse::parse;
use crate::structure::{Item, NodeId, Structure};
use crate::template::TemplateKind;
use crate::tree::{Items, OpId, OpKind, OperationTree, Start};

/// What becomes of an item.
#[derive(Clone, Copy)]
enum Role {
    /// It stays an item.
    Kept,
    /// It is a space beside a sign or a bracket that a slot stands for.
    Dropped,
    /// It is the sign of an operation that becomes a template.
    Sign(TemplateKind),
}

/// The block that is being filled, and the template whose slot it is.
struct Filling {
    block: NodeId,
    items: Vec<Item>,
    /// The slots of the template that come after it; none in the root.
    next: Vec<NodeId>,
}

/// The line with the characters `items` in which each operation that a
/// template stands for is that template, or `None` when it is not complete
/// from `start`.
pub(crate) fn with_templates(items: &[Item], start: Start) -> Option<Structure> {
    let tree = parse(&Items::of_characters(NodeId::ROOT, items), start);
    if tree.completeness() != Completeness::Complete {
        return None;
    }
    let plan = Plan::of(&tree, items.len());
    let mut structure = Structure::new();
    let mut outer: Vec<Filling> = Vec::new();
    let mut filling = Filling {
        block: NodeId::ROOT,
        items: Vec::with_capacity(items.len()),
        next: Vec::new(),
    };
    let open = |structure: &mut Structure, around: &mut Vec<Item>, kind: TemplateKind| {
        let template = structure.add_template(kind);
        around.push(Item::Template(template, kind));
        let mut slots = structure.content().slots(template).to_vec();
        slots.reverse();
        Some(Filling {
            block: slots.pop()?,
            items: Vec::new(),
            next: slots,
        })
    };
    for index in 0..=items.len() {
        for _ in 0..plan.ends(index) {
            structure.set_block(filling.block, filling.items);
            filling = outer.pop()?;
        }
        for _ in 0..plan.starts(index) {
            let slot = open(&mut structure, &mut filling.items, TemplateKind::Fraction)?;
            outer.push(core::mem::replace(&mut filling, slot));
        }
        let Some(&item) = items.get(index) else {
            break;
        };
        match plan.role(index) {
            Role::Kept => filling.items.push(item),
            Role::Dropped => {}
            Role::Sign(kind) if kind.has_base() => {
                let slot = open(&mut structure, &mut filling.items, kind)?;
                outer.push(core::mem::replace(&mut filling, slot));
            }
            Role::Sign(_) => {
                let block = filling.next.pop()?;
                let done = core::mem::take(&mut filling.items);
                structure.set_block(core::mem::replace(&mut filling.block, block), done);
            }
        }
    }
    structure.set_block(filling.block, filling.items);
    Some(structure)
}

/// What becomes of each item, and where templates start and end.
struct Plan {
    roles: Vec<Role>,
    /// How many fractions start before each item, and how many templates end
    /// before it. Those that start or end together lie in each other.
    starts: Vec<usize>,
    ends: Vec<usize>,
}

impl Plan {
    fn of(tree: &OperationTree, items: usize) -> Plan {
        let mut plan = Plan {
            roles: vec![Role::Kept; items],
            starts: vec![0; items + 1],
            ends: vec![0; items + 1],
        };
        for node in tree.nodes() {
            let OpKind::Binary(op) = tree.kind(node) else {
                continue;
            };
            let kind = TemplateKind::ALL
                .iter()
                .copied()
                .find(|kind| kind.operation() == op);
            if let Some(kind) = kind {
                plan.add(tree, node, kind);
            }
        }
        plan
    }

    /// Plans `node` as a template of `kind`.
    fn add(&mut self, tree: &OperationTree, node: OpId, kind: TemplateKind) {
        let (&[left, right], Some(sign), Some(whole)) =
            (tree.children(node), tree.sign(node), tree.range(node))
        else {
            return;
        };
        let (Some(before), Some(after)) = (tree.range(left), tree.range(right)) else {
            return;
        };
        for index in before.end()..after.start() {
            self.set(index, Role::Dropped);
        }
        self.set(sign.start(), Role::Sign(kind));
        self.drop_brackets(tree, right);
        // The base of a power is no slot and keeps its brackets.
        if !kind.has_base() {
            self.drop_brackets(tree, left);
            if let Some(starts) = self.starts.get_mut(whole.start()) {
                *starts += 1;
            }
        }
        if let Some(ends) = self.ends.get_mut(whole.end()) {
            *ends += 1;
        }
    }

    /// Drops the brackets of `node`, if it is a pair of them.
    fn drop_brackets(&mut self, tree: &OperationTree, node: OpId) {
        if tree.kind(node) == OpKind::Group
            && let Some(brackets) = tree.brackets(node)
        {
            self.set(brackets.left.start(), Role::Dropped);
            if let Some(right) = brackets.right {
                self.set(right.start(), Role::Dropped);
            }
        }
    }

    fn set(&mut self, index: usize, role: Role) {
        if let Some(item) = self.roles.get_mut(index) {
            *item = role;
        }
    }

    fn role(&self, index: usize) -> Role {
        self.roles.get(index).copied().unwrap_or(Role::Kept)
    }

    fn starts(&self, index: usize) -> usize {
        self.starts.get(index).copied().unwrap_or(0)
    }

    fn ends(&self, index: usize) -> usize {
        self.ends.get(index).copied().unwrap_or(0)
    }
}
