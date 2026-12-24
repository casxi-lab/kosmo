//! The update region of two display lists: the part of a surface that has
//! to be drawn again when one list follows the other.

use alloc::vec::Vec;
use core::cmp::{max, min};

use kosmo_types::{BufferDesc, Damage, Fx, MAX_DAMAGE_RECTS, Point, Rect};

use crate::list::{Command, DisplayList, Path, PathElement};

/// The 1/64-pixel units of one pixel.
const PIXEL: i64 = 64;

/// How many commands of the other list are searched for a command that does
/// not match in its place. It bounds the work; a match farther away is
/// missed, which only makes the region larger.
const LOOK_AHEAD: usize = 64;

/// The most rectangles kept while the region is built. One more replaces
/// them all by their outer box, which bounds the work.
const MAX_WORKING_RECTS: usize = 64;

/// The longest side, in pixels, of the box of an outline, with what is added
/// around it, that is trusted.
const MAX_OUTLINE_SIDE: i64 = 8_192;

/// The farthest edge from the origin, in pixels, of the box of an outline,
/// with what is added around it, that is trusted.
const MAX_OUTLINE_EDGE: i64 = 16_384;

/// The region of a surface that has to be drawn again when the display list
/// `new` follows `old`, joined with `pending`, the region that earlier
/// frames left undrawn. `buffer` describes the buffer of the surface, whose
/// size the result has.
///
/// Drawing `new` only inside the region, over the frame of `old`, gives byte
/// for byte the frame that drawing `new` whole gives. This holds when both
/// lists are for a surface of the size of `buffer`, both are drawn with the
/// same glyph masks, and the kept frame is the frame of `old` everywhere
/// outside `pending`; otherwise the caller draws the whole surface.
///
/// The lists are compared command by command, each with the offsets of its
/// groups added together and with its effective clip. The commands that both
/// lists hold in the same order draw the same in both; the region holds the
/// box of every other command, of the old list and of the new one:
///
/// - a filled rectangle: the rectangle;
/// - a rounded rectangle or a filled path: the box of its corners or of all
///   its points, control points included, and 1 pixel around it, since a
///   rasterizer may leave the box of the control points when it flattens a
///   curve;
/// - a stroke: the same box, and twice the width of the stroke around it,
///   which holds its joins and caps;
/// - a run of glyphs: its effective clip, since a list does not hold the
///   size of a glyph.
///
/// Each box is cut with the effective clip, or with the surface outside
/// every group, and grown to whole pixels. The effective clip also replaces
/// the box of a rounded rectangle, a path or a stroke that, with the pixels
/// added around it, is longer than 8,192 pixels or reaches farther than
/// 16,384 pixels from the origin. When the offsets of nested groups do not
/// fit in an [`Fx`], the region is the whole surface.
///
/// The rectangles of the region share no pixel, are at most
/// [`MAX_DAMAGE_RECTS`] and are ordered by their top and then their left
/// edge. Rectangles that overlap are replaced by the box around them until
/// none do, and when more than [`MAX_DAMAGE_RECTS`] are left, one box around
/// all of them replaces them.
///
/// ```
/// use kosmo_render::{Color, Command, ListBuilder, update_region};
/// use kosmo_types::{BufferDesc, Damage, DamageRect, Fx, PixelFormat, Point, Rect, Size};
///
/// let px = |pixels| Fx::from_pixels(pixels).unwrap();
/// let list = |left| {
///     let rect = Rect::new(Point::new(px(left), px(4)), Size::new(px(2), px(16)).unwrap());
///     let mut builder = ListBuilder::new();
///     builder.push(Command::FillRect { rect, color: Color::opaque(0, 0, 0) }).unwrap();
///     builder.finish().unwrap()
/// };
/// let buffer = BufferDesc::new(100, 40, 400, PixelFormat::Rgba8Premul).unwrap();
/// let none = Damage::new(buffer);
///
/// assert!(update_region(&list(10), &list(10), &none, buffer).is_empty());
/// // The place that the rectangle left and the place that it moved to.
/// let moved = update_region(&list(10), &list(30), &none, buffer);
/// assert_eq!(
///     moved.rects(),
///     [DamageRect::new(10, 4, 2, 16).unwrap(), DamageRect::new(30, 4, 2, 16).unwrap()]
/// );
/// ```
pub fn update_region(
    old: &DisplayList,
    new: &DisplayList,
    pending: &Damage,
    buffer: BufferDesc,
) -> Damage {
    let whole = Edges {
        left: 0,
        top: 0,
        right: i64::from(buffer.width()),
        bottom: i64::from(buffer.height()),
    };
    let surface = whole.scaled(PIXEL);
    let mut region = Region::default();
    match (items(old, surface), items(new, surface)) {
        (Some(old), Some(new)) => leftovers(&old, &new, |item| {
            region.join(item.outer_box(surface).to_pixels());
        }),
        _ => region.join(whole),
    }
    for rect in pending.rects() {
        let (left, top) = (i64::from(rect.x()), i64::from(rect.y()));
        let pending = Edges {
            left,
            top,
            right: left + i64::from(rect.width()),
            bottom: top + i64::from(rect.height()),
        };
        region.join(pending.cut(whole));
    }
    region.damage(buffer)
}

