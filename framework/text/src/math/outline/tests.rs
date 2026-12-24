use alloc::vec::Vec;

use kosmo_render::PathElement::{self, Close, CubicTo, LineTo, MoveTo, QuadTo};
use kosmo_render::{CoverageMask, Rasterizer, VelloRasterizer};
use skrifa::instance::{LocationRef, Size as Ppem};
use skrifa::outline::DrawSettings;
use skrifa::{FontRef, GlyphId, MetadataProvider};

use super::Side::{Above, Below};
use super::*;
use crate::fonts::{MATH_BYTES, SANS_BYTES};

/// The outline of the contours `contours`, drawn by its pen: each is its
/// start and the points of its segments, one to three for each.
fn outline(contours: &[(Place, &[&[Place]])]) -> Outline {
    let mut outline = Outline::default();
    let pixels = |[x, y]: Place| (x as f32 / 64.0, -y as f32 / 64.0);
    for (start, segments) in contours {
        let (x, y) = pixels(*start);
        outline.move_to(x, y);
        for points in *segments {
            let places: Vec<(f32, f32)> = points.iter().copied().map(pixels).collect();
            match places[..] {
                [(x, y)] => outline.line_to(x, y),
                [(a, b), (x, y)] => outline.quad_to(a, b, x, y),
                [(a, b), (c, d), (x, y)] => outline.curve_to(a, b, c, d, x, y),
                _ => unreachable!("a segment of {} points", points.len()),
            }
        }
        outline.close();
    }
    outline
}

/// The elements of `outline` as a path, none without a contour.
fn elements(outline: &Outline) -> Vec<PathElement> {
    let mut path = None;
    outline.add_to(&mut path);
    path.map_or_else(Vec::new, |path: Path| path.elements().to_vec())
}

/// The elements of the part of `contours` on the side `side` of `height`.
fn kept(contours: &[(Place, &[&[Place]])], side: Side, height: i32) -> Vec<PathElement> {
    let mut outline = outline(contours);
    outline.keep(side, Fx::from_units(height));
    elements(&outline)
}

fn at(x: i32, y: i32) -> Point {
    Point::new(Fx::from_units(x), Fx::from_units(y))
}

#[test]
fn a_triangle_is_cut_by_a_straight_edge() {
    let triangle: (Place, &[&[Place]]) = ([0, 128], &[&[[128, 128]], &[[64, 0]]]);
    assert_eq!(
        kept(&[triangle], Below, 64),
        [
            MoveTo(at(0, 128)),
            LineTo(at(128, 128)),
            LineTo(at(96, 64)),
            LineTo(at(32, 64)),
            LineTo(at(0, 128)),
            Close,
        ]
    );
    assert_eq!(
        kept(&[triangle], Above, 64),
        [
            MoveTo(at(96, 64)),
            LineTo(at(64, 0)),
            LineTo(at(32, 64)),
            LineTo(at(96, 64)),
            Close,
        ]
    );
    // An edge crosses the height half a unit to the right and to the left of
    // 0; both round toward positive infinity.
    for (x, rounded) in [(1, 1), (-1, 0)] {
        let triangle: (Place, &[&[Place]]) = ([0, -64], &[&[[x, 64]], &[[50, 64]]]);
        assert_eq!(kept(&[triangle], Below, 0)[0], MoveTo(at(rounded, 0)));
    }
}

#[test]
fn the_ends_of_a_tall_edge_lie_at_the_height() {
    // One step of a parameter is almost one unit of these edges, so the
    // place at the parameter of the cut is 20,002.
    let bar: (Place, &[&[Place]]) = ([0, 0], &[&[[0, 60_000]], &[[640, 60_000]], &[[640, 0]]]);
    assert_eq!(
        kept(&[bar], Above, 20_001),
        [
            MoveTo(at(0, 0)),
            LineTo(at(0, 20_001)),
            LineTo(at(640, 20_001)),
            LineTo(at(640, 0)),
            LineTo(at(0, 0)),
            Close,
        ]
    );
    assert_eq!(
        kept(&[bar], Below, 20_001),
        [
            MoveTo(at(0, 20_001)),
            LineTo(at(0, 60_000)),
            LineTo(at(640, 60_000)),
            LineTo(at(640, 20_001)),
            LineTo(at(0, 20_001)),
            Close,
        ]
    );
    // One step is more than one unit of longer edges, so the first of these
    // is cut at its end.
    let bar: (Place, &[&[Place]]) = ([0, 0], &[&[[0, 70_000]], &[[640, 70_000]], &[[640, 0]]]);
    assert_eq!(
        kept(&[bar], Above, 69_999),
        [
            MoveTo(at(0, 0)),
            LineTo(at(0, 69_999)),
            LineTo(at(640, 69_999)),
            LineTo(at(640, 0)),
            LineTo(at(0, 0)),
            Close,
        ]
    );
    assert_eq!(
        kept(&[bar], Below, 69_999),
        [
            MoveTo(at(0, 69_999)),
            LineTo(at(0, 70_000)),
            LineTo(at(640, 70_000)),
            LineTo(at(640, 69_999)),
            LineTo(at(0, 69_999)),
            Close,
        ]
    );
}

