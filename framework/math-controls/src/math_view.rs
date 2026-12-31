//! A formula set in two dimensions: its layout with the math font, what it
//! draws, and the read-only control that shows one.

use kosmo_controls::State;
use kosmo_math_layout::{Fitted, Ink, MathBoxes, MathDraw, MathMetrics, MathSizes, fit, layout};
use kosmo_math_model::presentation::{
    Bounds, Opened, PresentationTree, Shortened, is_invisible, visible_form,
};
use kosmo_platform::accesskit::{self, Role};
use kosmo_render::{Command, FontId, Glyph, GlyphId, Path, PathElement};
use kosmo_text::{GlyphPiece, Paragraph, SANS, TextStyle};
use kosmo_types::{Fx, Point, Rect, Size};
use kosmo_ui::{
    App, Catalog, ColorToken, Control, DrawContext, FontSize, Kind, Leaf, Locale, Measure,
    MeasureContext, Measured, Node, Reduction, SizeToken, TreeBox,
};

use crate::metrics::{FontMetrics, font_of, in_font};
use crate::omissions::note_of;

/// The most nodes of the presentation trees that the result view or the
/// read-only formula control sets in two dimensions, all trees of the control
/// together. A control that would set more leaves parts of what is long out. The
/// formula editing control has bounds of its own, which are larger:
/// [`MAX_INPUT_NODES`](crate::MAX_INPUT_NODES),
/// [`MAX_INPUT_COMMANDS`](crate::MAX_INPUT_COMMANDS) and
/// [`MAX_INPUT_ITEMS`](crate::MAX_INPUT_ITEMS).
///
/// The three bounds, with [`MAX_MATH_COMMANDS`] and [`MAX_MATH_ITEMS`], leave
/// room in a display list for the rest of a window: a display list that is
/// too long is refused, and the window would not be drawn at all.
pub const MAX_MATH_NODES: usize = Bounds::SHOWN.nodes;

/// The most commands of a display list that the result view or the read-only
/// formula control draws in two dimensions, without the ground of a selected
/// place; one that would draw more leaves parts of what is long out, and shows
/// text when that is not enough.
pub const MAX_MATH_COMMANDS: usize = 4_096;

/// The most items of a display list, glyphs and elements of paths, that the
/// result view or the read-only formula control draws in two dimensions; one
/// that would draw more leaves parts of what is long out, and shows text when
/// that is not enough.
pub const MAX_MATH_ITEMS: usize = 16_384;

/// The most that a formula draws: the commands of a display list and their
/// items, which are glyphs and elements of paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DrawBounds {
    /// The most commands.
    pub commands: usize,
    /// The most items of all these commands together.
    pub items: usize,
}

impl DrawBounds {
    /// The bounds of a control that shows one formula or one result.
    const WHOLE: DrawBounds = DrawBounds {
        commands: MAX_MATH_COMMANDS,
        items: MAX_MATH_ITEMS,
    };
}

/// The most characters of the line of text that takes the place of a formula
/// beyond a bound. A longer line is cut there, far beyond the right edge of
/// the widest surface.
const MAX_LINE: usize = 4_096;

/// What stands at the end of a line of text that is cut where it can be seen.
const CUT: &str = " ...";

/// The items of the frame of a hole: the start, three lines and the end of
/// its path.
const FRAME_ITEMS: usize = 5;