/// The edges of a box, right and bottom excluded, in 1/64 pixel or in whole
/// pixels as each use says. A box whose right edge is not after its left
/// one, or whose bottom edge is not after its top one, is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edges {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl Edges {
    /// The empty box at the origin.
    const EMPTY: Edges = Edges {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };

    /// `rect` moved by `at`, in 1/64 pixel.
    fn of(rect: Rect, at: Point) -> Edges {
        let left = units(rect.origin().x) + units(at.x);
        let top = units(rect.origin().y) + units(at.y);
        Edges {
            left,
            top,
            right: left + units(rect.size().width()),
            bottom: top + units(rect.size().height()),
        }
    }

    /// The box around all points of `path`, control points included, moved
    /// by `at`, in 1/64 pixel. It has no width or no height when the points
    /// lie on one vertical or horizontal line.
    fn around(path: &Path, at: Point) -> Edges {
        let mut around: Option<Edges> = None;
        let mut add = |point: Point| {
            let (x, y) = (units(point.x) + units(at.x), units(point.y) + units(at.y));
            let point = Edges {
                left: x,
                top: y,
                right: x,
                bottom: y,
            };
            around = Some(around.map_or(point, |around| around.outer(point)));
        };
        for element in path.elements() {
            match *element {
                PathElement::MoveTo(to) | PathElement::LineTo(to) => add(to),
                PathElement::QuadTo(control, to) => [control, to].into_iter().for_each(&mut add),
                PathElement::CubicTo(first, second, to) => {
                    [first, second, to].into_iter().for_each(&mut add);
                }
                PathElement::Close => {}
            }
        }
        around.unwrap_or(Edges::EMPTY)
    }

    /// The box with every edge multiplied by `factor`.
    fn scaled(self, factor: i64) -> Edges {
        Edges {
            left: self.left * factor,
            top: self.top * factor,
            right: self.right * factor,
            bottom: self.bottom * factor,
        }
    }

    /// The box with `margin` added on each side.
    fn grown(self, margin: i64) -> Edges {
        Edges {
            left: self.left - margin,
            top: self.top - margin,
            right: self.right + margin,
            bottom: self.bottom + margin,
        }
    }

    /// The part of the box inside `other`.
    fn cut(self, other: Edges) -> Edges {
        Edges {
            left: max(self.left, other.left),
            top: max(self.top, other.top),
            right: min(self.right, other.right),
            bottom: min(self.bottom, other.bottom),
        }
    }

    /// The smallest box that holds the edges of both.
    fn outer(self, other: Edges) -> Edges {
        Edges {
            left: min(self.left, other.left),
            top: min(self.top, other.top),
            right: max(self.right, other.right),
            bottom: max(self.bottom, other.bottom),
        }
    }

    fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    /// Whether a pixel lies in both, neither of them empty.
    fn overlaps(self, other: Edges) -> bool {
        !self.cut(other).is_empty()
    }

    /// The smallest box of whole pixels that holds this one, which is in
    /// 1/64 pixel; an empty box stays empty.
    fn to_pixels(self) -> Edges {
        if self.is_empty() {
            return Edges::EMPTY;
        }
        Edges {
            left: self.left.div_euclid(PIXEL),
            top: self.top.div_euclid(PIXEL),
            right: -(-self.right).div_euclid(PIXEL),
            bottom: -(-self.bottom).div_euclid(PIXEL),
        }
    }
}

