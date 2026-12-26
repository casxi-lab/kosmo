//! Where the linear text of a formula needs brackets that its blocks do not
//! hold.

use alloc::collections::{BTreeMap, BTreeSet};

use crate::parse::{is_whole_condition, tokens_of};
use crate::structure::{Fragment, Item, NodeId};
use crate::tree::{BinaryOp, Items, OpId, OpKind, OperationTree, Strays, Tightness};
use crate::{Token, TokenKind};

/// The slots and the templates that are written in brackets.
pub(super) struct Bracketed {
    slots: BTreeSet<NodeId>,
    /// The templates, each with the items that its brackets enclose.
    templates: BTreeMap<NodeId, Fragment>,
    /// The same items by their block and first index, the longest first.
    starts: BTreeMap<(NodeId, usize), Vec<Fragment>>,
}

/// What the linear text of a template ends with, as far as it can run into
/// what follows.
enum End {
    /// A right bracket, or a number with a space after it, which nothing runs
    /// into.
    Closed,
    /// A place where an operand is missing, which takes the next one.
    Open,
    /// A name, `spaced` when a space comes after it.
    Name { spaced: bool },
    /// The last digit or point of a number.
    Number,
}

impl Bracketed {
    /// Judges the templates of `items`, whose operation tree is `tree`.
    pub(super) fn of(items: &Items<'_>, tree: &OperationTree) -> Bracketed {
        let blocks = Blocks::of(items);
        let mut bracketed = Bracketed {
            slots: BTreeSet::new(),
            templates: BTreeMap::new(),
            starts: BTreeMap::new(),
        };
        let strays = tree.strays();
        // A node comes after its children, so what stands inside a template
        // is judged before the template.
        for node in tree.nodes() {
            for (index, &child) in tree.children(node).iter().enumerate() {
                bracketed.judge_operand(&blocks, tree, node, index, child);
            }
            bracketed.judge_slots(&blocks, tree, &strays, node);
        }
        for node in tree.nodes() {
            bracketed.judge_start(&blocks, tree, node);
            bracketed.judge_function(&blocks, tree, node);
        }
        for &whole in bracketed.templates.values() {
            bracketed
                .starts
                .entry((whole.block(), whole.start()))
                .or_default()
                .push(whole);
        }
        for starts in bracketed.starts.values_mut() {
            starts.sort_by_key(|whole| core::cmp::Reverse(whole.end()));
        }
        bracketed
    }

    /// Whether what `slot` holds is written in brackets.
    pub(super) fn slot(&self, slot: NodeId) -> bool {
        self.slots.contains(&slot)
    }

    /// The items of `template` with its base when they are written in
    /// brackets.
    pub(super) fn template(&self, template: NodeId) -> Option<Fragment> {
        self.templates.get(&template).copied()
    }

    /// The items of the bracketed templates that start at `index` of `block`,
    /// the outermost first.
    pub(super) fn templates_from(&self, block: NodeId, index: usize) -> &[Fragment] {
        self.starts.get(&(block, index)).map_or(&[], Vec::as_slice)
    }

    /// Judges `child`, the operand of `node` with this index, if it is a
    /// template that stands beside something in its block and is written with a
    /// sign.
    fn judge_operand(
        &mut self,
        blocks: &Blocks<'_>,
        tree: &OperationTree,
        node: OpId,
        index: usize,
        child: OpId,
    ) {
        let (OpKind::Template(kind), Some(template), Some(whole)) =
            (tree.kind(child), tree.template(child), tree.range(child))
        else {
            return;
        };
        if kind.function().is_some() {
            return;
        }
        let raised = kind.has_base();
        let binds = match (tree.kind(node), index) {
            // What stands alone in a slot gets the brackets of the slot.
            (OpKind::Template(around), index) if index >= usize::from(around.has_base()) => return,
            // The base of a superscript or of a power.
            (OpKind::Template(_) | OpKind::Binary(BinaryOp::Power), 0) => true,
            (OpKind::Binary(BinaryOp::Power | BinaryOp::Multiply | BinaryOp::Divide), 1)
            | (OpKind::Negate, _) => !raised,
            // Two operands without an operator. A comma or an equals sign in
            // the wrong place keeps them apart by itself.
            (OpKind::Missing, 1) => !raised && !blocks.follows_a_separator(whole),
            _ => false,
        };
        if (binds || self.runs_on(blocks, template, whole)) && !blocks.is_open(template) {
            self.templates.insert(template, whole);
        }
    }

