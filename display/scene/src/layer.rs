//! The layers of an output and the kinds of views.

/// A layer of an output. Every output has all five; the order of the
/// variants, which `Ord` follows, is their order from the bottom.
///
/// Every view of a layer is above every view of a lower layer, whatever
/// the stacking order within either layer. Application views go only into
/// the application layer and the shell's views only into the shell layer.
/// The background and overlay layers take no view yet, and the trusted
/// layer never takes a view of a session: it is reserved for content that
/// the display server draws itself, and it is empty so far.
///
/// ```
/// use kosmo_scene::Layer;
///
/// assert!(Layer::Application < Layer::Shell);
/// assert_eq!(Layer::ALL.last(), Some(&Layer::Trusted));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// The lowest layer.
    Background,
    /// The layer of application views.
    Application,
    /// The layer of the shell's views.
    Shell,
    /// The layer above the shell, for popups later.
    Overlay,
    /// The highest layer, for the server's own trusted content.
    Trusted,
}

impl Layer {
    /// The five layers from the bottom.
    pub const ALL: [Layer; 5] = [
        Layer::Background,
        Layer::Application,
        Layer::Shell,
        Layer::Overlay,
        Layer::Trusted,
    ];
}

/// The kind of a view, which fixes the one layer it may be placed in.
///
/// ```
/// use kosmo_scene::{Layer, ViewKind};
///
/// assert_eq!(ViewKind::Application.layer(), Layer::Application);
/// assert_eq!(ViewKind::Shell.layer(), Layer::Shell);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ViewKind {
    /// A view that an application created.
    Application,
    /// A view that the shell created through its extension.
    Shell,
}

impl ViewKind {
    /// The layer that views of this kind are placed in: the application
    /// layer for application views and the shell layer for the shell's
    /// views. No kind goes into the background, overlay or trusted layer.
    pub const fn layer(self) -> Layer {
        match self {
            ViewKind::Application => Layer::Application,
            ViewKind::Shell => Layer::Shell,
        }
    }
}