#[test]
fn a_segment_that_ends_at_the_height_leaves_no_empty_part() {
    // Its corner on the right lies at the height.
    let triangle: (Place, &[&[Place]]) = ([0, -64], &[&[[64, 0]], &[[0, 64]]]);
    assert_eq!(
        kept(&[triangle], Below, 0),
        [
            MoveTo(at(64, 0)),
            LineTo(at(0, 64)),
            LineTo(at(0, 0)),
            LineTo(at(64, 0)),
            Close,
        ]
    );
    assert_eq!(
        kept(&[triangle], Above, 0),
        [
            MoveTo(at(0, -64)),
            LineTo(at(64, 0)),
            LineTo(at(0, 0)),
            LineTo(at(0, -64)),
            Close,
        ]
    );
}

#[test]
fn a_curve_that_crosses_the_height_twice_is_cut_in_three() {
    // An arch from its feet at 128 to its top at 0.
    let arch: (Place, &[&[Place]]) = ([0, 128], &[&[[128, -128], [256, 128]]]);
    assert_eq!(
        kept(&[arch], Below, 32),
        [
            MoveTo(at(0, 128)),
            QuadTo(at(32, 64), at(64, 32)),
            LineTo(at(192, 32)),
            QuadTo(at(224, 64), at(256, 128)),
            LineTo(at(0, 128)),
            Close,
        ]
    );
    assert_eq!(
        kept(&[arch], Above, 32),
        [
            MoveTo(at(64, 32)),
            QuadTo(at(128, -32), at(192, 32)),
            LineTo(at(64, 32)),
            Close,
        ]
    );
    // The height of its top belongs to both sides.
    let whole = elements(&outline(&[arch]));
    assert_eq!(kept(&[arch], Below, 0), whole);
}

#[test]
fn a_cubic_curve_is_cut_at_its_parameter() {
    // Its height is linear in the parameter, so 32 is a quarter of it.
    let curve: (Place, &[&[Place]]) =
        ([0, 0], &[&[[64, 128], [128, 256], [192, 384]], &[[0, 384]]]);
    assert_eq!(
        kept(&[curve], Above, 96),
        [
            MoveTo(at(0, 0)),
            CubicTo(at(16, 32), at(32, 64), at(48, 96)),
            LineTo(at(0, 96)),
            LineTo(at(0, 0)),
            Close,
        ]
    );
}

#[test]
fn a_polynomial_changes_its_sign_where_bisection_finds_it() {
    let cases: [(&[i64], &[i64]); 12] = [
        (&[3], &[]),
        (&[5, 5], &[]),
        (&[-1, -1], &[]),
        // Zero counts with the positive values.
        (&[-64, 64], &[END / 2]),
        (&[64, -64], &[END / 2 + 1]),
        (&[-5, 0], &[END]),
        (&[0, -5], &[1]),
        (&[0, 5], &[]),
        // A parabola that touches 0, and one a little lower.
        (&[64, -64, 64], &[]),
        (&[64, -80, 64], &[21_846, 43_691]),
        // One that is 0 at a single parameter, next to the change of its slope.
        (&[-1, 1, -1], &[]),
        // 64 (2t - 1) (7t^2 - 7t + 1).
        (&[-64, 128, -128, 64], &[11_317, END / 2 + 1, 54_220]),
    ];
    for (coefficients, expected) in cases {
        assert_eq!(changes(coefficients), expected, "{coefficients:?}");
    }
}

#[test]
fn a_contour_with_nothing_on_the_side_is_dropped() {
    let square: (Place, &[&[Place]]) = ([0, 0], &[&[[64, 0]], &[[64, 64]], &[[0, 64]]]);
    let lower: (Place, &[&[Place]]) = ([0, 128], &[&[[64, 128]], &[[64, 192]], &[[0, 192]]]);
    let whole = elements(&outline(&[square]));
    assert_eq!(whole.len(), 6);
    assert_eq!(kept(&[square, lower], Above, 64), whole);
    assert_eq!(kept(&[square, lower], Above, 128), whole);
    // Its lowest edge alone is not a part of it.
    assert_eq!(kept(&[square], Below, 64), Vec::new());
    assert_eq!(kept(&[square], Above, -1), Vec::new());
    assert_eq!(kept(&[square], Below, 65), Vec::new());
    // A curve so steep that a control point of its first step is a unit away
    // from the height, on the side that is not kept.
    for (side, y) in [(Below, -20_000), (Above, 20_000)] {
        let steep: (Place, &[&[Place]]) = ([0, 0], &[&[[0, y], [64, y], [64, 0]]]);
        assert_eq!(kept(&[steep], side, 0), Vec::new());
    }
    // Both contours, each with the edge of its own cut.
    let both = [square, lower].map(|contour| kept(&[contour], Below, 32));
    assert_eq!(kept(&[square, lower], Below, 32), both.concat());
}

