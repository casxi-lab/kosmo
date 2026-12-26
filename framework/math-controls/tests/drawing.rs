//! What the read-only formula control draws: each formula that the tests of
//! the layout engine set, at every font size, with a glyph for each
//! character; the same pixels wherever its box lies between whole pixels;
//! ink beyond its ends in its box; signs of parts without seams, and rules
//! that meet their hooks; and one line of text for a formula beyond a bound.
//!
//! What the formula editing control draws: every character of the
//! character set as one glyph of Fira Mono, one advance apart on a line;
//! the marks of holes and the cursor in their colour tokens; a hole and the
//! cursor on the second line of a line broken in two drawn on that line;
//! and the same line drawn twice as the same display list.

mod support;

use kosmo_math_controls::{MAX_MATH_COMMANDS, MAX_MATH_ITEMS, MAX_MATH_NODES};
use kosmo_math_model::presentation::{Node, NodeKind, PresentationTree, Symbol};
use kosmo_math_model::{HoleKind, Origin};
use kosmo_render::{Command, DisplayList, Path, PathElement};
use kosmo_text::{FontGlyph, FontSet, MATH, SANS, TextStyle};
use kosmo_types::{Fx, Point, Rect, Size, round};
use kosmo_ui::{Appearance, ColorToken, ContrastMode, FontSize, FontTier, Output, TOKENS, Tokens};
use support::formulas::{self, FORMULAS};
use support::golden::{self, HEADER, tall_fraction, tree};
use support::{Calc, Checked, Ran, Shows, failed, font_set, typed};

/// The 77 characters of the character set of a line.
const CHARACTER_SET: &str =
    "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_.,+-*/^=<>!() ";

/// The one frame of `output`.
fn frame(output: &Output) -> Checked<&DisplayList> {
    match output.frames.as_slice() {
        [(_, list, _)] => Ok(list),
        _ => Err(format!("not one frame: {:?}", output.record.lines())),
    }
}

/// The commands of `list`.
fn drawn(list: &DisplayList) -> Vec<&Command> {
    list.commands().iter().collect()
}

/// The glyph runs of `commands` in the colour token `token`, each as the
/// x origins of its glyphs.
fn runs(commands: &[&Command], token: ColorToken) -> Vec<Vec<Fx>> {
    let color = TOKENS.color(token);
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Glyphs {
                color: c, glyphs, ..
            } if *c == color => Some(glyphs.iter().map(|glyph| glyph.origin.x).collect()),
            _ => None,
        })
        .collect()
}

/// The commands of `commands` other than glyph runs, as their colour
/// tokens and kinds.
fn shapes(commands: &[&Command]) -> Vec<(&'static str, Option<ColorToken>)> {
    let token = |color| {
        [
            ColorToken::Text,
            ColorToken::TextSecondary,
            ColorToken::Accent,
        ]
        .into_iter()
        .find(|token| TOKENS.color(*token) == color)
    };
    commands
        .iter()
        .filter_map(|command| match command {
            Command::FillRect { color, .. } => Some(("fill", token(*color))),
            Command::StrokePath { color, .. } => Some(("stroke", token(*color))),
            _ => None,
        })
        .collect()
}

#[test]
fn every_character_of_the_character_set_is_one_glyph() -> Checked {
    // The line is longer than the surface, so the text is broken into
    // lines, and each character is still one glyph, spaces included.
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed(CHARACTER_SET)?), &mut fonts)?;
    let list = frame(&output)?;
    let commands = drawn(list);
    let text = runs(&commands, ColorToken::Text);
    assert_eq!(text.len(), 1);
    assert_eq!(text[0].len(), 77);
    // The line is invalid and shows its holes too, before the cursor at its
    // end.
    let shapes = shapes(&commands);
    let Some(((_, cursor), holes)) = shapes.split_last() else {
        return Err("no cursor".to_string());
    };
    assert_eq!(*cursor, Some(ColorToken::Accent));
    assert!(!holes.is_empty());
    assert!(
        holes
            .iter()
            .all(|(_, color)| *color == Some(ColorToken::TextSecondary))
    );
    Ok(())
}

