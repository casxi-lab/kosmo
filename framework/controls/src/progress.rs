//! The progress indicator: determinate percentage/step progress and
//! view-model phase-driven indeterminate progress.

use kosmo_platform::accesskit::{self, Role};
use kosmo_types::{Fx, Point, Rect, Size};
use kosmo_ui::{App, Axis, Band, ColorToken, Control, DrawContext, Kind, Node, SizeToken};

use crate::State;

/// The value displayed by a [`ProgressIndicator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProgressValue {
    /// Determinate percentage in `0..=100` (values above 100 clamp to 100).
    Percent(u8),
    /// Determinate step progress (`current` out of `total`).
    Steps {
        /// Completed steps.
        current: u32,
        /// Total steps.
        total: u32,
    },
    /// Indeterminate progress positioned by a view-model phase in `0..=100`
    /// without an internal animation loop.
    Indeterminate {
        /// Phase position in `0..=100` (values above 100 clamp to 100).
        phase: u8,
    },
}

/// A horizontal progress indicator bar sized by [`SizeToken::ProgressHeight`].
///
/// Supports determinate percentage or step progress and view-model-driven
/// indeterminate phase progress without internal frame-clock animation.
/// Its accessibility node has `Role::ProgressIndicator`, named by its
/// accessible name, with numeric bounds and value when determinate.
///
/// ```
/// use kosmo_controls::{ProgressIndicator, ProgressValue};
///
/// let bar = ProgressIndicator::determinate("Evaluating", 60);
/// assert_eq!(bar.name(), "Evaluating");
/// assert_eq!(bar.value(), ProgressValue::Percent(60));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProgressIndicator {
    name: String,
    value: ProgressValue,
}

impl ProgressIndicator {
    /// A determinate percentage progress indicator (`0..=100`).
    pub fn determinate(name: impl Into<String>, percent: u8) -> ProgressIndicator {
        ProgressIndicator {
            name: name.into(),
            value: ProgressValue::Percent(percent.min(100)),
        }
    }

    /// A determinate step progress indicator (`current` of `total`).
    pub fn steps(name: impl Into<String>, current: u32, total: u32) -> ProgressIndicator {
        ProgressIndicator {
            name: name.into(),
            value: ProgressValue::Steps {
                current: current.min(total),
                total,
            },
        }
    }

    /// An indeterminate progress indicator positioned at `phase` (`0..=100`).
    pub fn indeterminate(name: impl Into<String>, phase: u8) -> ProgressIndicator {
        ProgressIndicator {
            name: name.into(),
            value: ProgressValue::Indeterminate {
                phase: phase.min(100),
            },
        }
    }

    /// The accessible name of the progress indicator.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The progress value.
    pub const fn value(&self) -> ProgressValue {
        self.value
    }
}

impl<A: App> Control<A> for ProgressIndicator {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("progress-indicator")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Band(Band::new(Axis::X, SizeToken::ProgressHeight))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::ProgressIndicator);
        node.set_label(self.name.as_str());
        match self.value {
            ProgressValue::Percent(p) => {
                node.set_min_numeric_value(0.0);
                node.set_max_numeric_value(100.0);
                node.set_numeric_value(f64::from(p.min(100)));
            }
            ProgressValue::Steps { current, total } => {
                node.set_min_numeric_value(0.0);
                node.set_max_numeric_value(f64::from(total));
                node.set_numeric_value(f64::from(current.min(total)));
            }
            ProgressValue::Indeterminate { .. } => {}
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        let size = cx.size();
        let rect = Rect::new(Point::default(), size);
        cx.fill_rounded_rect(rect, SizeToken::CornerRadius, ColorToken::Surface);
        let (w, h) = (size.width(), size.height());
        match self.value {
            ProgressValue::Percent(p) => {
                let fill_w = DrawContext::<State>::scale_ratio(w, u32::from(p.min(100)), 100);
                if fill_w > Fx::ZERO
                    && let Some(fill_size) = Size::new(fill_w, h)
                {
                    cx.fill_rounded_rect(
                        Rect::new(Point::default(), fill_size),
                        SizeToken::CornerRadius,
                        ColorToken::Accent,
                    );
                }
            }
            ProgressValue::Steps { current, total } => {
                let fill_w = DrawContext::<State>::scale_ratio(w, current.min(total), total);
                if fill_w > Fx::ZERO
                    && let Some(fill_size) = Size::new(fill_w, h)
                {
                    cx.fill_rounded_rect(
                        Rect::new(Point::default(), fill_size),
                        SizeToken::CornerRadius,
                        ColorToken::Accent,
                    );
                }
            }
            ProgressValue::Indeterminate { phase } => {
                let seg_w = DrawContext::<State>::scale_ratio(w, 1, 4);
                let travel = w.checked_sub(seg_w).unwrap_or(Fx::ZERO);
                let start_x =
                    DrawContext::<State>::scale_ratio(travel, u32::from(phase.min(100)), 100);
                if seg_w > Fx::ZERO
                    && let Some(seg_size) = Size::new(seg_w, h)
                {
                    cx.fill_rounded_rect(
                        Rect::new(Point::new(start_x, Fx::ZERO), seg_size),
                        SizeToken::CornerRadius,
                        ColorToken::Accent,
                    );
                }
            }
        }
        cx.stroke_rounded_rect(
            rect,
            SizeToken::CornerRadius,
            SizeToken::BorderWidth,
            ColorToken::Border,
        );
    }
}