    /// Judges the slots of `node`, if it is a template.
    fn judge_slots(
        &mut self,
        blocks: &Blocks<'_>,
        tree: &OperationTree,
        strays: &Strays,
        node: OpId,
    ) {
        let (OpKind::Template(kind), Some(template)) = (tree.kind(node), tree.template(node))
        else {
            return;
        };
        // The brackets of a function are around its slots already.
        if kind.function().is_some() {
            return;
        }
        let contents = tree
            .children(node)
            .iter()
            .skip(usize::from(kind.has_base()));
        for (&content, slot) in contents.zip(blocks.slots(template)) {
            let loose = match tree.tightness(content, strays) {
                Tightness::Empty | Tightness::Single => false,
                // An exponent in an exponent is easy to misread.
                Tightness::Raised => kind.has_base(),
                Tightness::Loose => true,
            };
            if loose {
                self.slots.insert(slot.block());
            }
        }
    }

    /// Judges `node`, if it is a template with which a condition starts: were
    /// its first characters the word `true` or `false`, or a call that is a
    /// condition, they would be the whole condition.
    fn judge_start(&mut self, blocks: &Blocks<'_>, tree: &OperationTree, node: OpId) {
        let (OpKind::Template(kind), Some(template), Some(whole)) =
            (tree.kind(node), tree.template(node), tree.range(node))
        else {
            return;
        };
        let is_written_with_a_sign = !kind.has_base() && kind.function().is_none();
        if !is_written_with_a_sign || !tree.starts_condition(node) || blocks.is_open(template) {
            return;
        }
        let Some(slot) = blocks.slots(template).next() else {
            return;
        };
        if self.slots.contains(&slot.block()) {
            return;
        }
        let tokens = tokens_of(slot.block(), slot.items());
        let Some(first) = tokens.first() else {
            return;
        };
        let in_brackets = slot.items().iter().any(|item| match *item {
            Item::Template(inner, _) => self
                .template(inner)
                .is_some_and(|whole| whole.start() == first.fragment.start()),
            Item::Char(_) => false,
        });
        let word: Vec<char> = slot
            .items()
            .get(first.fragment.range())
            .unwrap_or_default()
            .iter()
            .filter_map(|item| match *item {
                Item::Char(c) => Some(c),
                Item::Template(..) => None,
            })
            .collect();
        let call = tokens
            .get(1)
            .is_some_and(|next| next.kind == TokenKind::LeftBracket);
        if !in_brackets && is_whole_condition(&word, call) {
            self.templates.insert(template, whole);
        }
    }

    /// Judges `node`, if it is a template that stands for a function: its name
    /// would go on with one directly before it.
    fn judge_function(&mut self, blocks: &Blocks<'_>, tree: &OperationTree, node: OpId) {
        let (OpKind::Template(kind), Some(template), Some(whole)) =
            (tree.kind(node), tree.template(node), tree.range(node))
        else {
            return;
        };
        if kind.function().is_some()
            && !blocks.is_open(template)
            && blocks.follows_a_name(whole)
        {
            self.templates.insert(template, whole);
        }
    }

    /// Whether the characters of `template`, whose items are `whole`, would
    /// run into what follows them.
    fn runs_on(&self, blocks: &Blocks<'_>, template: NodeId, whole: Fragment) -> bool {
        let end = self.end(blocks, template);
        let rest = blocks
            .items(whole.block())
            .get(whole.end()..)
            .unwrap_or_default();
        let next = rest.first().and_then(first_character);
        match end {
            End::Closed => false,
            End::Number => next.is_some_and(|c| c.is_ascii_digit() || c == '.'),
            // Spaces do not keep a bracket from the name of a call.
            End::Name { spaced } => {
                let after = rest.iter().find(|&&item| item != Item::Char(' '));
                after.and_then(first_character) == Some('(')
                    || !spaced && next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            }
            // Neither spaces nor characters that cannot be read keep an
            // operand from a missing one.
            End::Open => {
                let after = first_readable(rest).and_then(first_character);
                after.is_some_and(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '(' | '_' | '.' | '-')
                })
            }
        }
    }

    /// What the linear text of `template` ends with: the bracket of a function,
    /// or else its last slot.
    fn end(&self, blocks: &Blocks<'_>, mut template: NodeId) -> End {
        let mut spaced = false;
        loop {
            let Some(slot) = blocks.slots(template).last() else {
                return End::Closed;
            };
            if self.slots.contains(&slot.block()) {
                return End::Closed;
            }
            let tokens = tokens_of(slot.block(), slot.items());
            // A character that cannot be read does not take the place of a
            // missing operand.
            let readable = |token: &&Token| token.kind != TokenKind::Unreadable;
            let Some(last) = tokens.iter().rfind(readable) else {
                return End::Open;
            };
            spaced |= slot.items().last() == Some(&Item::Char(' '));
            match last.kind {
                TokenKind::Name => return End::Name { spaced },
                TokenKind::Number if spaced => return End::Closed,
                TokenKind::Number => return End::Number,
                TokenKind::Operator => return End::Open,
                TokenKind::Template => {}
                _ => return End::Closed,
            }
            match slot.items().get(last.fragment.start()) {
                Some(&Item::Template(inner, kind))
                    if kind.function().is_none() && !self.templates.contains_key(&inner) =>
                {
                    template = inner;
                }
                _ => return End::Closed,
            }
        }
    }
}