#[test]
fn the_glyphs_of_a_line_on_one_line_are_one_advance_apart() -> Checked {
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed("x^2 + (y_1)")?), &mut fonts)?;
    let list = frame(&output)?;
    let commands = drawn(list);
    let text = runs(&commands, ColorToken::Text);
    let [xs] = text.as_slice() else {
        return Err(format!("not one run: {text:?}"));
    };
    assert_eq!(xs.len(), 11);
    assert_eq!(xs[0], Fx::ZERO);
    // The advance of Fira Mono, 0.6 em, is 9.6 pixels at 16 pixels, 614.4
    // units, and each origin is rounded once.
    for pair in xs.windows(2) {
        let step = pair[1].units() - pair[0].units();
        assert!(step == 614 || step == 615, "{xs:?}");
    }
    Ok(())
}

#[test]
fn holes_draw_their_marks_and_the_cursor_its_rectangle() -> Checked {
    // `(2x` misses an operator at 2 and a right bracket at the end, and
    // `1/` an operand at the end.
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed("(2x")?), &mut fonts)?;
    let list = frame(&output)?;
    let commands = drawn(list);
    assert_eq!(runs(&commands, ColorToken::Text).concat().len(), 3);
    assert_eq!(runs(&commands, ColorToken::TextSecondary).concat().len(), 1);
    assert_eq!(
        shapes(&commands),
        [
            ("fill", Some(ColorToken::TextSecondary)),
            ("fill", Some(ColorToken::Accent))
        ]
    );

    let (_, output) = Ran::first(Calc::over(typed("1/")?), &mut fonts)?;
    let commands = drawn(frame(&output)?);
    assert_eq!(runs(&commands, ColorToken::Text).concat().len(), 2);
    assert!(runs(&commands, ColorToken::TextSecondary).is_empty());
    assert_eq!(
        shapes(&commands),
        [
            ("stroke", Some(ColorToken::TextSecondary)),
            ("fill", Some(ColorToken::Accent))
        ]
    );
    Ok(())
}

