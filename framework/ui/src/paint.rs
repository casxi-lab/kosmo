//! The drawing pass: the display list of a surface's controls for its
//! damage region.

use kosmo_render::{Command, DisplayList, ListBuilder, ListError};
use kosmo_types::{Damage, DamageRect, Fx, Point, Rect, Size, round};

use crate::app::{App, Canvas, Control, DrawContext};
use crate::hit::{LayoutBox, LayoutError, LayoutResult, Placed, negate};
use crate::layout::LayoutTree;
use crate::tokens::Tokens;
use crate::tree::{Tree, WidgetId};

/// Why the drawing pass gave no display list.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaintError {
    /// The display list refused a command, or a control left a group open.
    List(ListError),
    /// A box is out of preorder, or a position does not fit the numeric
    /// representation, or, in a round, the frame of a surface would exceed
    /// the buffer limits (`LayoutError::InputOutOfRange`).
    Layout(LayoutError),
    /// A box names a control that the tree does not hold.
    MissingControl(WidgetId),
    /// This control drew a command with a colour that is not the value of
    /// a colour token, or a glyph run at a size that is neither the value of
    /// a font size token nor, in a measured leaf that a round draws, a
    /// reduced size of one.
    Untokened(WidgetId),
    /// A capability-gated control (such as a system modal dialog) was mounted
    /// onto a surface other than the overlay surface authorized by its
    /// capability.
    UnauthorizedSurface(WidgetId),
}

impl From<ListError> for PaintError {
    fn from(error: ListError) -> PaintError {
        PaintError::List(error)
    }
}

impl From<LayoutError> for PaintError {
    fn from(error: LayoutError) -> PaintError {
        PaintError::Layout(error)
    }
}

/// A box whose groups the pass has started: its index, what they clip to, and
/// whether the group of its children is started.
struct Open {
    index: usize,
    clip: Rect,
    children: bool,
}

/// The display list of the controls of `layout`, the layout result that hit
/// testing reads, for the region `damage` of their surface, with the
/// colours and font sizes of `tokens`.
///
/// The boxes are visited in preorder, which is the drawing order. A box
/// that is visible inside no rectangle of `damage`, moved by the scroll
/// offsets of its ancestors and clipped by their boxes as
/// [`hit_test`](crate::hit_test) does, is skipped with all its
/// descendants, which lie inside it. Each other box whose control draws
/// has [`Control::draw`] called, with commands relative to the box and
/// clipped to it. The children of a box are drawn in a group that clips
/// them to the box and moves them to its content, its position minus its
/// scroll offset. The group of a control's own commands starts with its
/// first command, so a control that draws nothing adds no group of its
/// own; the group of a box's children starts with its first child that is
/// visible in the damage, and holds no command when none of them draws.
/// Each control that draws adds a group of two commands around its
/// commands, and each box with a child visible in the damage adds a group
/// of two around its children; these count toward the limits of the
/// display list, and a frame beyond them makes the pass return
/// [`PaintError::List`].
///
/// Controls take their colours from `tokens` through
/// [`DrawContext::color`]. Each command that a control draws is checked
/// against `tokens`: a colour that is not the value of a colour token, or a
/// glyph run at a size that is not the value of a font size token, makes
/// the pass return [`PaintError::Untokened`]. The check compares values,
/// not where they come from, so a literal equal to a token's value passes.
/// A layout result does not tell which boxes are measured leaves, so the
/// [reduced sizes](crate::Reduction) of the font size tokens are refused
/// too, which the drawing pass of a round accepts from measured leaves.
///
/// The pass reads only its input. It returns an error, and no list, when a
/// visible box is out of preorder, when a position does not fit, when a box
/// names no control of `tree`, when a control draws a value outside
/// `tokens`, and when the list refuses a command or a control leaves a
/// group open.
pub fn paint<A: App>(
    tree: &Tree<A>,
    layout: &LayoutResult,
    damage: &Damage,
    tokens: &Tokens,
) -> Result<DisplayList, PaintError> {
    draw(tree, layout, None, damage, tokens)
}