/// The blocks of a formula.
struct Blocks<'a> {
    blocks: BTreeMap<NodeId, Items<'a>>,
    /// The block of each template.
    templates: BTreeMap<NodeId, NodeId>,
    /// The templates with a slot whose characters have brackets that do not
    /// pair, those of the templates in it included.
    open: BTreeSet<NodeId>,
}

impl<'a> Blocks<'a> {
    fn of(items: &Items<'a>) -> Blocks<'a> {
        let mut blocks = Blocks {
            blocks: BTreeMap::new(),
            templates: BTreeMap::new(),
            open: BTreeSet::new(),
        };
        // The slots with their templates, each before those inside it.
        let mut slots = Vec::new();
        let mut left = vec![(*items, None)];
        while let Some((block, around)) = left.pop() {
            for item in block.items() {
                if let Item::Template(template, _) = *item {
                    blocks.templates.insert(template, block.block());
                    left.extend(block.slots(template).map(|slot| (slot, Some(template))));
                }
            }
            blocks.blocks.insert(block.block(), block);
            slots.extend(around.map(|template| (block, template)));
        }
        for (slot, template) in slots.into_iter().rev() {
            let inside = |item: &Item| match *item {
                Item::Template(template, _) => blocks.open.contains(&template),
                Item::Char(_) => false,
            };
            if !brackets_pair(slot.items()) || slot.items().iter().any(inside) {
                blocks.open.insert(template);
            }
        }
        blocks
    }

    /// Whether brackets in a slot of `template` do not pair. Its characters
    /// cannot be read back whatever is written around them.
    fn is_open(&self, template: NodeId) -> bool {
        self.open.contains(&template)
    }

    fn items(&self, block: NodeId) -> &'a [Item] {
        self.blocks.get(&block).map_or(&[], Items::items)
    }

    /// The slots of `template`, in the order of the arguments.
    fn slots(&self, template: NodeId) -> impl Iterator<Item = Items<'a>> + use<'a> {
        self.templates
            .get(&template)
            .and_then(|block| self.blocks.get(block))
            .map(|block| block.slots(template))
            .into_iter()
            .flatten()
    }

    /// Whether a name ends directly before `whole`.
    fn follows_a_name(&self, whole: Fragment) -> bool {
        let before = self.items(whole.block()).get(..whole.start());
        let tokens = tokens_of(whole.block(), before.unwrap_or_default());
        tokens.last().is_some_and(|last| {
            last.kind == TokenKind::Name && last.fragment.end() == whole.start()
        })
    }

    /// Whether the token before `whole` is a comma or an equals sign, apart
    /// from characters that cannot be read.
    fn follows_a_separator(&self, whole: Fragment) -> bool {
        let before = self
            .items(whole.block())
            .get(..whole.start())
            .unwrap_or_default();
        matches!(
            before
                .iter()
                .rfind(|item| !matches!(item, Item::Char(' ' | '!'))),
            Some(Item::Char(',' | '='))
        )
    }
}

/// The first of `items` that is neither a space nor a character that cannot
/// be read: a `!`, unless the equals sign after it makes it a comparison.
fn first_readable(mut items: &[Item]) -> Option<&Item> {
    loop {
        items = match items {
            [Item::Char(' '), rest @ ..] => rest,
            [Item::Char('!'), rest @ ..] if rest.first() != Some(&Item::Char('=')) => rest,
            _ => return items.first(),
        };
    }
}

/// The first character of what `item` is written as, which comes after a
/// template.
fn first_character(item: &Item) -> Option<char> {
    match *item {
        Item::Char(c) => Some(c),
        Item::Template(_, kind) if kind.has_base() => None,
        // One that is written with a sign is in brackets, since it follows an
        // operand. The name of a function is not, after a template.
        Item::Template(_, kind) => kind.function().map_or(Some('('), |name| name.chars().next()),
    }
}

/// Whether every bracket among `items` has its partner there.
pub(crate) fn brackets_pair(items: &[Item]) -> bool {
    let mut open = 0_usize;
    for item in items {
        match *item {
            Item::Char('(') => open += 1,
            Item::Char(')') if open == 0 => return false,
            Item::Char(')') => open -= 1,
            _ => {}
        }
    }
    open == 0
}
