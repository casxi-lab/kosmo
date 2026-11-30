//! Queries of an accessibility tree by role and name.
//!
//! A test reads the tree that a backend kept for a surface through
//! `PlatformTestHooks::a11y_tree` and finds a node in it with [`find`], so
//! it queries the tree that the platform received rather than positions on
//! the screen. The query reads only the tree: it does not depend on the
//! framework core, and it finds the nodes of any driver that pushes
//! AccessKit tree updates.

use std::fmt;

use kosmo_platform::AccessibilityTree;
use kosmo_platform::accesskit::{NodeId, Role};

/// Why [`find`] found no single node. The two failures are distinct
/// values with distinct messages.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryError {
    /// No node of the tree has the role and the name.
    NotFound {
        /// The role asked for.
        role: Role,
        /// The name asked for.
        name: String,
    },
    /// More than one node of the tree has the role and the name.
    NotUnique {
        /// The role asked for.
        role: Role,
        /// The name asked for.
        name: String,
        /// The number of nodes that have both, at least 2.
        count: usize,
    },
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueryError::NotFound { role, name } => {
                write!(f, "no node has the role {role:?} and the name {name:?}")
            }
            QueryError::NotUnique { role, name, count } => write!(
                f,
                "{count} nodes have the role {role:?} and the name {name:?}, not one"
            ),
        }
    }
}

impl std::error::Error for QueryError {}

/// The one node of `tree` whose role is `role` and whose name is `name`.
///
/// A node's name is its AccessKit `label`, compared with `name` exactly,
/// letter case included; a node without a label has no name, and no query
/// finds it. The nodes are visited in the order of their identifiers.
///
/// With the feature `call-probes`, which only the command line turns on,
/// each call records the call probe `kosmo-testkit::find`.
///
/// # Errors
///
/// [`QueryError::NotFound`] when no node has both the role and the name,
/// and [`QueryError::NotUnique`] with their number when several have.
///
/// ```
/// use kosmo_platform::AccessibilityTree;
/// use kosmo_platform::accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
/// use kosmo_testkit::query::{QueryError, find};
///
/// let named = |role, label: &str| {
///     let mut node = Node::new(role);
///     node.set_label(label);
///     node
/// };
/// let mut list = named(Role::List, "History");
/// list.set_children(vec![NodeId(2), NodeId(3)]);
/// let tree = AccessibilityTree::new(TreeUpdate {
///     nodes: vec![
///         (NodeId(1), list),
///         (NodeId(2), named(Role::ListItem, "1+2 = 3")),
///         (NodeId(3), named(Role::ListItem, "1+2 = 3")),
///     ],
///     tree: Some(TreeInfo::new(NodeId(1))),
///     tree_id: TreeId::ROOT,
///     focus: NodeId(1),
/// })
/// .unwrap();
///
/// assert_eq!(find(&tree, Role::List, "History"), Ok(NodeId(1)));
/// assert_eq!(
///     find(&tree, Role::Button, "Evaluate"),
///     Err(QueryError::NotFound { role: Role::Button, name: "Evaluate".to_string() })
/// );
/// assert_eq!(
///     find(&tree, Role::ListItem, "1+2 = 3"),
///     Err(QueryError::NotUnique { role: Role::ListItem, name: "1+2 = 3".to_string(), count: 2 })
/// );
/// ```
pub fn find(tree: &AccessibilityTree, role: Role, name: &str) -> Result<NodeId, QueryError> {
    #[cfg(feature = "call-probes")]
    crate::probe!("kosmo-testkit::find");
    let mut matches = tree
        .nodes()
        .filter(|(_, node)| node.role() == role && node.label() == Some(name))
        .map(|(id, _)| id);
    match (matches.next(), matches.next()) {
        (Some(id), None) => Ok(id),
        (None, _) => Err(QueryError::NotFound {
            role,
            name: name.to_string(),
        }),
        (Some(_), Some(_)) => Err(QueryError::NotUnique {
            role,
            name: name.to_string(),
            count: 2 + matches.count(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use kosmo_platform::accesskit::{Node, TreeId, TreeInfo, TreeUpdate};

    use super::*;

    #[test]
    fn a_node_without_a_label_has_no_name_and_the_count_is_every_match() {
        let item = |label: Option<&str>| {
            let mut node = Node::new(Role::ListItem);
            if let Some(label) = label {
                node.set_label(label);
            }
            node
        };
        // Neither a node without a label whose value is the name nor a
        // node whose label has a space before the name has the name.
        let mut unlabelled = item(None);
        unlabelled.set_value("1+2 = 3");
        let mut list = Node::new(Role::List);
        list.set_children(vec![NodeId(2), NodeId(3), NodeId(4), NodeId(5), NodeId(6)]);
        let tree = AccessibilityTree::new(TreeUpdate {
            nodes: vec![
                (NodeId(1), list),
                (NodeId(2), unlabelled),
                (NodeId(3), item(Some("1+2 = 3"))),
                (NodeId(4), item(Some("1+2 = 3"))),
                (NodeId(5), item(Some("1+2 = 3"))),
                (NodeId(6), item(Some(" 1+2 = 3"))),
            ],
            tree: Some(TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(1),
        })
        .unwrap();
        assert_eq!(
            find(&tree, Role::ListItem, ""),
            Err(QueryError::NotFound {
                role: Role::ListItem,
                name: String::new(),
            })
        );
        assert_eq!(
            find(&tree, Role::ListItem, "1+2 = 3"),
            Err(QueryError::NotUnique {
                role: Role::ListItem,
                name: "1+2 = 3".to_string(),
                count: 3,
            })
        );
    }
}
