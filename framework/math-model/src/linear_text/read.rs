//! Reading a line of characters into templates.

use core::ops::Range;

use crate::Completeness;
use crate::parse::parse;
use crate::structure::{Fragment, Item, NodeId, Structure};
use crate::template::TemplateKind;
use crate::tree::{Items, OpId, OpKind, OperationTree, Start};

/// What becomes of an item.
#[derive(Clone, Copy)]
enum Role {
    /// It stays an item.
    Kept,
    /// It is a space beside a sign, or a bracket or the name of a function that
    /// a template stands for.
    Dropped,
    /// It is the sign of an operation that becomes a template, or a comma
    /// between two of its slots.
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
        for &kind in plan.starts(index).iter().rev() {
            let slot = open(&mut structure, &mut filling.items, kind)?;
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
    /// The templates without a base that start before each item, the innermost
    /// first, and how many templates end before it. Those that start or end
    /// together lie in each other.
    starts: Vec<Vec<TemplateKind>>,
    ends: Vec<usize>,
}

impl Plan {
    fn of(tree: &OperationTree, items: usize) -> Plan {
        let mut plan = Plan {
            roles: vec![Role::Kept; items],
            starts: vec![Vec::new(); items + 1],
            ends: vec![0; items + 1],
        };
        for node in tree.nodes() {
            let operation = tree.kind(node);
            match TemplateKind::of_operation(operation, tree.text(node)) {
                Some(kind) if operation == OpKind::Call => plan.add_call(tree, node, kind),
                Some(kind) => plan.add_binary(tree, node, kind),
                None => {}
            }
        }
        plan
    }

    /// Plans the call `node` as a template of `kind`. Its brackets and those
    /// that the line has around a whole argument are two pairs, and only the
    /// first is what the template is written with.
    fn add_call(&mut self, tree: &OperationTree, node: OpId, kind: TemplateKind) {
        let Some(whole) = tree.range(node) else {
            return;
        };
        // All but the arguments: the name, the brackets and the commas, with
        // the spaces beside them.
        let mut from = whole.start();
        for &argument in tree.children(node) {
            if let Some(argument) = tree.range(argument) {
                self.drop(from..argument.start());
                from = argument.end();
            }
        }
        self.drop(from..whole.end());
        for comma in tree.commas(node) {
            self.set(comma.start(), Role::Sign(kind));
        }
        self.start_and_end(whole, kind);
    }

    /// Plans the operation `node` as a template of `kind`.
    fn add_binary(&mut self, tree: &OperationTree, node: OpId, kind: TemplateKind) {
        let (&[left, right], Some(sign), Some(whole)) =
            (tree.children(node), tree.sign(node), tree.range(node))
        else {
            return;
        };
        let (Some(before), Some(after)) = (tree.range(left), tree.range(right)) else {
            return;
        };
        self.drop(before.end()..after.start());
        self.set(sign.start(), Role::Sign(kind));
        self.drop_brackets(tree, right);
        // The base of a power is no slot and keeps its brackets.
        if !kind.has_base() {
            self.drop_brackets(tree, left);
        }
        self.start_and_end(whole, kind);
    }

    /// Notes where the template of `kind` starts and ends that stands for the
    /// items `whole`. One with a base starts at its sign.
    fn start_and_end(&mut self, whole: Fragment, kind: TemplateKind) {
        if !kind.has_base()
            && let Some(starts) = self.starts.get_mut(whole.start())
        {
            starts.push(kind);
        }
        if let Some(ends) = self.ends.get_mut(whole.end()) {
            *ends += 1;
        }
    }

    fn drop(&mut self, items: Range<usize>) {
        for index in items {
            self.set(index, Role::Dropped);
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

    fn starts(&self, index: usize) -> &[TemplateKind] {
        self.starts.get(index).map_or(&[], Vec::as_slice)
    }

    fn ends(&self, index: usize) -> usize {
        self.ends.get(index).copied().unwrap_or(0)
    }
}
