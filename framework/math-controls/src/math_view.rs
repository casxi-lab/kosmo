//! A formula set in two dimensions: its layout with the math font, what it
//! draws, and the read-only control that shows one.

use kosmo_controls::State;
use kosmo_math_layout::{Ink, MathBoxes, MathDraw, MathMetrics, MathSizes, layout};
use kosmo_math_model::presentation::{PresentationTree, is_invisible, visible_form};
use kosmo_platform::accesskit::{self, Role};
use kosmo_render::{Command, FontId, Glyph, GlyphId, Path};
use kosmo_text::{GlyphPiece, Paragraph, SANS, TextStyle};
use kosmo_types::{Fx, Point, Rect, Size};
use kosmo_ui::{
    App, ColorToken, Control, DrawContext, FontSize, Kind, Leaf, Measure, MeasureContext, Measured,
    Node, Reduction, SizeToken,
};

use crate::metrics::{FontMetrics, font_of, in_font};

/// The most nodes of the presentation trees that the result view or the
/// read-only formula control sets in two dimensions, all trees of the control
/// together. A control that would set more shows a line of text. The formula
/// editing control has bounds of its own, which are larger:
/// [`MAX_INPUT_NODES`](crate::MAX_INPUT_NODES),
/// [`MAX_INPUT_COMMANDS`](crate::MAX_INPUT_COMMANDS) and
/// [`MAX_INPUT_ITEMS`](crate::MAX_INPUT_ITEMS).
///
/// The three bounds, with [`MAX_MATH_COMMANDS`] and [`MAX_MATH_ITEMS`], leave
/// room in a display list for the rest of a window: a display list that is
/// too long is refused, and the window would not be drawn at all.
pub const MAX_MATH_NODES: usize = 4_096;

/// The most commands of a display list that the result view or the read-only
/// formula control draws in two dimensions; one that would draw more shows a
/// line of text.
pub const MAX_MATH_COMMANDS: usize = 4_096;

/// The most items of a display list, glyphs and elements of paths, that the
/// result view or the read-only formula control draws in two dimensions; one
/// that would draw more shows a line of text.
pub const MAX_MATH_ITEMS: usize = 16_384;

/// The most characters of the line of text that takes the place of a formula
/// beyond a bound. A longer line is cut there, far beyond the right edge of
/// the widest surface.
const MAX_LINE: usize = 4_096;

/// The items of the frame of a hole: the start, three lines and the end of
/// its path.
const FRAME_ITEMS: usize = 5;

/// The layout of `tree` at the font size token `size`, or `None` when it
/// nests too deep or is too large. `previous` is the layout that was in its
/// place before, which saves work.
pub(crate) fn typeset(
    tree: &PresentationTree,
    size: FontSize,
    previous: Option<&MathBoxes>,
    cx: &mut MeasureContext<'_>,
) -> Option<MathBoxes> {
    let sizes = MathSizes::new([
        cx.font_size(size),
        cx.reduced_size(size, Reduction::First),
        cx.reduced_size(size, Reduction::Second),
    ]);
    let mut metrics = FontMetrics(cx.fonts().math());
    // The engine has no call probes, so its entry is recorded here, at the
    // only place that calls it.
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-layout::layout");
    layout(tree, sizes, &mut metrics, previous).ok()
}

/// How far ink reaches beyond the left end and beyond the right end of a
/// formula, on the left in whole pixels, so that the formula stays on whole
/// pixels behind the room for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Overhang {
    pub(crate) left: Fx,
    pub(crate) right: Fx,
}

impl Overhang {
    /// The overhang of `boxes`. Only a glyph can reach beyond the formula,
    /// and only one whose origin is within an em of the end.
    pub(crate) fn of(boxes: &MathBoxes, cx: &mut MeasureContext<'_>) -> Overhang {
        let mut metrics = FontMetrics(cx.fonts().math());
        let width = boxes.size().width().units();
        let (mut left, mut right) = (0, 0);
        for draw in boxes.draws() {
            let MathDraw::Glyph {
                glyph,
                size,
                origin,
                ..
            } = draw
            else {
                continue;
            };
            let (x, em) = (origin.x.units(), size.units());
            if x >= em && x < width - 2 * em {
                continue;
            }
            let ink = metrics.ink(*glyph, *size);
            let start = x + ink.origin().x.units();
            left = left.max(-start);
            right = right.max(start + ink.size().width().units() - width);
        }
        let pixel = Fx::UNITS_PER_PIXEL;
        Overhang {
            left: Fx::from_units((left + pixel - 1).div_euclid(pixel) * pixel),
            right: Fx::from_units(right),
        }
    }
}

/// What a formula or several draw, in the coordinates of the leaf that holds
/// them. It is made when the leaf is measured, since only then there is a
/// font set to assemble signs with.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Drawing {
    /// The glyphs, those of one font, size and ink together. There are two
    /// fonts, three sizes and three inks, so there are few of them.
    runs: Vec<Run>,
    shapes: Vec<Shape>,
    /// The items of all these commands.
    items: usize,
}