#[test]
fn bounds_and_moves_are_those_of_the_points() {
    assert_eq!(Outline::default().bounds(), Rect::default());
    // An arch with a dot inside it.
    let mut arch = outline(&[
        ([8, 128], &[&[[128, -128], [256, 128]]]),
        ([64, 64], &[&[[80, 64]], &[[80, 80]]]),
    ]);
    let bounds = |x, y, width, height| {
        let size = Size::new(Fx::from_units(width), Fx::from_units(height)).unwrap();
        Rect::new(at(x, y), size)
    };
    assert_eq!(arch.bounds(), bounds(8, -128, 248, 256));
    arch.translate(at(-9, 1000));
    assert_eq!(arch.bounds(), bounds(-1, 872, 248, 256));
    assert_eq!(
        elements(&arch),
        [
            MoveTo(at(-1, 1128)),
            QuadTo(at(119, 872), at(247, 1128)),
            LineTo(at(-1, 1128)),
            Close,
            MoveTo(at(55, 1064)),
            LineTo(at(71, 1064)),
            LineTo(at(71, 1080)),
            LineTo(at(55, 1064)),
            Close,
        ]
    );
    // Beyond the fixed point every coordinate is the last one of its range.
    arch.translate(at(i32::MAX, i32::MIN));
    arch.translate(at(0, -1000));
    assert_eq!(
        elements(&arch)[..2],
        [
            MoveTo(at(i32::MAX - 1, i32::MIN + 128)),
            QuadTo(at(i32::MAX, i32::MIN), at(i32::MAX, i32::MIN + 128)),
        ]
    );
}

/// The mask of `outline` in 48 by 64 pixels, with the origin 8 pixels from
/// the left and 48 from the top.
fn mask(outline: &Outline) -> Vec<u8> {
    let mut mask = CoverageMask::new(-8, -48, 48, 64).unwrap();
    let mut path = None;
    outline.add_to(&mut path);
    if let Some(path) = path {
        let mut rasterizer = VelloRasterizer::new();
        rasterizer.fill_coverage(&path, &mut mask).unwrap();
    }
    mask.coverage().to_vec()
}

#[test]
fn a_glyph_cut_at_a_pixel_edge_has_the_pixels_of_the_whole_glyph() {
    let mut greatest = (0, ' ', 0.0, 0);
    // Curves of both kinds, glyphs with holes and several contours, and
    // the size of an ordinary formula and of a great one.
    for (font, characters) in [
        (
            MATH_BYTES,
            "&(){}@80\u{1d454}\u{1d465}\u{3b8}\u{221a}\u{2260}",
        ),
        (SANS_BYTES, "&@8Rg\u{108}\u{3b8}"),
    ] {
        let font = FontRef::new(font).unwrap();
        for (character, pixels) in characters.chars().flat_map(|c| [(c, 16.0), (c, 35.0)]) {
            let glyph: GlyphId = font.charmap().map(character).unwrap();
            let draw = || {
                let mut outline = Outline::default();
                let settings = DrawSettings::unhinted(Ppem::new(pixels), LocationRef::default());
                let glyph = font.outline_glyphs().get(glyph).unwrap();
                glyph.draw(settings, &mut outline).unwrap();
                outline
            };
            let whole = mask(&draw());
            assert!(whole.iter().any(|value| *value > 0));
            for row in 0..=64 {
                let height = Fx::from_units((row - 48) * 64);
                let (mut above, mut below) = (draw(), draw());
                above.keep(Above, height);
                below.keep(Below, height);
                let (above, below) = (mask(&above), mask(&below));
                let edge = row as usize * 48;
                assert!(above[edge..].iter().all(|value| *value == 0));
                assert!(below[..edge].iter().all(|value| *value == 0));
                let halves = above[..edge].iter().chain(&below[edge..]);
                let changes = halves
                    .zip(&whole)
                    .map(|(half, value)| half.abs_diff(*value));
                let change = changes.max().unwrap();
                if change > greatest.0 {
                    greatest = (change, character, pixels, row);
                }
            }
        }
    }
    // The rasterizer draws a curve as chords that are at most a quarter of a
    // pixel from it, and other chords for the parts of a cut curve.
    assert!(greatest.0 <= 64, "{greatest:?}");
}
