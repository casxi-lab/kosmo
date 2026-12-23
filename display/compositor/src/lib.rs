//! Software compositing, private view backing copies, scan-out format
//! conversion and per-output frame budget state for kosmo's display
//! server.
//!
//! `kosmo-compositor` sits in layer `D2` of the `display/` workspace,
//! outside the trusted pure core: it reads the read-only scene from
//! [`kosmo_scene::ViewTree`], seals committed client buffers into private
//! [`Rgba8Premul`](kosmo_types::PixelFormat::Rgba8Premul) copies using
//! [`kosmo_surface::copy_rows`] and [`kosmo_surface::copy_rect_rows`],
//! composites only damaged pixels using pure integer arithmetic, converts
//! damaged output rectangles to scan-out formats solely through
//! [`kosmo_types::convert`], and maintains per-output frame budget and
//! drop-frame state driven by caller-supplied [`MonoTime`](kosmo_types::MonoTime)
//! readings.
//!
//! Because every pixel calculation depends only on the pixel coordinate,
//! the background clear color, the ordered [`Placed`](kosmo_scene::Placed)
//! views and their private copies, compositing a [`Damage`](kosmo_types::Damage)
//! region produces the exact same bytes inside the damaged rectangles as
//! composing the whole output frame.
//!
//! ```
//! use kosmo_compositor::{
//!     FrameBuffer, PrivateCopies, compose_tree_scene,
//! };
//! use kosmo_scene::{
//!     Input, Layer, Limits, Outcome, OutputKey, Rect, SessionKey, Size, ViewKind, ViewKey,
//!     ViewTree,
//! };
//! use kosmo_types::{BufferDesc, Damage, PixelFormat};
//!
//! let size = Size::new(4, 4);
//! let mut tree = ViewTree::new(&[size], Limits { views: 8, views_per_session: 8 }).unwrap();
//! let (output, view, session) = (OutputKey::new(0), ViewKey::new(1), SessionKey::new(1));
//! assert_eq!(
//!     tree.step(Input::Register { view, session, kind: ViewKind::Application }),
//!     Outcome::Accepted
//! );
//! assert_eq!(
//!     tree.step(Input::Place {
//!         view,
//!         output,
//!         layer: Layer::Application,
//!         rect: Rect::new(1, 1, 2, 2),
//!     }),
//!     Outcome::Accepted
//! );
//!
//! let mut copies = PrivateCopies::new();
//! copies.allocate(view, 2, 2).unwrap();
//! let src_desc = BufferDesc::new(2, 2, 8, PixelFormat::Rgba8Premul).unwrap();
//! let src = [200_u8, 40, 20, 255].repeat(4);
//! let mut view_damage = Damage::new(src_desc);
//! view_damage.add(0, 0, 2, 2);
//! copies.seal_commit(view, src_desc, &src, &view_damage).unwrap();
//!
//! let mut target = FrameBuffer::new_opaque_black(4, 4).unwrap();
//! let mut out_damage = Damage::new(target.desc());
//! out_damage.add(0, 0, 4, 4);
//! compose_tree_scene(&tree, output, &copies, [10, 20, 30, 255], &out_damage, &mut target).unwrap();
//!
//! // Pixel (0, 0) gets the background; pixel (1, 1) gets the view pixel.
//! assert_eq!(&target.bytes()[0..4], &[10, 20, 30, 255]);
//! assert_eq!(&target.bytes()[20..24], &[200, 40, 20, 255]);
//! ```

#![forbid(unsafe_code)]

extern crate alloc;

mod budget;
mod buffer;
mod compose;
#[cfg(any(test, feature = "call-probes"))]
pub mod probes;
mod transform;

/// Records a call of the entry named by the literal, `"<crate>::<entry>"`.
#[cfg(any(test, feature = "call-probes"))]
#[macro_export]
macro_rules! probe {
    ($entry:literal) => {
        $crate::probes::record($entry)
    };
}

pub use budget::{
    BudgetError, DEFAULT_FRAME_PERIOD_NS, OutputFrameState, REQ_PER_ROUND, SLICE_PX, SliceOutcome,
};
pub use buffer::{
    CopySliceCursor, CopySliceOutcome, FrameBuffer, FrameError, PrivateCopies, SealError, ViewId,
};
pub use compose::{
    ComposeError, ComposeOptions, blend_source_over, compose_scene, compose_scene_with_options,
    compose_tree_scene, compose_tree_scene_with_options, dim_shell_pixel,
};
pub use transform::{
    OutputScale, OutputTransform, TransformError, physical_dimensions,
    transform_and_scale_framebuffer,
};