/// All glyphs of one font, size and ink.
#[derive(Debug, PartialEq, Eq)]
struct Run {
    font: FontId,
    size: Fx,
    ink: Ink,
    glyphs: Vec<Glyph>,
}

/// What is drawn besides glyphs.
#[derive(Debug, PartialEq, Eq)]
enum Shape {
    Rule {
        rect: Rect,
        ink: Ink,
    },
    /// A sign that is assembled from parts.
    Sign {
        path: Path,
        ink: Ink,
    },
    /// The frame of a hole.
    Frame {
        rect: Rect,
    },
}

impl Drawing {
    /// Adds the formula `boxes` with its top left corner at `at`. `None` when
    /// a place does not fit the numeric representation, or as soon as there
    /// are more than `most` items: a few tall brackets have very many.
    pub(crate) fn add(
        &mut self,
        boxes: &MathBoxes,
        at: Point,
        most: usize,
        cx: &mut MeasureContext<'_>,
    ) -> Option<()> {
        let moved = |rect: Rect| {
            let origin = rect.origin().translated(at.x, at.y)?;
            Some(Rect::new(origin, rect.size()))
        };
        for draw in boxes.draws() {
            if self.items > most {
                return None;
            }
            let shape = match draw {
                MathDraw::Glyph {
                    glyph,
                    size,
                    origin,
                    ink,
                } => {
                    let glyphs = self.run(font_of(*glyph), *size, *ink);
                    glyphs.push(Glyph {
                        id: GlyphId::new(glyph.id.into()),
                        origin: origin.translated(at.x, at.y)?,
                    });
                    self.items += 1;
                    continue;
                }
                MathDraw::Rule { rect, ink } => Shape::Rule {
                    rect: moved(*rect)?,
                    ink: *ink,
                },
                MathDraw::Assembly { pieces, size, ink } => {
                    let pieces = pieces.iter().map(|piece| {
                        Some(GlyphPiece {
                            glyph: in_font(piece.glyph),
                            origin: piece.origin.translated(at.x, at.y)?,
                            top: piece.top.checked_add(at.y)?,
                            bottom: piece.bottom.checked_add(at.y)?,
                        })
                    });
                    let pieces: Vec<GlyphPiece> = pieces.collect::<Option<_>>()?;
                    Shape::Sign {
                        path: cx.fonts().math().assembly_path(&pieces, *size),
                        ink: *ink,
                    }
                }
                MathDraw::Hole { rect } => Shape::Frame {
                    rect: moved(*rect)?,
                },
                // The engine draws nothing else.
                _ => return None,
            };
            self.items += match &shape {
                Shape::Rule { .. } => 0,
                Shape::Sign { path, .. } => path.elements().len(),
                Shape::Frame { .. } => FRAME_ITEMS,
            };
            self.shapes.push(shape);
        }
        (self.items <= most).then_some(())
    }

    /// The glyphs of `font` at the size `size` in the ink `ink`.
    fn run(&mut self, font: FontId, size: Fx, ink: Ink) -> &mut Vec<Glyph> {
        let key = (font, size, ink);
        let found = self
            .runs
            .iter()
            .position(|run| (run.font, run.size, run.ink) == key);
        let index = found.unwrap_or(self.runs.len());
        if found.is_none() {
            self.runs.push(Run {
                font,
                size,
                ink,
                glyphs: Vec::new(),
            });
        }
        &mut self.runs[index].glyphs
    }

    /// The commands that it draws.
    pub(crate) fn commands(&self) -> usize {
        self.runs.len() + self.shapes.len()
    }

    /// The items of its commands.
    pub(crate) const fn items(&self) -> usize {
        self.items
    }

    /// Draws it, the formulas themselves in the color token `text`.
    pub(crate) fn draw(&self, text: ColorToken, cx: &mut DrawContext<'_, State>) {
        let token = |ink: Ink| match ink {
            Ink::Text => text,
            Ink::Secondary => ColorToken::TextSecondary,
            Ink::Error => ColorToken::Error,
        };
        for run in &self.runs {
            let color = cx.color(token(run.ink));
            cx.draw(Command::Glyphs {
                font: run.font,
                size: run.size,
                color,
                glyphs: run.glyphs.clone(),
            });
        }
        for shape in &self.shapes {
            match shape {
                Shape::Rule { rect, ink } => cx.fill_rect(*rect, token(*ink)),
                Shape::Sign { path, ink } => {
                    let color = cx.color(token(*ink));
                    cx.draw(Command::FillPath {
                        path: path.clone(),
                        color,
                    });
                }
                Shape::Frame { rect } => {
                    cx.stroke_rect(*rect, SizeToken::BorderWidth, ColorToken::TextSecondary);
                }
            }
        }
    }
}

