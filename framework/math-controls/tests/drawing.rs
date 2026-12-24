//! What the read-only formula control draws: each formula that the tests of
//! the layout engine set, at every font size, with a glyph for each
//! character; the same pixels wherever its box lies between whole pixels;
//! signs of parts without seams, and rules that meet their hooks; and one
//! line of text for a formula beyond a bound.
//!
//! What the formula editing control draws: every character of the
//! character set as one glyph of Fira Mono, one advance apart on a line;
//! the marks of holes and the cursor in their colour tokens; a hole and the
//! cursor on the second line of a line broken in two drawn on that line;
//! and the same line drawn twice as the same display list.

mod support;

use kosmo_math_controls::{MAX_MATH_ITEMS, MAX_MATH_NODES};
use kosmo_math_model::Origin;
use kosmo_math_model::presentation::{Node, NodeKind, PresentationTree};
use kosmo_render::{Command, DisplayList, Path, PathElement};
use kosmo_text::{FontSet, MATH, SANS};
use kosmo_types::{Fx, Point, Rect, round};
use kosmo_ui::{Appearance, ColorToken, ContrastMode, FontTier, Output, TOKENS, Tokens};
use support::formulas::{self, FORMULAS};
use support::golden::{self, HEADER, tall_fraction, tree};
use support::{Calc, Checked, Ran, failed, font_set, typed};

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
    Ok(frame(&output)?.commands().iter().cloned().collect())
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
        let (width, height) = ROOM;
        let app = Calc::with_math(PresentationTree::new(formula), at(512, 512));
        let (_, output) = Ran::first_with_tokens(app, width, height, tokens, fonts)?;
        let pixels = golden::draw(&output, width, height, tokens, fonts)?;
        let mut groups = vec![Point::default()];
        let mut commands = Vec::new();
        for command in frame(&output)?.commands() {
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

#[test]
fn the_rule_of_a_root_meets_its_hook() -> Checked {
    let mut fonts = font_set()?;
    let mut roots = vec![(
        "assembled",
        FontTier::Standard,
        formulas::root(tall_fraction(golden::TALL), Origin::Frame),
    )];
    for tier in TIERS {
        roots.push(("a glyph", tier, tree("square-root")?));
    }
    // Two edges that share a pixel cover it a little less than one that goes
    // through it. A gap of a quarter of a pixel takes 57 from the ink of a row
    // that the rule covers.
    let most = 16;
    let mut lacking = Vec::new();
    for (what, tier, root) in roots {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        let canvas = Canvas::of(root, tokens, &mut fonts)?;
        let rules = canvas.rules();
        // The rule of the root is above those of the fractions.
        let [left, top, right, bottom] = *rules
            .iter()
            .min_by_key(|[_, top, ..]| *top)
            .ok_or("no rule")?;
        let middle = (left + right).div_euclid(128);
        for y in top.div_euclid(64)..beyond(bottom) {
            let expected = canvas.ink(middle, y)?;
            // The hook ends a quarter of a pixel behind the left end of the
            // rule, so a gap would be in this column or the next one. To the
            // left there is the slope of the hook alone.
            let join = left.div_euclid(64);
            for x in [join, join + 1] {
                let found = canvas.ink(x, y)?;
                if found.saturating_add(most) < expected {
                    lacking.push(format!(
                        "{what} at {tier:?}: {found} in the column {x} of the row {y}, not {expected}"
                    ));
                }
            }
        }
    }
    assert!(lacking.is_empty(), "{lacking:#?}");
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

#[test]
fn a_formula_beyond_a_bound_is_one_line_of_text() -> Checked {
    let mut fonts = font_set()?;
    let text = |characters: usize| {
        let text = NodeKind::Text("a".repeat(characters).into());
        Node::new(text, Origin::Frame).map_err(failed)
    };
    for (what, last, beyond) in [
        ("nodes", ones(MAX_MATH_NODES - 1)?, ones(MAX_MATH_NODES)?),
        ("items", text(MAX_MATH_ITEMS)?, text(MAX_MATH_ITEMS + 1)?),
        ("levels", stacked(64), stacked(65)),
    ] {
        let last = drawn_formula(last, TOKENS, &mut fonts)?;
        assert!(!is_a_line_of_text(&last), "{what}");
        let beyond = drawn_formula(beyond, TOKENS, &mut fonts)?;
        assert!(is_a_line_of_text(&beyond), "{what}");
        // The line does not make a frame too long either.
        for command in &beyond {
            if let Command::Glyphs { glyphs, .. } = command {
                assert!(glyphs.len() <= 4_096, "{what}: {}", glyphs.len());
            }
        }
    }
    Ok(())
}