/// `value` in 1/64 pixel, with room for sums.
fn units(value: Fx) -> i64 {
    i64::from(value.units())
}

/// A command that draws, with what the groups around it add. Two equal
/// items draw the same on the same surface with the same glyph masks: the
/// clips around a command count only as the one rectangle that they leave,
/// as [`Rasterizer`](crate::Rasterizer) states.
///
/// The parts are compared as they are written: a command at other
/// coordinates in a group of another offset is not equal, even where both
/// come to the same place, and neither are a clip that covers the surface
/// and no clip, since a rasterizer may round the two differently.
#[derive(PartialEq, Eq)]
struct Item<'a> {
    /// The offsets of the enclosing groups added together.
    at: Point,
    /// The clips of the enclosing groups cut with each other and with the
    /// surface, in 1/64 pixel, or `None` outside every group.
    clip: Option<Edges>,
    command: &'a Command,
}

impl Item<'_> {
    /// The box outside which the item draws nothing, in 1/64 pixel and
    /// inside `surface`; an empty box when it draws nothing at all.
    fn outer_box(&self, surface: Edges) -> Edges {
        let clip = self.clip.unwrap_or(surface);
        let drawn = match self.command {
            Command::FillRect { rect, .. } => Edges::of(*rect, self.at),
            Command::FillRoundedRect { rect, .. } => outline(Edges::of(*rect, self.at), 0, clip),
            Command::FillPath { path, .. } => outline(Edges::around(path, self.at), 0, clip),
            Command::StrokePath { width, .. } if *width == Fx::ZERO => Edges::EMPTY,
            Command::StrokePath { path, width, .. } => {
                outline(Edges::around(path, self.at), 2 * units(*width), clip)
            }
            Command::Glyphs { glyphs, .. } if glyphs.is_empty() => Edges::EMPTY,
            Command::Glyphs { .. } => clip,
            // Groups are not items: they are the offset and the clip of the
            // commands inside them.
            Command::PushClip { .. } | Command::PopClip => Edges::EMPTY,
        };
        drawn.cut(clip)
    }
}

/// The box of an outline whose points lie in `points` and which reaches
/// `reach` beyond them: the box grown by the reach and by 1 pixel, or
/// `clip` when the box is too large to be trusted.
///
/// The pixel is for the rasterizer, which flattens curves within a
/// tolerance and may leave the box of the control points by a small part of
/// a pixel. The tolerance holds only up to a size. The pixel also keeps one
/// in which the outline and the edge of the clip lie beside each other: both
/// cover a part of it, and the product of the two coverages gives it color.
fn outline(points: Edges, reach: i64, clip: Edges) -> Edges {
    let drawn = points.grown(reach + PIXEL);
    let longest = max(drawn.right - drawn.left, drawn.bottom - drawn.top);
    let farthest = max(max(-drawn.left, -drawn.top), max(drawn.right, drawn.bottom));
    if longest > MAX_OUTLINE_SIDE * PIXEL || farthest > MAX_OUTLINE_EDGE * PIXEL {
        clip
    } else {
        drawn
    }
}

/// The commands of `list` that draw on `surface`, in drawing order, or
/// `None` when the offsets of nested groups do not fit in an [`Fx`].
/// Commands inside an empty clip are left out.
fn items(list: &DisplayList, surface: Edges) -> Option<Vec<Item<'_>>> {
    let mut items = Vec::with_capacity(list.commands().len());
    let mut groups: Vec<(Point, Option<Edges>)> = Vec::new();
    let mut at = Point::default();
    let mut clip: Option<Edges> = None;
    for command in list.commands() {
        match command {
            Command::PushClip { rect, offset } => {
                groups.push((at, clip));
                clip = Some(Edges::of(*rect, at).cut(clip.unwrap_or(surface)));
                at = at.translated(offset.x, offset.y)?;
            }
            Command::PopClip => (at, clip) = groups.pop().unwrap_or_default(),
            _ if clip.is_some_and(Edges::is_empty) => {}
            _ => items.push(Item { at, clip, command }),
        }
    }
    Some(items)
}