/// The read-only formula control: a formula set in two dimensions at
/// `FontSize::Body`, as a measured leaf with the baseline of the formula.
///
/// The formula itself is drawn in `ColorToken::Text`, its holes and other
/// marks in `ColorToken::TextSecondary`, and a part that an error is about in
/// `ColorToken::Error`. A formula that nests deeper than 64 levels, as
/// `kosmo_math_layout::layout` counts them, or that is beyond
/// [`MAX_MATH_NODES`], [`MAX_MATH_COMMANDS`] or [`MAX_MATH_ITEMS`], is one
/// line of text in Fira Sans instead, of at most 4,096 characters. What is
/// wider than the box is clipped.
///
/// Its accessibility node is a `Role::Math` that is named by the formula
/// written in one line. The control has no presentation state of its own and
/// handles no command.
///
/// ```
/// use kosmo_math_controls::MathView;
/// use kosmo_math_model::presentation::{Node, NodeKind, PresentationTree};
/// use kosmo_math_model::Origin;
///
/// let number = |text: &str| Node::new(NodeKind::Number(text.into()), Origin::Frame);
/// let half = NodeKind::Fraction { numerator: number("1")?, denominator: number("2")? };
/// let view = MathView::new(PresentationTree::new(Node::new(half, Origin::Frame)?));
/// assert_eq!(view.name(), "1/2");
/// # Ok::<(), kosmo_math_model::presentation::TooDeep>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MathView {
    name: String,
    leaf: Leaf,
}

impl MathView {
    /// The control that shows `tree`.
    pub fn new(tree: PresentationTree) -> MathView {
        let name = tree.linear_text();
        MathView {
            leaf: Leaf::new(Content {
                tree,
                line: name.clone(),
            }),
            name,
        }
    }

    /// The formula written in one line, the name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The content of the leaf of a [`MathView`].
#[derive(Debug, PartialEq, Eq)]
struct Content {
    tree: PresentationTree,
    /// The formula written in one line.
    line: String,
}

/// What a [`MathView`] keeps of its layout.
#[derive(Debug, PartialEq, Eq)]
enum Shown {
    Formula {
        boxes: Box<MathBoxes>,
        drawing: Drawing,
    },
    /// The line of text, `None` when the font set does not lay it out.
    Line(Option<Paragraph>),
}

impl Content {
    /// The formula in two dimensions, or `None` when it is beyond a bound.
    fn typeset(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Option<Measured<Shown>> {
        if self.tree.root().count() > MAX_MATH_NODES {
            return None;
        }
        let previous = match cx.previous::<Content>() {
            Some((_, Shown::Formula { boxes, .. })) => Some(&**boxes),
            _ => None,
        };
        let boxes = typeset(&self.tree, size, previous, cx)?;
        let overhang = Overhang::of(&boxes, cx);
        let mut drawing = Drawing::default();
        drawing.add(
            &boxes,
            Point::new(overhang.left, Fx::ZERO),
            MAX_MATH_ITEMS,
            cx,
        )?;
        if drawing.commands() > MAX_MATH_COMMANDS {
            return None;
        }
        let width = boxes
            .size()
            .width()
            .checked_add(overhang.left)?
            .checked_add(overhang.right)?;
        Some(Measured {
            size: Size::new(width, boxes.size().height())?,
            baseline: boxes.baseline(),
            boxes: Shown::Formula {
                boxes: Box::new(boxes),
                drawing,
            },
        })
    }
}

impl Measure for Content {
    type Boxes = Shown;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Shown> {
        if let Some(measured) = self.typeset(size, cx) {
            return measured;
        }
        let style = TextStyle::new(SANS, cx.font_size(size));
        let line = style.and_then(|style| cx.fonts().layout(&visible(&self.line), style, None));
        let line = line.ok();
        Measured {
            size: line
                .as_ref()
                .and_then(|line| Size::new(line.width(), line.height()))
                .unwrap_or(Size::ZERO),
            baseline: line
                .as_ref()
                .and_then(|line| line.lines().first())
                .map_or(Fx::ZERO, |line| line.baseline()),
            boxes: Shown::Line(line),
        }
    }
}

/// The first [`MAX_LINE`] characters of `line` with the code point in the place
/// of each character that cannot be seen or that would end the line.
fn visible(line: &str) -> String {
    let mut shown = String::new();
    // A code point is written as at least one character.
    for c in line.chars().take(MAX_LINE) {
        if c.is_control() || is_invisible(c) {
            shown.push_str(&visible_form(c));
        } else {
            shown.push(c);
        }
    }
    shown.chars().take(MAX_LINE).collect()
}

impl<A: App> Control<A> for MathView {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("math")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Measured {
            leaf: &self.leaf,
            size: FontSize::Body,
        }
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Math);
        node.set_label(self.name.as_str());
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        match cx.measured::<Content>() {
            Some(Shown::Formula { drawing, .. }) => drawing.draw(ColorToken::Text, cx),
            Some(Shown::Line(Some(line))) => {
                // The run starts at the origin, which moves no glyph, so it
                // cannot fail.
                if let Ok(run) = line.run(Point::default(), cx.color(ColorToken::Text)) {
                    cx.draw(run);
                }
            }
            Some(Shown::Line(None)) | None => {}
        }
    }
}
