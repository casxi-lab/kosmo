//! The layers of an output and the kinds of views.

/// A layer of an output. Every output has all five; the order of the
/// variants, which `Ord` follows, is their order from the bottom.
///
/// Every view of a layer is above every view of a lower layer, whatever
/// the stacking order within either layer. Application views go only into
/// the application layer; shell views may use the background, shell and
/// overlay layers; popup views go only into the overlay layer; and the
/// trusted layer never takes a view of a session: it is reserved for
/// content that the display server draws itself.
///
/// ```
/// use kosmo_scene::Layer;
///
/// assert!(Layer::Application < Layer::Shell);
/// assert!(Layer::Shell < Layer::Overlay);
/// assert_eq!(Layer::ALL.last(), Some(&Layer::Trusted));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// The lowest layer, for shell backgrounds.
    Background,
    /// The layer of application views.
    Application,
    /// The layer of the shell's views.
    Shell,
    /// The layer above the shell, for shell overlays and popups.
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

/// The kind of a view, which governs which layers it may occupy and which
/// operations apply to it.
///
/// ```
/// use kosmo_scene::{Layer, ViewKind};
///
/// assert_eq!(ViewKind::Application.layer(), Layer::Application);
/// assert_eq!(ViewKind::Shell.layer(), Layer::Shell);
/// assert_eq!(ViewKind::Popup.layer(), Layer::Overlay);
/// assert!(ViewKind::Shell.allows_layer(Layer::Background));
/// assert!(ViewKind::Shell.allows_layer(Layer::Shell));
/// assert!(ViewKind::Shell.allows_layer(Layer::Overlay));
/// assert!(!ViewKind::Shell.allows_layer(Layer::Application));
/// assert!(!ViewKind::Shell.allows_layer(Layer::Trusted));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ViewKind {
    /// A view that an application created.
    Application,
    /// A view that the shell created through its extension.
    Shell,
    /// A transient popup view anchored to a parent view of the same session.
    Popup,
}

impl ViewKind {
    /// The default layer for views of this kind: the application layer for
    /// application views, the shell layer for shell views and the overlay
    /// layer for popup views.
    pub const fn layer(self) -> Layer {
        match self {
            ViewKind::Application => Layer::Application,
            ViewKind::Shell => Layer::Shell,
            ViewKind::Popup => Layer::Overlay,
        }
    }

    /// Whether a view of this kind may be placed in `layer`.
    ///
    /// Application views are restricted to [`Layer::Application`], popup
    /// views to [`Layer::Overlay`], and shell views to [`Layer::Background`],
    /// [`Layer::Shell`] and [`Layer::Overlay`]. No view kind may enter
    /// [`Layer::Trusted`].
    pub const fn allows_layer(self, layer: Layer) -> bool {
        match self {
            ViewKind::Application => matches!(layer, Layer::Application),
            ViewKind::Shell => {
                matches!(layer, Layer::Background | Layer::Shell | Layer::Overlay)
            }
            ViewKind::Popup => matches!(layer, Layer::Overlay),
        }
    }
}
