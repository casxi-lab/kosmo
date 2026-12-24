//! The outline of a glyph: the bounds of its points, and its part between
//! two heights, cut with integers alone.

use alloc::vec::Vec;

use kosmo_render::Path;
use kosmo_types::{Fx, Point, Rect, Size, round};
use skrifa::outline::OutlinePen;

/// A point in units of 1/64 pixel, `x` and then `y`, which grows down.
type Place = [i64; 2];

/// The parameter of a curve at its end. Parameters are whole numbers from
/// 0, its start, to this one.
const END: i64 = 1 << 16;

/// A line or a curve of an outline by its control points, the first of them
/// its start and the last its end.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Segment {
    points: [Place; 4],
    /// 1 for a line, 2 for a quadratic and 3 for a cubic curve.
    degree: usize,
}

impl Segment {
    fn new<const N: usize>(places: [Place; N]) -> Segment {
        let mut points = [[0; 2]; 4];
        points[..N].copy_from_slice(&places);
        Segment {
            points,
            degree: N - 1,
        }
    }

    fn points(&self) -> &[Place] {
        &self.points[..=self.degree]
    }

    fn end(&self) -> Place {
        self.points[self.degree]
    }

    /// The part of the segment from the parameter `from` to `to`, each
    /// coordinate of its control points rounded once.
    fn between(&self, from: i64, to: i64) -> Segment {
        let mut part = *self;
        for (index, point) in part.points[..=self.degree].iter_mut().enumerate() {
            let mut at = [from; 3];
            at[..index].fill(to);
            for (axis, value) in point.iter_mut().enumerate() {
                let bits = 16 * self.degree;
                let exact = blossom(self.points().iter().map(|p| p[axis]), &at[..self.degree]);
                *value = ((exact + (1 << (bits - 1))) >> bits) as i64;
            }
        }
        part
    }
}

/// The blossom of the polynomial with the Bernstein coefficients
/// `coefficients` at the parameters `at`, one fewer, multiplied by
/// [`END`] for each of them. With all of them equal it is the value there.
fn blossom(coefficients: impl Iterator<Item = i64>, at: &[i64]) -> i128 {
    let mut values = [0; 4];
    for (value, coefficient) in values.iter_mut().zip(coefficients) {
        *value = i128::from(coefficient);
    }
    for (level, t) in at.iter().enumerate() {
        for index in 0..at.len() - level {
            let (near, far) = (values[index], values[index + 1]);
            values[index] = near * i128::from(END - t) + far * i128::from(*t);
        }
    }
    values[0]
}