/// Matches equal items of both lists in order and calls `changed` for every
/// item of either list that is left over.
///
/// Any match that keeps the order is right: the items left over draw nothing
/// outside their boxes, and what remains there is the same sequence in both
/// lists. The match takes the common start and the common end, and between
/// them the nearest equal item within [`LOOK_AHEAD`].
fn leftovers(old: &[Item<'_>], new: &[Item<'_>], mut changed: impl FnMut(&Item<'_>)) {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (mut old, mut new) = (&old[start..], &new[start..]);
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);
    while let ([a, old_rest @ ..], [b, new_rest @ ..]) = (old, new) {
        if a == b {
            (old, new) = (old_rest, new_rest);
            continue;
        }
        let in_old = old_rest.iter().take(LOOK_AHEAD).position(|item| item == b);
        let in_new = new_rest.iter().take(LOOK_AHEAD).position(|item| item == a);
        match (in_old, in_new) {
            // The items before the nearer match are left over. When both
            // are as near, those of the old list are.
            (Some(skipped), other) if other.is_none_or(|other| skipped <= other) => {
                old[..=skipped].iter().for_each(&mut changed);
                old = &old[skipped + 1..];
            }
            (_, Some(skipped)) => {
                new[..=skipped].iter().for_each(&mut changed);
                new = &new[skipped + 1..];
            }
            _ => {
                changed(a);
                changed(b);
                (old, new) = (old_rest, new_rest);
            }
        }
    }
    old.iter().chain(new).for_each(changed);
}

/// Boxes in whole pixels of which no two share a pixel.
#[derive(Default)]
struct Region {
    boxes: Vec<Edges>,
}

impl Region {
    /// Adds `next`, unless it is empty, and joins it with every box that it
    /// overlaps, also after it has grown.
    fn join(&mut self, mut next: Edges) {
        if next.is_empty() {
            return;
        }
        let mut place = 0;
        while let Some(&other) = self.boxes.get(place) {
            if other.overlaps(next) {
                next = next.outer(other);
                self.boxes.swap_remove(place);
                // The larger box may meet boxes that were passed.
                place = 0;
            } else {
                place += 1;
            }
        }
        self.boxes.push(next);
        self.limit(MAX_WORKING_RECTS);
    }

    /// Replaces the boxes by the one around them when they are more than
    /// `most`.
    fn limit(&mut self, most: usize) {
        if self.boxes.len() > most
            && let Some(around) = self.boxes.drain(..).reduce(Edges::outer)
        {
            self.boxes.push(around);
        }
    }

