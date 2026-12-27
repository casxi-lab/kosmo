//! What the read-only formula control draws: each formula that the tests of
//! the layout engine set, at every font size, with a glyph for each
//! character; the same pixels wherever its box lies between whole pixels;
//! ink beyond its ends in its box; signs of parts without seams, and rules
//! that meet their hooks; one line of text for a formula beyond a bound; and
//! how much less a formula draws that is one of many.

mod support;

use kosmo_math_controls::{
    DrawBounds, MAX_MATH_COMMANDS, MAX_MATH_ITEMS, MAX_MATH_NODES, MathView,
};
use kosmo_math_model::presentation::{Node, NodeKind, PresentationTree, Symbol};
use kosmo_math_model::{HoleKind, Origin};
use kosmo_render::{Command, DisplayList, Path, PathElement};
use kosmo_text::{FontGlyph, FontSet, MATH, SANS, TextStyle};
use kosmo_types::{Fx, Point, Rect, Size, round};
use kosmo_ui::{
    Appearance, ColorToken, ContrastMode, FontSize, FontTier, Locale, Output, TOKENS, Tokens,
};
use support::formulas::{self, FORMULAS};
use support::golden::{self, HEADER, tall_fraction, tree};
use support::{Calc, Checked, Ran, SURFACE, Shows, failed, font_set};