/// The formulas `trees` of one control at the font size token `size`, broken
/// into lines where they are wider than the room for lines, and all of them one
/// step smaller where that is not enough. Only what cannot be broken is wider
/// than the room then. `None` when they have more than [`MAX_MATH_NODES`] nodes
/// together, and when one nests too deep or is too large. `previous` are the
/// layouts that were in their places before, which save work.
pub(crate) fn typeset(
    trees: &[&PresentationTree],
    size: FontSize,
    previous: &[&MathBoxes],
    cx: &mut MeasureContext<'_>,
) -> Option<Vec<MathBoxes>> {
    let nodes = trees.iter().map(|tree| tree.root().count());
    if nodes.sum::<usize>() > MAX_MATH_NODES {
        return None;
    }
    let sizes = sizes_of(size, cx);
    let set = |width, previous: &[&MathBoxes], cx: &mut MeasureContext<'_>| {
        // The engine has no call probes, so its entries are recorded here, at
        // the only place that calls `fit`, which lays each formula out with
        // `layout` and breaks it.
        #[cfg(feature = "call-probes")]
        {
            kosmo_testkit::probe!("kosmo-math-layout::layout");
            kosmo_testkit::probe!("kosmo-math-layout::fit");
        }
        let mut metrics = FontMetrics(cx.fonts().math());
        fit(trees, sizes, width, &mut metrics, previous).ok()
    };
    let room = cx.wrap_width();
    let fitted = set(room, previous, cx)?;
    #[cfg(feature = "call-probes")]
    cx.count_parts(fitted.laid_out());
    let Fitted {
        formulas,
        is_smaller,
        ..
    } = fitted;
    let is_whole = |boxes: &MathBoxes| {
        boxes.breaks() == 0 && width_of(boxes, Overhang::of(boxes, cx)) <= room.units()
    };
    if !is_smaller && formulas.iter().all(is_whole) {
        return Some(formulas);
    }
    // Each line needs room for the ink that reaches beyond its ends. It is that
    // of the glyph that needs the most, not of the ones at the ends, so that it
    // does not depend on the width: with more room there are never more lines.
    let most = Overhang::most(&formulas, sizes.at(0), cx).units();
    if most == 0 {
        return Some(formulas);
    }
    let room = Fx::from_units((room.units() - most).max(0));
    let before: Vec<&MathBoxes> = formulas.iter().collect();
    let fitted = set(room, &before, cx)?;
    #[cfg(feature = "call-probes")]
    cx.count_parts(fitted.laid_out());
    Some(fitted.formulas)
}

/// The layout of the one formula `tree` at the font size token `size` in one
/// line, however wide that is, or `None` when it nests too deep or is too large.
/// `previous` is the layout that was in its place before, which saves work.
pub(crate) fn typeset_line(
    tree: &PresentationTree,
    size: FontSize,
    previous: Option<&MathBoxes>,
    cx: &mut MeasureContext<'_>,
) -> Option<MathBoxes> {
    let sizes = sizes_of(size, cx);
    let mut metrics = FontMetrics(cx.fonts().math());
    // Recorded here because the engine has no call probes.
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-layout::layout");
    let boxes = layout(tree, sizes, &mut metrics, previous).ok()?;
    #[cfg(feature = "call-probes")]
    cx.count_parts(boxes.work().laid_out as u64);
    Some(boxes)
}

/// The font sizes of a formula at the font size token `size`.
fn sizes_of(size: FontSize, cx: &MeasureContext<'_>) -> MathSizes {
    MathSizes::new([
        cx.font_size(size),
        cx.reduced_size(size, Reduction::First),
        cx.reduced_size(size, Reduction::Second),
    ])
}