/// The drawing pass of a round: [`paint`] over the layout result of
/// `laid`, in which the control of each text leaf gets the text that the
/// layout laid out through [`DrawContext::text`], and that of each measured
/// leaf the boxes that it keeps through [`DrawContext::measured`]. Glyph
/// runs of measured leaves can also have the reduced sizes of `tokens`, and
/// their drawing is moved onto whole pixels, as [`on_pixels`] states. Whether
/// a leaf is visible is judged by its box, as for any other control. A text that
/// fits in its box is drawn whole, also where its last glyph reaches beyond the
/// box: the groups of its box and of the boxes around it that end there clip
/// [behind it](LayoutTree::overhangs), and its box is visible there too.
pub(crate) fn paint_tree<A: App>(
    tree: &Tree<A>,
    laid: &LayoutTree,
    damage: &Damage,
    tokens: &Tokens,
) -> Result<DisplayList, PaintError> {
    draw(tree, &laid.result()?, Some(laid), damage, tokens)
}

/// [`paint`], with the boxes of `laid`, when there is one, for the text and
/// the measured leaf of each box of `layout` at the same index. Whether a
/// control can draw at reduced sizes comes from its box there and not from
/// the control.
fn draw<A: App>(
    tree: &Tree<A>,
    layout: &LayoutResult,
    laid: Option<&LayoutTree>,
    damage: &Damage,
    tokens: &Tokens,
) -> Result<DisplayList, PaintError> {
    let damage = damage
        .rects()
        .iter()
        .map(|&rect| in_units(rect))
        .collect::<Result<Vec<Rect>, LayoutError>>()?;
    let boxes = layout.boxes();
    let overhangs = laid.map(LayoutTree::overhangs).transpose()?;
    let mut list = ListBuilder::new();
    let mut placed: Vec<Option<Placed>> = Vec::with_capacity(boxes.len());
    let mut open: Vec<Open> = Vec::new();
    for (index, layout_box) in boxes.iter().enumerate() {
        let parent = match layout_box.parent {
            Some(parent) => match placed.get(parent).copied().flatten() {
                Some(place) => Some((parent, place)),
                None => {
                    // The parent was skipped.
                    placed.push(None);
                    continue;
                }
            },
            None => None,
        };
        let parent_place = parent.map(|(_, place)| place);
        let overhang = overhangs.as_ref().and_then(|all| all.get(index).copied());
        let clip = match overhang.filter(|overhang| *overhang > Fx::ZERO) {
            Some(overhang) => {
                let around = parent_place.map_or(Point::default(), |place| place.content);
                reaching(layout_box.rect, around.x, overhang).ok_or(LayoutError::Overflow)?
            }
            None => layout_box.rect,
        };
        let drawn = LayoutBox {
            rect: clip,
            ..*layout_box
        };
        let place = Placed::of(parent_place, &drawn)?;
        let mut visible = false;
        for &rect in &damage {
            let both = place
                .visible
                .intersection(rect)
                .ok_or(LayoutError::Overflow)?;
            visible |= both.size().width() > Fx::ZERO && both.size().height() > Fx::ZERO;
        }
        if !visible {
            placed.push(None);
            continue;
        }
        placed.push(Some(place));
        // End the groups of the boxes before this one that are not its
        // ancestors.
        if let Some((parent, _)) = parent {
            if !open.iter().any(|started| started.index == parent) {
                return Err(LayoutError::Order.into());
            }
            while let Some(last) = open.pop_if(|started| started.index != parent) {
                end(&mut list, last)?;
            }
        }
        // Start the group of the parent's children.
        if let Some(last) = open.last_mut()
            && !last.children
        {
            let parent = boxes.get(last.index).ok_or(LayoutError::Order)?;
            let origin = parent.rect.origin();
            let offset = origin
                .translated(negate(parent.scroll.x)?, negate(parent.scroll.y)?)
                .ok_or(LayoutError::Overflow)?;
            list.push(Command::PushClip {
                rect: last.clip,
                offset,
            })?;
            last.children = true;
        }
        if layout_box.draws {
            let id = layout_box.widget;
            let (Some(control), Some(state)) = (tree.control(id), tree.state(id)) else {
                return Err(PaintError::MissingControl(id));
            };
            let laid = laid.and_then(|laid| laid.boxes().get(index));
            // What a box draws itself ends at the box, unless it is a text.
            let own = laid.and_then(|laid| laid.text.as_ref());
            let own = own.filter(|text| text.overhang > Fx::ZERO);
            let own = own.map_or(layout_box.rect, |_| clip);
            let mut canvas = Canvas::new(&mut list, tokens, id, own);
            if let Some(leaf) = laid.filter(|laid| laid.measured.is_some()) {
                // A measured leaf always has a baseline.
                let baseline = leaf.baseline.unwrap_or(Fx::ZERO);
                let group = on_pixels(layout_box.rect, place.content, baseline)
                    .ok_or(LayoutError::Overflow)?;
                canvas = canvas.with_reduced_sizes(true).with_group(group);
            }
            let mut cx = DrawContext::new(id, state, layout_box.rect.size(), laid, canvas);
            control.draw(&mut cx);
            cx.into_canvas().finish()?;
        }
        open.push(Open {
            index,
            clip,
            children: false,
        });
    }
    while let Some(last) = open.pop() {
        end(&mut list, last)?;
    }
    Ok(list.finish()?)
}