/// The parameters at which the polynomial with the Bernstein coefficients
/// `coefficients` changes between negative values and others, ascending:
/// each is the first one with the new sign.
///
/// Between the changes of its derivative a polynomial only rises or only
/// falls, so it changes once at most there, and bisection finds where. The
/// derivative changes between two parameters, so values of another sign for
/// less than two steps around such a place may be left out.
fn changes(coefficients: &[i64]) -> Vec<i64> {
    if coefficients.len() < 2 {
        return Vec::new();
    }
    let slopes: Vec<i64> = coefficients.windows(2).map(|p| p[1] - p[0]).collect();
    let mut turns = changes(&slopes);
    turns.insert(0, 0);
    turns.push(END);
    let negative = |t: i64| {
        let at = [t; 3];
        blossom(coefficients.iter().copied(), &at[..coefficients.len() - 1]) < 0
    };
    turns
        .windows(2)
        .filter_map(|turn| {
            let (mut low, mut high) = (turn[0], turn[1]);
            let before = negative(low);
            if negative(high) == before {
                return None;
            }
            while high - low > 1 {
                let middle = (low + high) / 2;
                if negative(middle) == before {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            Some(high)
        })
        .collect()
}

/// Which side of a height is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side {
    Above,
    Below,
}

/// The outline of a glyph: its closed contours, each segment starting where
/// the one before it ends.
#[derive(Debug, Default)]
pub(super) struct Outline {
    contours: Vec<Vec<Segment>>,
    /// The start of the contour that a pen draws, and its place there.
    start: Place,
    at: Place,
}

impl Outline {
    /// The smallest rectangle around all control points, empty at the
    /// origin for an outline without a point.
    pub(super) fn bounds(&self) -> Rect {
        let mut points = self.contours.iter().flatten().flat_map(Segment::points);
        let Some(first) = points.next() else {
            return Rect::default();
        };
        let (mut least, mut greatest) = (*first, *first);
        for point in points {
            for axis in 0..2 {
                least[axis] = least[axis].min(point[axis]);
                greatest[axis] = greatest[axis].max(point[axis]);
            }
        }
        let side = |axis: usize| units(greatest[axis] - least[axis]);
        Rect::new(
            place(least),
            Size::new(side(0), side(1)).unwrap_or_default(),
        )
    }

    /// Moves the outline by `by`.
    pub(super) fn translate(&mut self, by: Point) {
        let by = [i64::from(by.x.units()), i64::from(by.y.units())];
        for segment in self.contours.iter_mut().flatten() {
            for point in &mut segment.points {
                point[0] += by[0];
                point[1] += by[1];
            }
        }
    }

    /// Keeps the part of the outline on the side `side` of `height`,
    /// bounded by a straight edge there.
    ///
    /// A part of a segment without a control point beyond the height on that
    /// side is left out: at most it lies along the edge, which joins its
    /// neighbors in its place.
    pub(super) fn keep(&mut self, side: Side, height: Fx) {
        let height = i64::from(height.units());
        let depth = |point: Place| match side {
            Side::Above => height - point[1],
            Side::Below => point[1] - height,
        };
        for contour in &mut self.contours {
            let mut kept: Vec<Segment> = Vec::new();
            for segment in contour.iter() {
                let depths = segment.points.map(depth);
                let cuts = changes(&depths[..=segment.degree]);
                let mut inside = depths[0] >= 0;
                let mut from = 0;
                for (index, to) in cuts.iter().copied().chain([END]).enumerate() {
                    if inside {
                        let mut part = segment.between(from, to);
                        if from > 0 {
                            part.points[0][1] = height;
                        }
                        if index < cuts.len() {
                            part.points[part.degree][1] = height;
                        }
                        if part.points().iter().any(|point| depth(*point) > 0) {
                            join(&mut kept, part.points[0]);
                            kept.push(part);
                        }
                    }
                    inside = !inside;
                    from = to;
                }
            }
            if let Some(first) = kept.first().map(|segment| segment.points[0]) {
                join(&mut kept, first);
            }
            *contour = kept;
        }
    }

    /// Adds the contours to `path`, which starts with the first of them.
    pub(super) fn add_to(&self, path: &mut Option<Path>) {
        for contour in &self.contours {
            let Some(first) = contour.first() else {
                continue;
            };
            let start = place(first.points[0]);
            let path = match path {
                Some(path) => path.move_to(start),
                None => path.insert(Path::new(start)),
            };
            for segment in contour {
                let [_, a, b, c] = segment.points.map(place);
                match segment.degree {
                    1 => path.line_to(a),
                    2 => path.quad_to(a, b),
                    _ => path.cubic_to(a, b, c),
                };
            }
            path.close();
        }
    }

    /// The place of skrifa's (`x`, `y`), whose `y` grows up. Both are
    /// multiples of 1/64 pixel, so the rounding changes nothing.
    fn place(&self, x: f32, y: f32) -> Place {
        [x, -y].map(|value| round(value * 64.0).map_or(0, |value| value.units().into()))
    }

    /// Adds the segment `segment`, which starts at the place of the pen.
    fn add(&mut self, segment: Segment) {
        self.at = segment.end();
        match self.contours.last_mut() {
            Some(contour) => contour.push(segment),
            None => self.contours.push([segment].to_vec()),
        }
    }
}

/// Adds a straight segment from the end of `contour` to `to`, unless it ends
/// there or is empty.
fn join(contour: &mut Vec<Segment>, to: Place) {
    if let Some(end) = contour.last().map(Segment::end).filter(|end| *end != to) {
        contour.push(Segment::new([end, to]));
    }
}

/// `value` units, cut to the range of [`Fx`].
fn units(value: i64) -> Fx {
    Fx::from_units(value.clamp(i32::MIN.into(), i32::MAX.into()) as i32)
}

fn place([x, y]: Place) -> Point {
    Point::new(units(x), units(y))
}

impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.place(x, y);
        self.at = self.start;
        self.contours.push(Vec::new());
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.add(Segment::new([self.at, self.place(x, y)]));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.add(Segment::new([
            self.at,
            self.place(cx0, cy0),
            self.place(x, y),
        ]));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.add(Segment::new([
            self.at,
            self.place(cx0, cy0),
            self.place(cx1, cy1),
            self.place(x, y),
        ]));
    }

    fn close(&mut self) {
        if self.at != self.start {
            self.add(Segment::new([self.at, self.start]));
        }
    }
}

#[cfg(test)]
mod tests;