/// The width of `boxes` in 1/64 pixel with the ink that reaches beyond its ends.
pub(crate) fn width_of(boxes: &MathBoxes, overhang: Overhang) -> i32 {
    boxes.size().width().units() + overhang.left.units() + overhang.right.units()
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

    /// The room that the ink of `formulas` can need beyond both ends of a line,
    /// wherever they are broken and at the size `size` or a smaller one.
    fn most(formulas: &[MathBoxes], size: Fx, cx: &mut MeasureContext<'_>) -> Fx {
        let mut metrics = FontMetrics(cx.fonts().math());
        let glyphs = formulas.iter().flat_map(MathBoxes::draws);
        let glyphs = glyphs.filter_map(|draw| match draw {
            MathDraw::Glyph { glyph, .. } => Some((glyph.font, glyph.id, *glyph)),
            _ => None,
        });
        // A formula has few different glyphs.
        let mut glyphs: Vec<_> = glyphs.collect();
        glyphs.sort_unstable_by_key(|&(font, id, _)| (font, id));
        glyphs.dedup_by_key(|&mut (font, id, _)| (font, id));
        let (mut left, mut right) = (0, 0);
        for (_, _, glyph) in glyphs {
            let ink = metrics.ink(glyph, size);
            let start = ink.origin().x.units();
            let end = i64::from(start + ink.size().width().units());
            let em = i64::from(metrics.units_per_em(glyph.font)).max(1);
            let advance = i64::from(metrics.advance(glyph)) * i64::from(size.units()) / em;
            left = left.max(-start);
            right = right.max(end - advance);
        }
        let pixel = Fx::UNITS_PER_PIXEL;
        let left = (left + pixel - 1).div_euclid(pixel) * pixel;
        // The ink of a glyph is at most a few em wide.
        Fx::from_units(left + i32::try_from(right).unwrap_or(0))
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

/// What the parts of a [`Drawing`] count in [`Drawing::bytes`]: a command, a
/// glyph and an element of a path.
const COMMAND_BYTES: usize = 64;
const GLYPH_BYTES: usize = 16;
const ELEMENT_BYTES: usize = 32;
const _: () = assert!(size_of::<Run>() <= COMMAND_BYTES);
const _: () = assert!(size_of::<Shape>() <= COMMAND_BYTES);
const _: () = assert!(size_of::<Glyph>() <= GLYPH_BYTES);
const _: () = assert!(size_of::<PathElement>() <= ELEMENT_BYTES);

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

    /// The bytes that it counts where layouts are kept: a fixed size for each
    /// command, glyph and element of a path, no smaller than what they take up.
    pub(crate) fn bytes(&self) -> usize {
        let glyphs: usize = self.runs.iter().map(|run| run.glyphs.len()).sum();
        let elements = self.shapes.iter().map(|shape| match shape {
            Shape::Sign { path, .. } => path.elements().len(),
            Shape::Rule { .. } | Shape::Frame { .. } => 0,
        });
        COMMAND_BYTES * self.commands()
            + GLYPH_BYTES * glyphs
            + ELEMENT_BYTES * elements.sum::<usize>()
    }

    /// The commands that it draws.
    pub(crate) fn commands(&self) -> usize {
        self.runs.len() + self.shapes.len()
    }

    /// The items of its commands.
    pub(crate) const fn items(&self) -> usize {
        self.items
    }

    /// Draws it, the formulas themselves in the color token `text` and the
    /// characters of an error in `error`. The lines of an error are always in
    /// `ColorToken::Error`.
    pub(crate) fn draw(
        &self,
        text: ColorToken,
        error: ColorToken,
        cx: &mut DrawContext<'_, State>,
    ) {
        let token = |ink: Ink| match ink {
            Ink::Text => text,
            Ink::Secondary => ColorToken::TextSecondary,
            Ink::Error => ColorToken::Error,
        };
        let sign = |ink| if ink == Ink::Error { error } else { token(ink) };
        for run in &self.runs {
            let color = cx.color(sign(run.ink));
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
                    let color = cx.color(sign(*ink));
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
/// `ColorToken::Error`. A formula that is wider than the room for lines is
/// broken into lines, and set one step smaller when that is not enough. What is
/// wider than the box even then is clipped, unless the control is in a scroll
/// container that wraps.
///
/// A formula that nests deeper than 64 levels, as `kosmo_math_layout::layout`
/// counts them, that is beyond [`MAX_MATH_NODES`], [`MAX_MATH_COMMANDS`] or
/// [`MAX_MATH_ITEMS`], or that is too long to be broken into lines, is shown
/// with parts of what is long left out, each with the number of these parts
/// beside its mark, as [`PresentationTree::shortened`] leaves them out. When
/// there is nothing long in it, it is one line of text in Fira Sans, of at most
/// 4,096 characters.
///
/// [`MathView::within`] gives one that draws much less, for a formula that is
/// one of many.
///
/// Its accessibility node is a `Role::Math` with its name, which is the formula
/// written in one line unless it was given another one. The control has no
/// presentation state of its own and handles no command.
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
    /// The control that shows `tree`, with the notes beside what is left out in
    /// English.
    pub fn new(tree: PresentationTree) -> MathView {
        MathView::in_language(tree, Locale::En)
    }

    /// The control that shows `tree`, with the notes beside what is left out in
    /// the language `locale`.
    pub fn in_language(tree: PresentationTree, locale: Locale) -> MathView {
        let name = tree.linear_text();
        MathView::with(tree, name, locale, None)
    }

    /// The control named `name` that shows `tree` as one of many formulas, with
    /// the notes beside what is left out in the language `locale`.
    ///
    /// It draws at most `most` in the group of the control. Parts of what is long
    /// are left out as in a result, also when the formula would be within the
    /// bounds without that: a sum of more than 20 terms, for instance, shows 10.
    /// When it draws more than `most` even so, more is left out, in at most three
    /// steps. When that is not enough, it is its name in Fira Sans, of at most
    /// `most.items` characters, which is broken into lines and ends with ` ...`
    /// when it is cut.
    ///
    /// The conditions of a [list](NodeKind::ConditionList) and those beside the
    /// values of a piecewise value are never left out. A condition alone looks like
    /// a value, so give it as a list of one.
    pub fn within(
        tree: PresentationTree,
        name: impl Into<String>,
        locale: Locale,
        most: DrawBounds,
    ) -> MathView {
        MathView::with(tree, name.into(), locale, Some(most))
    }

    fn with(
        tree: PresentationTree,
        name: String,
        locale: Locale,
        most: Option<DrawBounds>,
    ) -> MathView {
        MathView {
            leaf: Leaf::new(Content {
                tree,
                line: name.clone(),
                locale,
                most,
            }),
            name,
        }
    }

    /// Whether the view of the box `laid` shows its formula in part, also when that is a
    /// line of text that is cut. `None` for the box of another control and for one that
    /// [was not laid out](TreeBox::skipped).
    pub fn is_shortened(laid: &TreeBox) -> Option<bool> {
        let (_, shown) = laid.measured::<Content>()?;
        Some(match shown {
            Shown::Formula { is_shortened, .. } => *is_shortened,
            Shown::Line { is_cut, .. } => *is_cut,
        })
    }

    /// The name of its accessibility node, which is the formula written in one
    /// line unless it was given another one.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The content of the leaf of a [`MathView`].
#[derive(Debug, PartialEq, Eq)]
struct Content {
    tree: PresentationTree,
    /// The name of the control.
    line: String,
    /// The language of the notes beside what is left out.
    locale: Locale,
    /// The bounds of a formula that is one of many.
    most: Option<DrawBounds>,
}

/// What a [`MathView`] keeps of its layout.
#[derive(Debug, PartialEq, Eq)]
enum Shown {
    Formula {
        boxes: Box<MathBoxes>,
        drawing: Drawing,
        /// Whether parts of the formula are left out.
        is_shortened: bool,
    },
    Line {
        /// `None` when the font set does not lay it out.
        text: Option<Paragraph>,
        is_cut: bool,
    },
}

impl Content {
    /// The formula `tree` in two dimensions, in which parts are left out when it
    /// `is_shortened`, or `None` when it is beyond a bound or draws more than `most`.
    fn typeset(
        tree: &PresentationTree,
        is_shortened: bool,
        most: DrawBounds,
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> Option<Measured<Shown>> {
        let previous = match cx.previous::<Content>() {
            Some((_, Shown::Formula { boxes, .. })) => Some(&**boxes),
            _ => None,
        };
        let previous: Vec<&MathBoxes> = previous.into_iter().collect();
        let boxes = typeset(&[tree], size, &previous, cx)?.pop()?;
        let overhang = Overhang::of(&boxes, cx);
        let mut drawing = Drawing::default();
        drawing.add(&boxes, Point::new(overhang.left, Fx::ZERO), most.items, cx)?;
        if drawing.commands() > most.commands {
            return None;
        }
        let width = Fx::from_units(width_of(&boxes, overhang));
        Some(Measured {
            size: Size::new(width, boxes.size().height())?,
            baseline: boxes.baseline(),
            boxes: Shown::Formula {
                boxes: Box::new(boxes),
                drawing,
                is_shortened,
            },
        })
    }

    /// The formula with parts of what is long left out and a note beside each
    /// mark, or `None` when there is nothing to leave out.
    fn shortened(&self) -> Option<PresentationTree> {
        let short = self.tree.shortened(&Opened::new(), Bounds::SHOWN)?;
        (!short.omissions().is_empty()).then(|| noted(&short, self.locale))
    }

    /// The formula in two dimensions, within what it may draw, or `None`.
    fn formula(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Option<Measured<Shown>> {
        let Some(most) = self.most else {
            let whole = Content::typeset(&self.tree, false, DrawBounds::WHOLE, size, cx);
            return whole.or_else(|| {
                Content::typeset(&self.shortened()?, true, DrawBounds::WHOLE, size, cx)
            });
        };
        let mut shortenings = self.tree.shortenings(Bounds::SHOWN);
        shortenings.find_map(|short| {
            let is_shortened = !short.omissions().is_empty();
            Content::typeset(&noted(&short, self.locale), is_shortened, most, size, cx)
        })
    }

    /// The text that stands for the formula, broken into lines when it is one of
    /// many, and whether it is cut. There is none when the font set does not lay it out.
    fn text(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> (Option<Paragraph>, bool) {
        let most = self.most.map_or(MAX_LINE, |most| most.items);
        let (mut text, is_cut) = visible(&self.line, most);
        if is_cut && self.most.is_some() {
            let kept = most.saturating_sub(CUT.len());
            text = text.chars().take(kept).chain(CUT.chars()).collect();
        }
        let width = self.most.map(|_| cx.wrap_width());
        let style = TextStyle::new(SANS, cx.font_size(size)).ok();
        let text = style.and_then(|style| cx.fonts().layout(&text, style, width).ok());
        (text, is_cut)
    }
}

/// The formula `short` with the note of each omission in the language `locale`.
pub(crate) fn noted(short: &Shortened, locale: Locale) -> PresentationTree {
    if short.omissions().is_empty() {
        return short.tree().clone();
    }
    // The built-in catalogs are whole, which their tests check.
    Catalog::builtin(locale).map_or_else(
        |_| short.tree().clone(),
        |catalog| short.with_notes(|omission| note_of(omission, &catalog)),
    )
}

impl Measure for Content {
    type Boxes = Shown;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Shown> {
        if let Some(formula) = self.formula(size, cx) {
            return formula;
        }
        let (line, is_cut) = self.text(size, cx);
        Measured {
            size: line
                .as_ref()
                .and_then(|line| Size::new(line.width(), line.height()))
                .unwrap_or(Size::ZERO),
            baseline: line
                .as_ref()
                .and_then(|line| line.lines().first())
                .map_or(Fx::ZERO, |line| line.baseline()),
            boxes: Shown::Line { text: line, is_cut },
        }
    }

    fn bytes(&self, shown: &Shown) -> usize {
        let shown = match shown {
            Shown::Formula { boxes, drawing, .. } => boxes.bytes() + drawing.bytes(),
            Shown::Line { text, .. } => text.as_ref().map_or(0, Paragraph::bytes),
        };
        size_of::<Content>() + size_of::<Shown>() + self.line.len() + shown
    }
}

/// The first `most` characters of `line` with the code point in the place of each
/// character that cannot be seen or that would end the line, and whether there
/// are more.
fn visible(line: &str, most: usize) -> (String, bool) {
    let mut shown = String::new();
    // A code point is written as at least one character.
    for c in line.chars().take(most.saturating_add(1)) {
        if c.is_control() || is_invisible(c) {
            shown.push_str(&visible_form(c));
        } else {
            shown.push(c);
        }
    }
    let is_cut = shown.chars().nth(most).is_some();
    (shown.chars().take(most).collect(), is_cut)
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
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::math_view");
        match cx.measured::<Content>() {
            Some(Shown::Formula { drawing, .. }) => {
                drawing.draw(ColorToken::Text, ColorToken::Error, cx);
            }
            Some(Shown::Line {
                text: Some(line), ..
            }) => {
                // The run starts at the origin, which moves no glyph, so it
                // cannot fail.
                if let Ok(run) = line.run(Point::default(), cx.color(ColorToken::Text)) {
                    cx.draw(run);
                }
            }
            Some(Shown::Line { text: None, .. }) | None => {}
        }
    }
}