    /// The region as the damage of `buffer`, inside which every box lies.
    fn damage(mut self, buffer: BufferDesc) -> Damage {
        self.limit(MAX_DAMAGE_RECTS);
        self.boxes
            .sort_unstable_by_key(|area| (area.top, area.left));
        // Inside the buffer, so every value fits in a u32.
        let pixels = |value: i64| u32::try_from(value).unwrap_or(0);
        let mut damage = Damage::new(buffer);
        for area in self.boxes {
            damage.add(
                pixels(area.left),
                pixels(area.top),
                pixels(area.right - area.left),
                pixels(area.bottom - area.top),
            );
        }
        damage
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use core::slice;

    use kosmo_types::{PixelFormat, Size};

    use super::*;
    use crate::list::{Cap, Color, FontId, Glyph, GlyphId, Join, ListBuilder};

    const INK: Color = Color::opaque(20, 20, 60);
    const RED: Color = Color::opaque(200, 40, 30);

    /// Left, top, width and height in pixels.
    type Area = (u32, u32, u32, u32);

    const WHOLE: Area = (0, 0, 100, 60);
    const NOTHING: [Area; 0] = [];

    fn px(pixels: i32) -> Fx {
        Fx::from_pixels(pixels).unwrap()
    }

    fn at(x: i32, y: i32) -> Point {
        Point::new(px(x), px(y))
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect::new(at(x, y), Size::new(px(width), px(height)).unwrap())
    }

    fn fill(x: i32, y: i32, width: i32, height: i32) -> Command {
        Command::FillRect {
            rect: rect(x, y, width, height),
            color: INK,
        }
    }

    /// The caret of a line of text at `x`.
    fn caret(x: i32) -> Command {
        fill(x, 8, 2, 16)
    }

    fn list(commands: &[Command]) -> DisplayList {
        let mut builder = ListBuilder::new();
        for command in commands {
            builder.push(command.clone()).unwrap();
        }
        builder.finish().unwrap()
    }

    /// `commands` over an opaque ground.
    fn grounded(commands: &[Command]) -> DisplayList {
        let mut all = vec![fill(0, 0, 100, 60)];
        all.extend_from_slice(commands);
        list(&all)
    }

    /// `commands` in a group clipped to `clip` and moved by `offset`.
    fn group(clip: Rect, offset: Point, commands: &[Command]) -> Vec<Command> {
        let mut all = vec![Command::PushClip { rect: clip, offset }];
        all.extend_from_slice(commands);
        all.push(Command::PopClip);
        all
    }

    /// The region between two lists on a surface of 100 by 60 pixels, joined
    /// with `pending`. Its rectangles never share a pixel and are never more
    /// than a damage region holds.
    fn joined(old: &DisplayList, new: &DisplayList, pending: &[Area]) -> Vec<Area> {
        let buffer = BufferDesc::new(100, 60, 400, PixelFormat::Rgba8Premul).unwrap();
        let mut before = Damage::new(buffer);
        for &(x, y, width, height) in pending {
            before.add(x, y, width, height);
        }
        let region = update_region(old, new, &before, buffer);
        let areas: Vec<Area> = region
            .rects()
            .iter()
            .map(|rect| (rect.x(), rect.y(), rect.width(), rect.height()))
            .collect();
        assert!(areas.len() <= MAX_DAMAGE_RECTS);
        for (index, a) in areas.iter().enumerate() {
            for b in &areas[index + 1..] {
                let apart =
                    a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
                assert!(apart, "{a:?} and {b:?} share a pixel");
            }
        }
        areas
    }

    fn region(old: &DisplayList, new: &DisplayList) -> Vec<Area> {
        joined(old, new, &[])
    }

    #[test]
    fn equal_lists_give_no_region() {
        let commands = [fill(10, 10, 20, 8), caret(40)];
        assert_eq!(region(&grounded(&commands), &grounded(&commands)), NOTHING);
    }

    #[test]
    fn a_new_caret_gives_its_rectangle() {
        let text = fill(20, 10, 30, 8);
        let old = grounded(slice::from_ref(&text));
        let new = grounded(&[text, caret(10)]);
        assert_eq!(region(&old, &new), [(10, 8, 2, 16)]);
    }

    #[test]
    fn a_caret_that_is_gone_gives_its_rectangle() {
        let text = fill(20, 10, 30, 8);
        let old = grounded(&[caret(10), text.clone()]);
        let new = grounded(&[text]);
        assert_eq!(region(&old, &new), [(10, 8, 2, 16)]);
    }

    #[test]
    fn another_color_gives_the_rectangle() {
        let colored = |color| {
            let rect = rect(10, 10, 20, 8);
            grounded(&[Command::FillRect { rect, color }, caret(40)])
        };
        assert_eq!(region(&colored(RED), &colored(INK)), [(10, 10, 20, 8)]);
    }

    #[test]
    fn a_changed_run_of_glyphs_gives_its_clip() {
        let run = |id| {
            let glyph = Glyph {
                id: GlyphId::new(id),
                origin: at(4, 14),
            };
            let run = Command::Glyphs {
                font: FontId::new(0),
                size: px(12),
                color: INK,
                glyphs: vec![glyph],
            };
            grounded(&group(rect(8, 8, 40, 20), at(8, 8), &[run]))
        };
        assert_eq!(region(&run(1), &run(2)), [(8, 8, 40, 20)]);
    }

    #[test]
    fn a_move_gives_the_old_and_the_new_place() {
        let placed = |x| grounded(&[fill(x, 10, 8, 8), caret(90)]);
        assert_eq!(
            region(&placed(10), &placed(40)),
            [(10, 10, 8, 8), (40, 10, 8, 8)]
        );
    }

    #[test]
    fn two_commands_that_change_their_order_give_the_box_of_one() {
        let (a, b) = (fill(10, 10, 20, 20), fill(20, 20, 20, 20));
        let old = grounded(&[a.clone(), b.clone()]);
        let new = grounded(&[b, a]);
        // It holds the pixels that both cover, which are all that change.
        assert_eq!(region(&old, &new), [(10, 10, 20, 20)]);
    }

    #[test]
    fn another_clip_gives_the_boxes_under_both_clips() {
        let clipped = |width| {
            grounded(&group(
                rect(10, 10, width, 20),
                at(0, 0),
                &[fill(0, 0, 60, 60)],
            ))
        };
        assert_eq!(region(&clipped(20), &clipped(30)), [(10, 10, 30, 20)]);
    }

    #[test]
    fn a_change_that_is_clipped_away_gives_no_region() {
        let hidden = |x| grounded(&group(rect(10, 10, 20, 20), at(0, 0), &[fill(x, 10, 5, 5)]));
        assert_eq!(region(&hidden(50), &hidden(60)), NOTHING);
        // Inside clips that do not meet, and beyond the surface.
        let inner = |x| group(rect(40, 40, 5, 5), at(0, 0), &[fill(x, 0, 60, 60)]);
        let nested = |x| grounded(&group(rect(10, 10, 20, 20), at(0, 0), &inner(x)));
        assert_eq!(region(&nested(0), &nested(1)), NOTHING);
        let outside = |x| grounded(&[fill(x, 10, 5, 5)]);
        assert_eq!(region(&outside(100), &outside(110)), NOTHING);
    }

    #[test]
    fn two_distant_changes_give_two_rectangles() {
        let text = fill(30, 10, 30, 8);
        let old = grounded(slice::from_ref(&text));
        let new = grounded(&[caret(10), text, caret(80)]);
        assert_eq!(region(&old, &new), [(10, 8, 2, 16), (80, 8, 2, 16)]);
    }

    #[test]
    fn sixteen_rectangles_stay_and_seventeen_give_the_one_around_them() {
        let carets = |count| {
            let carets: Vec<Command> = (0..count).map(|index| caret(5 * index)).collect();
            grounded(&carets)
        };
        let sixteen: Vec<Area> = (0..16).map(|index| (5 * index, 8, 2, 16)).collect();
        assert_eq!(region(&carets(0), &carets(16)), sixteen);
        assert_eq!(region(&carets(0), &carets(17)), [(0, 8, 82, 16)]);
        assert_eq!(region(&carets(0), &carets(18)), [(0, 8, 87, 16)]);
    }

    #[test]
    fn offsets_that_do_not_fit_give_the_whole_surface() {
        let inner = group(
            rect(0, 0, 9, 9),
            Point::new(Fx::from_units(1), Fx::ZERO),
            &[],
        );
        let far = list(&group(
            rect(0, 0, 9, 9),
            Point::new(Fx::MAX, Fx::ZERO),
            &inner,
        ));
        let near = grounded(&[]);
        assert_eq!(region(&near, &far), [WHOLE]);
        assert_eq!(region(&far, &near), [WHOLE]);
        assert_eq!(region(&far, &far), [WHOLE]);
    }

    #[test]
    fn a_pending_region_is_joined_with_the_changes_that_it_overlaps() {
        let (old, new) = (grounded(&[]), grounded(&[caret(10)]));
        assert_eq!(joined(&old, &new, &[(11, 20, 10, 10)]), [(10, 8, 11, 22)]);
        assert_eq!(
            joined(&old, &new, &[(40, 0, 5, 5)]),
            [(40, 0, 5, 5), (10, 8, 2, 16)]
        );
        // A pending region may overlap itself.
        assert_eq!(
            joined(&old, &old, &[(0, 0, 9, 9), (4, 4, 9, 9)]),
            [(0, 0, 13, 13)]
        );
    }

    #[test]
    fn a_change_inside_a_whole_pending_region_adds_no_rectangle() {
        let (old, new) = (grounded(&[]), grounded(&[caret(10)]));
        assert_eq!(joined(&old, &new, &[WHOLE]), [WHOLE]);
    }

    #[test]
    fn rectangles_that_only_touch_stay_apart() {
        let new = grounded(&[caret(10), caret(12), fill(14, 24, 5, 5)]);
        assert_eq!(
            region(&grounded(&[]), &new),
            [(10, 8, 2, 16), (12, 8, 2, 16), (14, 24, 5, 5)]
        );
    }

    #[test]
    fn a_box_that_grows_joins_the_boxes_it_then_overlaps() {
        // The third overlaps the first, and only the box around these two
        // overlaps the second.
        let first = fill(0, 0, 10, 10);
        let second = fill(12, 2, 10, 4);
        let third = fill(5, 8, 10, 2);
        for new in [
            grounded(&[first.clone(), second.clone(), third.clone()]),
            grounded(&[second, first, third]),
        ] {
            assert_eq!(region(&grounded(&[]), &new), [(0, 0, 22, 10)]);
        }
    }

    #[test]
    fn an_outline_gets_a_pixel_around_it_and_a_stroke_twice_its_width_more() {
        let drawn = |command: Command| region(&grounded(&[]), &grounded(&[command]));
        let rounded = Command::FillRoundedRect {
            rect: rect(20, 20, 10, 10),
            radius: px(3),
            color: INK,
        };
        assert_eq!(drawn(rounded), [(19, 19, 12, 12)]);
        // The control points count, and so do parts of a pixel.
        let mut curve = Path::new(Point::new(px(20), Fx::from_units(20 * 64 + 1)));
        curve.cubic_to(at(25, 40), at(45, 22), at(30, 21)).close();
        let filled = Command::FillPath {
            path: curve,
            color: INK,
        };
        assert_eq!(drawn(filled), [(19, 19, 27, 22)]);
        let line = |width| {
            let mut path = Path::new(at(20, 30));
            path.line_to(at(40, 30));
            Command::StrokePath {
                path,
                width,
                join: Join::Miter,
                cap: Cap::Square,
                color: INK,
            }
        };
        assert_eq!(drawn(line(px(2))), [(15, 25, 30, 10)]);
        assert_eq!(drawn(line(Fx::ZERO)), NOTHING);
    }

    #[test]
    fn an_outline_that_is_too_large_gives_its_clip() {
        let bar = |x, width| Command::FillRoundedRect {
            rect: rect(x, 20, width, 10),
            radius: Fx::ZERO,
            color: INK,
        };
        let clipped = |command| {
            let clipped = group(rect(10, 10, 30, 30), at(0, 0), &[command]);
            region(&grounded(&[]), &grounded(&clipped))
        };
        // 8,192 pixels long and up to 16,384 pixels away, with the pixel
        // around it.
        assert_eq!(clipped(bar(0, 8_190)), [(10, 19, 30, 12)]);
        assert_eq!(clipped(bar(0, 8_191)), [(10, 10, 30, 30)]);
        assert_eq!(clipped(bar(16_283, 100)), NOTHING);
        assert_eq!(clipped(bar(16_284, 100)), [(10, 10, 30, 30)]);
        assert_eq!(clipped(bar(-16_384, 100)), [(10, 10, 30, 30)]);
        // Without a clip, the surface.
        assert_eq!(region(&grounded(&[]), &grounded(&[bar(0, 8_191)])), [WHOLE]);
    }

    #[test]
    fn groups_that_come_to_the_same_offset_and_clip_are_equal() {
        let commands = [fill(3, 3, 10, 10), caret(20)];
        let one = group(rect(0, 0, 50, 50), at(5, 5), &commands);
        // The inner clip is in the coordinates of the outer group.
        let inner = group(rect(-2, -2, 50, 50), at(3, 3), &commands);
        let two = group(rect(0, 0, 60, 60), at(2, 2), &inner);
        assert_eq!(region(&grounded(&one), &grounded(&two)), NOTHING);
        // No clip is not the same as a clip that covers the surface.
        let covered = group(rect(0, 0, 100, 60), at(0, 0), &[caret(10)]);
        assert_eq!(
            region(&grounded(&[caret(10)]), &grounded(&covered)),
            [(10, 8, 2, 16)]
        );
    }

    #[test]
    fn a_match_beyond_the_look_ahead_is_missed_and_its_box_is_drawn_again() {
        // Between two squares that move, `count` new ones appear before a
        // square that stays.
        let list = |count, edge| {
            let mut commands = vec![fill(edge, 0, 2, 2)];
            commands.extend((0..count).map(|_| fill(0, 40, 2, 2)));
            commands.extend([fill(50, 15, 4, 4), fill(edge, 25, 2, 2)]);
            grounded(&commands)
        };
        let old = list(0, 0);
        let (a, b) = ((0, 0, 2, 2), (4, 0, 2, 2));
        let (c, d) = ((0, 25, 2, 2), (4, 25, 2, 2));
        assert_eq!(
            region(&old, &list(LOOK_AHEAD, 4)),
            [a, b, c, d, (0, 40, 2, 2)]
        );
        assert_eq!(
            region(&old, &list(LOOK_AHEAD + 1, 4)),
            [a, b, (50, 15, 4, 4), c, d, (0, 40, 2, 2)]
        );
    }
}