/// The box `rect` with its right edge `overhang` farther to the right and then on
/// the next whole pixel of the surface, on which the coordinates of `rect` start at
/// `around`. An edge inside a pixel would dim what is drawn in it. `None` when a
/// place does not fit the numeric representation.
fn reaching(rect: Rect, around: Fx, overhang: Fx) -> Option<Rect> {
    let width = rect.size().width().checked_add(overhang)?;
    let end = around.checked_add(rect.origin().x)?.checked_add(width)?;
    let width = width.checked_add(to_whole_pixel(end))?;
    Some(Rect::new(
        rect.origin(),
        Size::new(width, rect.size().height())?,
    ))
}

/// How far the next whole pixel is from `edge`, which can be on one.
fn to_whole_pixel(edge: Fx) -> Fx {
    Fx::from_units(edge.units().wrapping_neg().rem_euclid(Fx::UNITS_PER_PIXEL))
}

/// The clip and the offset of the group of a measured leaf whose box is
/// `rect` in the group around it and lies at `at` on the surface, with its
/// baseline `baseline` below its top.
///
/// The leaf is moved so that its baseline and its left edge are on the
/// nearest whole pixels of the surface, with ties towards positive infinity
/// as the rasterizer rounds the baselines of glyphs. So the lines and the
/// paths of a formula keep their places among its glyphs wherever its box
/// lies. The clip is the moved box with its edges moved outwards to whole
/// pixels, since an edge inside a pixel would also dim what the leaf draws
/// in it. `None` when a place does not fit the numeric representation.
fn on_pixels(rect: Rect, at: Point, baseline: Fx) -> Option<(Rect, Point)> {
    let to_nearest = |place: Fx| Fx::from_pixels(round(place))?.checked_sub(place);
    let across = to_nearest(at.x)?;
    let down = to_nearest(at.y.checked_add(baseline)?)?;
    let offset = rect.origin().translated(across, down)?;
    let size = rect.size();
    let top = at.y.checked_add(down)?;
    let bottom = top.checked_add(size.height())?;
    // How far the edges are from the whole pixels outside them. The left
    // edge is on one.
    let above = Fx::from_units(top.units().rem_euclid(Fx::UNITS_PER_PIXEL));
    let clip = Rect::new(
        offset.translated(Fx::ZERO, Fx::ZERO.checked_sub(above)?)?,
        Size::new(
            size.width().checked_add(to_whole_pixel(size.width()))?,
            size.height()
                .checked_add(above)?
                .checked_add(to_whole_pixel(bottom))?,
        )?,
    );
    Some((clip, offset))
}

/// Ends the group of the children of a box, if it was started.
fn end(list: &mut ListBuilder, open: Open) -> Result<(), ListError> {
    if open.children {
        list.push(Command::PopClip)?;
    }
    Ok(())
}

/// A damage rectangle in the numeric representation.
fn in_units(rect: DamageRect) -> Result<Rect, LayoutError> {
    let pixels = |value: u32| {
        i32::try_from(value)
            .ok()
            .and_then(Fx::from_pixels)
            .ok_or(LayoutError::Overflow)
    };
    let origin = Point::new(pixels(rect.x())?, pixels(rect.y())?);
    let size =
        Size::new(pixels(rect.width())?, pixels(rect.height())?).ok_or(LayoutError::Overflow)?;
    Ok(Rect::new(origin, size))
}

#[cfg(test)]
mod tests;
