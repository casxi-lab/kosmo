//! The list, a named column of items, and the list item, a text leaf.

use kosmo_platform::accesskit::{self, Role};
use kosmo_ui::{App, Column, Control, DrawContext, Font, FontSize, Kind, Node, Space, Text};

use crate::{State, draw_text};

/// A list: a named column of its children, usually [`ListItem`]s, from
/// top to bottom with a spacing token between them, or none.
///
/// Its accessibility node is a `Role::List` named by its name. The
/// accessibility entry of a control changes only its own node, so the
/// role of each item comes from the item: a [`ListItem`] is a
/// `Role::ListItem`.
///
/// ```
/// use kosmo_controls::List;
/// use kosmo_ui::Space;
///
/// let list = List::new("History").spacing(Space::S);
/// assert_eq!(list.name(), "History");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct List {
    name: String,
    spacing: Option<Space>,
}

impl List {
    /// The list named `name`, without spacing between its children.
    pub fn new(name: impl Into<String>) -> List {
        List {
            name: name.into(),
            spacing: None,
        }
    }

    /// The list with the spacing token `spacing` between its children.
    pub fn spacing(self, spacing: Space) -> List {
        List {
            spacing: Some(spacing),
            ..self
        }
    }

    /// The list's name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<A: App> Control<A> for List {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("list")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let column = Column::new();
        Node::Column(match self.spacing {
            Some(spacing) => column.spacing(spacing),
            None => column,
        })
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::List);
        node.set_label(self.name.as_str());
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}

/// An item of a [`List`]: a text leaf in Fira Sans at `FontSize::Body`, in
/// `ColorToken::Text`, as a [`Label`](crate::Label) with its defaults.
///
/// Its accessibility node is a `Role::ListItem`, named by its text as the
/// default of a text leaf is.
///
/// ```
/// use kosmo_controls::ListItem;
///
/// assert_eq!(ListItem::new("1+2 = 3").text(), "1+2 = 3");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ListItem {
    text: String,
}

impl ListItem {
    /// The item `text`.
    pub fn new(text: impl Into<String>) -> ListItem {
        ListItem { text: text.into() }
    }

    /// The item's text.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl<A: App> Control<A> for ListItem {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("list-item")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Text(Text::new(&self.text, Font::Sans, FontSize::Body))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::ListItem);
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        draw_text(cx);
    }
}