#[test]
fn a_hole_and_the_cursor_on_the_second_line_are_drawn_on_that_line() -> Checked {
    // The line is longer than the surface, so the text is broken after
    // the space in front of `5`: the missing operand at the end, and the
    // cursor in front of it, are on the second line.
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed("1 + 2 + 3 + 4 + 5 +")?), &mut fonts)?;
    let commands = drawn(frame(&output)?);
    let mut baselines: Vec<Fx> = commands
        .iter()
        .filter_map(|command| match command {
            Command::Glyphs { glyphs, .. } => Some(glyphs.iter().map(|glyph| glyph.origin.y)),
            _ => None,
        })
        .flatten()
        .collect();
    baselines.dedup();
    let &[first, second] = baselines.as_slice() else {
        return Err(format!("not two lines: {baselines:?}"));
    };
    assert!(first < second, "{baselines:?}");
    // The outline of the missing operand lies between the two baselines,
    // down to the second.
    let outlines: Vec<Vec<Fx>> = commands
        .iter()
        .filter_map(|command| match command {
            Command::StrokePath { path, .. } => Some(
                path.elements()
                    .iter()
                    .filter_map(|element| match element {
                        PathElement::MoveTo(point) | PathElement::LineTo(point) => Some(point.y),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    let [outline] = outlines.as_slice() else {
        return Err(format!("not one outline: {outlines:?}"));
    };
    assert!(
        outline.iter().all(|y| first < *y && *y <= second),
        "{outline:?} not between {first:?} and {second:?}"
    );
    // The cursor starts below the first baseline and reaches across the
    // second.
    let accent = TOKENS.color(ColorToken::Accent);
    let cursors: Vec<(Fx, Fx)> = commands
        .iter()
        .filter_map(|command| match command {
            Command::FillRect { rect, color } if *color == accent => {
                let top = rect.origin().y;
                Some((top, top.checked_add(rect.size().height())?))
            }
            _ => None,
        })
        .collect();
    let &[(top, bottom)] = cursors.as_slice() else {
        return Err(format!("not one cursor: {cursors:?}"));
    };
    assert!(
        first < top && top <= second && second < bottom,
        "the cursor from {top:?} to {bottom:?} is not on the line of {second:?}"
    );
    Ok(())
}

#[test]
fn one_line_drawn_twice_gives_the_same_display_list() -> Checked {
    let mut fonts = font_set()?;
    let (_, first) = Ran::first(Calc::over(typed("2(x+")?), &mut fonts)?;
    let (_, second) = Ran::first(Calc::over(typed("2(x+")?), &mut font_set()?)?;
    assert_eq!(frame(&first)?.text(), frame(&second)?.text());
    Ok(())
}

/// The four font tiers.
const TIERS: [FontTier; 4] = [
    FontTier::Standard,
    FontTier::Large,
    FontTier::ExtraLarge,
    FontTier::Double,
];

/// The size of a surface that has room for each of the formulas at each font
/// size, in pixels.
const ROOM: (u32, u32) = (1_280, 480);

/// `units` of 1/64 pixel along both axes.
fn at(x: i32, y: i32) -> Point {
    Point::new(Fx::from_units(x), Fx::from_units(y))
}

/// The commands of the one frame of `formula` at (8, 8) pixels.
fn drawn_formula(formula: Node, tokens: Tokens, fonts: &mut FontSet) -> Checked<Vec<Command>> {
    let app = Calc::with_math(PresentationTree::new(formula), at(512, 512));
    let (_, output) = Ran::first_with_tokens(app, ROOM.0, ROOM.1, tokens, fonts)?;
    Ok(frame(&output)?.commands().to_vec())
}

/// Whether `commands` draw nothing but one run of Fira Sans, as a formula
/// that is not set in two dimensions does.
fn is_a_line_of_text(commands: &[Command]) -> bool {
    let mut drawing = commands
        .iter()
        .filter(|command| !matches!(command, Command::PushClip { .. } | Command::PopClip));
    matches!(drawing.next(), Some(Command::Glyphs { font, .. }) if *font == SANS)
        && drawing.next().is_none()
}

#[test]
fn every_formula_is_set_at_every_font_size_with_a_glyph_for_each_character() -> Checked {
    let mut fonts = font_set()?;
    let mut set = 0;
    for tier in TIERS {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        for formula in &FORMULAS {
            let name = formula.name;
            let commands = drawn_formula((formula.tree)(), tokens, &mut fonts)?;
            assert!(!commands.is_empty(), "{name} at {tier:?}");
            assert!(!is_a_line_of_text(&commands), "{name} at {tier:?}");
            for command in &commands {
                if let Command::Glyphs { font, glyphs, .. } = command {
                    assert!([MATH, SANS].contains(font), "{name}: {font:?}");
                    // The glyph 0 of a font is the one for a character that
                    // the font does not have.
                    let missing = glyphs.iter().filter(|glyph| glyph.id.get() == 0).count();
                    assert_eq!(missing, 0, "{name} at {tier:?}");
                }
            }
            set += 1;
        }
    }
    assert_eq!(set, 192);
    Ok(())
}

#[test]
fn a_formula_has_the_same_pixels_wherever_its_box_lies_between_whole_pixels() -> Checked {
    const SURFACE: (u32, u32) = (40, 64);
    let mut fonts = font_set()?;
    let mut pixels = |place: Point| -> Checked<(Vec<u8>, Fx)> {
        let app = Calc::with_math(PresentationTree::new(tree("squares-in-fraction")?), place);
        let (ran, output) = Ran::first_on(app, SURFACE.0, SURFACE.1, &mut fonts)?;
        let (formula, found) = ran.math()?;
        assert_eq!(found, place);
        let baseline = formula.baseline.ok_or("no baseline")?;
        let drawn = golden::draw(&output, SURFACE.0, SURFACE.1, TOKENS, &mut fonts)?;
        Ok((drawn, baseline))
    };
    let (_, baseline) = pixels(at(512, 512))?;
    // The baseline is between whole pixels when the box is on one.
    let beyond = baseline.units().rem_euclid(64);
    assert_ne!(beyond, 0);
    // Here the baseline and the left edge are on whole pixels.
    let top = 640 - beyond;
    let (expected, _) = pixels(at(512, top))?;
    let mut tops = Vec::new();
    for (across, down) in [(-32, -32), (-1, 31), (31, -7), (0, 24), (17, -20)] {
        let (drawn, _) = pixels(at(512 + across, top + down))?;
        golden::compare("the moved formula", SURFACE.0, &expected, &drawn)?;
        tops.push(round(Fx::from_units(top + down)));
    }
    // The top of the box alone would not tell where the formula goes.
    tops.sort_unstable();
    tops.dedup();
    assert_eq!(tops.len(), 2, "{tops:?}");
    // Half a pixel to the right or down is nearer to the next pixel.
    for (across, down) in [(32, 0), (0, 32)] {
        let (drawn, _) = pixels(at(512 + across, top + down))?;
        assert_ne!(drawn, expected, "{across} {down}");
    }
    Ok(())
}

/// What `commands` draw in fonts other than Fira Sans, each with what it is
/// and with its place in the leaf.
fn placed(commands: &[Command]) -> Vec<(String, Point)> {
    let mut placed = Vec::new();
    for command in commands {
        match command {
            Command::Glyphs {
                font, size, glyphs, ..
            } if *font != SANS => {
                placed.extend(glyphs.iter().map(|glyph| {
                    let what = format!("{font:?} {size:?} {:?}", glyph.id);
                    (what, glyph.origin)
                }));
            }
            Command::FillRect { rect, .. } => {
                placed.push((format!("rule {:?}", rect.size()), rect.origin()));
            }
            Command::FillPath { path, .. } | Command::StrokePath { path, .. } => {
                let [left, top, right, bottom] = bounds(path, Point::default());
                let what = format!("path {} {}", right - left, bottom - top);
                placed.push((what, at(left, top)));
            }
            _ => {}
        }
    }
    placed
}

#[test]
fn ink_beyond_the_ends_of_a_formula_is_in_its_box_and_moves_all_of_it() -> Checked {
    // The math font lacks this letter, and the one of Fira Sans reaches beyond
    // its advance on both sides.
    const LETTER: char = 'ʃ';
    let mut fonts = font_set()?;
    let bars = golden::scene("math-tall-signs")?;
    let signs = (bars.app)()?.math.ok_or("no formula")?.tree.root().clone();
    let hole = formulas::hole(HoleKind::MissingOperand, Origin::Frame);
    let letter = || formulas::node(NodeKind::Text(LETTER.into()), Origin::Frame);
    let row = |nodes| formulas::row(nodes, Origin::Frame);
    let inside = row(vec![signs, tree("square-root")?, hole]);
    let beyond = row(vec![letter(), inside.clone(), letter()]);
    for tier in TIERS {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        let app = Calc::with_math(PresentationTree::new(beyond.clone()), at(512, 512));
        let (ran, output) = Ran::first_with_tokens(app, ROOM.0, ROOM.1, tokens, &mut fonts)?;
        let commands = frame(&output)?.commands();
        let mut letters = Vec::new();
        for command in commands {
            if let Command::Glyphs {
                font: SANS,
                size,
                glyphs,
                ..
            } = command
            {
                letters.extend(glyphs.iter().map(|glyph| (*size, *glyph)));
            }
        }
        let [(size, first), (_, last)] = letters[..] else {
            return Err(format!("{} letters", letters.len()));
        };
        let mut math = fonts.math();
        let glyph = math.glyph(LETTER, 0);
        assert_eq!((glyph.font, glyph.missing), (SANS, false));
        assert_eq!([first.id, last.id], [glyph.id; 2]);
        let ink = math.ink(glyph, size);
        let left = ink.origin().x.units();
        let right = left + ink.size().width().units();
        let em = i32::from(math.units_per_em(SANS));
        assert!(left < 0 && right * em > math.advance(glyph) * size.units());

        // All of the ink is in the box, whose left edge is less than a pixel
        // away from it, and the formula starts at a whole pixel.
        let start = first.origin.x.units();
        assert_eq!(start.rem_euclid(64), 0, "{tier:?}");
        assert!((0..64).contains(&(start + left)), "{tier:?}: {start}");
        let width = ran.math()?.0.size.width().units();
        assert_eq!(last.origin.x.units() + right, width, "{tier:?}");

        // Everything between the letters is where it is without them, but for
        // one step to the right.
        let alone = placed(&drawn_formula(inside.clone(), tokens, &mut fonts)?);
        let moved = placed(commands);
        let by = moved[0].1.x.units() - alone[0].1.x.units();
        assert!(by > start, "{tier:?}: {by}");
        let there = |(what, place): (String, Point)| {
            let place = place.translated(Fx::from_units(by), Fx::ZERO);
            place.map(|place| (what, place))
        };
        let expected: Option<Vec<_>> = alone.into_iter().map(there).collect();
        assert_eq!(Some(moved), expected, "{tier:?}");
    }
    Ok(())
}

/// A canvas of a formula and its commands with the places of their groups on
/// it.
struct Canvas {
    width: u32,
    pixels: Vec<u8>,
    commands: Vec<(Point, Command)>,
}

impl Canvas {
    /// The canvas of `formula` at (8, 8) pixels.
    fn of(formula: Node, tokens: Tokens, fonts: &mut FontSet) -> Checked<Canvas> {
        let frame = drawn_formula(formula, tokens, fonts)?;
        Canvas::with(&frame, tokens, fonts)
    }

    /// The canvas with the commands `frame` of a frame on it.
    fn with(frame: &[Command], tokens: Tokens, fonts: &mut FontSet) -> Checked<Canvas> {
        let (width, height) = ROOM;
        let pixels = golden::draw_commands(frame, width, height, tokens, fonts)?;
        let mut groups = vec![Point::default()];
        let mut commands = Vec::new();
        for command in frame {
            let place = groups.last().copied().ok_or("no group")?;
            match command {
                Command::PushClip { offset, .. } => {
                    let inside = place.translated(offset.x, offset.y);
                    groups.push(inside.ok_or("the place does not fit")?);
                }
                Command::PopClip => {
                    groups.pop();
                }
                _ => commands.push((place, command.clone())),
            }
        }
        Ok(Canvas {
            width,
            pixels,
            commands,
        })
    }

    /// How dark the pixel in the column `x` of the row `y` is: its background
    /// is white.
    fn ink(&self, x: i32, y: i32) -> Checked<u8> {
        let index = usize::try_from(y * self.width.cast_signed() + x).map_err(failed)?;
        let red = self.pixels.get(HEADER + index * 4).ok_or("no pixel")?;
        Ok(255 - red)
    }

    /// The bounds of the paths that are filled, in the order of the commands:
    /// the left, top, right and bottom edge in 1/64 pixel.
    fn signs(&self) -> Vec<[i32; 4]> {
        self.commands
            .iter()
            .filter_map(|(place, command)| match command {
                Command::FillPath { path, .. } => Some(bounds(path, *place)),
                _ => None,
            })
            .collect()
    }

    /// The rectangles that are filled, as [`Canvas::signs`] gives paths.
    fn rules(&self) -> Vec<[i32; 4]> {
        self.commands
            .iter()
            .filter_map(|(place, command)| match command {
                Command::FillRect { rect, .. } => Some(edges(*rect, *place)),
                _ => None,
            })
            .collect()
    }
}

/// The edges of `rect` in a group at `place`.
fn edges(rect: Rect, place: Point) -> [i32; 4] {
    let (x, y) = (
        place.x.units() + rect.origin().x.units(),
        place.y.units() + rect.origin().y.units(),
    );
    let size = rect.size();
    [x, y, x + size.width().units(), y + size.height().units()]
}

/// The edges of the points of `path` in a group at `place`.
fn bounds(path: &Path, place: Point) -> [i32; 4] {
    let mut found = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
    let mut add = |point: &Point| {
        let (x, y) = (
            place.x.units() + point.x.units(),
            place.y.units() + point.y.units(),
        );
        found = [
            found[0].min(x),
            found[1].min(y),
            found[2].max(x),
            found[3].max(y),
        ];
    };
    for element in path.elements() {
        match element {
            PathElement::MoveTo(end) | PathElement::LineTo(end) => add(end),
            PathElement::QuadTo(control, end) => [control, end].into_iter().for_each(&mut add),
            PathElement::CubicTo(first, second, end) => {
                [first, second, end].into_iter().for_each(&mut add);
            }
            PathElement::Close => {}
        }
    }
    found
}

/// The first whole pixel at or beyond `edge`.
fn beyond(edge: i32) -> i32 {
    -(-edge).div_euclid(64)
}

#[test]
fn a_bar_of_parts_has_no_seam() -> Checked {
    let bars = golden::scene("math-tall-signs")?;
    let tokens = Tokens::for_appearance(bars.appearance);
    let app = (bars.app)()?;
    let formula = app.math.ok_or("no formula")?.tree.root().clone();
    let canvas = Canvas::of(formula, tokens, &mut font_set()?)?;
    // Two brackets, two bars and the sign of the root, all assembled.
    let signs = canvas.signs();
    assert_eq!(signs.len(), 5, "{signs:?}");
    for [left, top, right, bottom] in [signs[2], signs[3]] {
        let columns = left.div_euclid(64)..beyond(right);
        let row =
            |y: i32| -> Checked<Vec<u8>> { columns.clone().map(|x| canvas.ink(x, y)).collect() };
        let first = row(beyond(top))?;
        assert!(first.iter().any(|ink| *ink > 128), "{first:?}");
        for y in beyond(top)..bottom.div_euclid(64) {
            assert_eq!(row(y)?, first, "row {y}");
        }
    }
    Ok(())
}

/// The right end of the ink of the sign of a root, the leftmost sign on
/// `canvas`, in 1/64 pixel. It is the end of the hook.
fn end_of_hook(canvas: &Canvas, fonts: &mut FontSet) -> Checked<i32> {
    let mut signs = canvas.signs();
    for (place, command) in &canvas.commands {
        let Command::Glyphs {
            font, size, glyphs, ..
        } = command
        else {
            continue;
        };
        for glyph in glyphs {
            let drawn = FontGlyph {
                font: *font,
                id: glyph.id,
                missing: false,
            };
            let origin = place.translated(glyph.origin.x, glyph.origin.y);
            let ink = fonts.math().ink(drawn, *size);
            signs.push(edges(ink, origin.ok_or("the place does not fit")?));
        }
    }
    let first = signs.iter().min_by_key(|[left, ..]| *left);
    Ok(first.ok_or("no sign")?[2])
}

/// How much less ink a pixel at the join of a root has than the rule of the
/// root in the same row, at most, where the hook of the root ends at `hook`.
///
/// The join is every column from the one with the end of the hook to the one
/// with the left end of the rule. Whatever lies between the two ends is in
/// these columns, so a gap is in no other, wherever the rule starts. To the
/// left of both ends there is the slope of the hook, which has less ink.
fn lack_at_the_join(canvas: &Canvas, hook: i32) -> Checked<u8> {
    // The rule of the root is above those of the fractions.
    let rules = canvas.rules();
    let highest = rules.iter().min_by_key(|[_, top, ..]| *top);
    let [left, top, right, bottom] = *highest.ok_or("no rule")?;
    let middle = (left + right).div_euclid(128);
    let mut most = 0;
    for y in top.div_euclid(64)..beyond(bottom) {
        let expected = canvas.ink(middle, y)?;
        for x in left.min(hook).div_euclid(64)..=left.max(hook).div_euclid(64) {
            most = most.max(expected.saturating_sub(canvas.ink(x, y)?));
        }
    }
    Ok(most)
}

/// The commands `frame` with the highest rule moved to the right by `moved`
/// of 1/64 pixel and `shorter` by as much.
fn with_the_rule_moved(frame: &[Command], moved: i32, shorter: i32) -> Checked<Vec<Command>> {
    let mut frame = frame.to_vec();
    let rules = frame.iter_mut().filter_map(|command| match command {
        Command::FillRect { rect, .. } => Some(rect),
        _ => None,
    });
    let rule = rules.min_by_key(|rect| rect.origin().y).ok_or("no rule")?;
    let (origin, size) = (rule.origin(), rule.size());
    let width = Fx::from_units(size.width().units() - shorter);
    *rule = Rect::new(
        origin
            .translated(Fx::from_units(moved), Fx::default())
            .ok_or("the rule does not fit")?,
        Size::new(width, size.height()).ok_or("no rule is left")?,
    );
    Ok(frame)
}

#[test]
fn the_rule_of_a_root_meets_its_hook() -> Checked {
    /// The ink that two edges in one pixel cover less than one that goes
    /// through it, at most. Wherever the edges are in their pixels, the ends
    /// that lie over each other here lack at most 15.2, and a gap of a quarter
    /// of a pixel lacks at least 17.4, both at the smallest font size.
    const ROUNDING: u8 = 16;
    let mut fonts = font_set()?;
    let mut roots = vec![(
        "assembled",
        FontTier::Standard,
        formulas::root(tall_fraction(golden::TALL), Origin::Frame),
    )];
    for tier in TIERS {
        roots.push(("a glyph", tier, tree("square-root")?));
    }
    for (what, tier, root) in roots {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        let frame = drawn_formula(root, tokens, &mut fonts)?;
        let canvas = Canvas::with(&frame, tokens, &mut fonts)?;
        let hook = end_of_hook(&canvas, &mut fonts)?;
        let lack = lack_at_the_join(&canvas, hook)?;
        assert!(lack <= ROUNDING, "{what} at {tier:?}: {lack}");
        // The same frame with a gap of a quarter of a pixel, once with the
        // whole rule farther to the right and once with a shorter one, is
        // told from one without.
        let rules = canvas.rules();
        let left = rules.iter().min_by_key(|[_, top, ..]| *top);
        let moved = hook + 16 - left.ok_or("no rule")?[0];
        for shorter in [0, moved] {
            let apart = with_the_rule_moved(&frame, moved, shorter)?;
            let canvas = Canvas::with(&apart, tokens, &mut fonts)?;
            let lack = lack_at_the_join(&canvas, hook)?;
            assert!(lack > ROUNDING, "{what} at {tier:?}, {shorter}: {lack}");
        }
    }
    Ok(())
}

/// A row of `count` nodes that are the digit 1, one node more in all.
fn ones(count: usize) -> Checked<Node> {
    let one = || Node::new(NodeKind::Number("1".into()), Origin::Frame).map_err(failed);
    let nodes: Checked<Vec<Node>> = (0..count).map(|_| one()).collect();
    Node::new(NodeKind::Row(nodes?), Origin::Frame).map_err(failed)
}

/// `levels` fractions, each the numerator of the next.
fn stacked(levels: usize) -> Node {
    let one = || formulas::number("1", Origin::Frame);
    (0..levels).fold(one(), |above, _| {
        formulas::fraction(above, one(), Origin::Frame)
    })
}

/// The most characters of the line of text in the place of a formula.
const LINE: usize = 4_096;

#[test]
fn a_formula_beyond_a_bound_without_something_long_is_one_line_of_text() -> Checked {
    let mut fonts = font_set()?;
    let text = |characters: usize| {
        let text = NodeKind::Text("a".repeat(characters));
        Node::new(text, Origin::Frame).map_err(failed)
    };
    for (what, last, beyond) in [
        ("nodes", ones(MAX_MATH_NODES - 1)?, ones(MAX_MATH_NODES)?),
        ("items", text(MAX_MATH_ITEMS)?, text(MAX_MATH_ITEMS + 1)?),
    ] {
        let last = drawn_formula(last, TOKENS, &mut fonts)?;
        assert!(!is_a_line_of_text(&last), "{what}");
        let beyond = drawn_formula(beyond, TOKENS, &mut fonts)?;
        assert!(is_a_line_of_text(&beyond), "{what}");
        // The line does not make a frame too long either.
        for command in &beyond {
            if let Command::Glyphs { glyphs, .. } = command {
                assert!(glyphs.len() <= LINE, "{what}: {}", glyphs.len());
            }
        }
    }
    // Of what nests too deep the outer levels are shown.
    for levels in [64, 65] {
        let shown = drawn_formula(stacked(levels), TOKENS, &mut fonts)?;
        assert!(!is_a_line_of_text(&shown), "{levels}");
        let lines = shown.iter();
        let lines = lines.filter(|command| matches!(command, Command::FillRect { .. }));
        assert_eq!(lines.count(), if levels == 64 { 64 } else { 8 });
    }
    // The line is one, in which each character can be seen.
    let hidden = format!("\n\u{202e}{}", "a".repeat(MAX_MATH_ITEMS));
    let hidden = Node::new(NodeKind::Text(hidden), Origin::Frame).map_err(failed)?;
    let shown = format!("\\u{{a}}\\u{{202e}}{}", "a".repeat(LINE));
    let shown: String = shown.chars().take(LINE).collect();
    let style = TextStyle::new(SANS, TOKENS.font_size(FontSize::Body)).map_err(failed)?;
    let line = fonts.layout(&shown, style, None).map_err(failed)?;
    let expected = line
        .run(Point::default(), TOKENS.color(ColorToken::Text))
        .map_err(failed)?;
    let drawn = drawn_formula(hidden, TOKENS, &mut fonts)?;
    assert!(is_a_line_of_text(&drawn) && drawn.contains(&expected));
    Ok(())
}

#[test]
fn a_formula_that_is_too_long_to_be_broken_is_shown_in_part() -> Checked {
    // Within the bounds of nodes and items, and in one line longer than the
    // largest coordinate only at twice the font size.
    let mut nodes = Vec::new();
    for _ in 0..2_048 {
        if !nodes.is_empty() {
            nodes.push(formulas::infix(Symbol::Plus, Origin::Frame));
        }
        nodes.push(formulas::number("1234567", Origin::Frame));
    }
    let sum = formulas::row(nodes, Origin::Frame);
    assert_eq!(sum.count(), MAX_MATH_NODES);
    let mut fonts = font_set()?;
    let mut glyphs = |tier, shows| -> Checked<usize> {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        let mut app = Calc::with_math(PresentationTree::new(sum.clone()), at(512, 512));
        app.shows = shows;
        let (_, output) = Ran::first_with_tokens(app, ROOM.0, ROOM.1, tokens, &mut fonts)?;
        let commands = frame(&output)?.commands();
        assert!(!is_a_line_of_text(commands), "{tier:?}");
        let glyphs = commands.iter().map(|command| match command {
            Command::Glyphs { glyphs, .. } => glyphs.len(),
            _ => 0,
        });
        Ok(glyphs.sum())
    };
    let whole = 2_048 * 7 + 2_047;
    assert!(whole <= MAX_MATH_ITEMS);
    // Ten numbers and ten signs, the mark, and the note with its nine characters.
    let note = "2038 terms".split(' ').map(str::len).sum::<usize>();
    let part = 10 * 7 + 10 + 1 + note;
    // With some room taken by a padding, and with as much as there can be.
    for shows in [Shows::Math, Shows::MathInRow] {
        assert_eq!(glyphs(FontTier::Standard, shows)?, whole, "{shows:?}");
        assert_eq!(glyphs(FontTier::Double, shows)?, part, "{shows:?}");
    }
    Ok(())
}

#[test]
fn a_formula_with_more_commands_than_the_bound_is_shown_in_part() -> Checked {
    // Roots in roots have as many commands as nodes, and more where the sign of
    // a root is assembled from parts. Such a sign has many items: with deeper
    // roots the items reach their bound first, and with flatter ones the nodes.
    let root = |inside| formulas::root(inside, Origin::Frame);
    let two = || formulas::number("2", Origin::Frame);
    let roots = || (0..18).fold(two(), |inside, _| root(inside));
    let sum = |more: usize| {
        let fractions = (0..99).map(|_| formulas::fraction(roots(), roots(), Origin::Frame));
        let terms = fractions.chain((0..more).map(|_| root(two())));
        let mut nodes = Vec::new();
        for term in terms {
            if !nodes.is_empty() {
                nodes.push(formulas::infix(Symbol::Plus, Origin::Frame));
            }
            nodes.push(term);
        }
        formulas::row(nodes, Origin::Frame)
    };
    let mut fonts = font_set()?;
    let mut drawn = |formula: &Node| -> Checked<Vec<Command>> {
        let mut commands = drawn_formula(formula.clone(), TOKENS, &mut fonts)?;
        commands.retain(|command| !matches!(command, Command::PushClip { .. } | Command::PopClip));
        Ok(commands)
    };
    let least = drawn(&sum(0))?.len();
    let more = MAX_MATH_COMMANDS
        .checked_sub(least)
        .ok_or_else(|| format!("too many commands: {least}"))?;
    let most = drawn(&sum(more))?;
    assert_eq!(most.len(), MAX_MATH_COMMANDS);
    assert!(!is_a_line_of_text(&most));
    // One more root is within the two other bounds.
    let beyond = sum(more + 1);
    assert!(beyond.count() <= MAX_MATH_NODES);
    let items = most.iter().map(|command| match command {
        Command::Glyphs { glyphs, .. } => glyphs.len(),
        Command::FillPath { path, .. } => path.elements().len(),
        _ => 0,
    });
    let items: usize = items.sum();
    assert!(items + "+√2".chars().count() <= MAX_MATH_ITEMS, "{items}");
    // Ten of its terms are left, and the outer levels of each.
    let shown = drawn(&beyond)?;
    assert!(!is_a_line_of_text(&shown));
    assert!(shown.len() < 200, "{}", shown.len());
    Ok(())
}