/// The one frame of `output`.
fn frame(output: &Output) -> Checked<&DisplayList> {
    match output.frames.as_slice() {
        [(_, list, _)] => Ok(list),
        _ => Err(format!("not one frame: {:?}", output.record.lines())),
    }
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

/// The commands of `formula` as one of many that may each draw `most`, on a
/// surface `width` pixels wide, without the groups.
fn one_of_many(
    formula: Node,
    most: DrawBounds,
    width: u32,
    fonts: &mut FontSet,
) -> Checked<Vec<Command>> {
    let mut app = Calc::with_math(PresentationTree::new(formula), at(512, 512));
    app.most = Some(most);
    app.shows = Shows::MathInColumn;
    let (_, output) = Ran::first_on(app, width, ROOM.1, fonts)?;
    let commands = frame(&output)?.commands().iter();
    let commands =
        commands.filter(|command| !matches!(command, Command::PushClip { .. } | Command::PopClip));
    Ok(commands.cloned().collect())
}

/// The items of `commands`, and the glyphs among them.
fn items(commands: &[Command]) -> (usize, usize) {
    let glyphs = commands.iter().map(|command| match command {
        Command::Glyphs { glyphs, .. } => glyphs.len(),
        _ => 0,
    });
    let elements = commands.iter().map(|command| match command {
        Command::FillPath { path, .. } => path.elements().len(),
        _ => 0,
    });
    let glyphs = glyphs.sum::<usize>();
    (glyphs + elements.sum::<usize>(), glyphs)
}

/// The sum of `count` copies of `term`.
fn sum_of(count: usize, term: &Node) -> Node {
    let mut nodes = Vec::new();
    for _ in 0..count {
        if !nodes.is_empty() {
            nodes.push(formulas::infix(Symbol::Plus, Origin::Frame));
        }
        nodes.push(term.clone());
    }
    formulas::row(nodes, Origin::Frame)
}

#[test]
fn a_formula_that_is_one_of_many_leaves_out_as_much_as_a_result_and_more_beyond_its_bounds()
-> Checked {
    let mut fonts = font_set()?;
    let room = DrawBounds {
        commands: 32,
        items: 280,
    };
    let seven = formulas::number("7", Origin::Frame);
    // Up to 20 terms are shown, and of more the five at both ends, the mark and
    // the note.
    let mut glyphs = |count| -> Checked<usize> {
        let drawn = one_of_many(sum_of(count, &seven), room, ROOM.0, &mut fonts)?;
        assert!(!is_a_line_of_text(&drawn));
        Ok(items(&drawn).1)
    };
    let short = |note: &str| 10 + 10 + 1 + note.chars().filter(|&c| c != ' ').count();
    assert_eq!(glyphs(20)?, 39);
    assert_eq!(glyphs(21)?, short("11 terms"));
    assert_eq!(glyphs(400)?, short("390 terms"));
    // The control for a formula of its own shows all of it.
    let whole = drawn_formula(sum_of(21, &seven), TOKENS, &mut fonts)?;
    assert_eq!(items(&whole).1, 41);
    // A rule for each fraction, and runs for the two sizes and the note: 20
    // fractions are within 32 commands and not within 20, where fewer are shown.
    let fraction = formulas::fraction(seven.clone(), seven.clone(), Origin::Frame);
    let sum = sum_of(20, &fraction);
    let rules = |drawn: &[Command]| {
        let rules = drawn.iter();
        rules
            .filter(|command| matches!(command, Command::FillRect { .. }))
            .count()
    };
    let drawn = one_of_many(sum.clone(), room, ROOM.0, &mut fonts)?;
    assert_eq!(rules(&drawn), 20);
    for (commands, shown) in [(20, 5), (12, 5), (6, 2)] {
        let most = DrawBounds { commands, ..room };
        let drawn = one_of_many(sum.clone(), most, ROOM.0, &mut fonts)?;
        assert!(drawn.len() <= commands, "{commands}: {}", drawn.len());
        assert_eq!(rules(&drawn), shown, "{commands}");
    }
    Ok(())
}

#[test]
fn a_formula_that_is_one_of_many_is_broken_text_when_too_little_can_be_left_out() -> Checked {
    let mut fonts = font_set()?;
    let most = DrawBounds {
        commands: 32,
        items: 280,
    };
    let width = 400;
    // As much as is allowed is not cut.
    let drawn = one_of_many(ones(280)?, most, width, &mut fonts)?;
    assert!(!is_a_line_of_text(&drawn));
    assert_eq!(items(&drawn).1, 280);
    // Conditions are never left out, however many there are.
    let x = || formulas::name("x", Origin::Frame);
    let above = |right| {
        let sign = formulas::infix(Symbol::Greater, Origin::Frame);
        let right = formulas::number(right, Origin::Frame);
        formulas::row(vec![x(), sign, right], Origin::Frame)
    };
    let list = |count: usize| {
        let conditions = (0..count).map(|_| above("1")).collect();
        Node::new(NodeKind::ConditionList(conditions), Origin::Frame).map_err(failed)
    };
    let drawn = one_of_many(list(30)?, most, width, &mut fonts)?;
    assert!(!is_a_line_of_text(&drawn));
    assert_eq!(items(&drawn).1, 90);
    // Beyond the bound the text is cut where it can be seen, and has as many
    // lines as it needs; a single word stays in one.
    let style = TextStyle::new(SANS, TOKENS.font_size(FontSize::Body)).map_err(failed)?;
    let room = Fx::from_pixels(width as i32).ok_or("too wide")?;
    for (formula, is_broken) in [(list(94)?, true), (ones(281)?, false)] {
        let text = PresentationTree::new(formula.clone()).linear_text();
        let text: String = text.chars().take(276).chain(" ...".chars()).collect();
        let expected = fonts.layout(&text, style, Some(room)).map_err(failed)?;
        assert_eq!(expected.lines().len() > 2, is_broken, "{text}");
        let expected = expected
            .run(Point::default(), TOKENS.color(ColorToken::Text))
            .map_err(failed)?;
        let drawn = one_of_many(formula, most, width, &mut fonts)?;
        assert_eq!(drawn, [expected], "{text}");
    }
    Ok(())
}

#[test]
fn a_view_knows_whether_it_shows_its_formula_in_part() -> Checked {
    let mut fonts = font_set()?;
    let bounds = |commands, items| Some(DrawBounds { commands, items });
    let seven = formulas::number("7", Origin::Frame);
    let bar = formulas::fraction(seven.clone(), seven.clone(), Origin::Frame);
    let list = |count| {
        let conditions = vec![seven.clone(); count];
        Node::new(NodeKind::ConditionList(conditions), Origin::Frame).map_err(failed)
    };
    for (formula, most, expected) in [
        (sum_of(20, &seven), bounds(32, 280), false),
        // More terms than a result shows, which a formula of its own has all the same.
        (sum_of(21, &seven), bounds(32, 280), true),
        (sum_of(21, &seven), None, false),
        (sum_of(MAX_MATH_NODES, &seven), None, true),
        // More fraction bars or more glyphs than one of many may draw.
        (sum_of(20, &bar), bounds(32, 280), false),
        (sum_of(20, &bar), bounds(20, 280), true),
        (sum_of(20, &seven), bounds(32, 38), true),
        // A line of text, whole and cut.
        (list(4)?, bounds(0, 280), false),
        (list(400)?, bounds(32, 280), true),
    ] {
        let mut app = Calc::with_math(PresentationTree::new(formula), at(512, 512));
        (app.most, app.shows) = (most, Shows::MathInColumn);
        let (ran, _) = Ran::first_on(app, ROOM.0, ROOM.1, &mut fonts)?;
        let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
        let views = laid.boxes().iter().filter_map(MathView::is_shortened);
        assert_eq!(views.collect::<Vec<_>>(), [expected], "{most:?}");
    }
    Ok(())
}

#[test]
fn a_formula_that_is_one_of_many_shows_as_much_as_fits_in_one_of_the_steps() -> Checked {
    let mut fonts = font_set()?;
    let most = DrawBounds {
        commands: 32,
        items: 280,
    };
    let number = |digits: usize| formulas::number(&"7".repeat(digits), Origin::Frame);
    let fraction = |digits| formulas::fraction(number(digits), number(digits), Origin::Frame);
    // Glyphs of the first step that fits. A number of which digits are left out is
    // more nodes than the whole one, so a step that shows less can have more nodes.
    for (term, count, shown) in [
        // Ten digits, a mark and "26 digits" for each number.
        (number(36), 8, 8 * (10 + 1 + 8) + 7),
        (fraction(36), 4, 4 * 2 * (10 + 1 + 8) + 3),
        // A fraction at each end, with five digits, a mark and "13 digits" for each
        // number, and between them the mark and "6 terms".
        (fraction(18), 8, 2 * 2 * (5 + 1 + 8) + 2 + 1 + 6),
        (number(50), 10, 10 * (10 + 1 + 8) + 9),
    ] {
        let drawn = one_of_many(sum_of(count, &term), most, ROOM.0, &mut fonts)?;
        assert_eq!(items(&drawn).1, shown, "{count}: {drawn:?}");
    }
    Ok(())
}

#[test]
fn a_formula_that_is_one_of_many_has_its_notes_in_its_language() -> Checked {
    let mut fonts = font_set()?;
    let most = DrawBounds {
        commands: 32,
        items: 280,
    };
    let seven = formulas::number("7", Origin::Frame);
    for (locale, note) in [(Locale::En, "11 terms"), (Locale::De, "11 Summanden")] {
        let formula = PresentationTree::new(sum_of(21, &seven));
        let mut app = Calc::with_math(formula, at(512, 512));
        (app.most, app.locale, app.shows) = (Some(most), locale, Shows::MathInColumn);
        let (_, output) = Ran::first_on(app, ROOM.0, ROOM.1, &mut fonts)?;
        let commands = frame(&output)?.commands();
        let glyphs = note.chars().filter(|&c| c != ' ').count();
        assert_eq!(items(commands).1, 10 + 10 + 1 + glyphs, "{note}");
    }
    Ok(())
}

#[test]
fn no_formula_that_is_one_of_many_draws_more_than_it_may() -> Checked {
    let mut fonts = font_set()?;
    let mut lines = 0;
    for formula in &FORMULAS {
        for count in [1, 6, 40] {
            for (commands, items_) in [(32, 280), (16, 170), (3, 40), (1, 4)] {
                let most = DrawBounds {
                    commands,
                    items: items_,
                };
                let sum = sum_of(count, &(formula.tree)());
                let drawn = one_of_many(sum, most, 300, &mut fonts)?;
                let what = format!("{} x {count} within {most:?}", formula.name);
                assert!(drawn.len() <= commands, "{what}: {} commands", drawn.len());
                assert!(
                    items(&drawn).0 <= items_,
                    "{what}: {} items",
                    items(&drawn).0
                );
                lines += usize::from(is_a_line_of_text(&drawn));
            }
        }
    }
    assert!(lines > 0);
    Ok(())
}
