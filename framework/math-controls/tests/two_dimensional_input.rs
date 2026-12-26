//! What the formula editing control draws: the selection
//! behind the formula and the cursor in front of it, in their colour tokens;
//! the cursor at every position, as high as the characters there, and always
//! on the surface, however long the formula is; a line that is as high empty
//! as with one digit in it; and one line of text for a formula beyond a bound,
//! with the same marks; and the part that an error is about, in its colour with
//! a line below. And how its keys move the cursor there: up and down by
//! what is above and below, from hole to hole, and out of a slot only when a
//! key asks for it.

mod support;

use kosmo_math_controls::{Edit, MAX_INPUT_COMMANDS, MAX_INPUT_ITEMS, MAX_INPUT_NODES};
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::{
    EditBuffer, Fragment, MAX_PARSE_DEPTH, Place, Position, Snapshot, Start, TemplateKind, Writing,
    linear_text,
};
use kosmo_render::{Command, PathElement};
use kosmo_text::{FontSet, MATH, MONO};
use kosmo_types::{Fx, KeyAction, KeyMeaning, NamedKey, Point, Rect};
use kosmo_ui::{
    Appearance, ColorToken, CommandId, ContrastMode, Event, FontSize, FontTier, MOVE_DOWN, MOVE_UP,
    Output, Space, TOKENS, Tokens,
};
use support::{
    Calc, Checked, Ran, SURFACE, Shows, failed, font_set, key, keyed, place_of, press, text_of,
};

/// The font sizes of a table of design tokens.
const TIERS: [FontTier; 4] = [
    FontTier::Standard,
    FontTier::Large,
    FontTier::ExtraLarge,
    FontTier::Double,
];

/// A surface that has room for the short formulas.
const ROOM: (u32, u32) = (200, 80);

/// What a frame draws, without its groups.
struct Drawn {
    commands: Vec<Command>,
    /// How far each command is moved by the groups around it.
    offsets: Vec<Point>,
}

impl Drawn {
    /// What the one frame of `output` draws.
    fn of(output: &Output) -> Checked<Drawn> {
        let [(_, list, _)] = output.frames.as_slice() else {
            return Err(format!("not one frame: {:?}", output.record.lines()));
        };
        let mut drawn = Drawn {
            commands: Vec::new(),
            offsets: Vec::new(),
        };
        let mut groups = vec![Point::default()];
        for command in list.commands() {
            let around = *groups.last().ok_or("no group")?;
            match command {
                Command::PushClip { offset, .. } => {
                    let moved = around.translated(offset.x, offset.y);
                    groups.push(moved.ok_or("a group does not fit")?);
                }
                Command::PopClip => {
                    groups.pop();
                }
                _ => {
                    drawn.commands.push(command.clone());
                    drawn.offsets.push(around);
                }
            }
        }
        Ok(drawn)
    }

    /// Where the rectangles that are filled with `token` are on the surface.
    fn filled(&self, token: ColorToken) -> Vec<Rect> {
        let commands = self.commands.iter().zip(&self.offsets);
        commands
            .filter_map(|(command, offset)| match command {
                Command::FillRect { rect, color } if *color == TOKENS.color(token) => {
                    let corner = rect.origin().translated(offset.x, offset.y)?;
                    Some(Rect::new(corner, rect.size()))
                }
                _ => None,
            })
            .collect()
    }

    /// Where the frames of holes are on the surface: the left, top, right and
    /// bottom ends of the middle of their lines, in 1/64 pixel.
    fn frames(&self) -> Vec<[i32; 4]> {
        let commands = self.commands.iter().zip(&self.offsets);
        commands
            .filter_map(|(command, offset)| match command {
                Command::StrokePath { path, color, .. }
                    if *color == TOKENS.color(ColorToken::TextSecondary) =>
                {
                    let corners = path.elements().iter().filter_map(|element| match element {
                        PathElement::MoveTo(corner) | PathElement::LineTo(corner) => Some(corner),
                        _ => None,
                    });
                    let (xs, ys): (Vec<i32>, Vec<i32>) = corners
                        .map(|corner| (corner.x.units(), corner.y.units()))
                        .unzip();
                    let (x, y) = (offset.x.units(), offset.y.units());
                    Some([
                        xs.iter().min()? + x,
                        ys.iter().min()? + y,
                        xs.iter().max()? + x,
                        ys.iter().max()? + y,
                    ])
                }
                _ => None,
            })
            .collect()
    }

    /// The places of the glyphs that are drawn in `token`, in 1/64 pixel.
    fn glyphs(&self, token: ColorToken) -> Vec<[i32; 2]> {
        let commands = self.commands.iter().zip(&self.offsets);
        let mut places = Vec::new();
        for (command, offset) in commands {
            if let Command::Glyphs { color, glyphs, .. } = command
                && *color == TOKENS.color(token)
            {
                places.extend(glyphs.iter().map(|glyph| {
                    let origin = glyph.origin;
                    [
                        origin.x.units() + offset.x.units(),
                        origin.y.units() + offset.y.units(),
                    ]
                }));
            }
        }
        places
    }

    /// The cursor of a formula without a selection.
    fn cursor(&self) -> Checked<Rect> {
        match self.filled(ColorToken::Accent).as_slice() {
            [cursor] => Ok(*cursor),
            other => Err(format!("not one cursor: {other:?}")),
        }
    }

    /// Whether there are glyphs, and all of them are of Fira Mono.
    fn is_a_line_of_text(&self) -> bool {
        let mut fonts = self.commands.iter().filter_map(|command| match command {
            Command::Glyphs { font, .. } => Some(*font),
            _ => None,
        });
        fonts.next() == Some(MONO) && fonts.all(|font| font == MONO)
    }

    fn items(&self) -> usize {
        self.commands.iter().map(Command::items).sum()
    }
}

/// What the first frame over `line` draws on a surface of `size` pixels.
fn drawn_on(line: &EditBuffer, size: (u32, u32), fonts: &mut FontSet) -> Checked<Drawn> {
    let app = Calc::over(line.clone());
    let (_, output) = Ran::first_on(app, size.0, size.1, fonts)?;
    Drawn::of(&output)
}

/// `length` in pixels, when it is a whole number of them.
fn pixels(length: Fx) -> Checked<i32> {
    match (length.units() / 64, length.units() % 64) {
        (whole, 0) => Ok(whole),
        _ => Err(format!("{length:?} is no whole number of pixels")),
    }
}

/// Where `rect` begins and ends along both axes, in pixels.
fn edges(rect: Rect) -> Checked<[i32; 4]> {
    let (corner, size) = (rect.origin(), rect.size());
    let (left, top) = (pixels(corner.x)?, pixels(corner.y)?);
    let (width, height) = (pixels(size.width())?, pixels(size.height())?);
    Ok([left, top, left + width, top + height])
}

#[test]
fn the_selection_is_behind_the_formula_and_the_cursor_in_front_of_it() -> Checked {
    let mut fonts = font_set()?;
    let mut drawn = |keys| drawn_on(&keyed(keys)?, ROOM, &mut fonts);
    let color_of = |command: Option<&Command>| match command {
        Some(Command::FillRect { color, .. }) => Some(*color),
        _ => None,
    };
    // From the end of the first denominator one place to the right, which
    // leaves the fraction, so all of it is selected.
    let selecting = drawn("1/2→+1/3←←←←←←⇒")?;
    let (first, last) = (selecting.commands.first(), selecting.commands.last());
    assert_eq!(color_of(first), Some(TOKENS.color(ColorToken::Selection)));
    assert_eq!(color_of(last), Some(TOKENS.color(ColorToken::Text)));
    assert!(selecting.filled(ColorToken::Accent).is_empty());
    let [selection] = selecting.filled(ColorToken::Selection)[..] else {
        return Err("not one selection".to_string());
    };
    // The cursor is at the end of the selection that moves.
    let [left, top, right, bottom] = edges(selection)?;
    let cursor = selecting.filled(ColorToken::Text);
    let cursor = edges(*cursor.last().ok_or("no cursor")?)?;
    assert_eq!((cursor[0] + cursor[2]) / 2, right);
    assert!(left >= 0 && top <= cursor[1] && cursor[3] <= bottom);

    let without = drawn("1/2→+1/3←←←←←←")?;
    assert!(without.filled(ColorToken::Selection).is_empty());
    let last = without.commands.last();
    assert_eq!(color_of(last), Some(TOKENS.color(ColorToken::Accent)));
    // Nothing else moves or changes.
    let formula = |drawn: &Drawn, cursor: ColorToken| -> Vec<Command> {
        let marks = [ColorToken::Selection, cursor].map(|token| TOKENS.color(token));
        let width = TOKENS.space(Space::Xs);
        let is_mark = |command: &Command| match command {
            Command::FillRect { rect, color } => {
                marks.contains(color) && (*color != marks[1] || rect.size().width() == width)
            }
            _ => false,
        };
        let commands = drawn.commands.iter().filter(|command| !is_mark(command));
        commands.cloned().collect()
    };
    assert_eq!(
        formula(&selecting, ColorToken::Text),
        formula(&without, ColorToken::Accent)
    );
    Ok(())
}

#[test]
fn the_cursor_is_as_high_as_the_characters_where_it_stands() -> Checked {
    let mut fonts = font_set()?;
    // (keys, height of the cursor) at the font size of 16 pixels. An exponent
    // and a fraction in a fraction have 72 % of it, and an exponent in an
    // exponent has 58 %.
    for (keys, expected) in [
        ("", 16),
        ("x", 16),
        ("x^2", 12),
        ("x^2→", 16),
        ("x^2^3", 9),
        ("1/2", 16),
        ("1/1+1/2", 12),
        ("1/1+1/2→", 16),
    ] {
        let [left, top, right, bottom] =
            edges(drawn_on(&keyed(keys)?, ROOM, &mut fonts)?.cursor()?)?;
        assert_eq!(right - left, 2, "{keys}");
        assert!(
            (bottom - top - expected).abs() <= 1,
            "{keys}: {top} {bottom}"
        );
    }
    Ok(())
}

#[test]
fn the_first_characters_of_a_line_move_nothing() -> Checked {
    let mut fonts = font_set()?;
    for tier in TIERS {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        let mut place = |keys: &str| -> Checked<_> {
            let mut app = Calc::over(keyed(keys)?);
            app.shows = Shows::Both;
            let (ran, _) = Ran::first_with_tokens(app, ROOM.0, ROOM.1, tokens, &mut fonts)?;
            let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
            let input = laid.boxes().get(1).ok_or("no box of the control")?;
            let baseline = input.baseline.ok_or("no baseline")?;
            Ok((input.size.height(), baseline))
        };
        let empty = place("")?;
        assert_eq!(Some(empty.0), tokens.line_height(FontSize::Body));
        for keys in ["1", "x+1", "2*(x-1)", "x>=1"] {
            assert_eq!(place(keys)?, empty, "{keys} at {tier:?}");
        }
        assert!(place("1/2")?.0 > empty.0, "{tier:?}");
    }
    Ok(())
}

#[test]
fn the_cursor_is_on_the_surface_at_every_position_of_a_long_formula() -> Checked {
    // Wider and higher than the surface.
    const SMALL: (u32, u32) = (96, 40);
    let mut fonts = font_set()?;
    let mut line = keyed("a+b+c+d+1/1+1/1+1/2→→→+w+x+y+z^2")?;
    let [mut positions, mut centred] = [0, 0];
    let mut first_and_last = Vec::new();
    loop {
        let cursor = edges(drawn_on(&line, SMALL, &mut fonts)?.cursor()?)?;
        let [left, top, right, bottom] = cursor;
        assert!(left >= 0 && right <= 96, "{cursor:?}");
        assert!(top >= 0 && bottom <= 40, "{cursor:?}");
        centred += usize::from((left + right) / 2 == 48);
        positions += 1;
        first_and_last.push(cursor);
        let before = line.cursor();
        line.move_left();
        if line.cursor() == before {
            break;
        }
    }
    // The line has 19 of them, the six slots of the fractions 2, 4, 2, 4, 2
    // and 2, and the exponent 2. The one behind the exponent is not visited.
    assert_eq!(positions, 36);
    // Only near the ends of the formula it is not in the middle.
    assert!(centred > positions / 2, "{centred}");
    assert_eq!(first_and_last.last().ok_or("no cursor")?[0], 0);
    assert!(first_and_last[0][2] > 90, "{:?}", first_and_last[0]);
    Ok(())
}

#[test]
fn the_holes_are_those_of_the_start_symbol() -> Checked {
    let mut fonts = font_set()?;
    // As a condition the line also misses a comparison.
    for (start, holes) in [(Start::Input, 0), (Start::Condition, 1)] {
        let app = Calc {
            start: Some(start),
            ..Calc::over(keyed("x^2→")?)
        };
        let (_, output) = Ran::first_on(app, ROOM.0, ROOM.1, &mut fonts)?;
        assert_eq!(Drawn::of(&output)?.frames().len(), holes, "{start:?}");
    }
    Ok(())
}

/// A line of `count` fractions without content side by side.
fn empty_fractions(count: usize) -> Checked<EditBuffer> {
    let mut one = EditBuffer::new();
    one.insert_template(TemplateKind::Fraction)
        .map_err(failed)?;
    side_by_side(&one, count)
}

/// A line of `count` copies of `one`, which is one item.
fn side_by_side(one: &EditBuffer, count: usize) -> Checked<EditBuffer> {
    let mut line = EditBuffer::new();
    // The line doubles for each binary digit of the count.
    for digit in (0..usize::BITS - count.leading_zeros()).rev() {
        let half = line.snapshot();
        line.insert_fragment(&half, half.line()).map_err(failed)?;
        if count >> digit & 1 == 1 {
            let one = one.snapshot();
            line.insert_fragment(&one, one.line()).map_err(failed)?;
        }
    }
    assert_eq!(line.items().len(), count);
    Ok(line)
}

/// How many nodes the tree of `line` has.
fn nodes_of(line: &EditBuffer) -> Checked<usize> {
    let snapshot = line.snapshot();
    let tree = PresentationTree::of_structure(&snapshot.content(), Start::Input);
    Ok(tree.ok_or("no tree")?.root().count())
}

#[test]
fn a_formula_beyond_a_bound_is_one_line_of_text() -> Checked {
    let mut fonts = font_set()?;
    let signs = |count: usize| -> Checked<EditBuffer> {
        let mut line = EditBuffer::new();
        line.insert_text(&"+".repeat(count)).map_err(failed)?;
        Ok(line)
    };
    for (what, last, beyond) in [
        ("nodes", empty_fractions(2_048)?, empty_fractions(2_049)?),
        ("items", signs(3_412)?, signs(3_413)?),
    ] {
        let last_drawn = drawn_on(&last, ROOM, &mut fonts)?;
        assert!(!last_drawn.is_a_line_of_text(), "{what}");
        assert!(last_drawn.items() <= MAX_INPUT_ITEMS, "{what}");
        let beyond_drawn = drawn_on(&beyond, ROOM, &mut fonts)?;
        assert!(beyond_drawn.is_a_line_of_text(), "{what}");
        assert!(beyond_drawn.items() <= MAX_INPUT_ITEMS, "{what}");
        beyond_drawn.cursor()?;
        for drawn in [&last_drawn, &beyond_drawn] {
            assert!(drawn.commands.len() <= MAX_INPUT_COMMANDS, "{what}");
        }
        if what == "nodes" {
            assert_eq!(nodes_of(&last)?, MAX_INPUT_NODES);
            assert_eq!(last_drawn.items(), MAX_INPUT_ITEMS);
        } else {
            assert!(nodes_of(&beyond)? < MAX_INPUT_NODES);
            assert!(last_drawn.items() + 6 > MAX_INPUT_ITEMS);
        }
    }
    // Nor has one a tree that nests too deep.
    let deep = keyed(&format!("x{}", "^2→".repeat(256)))?;
    assert!(nodes_of(&deep).is_err());
    assert!(drawn_on(&deep, ROOM, &mut fonts)?.is_a_line_of_text());
    Ok(())
}

/// Roots and absolute values nested as deep as a line can be are still drawn in
/// two dimensions. The brace of a piecewise value is put together of more parts
/// the higher it is, so piecewise values in one another reach the bound of the
/// items first.
#[test]
fn templates_in_one_another_are_drawn_up_to_the_bounds() -> Checked {
    let mut fonts = font_set()?;
    for ([before, behind], levels) in [
        (["sqrt(", ")"], MAX_PARSE_DEPTH),
        (["rootn(", ", 3)"], MAX_PARSE_DEPTH),
        (["abs(", ")"], MAX_PARSE_DEPTH),
        (["piecewise(x > 0, ", ", 2)"], 53),
    ] {
        for (levels, is_text) in [(levels, false), (levels + 1, true)] {
            if levels > MAX_PARSE_DEPTH {
                break;
            }
            let formula = format!("{}1{}", before.repeat(levels), behind.repeat(levels));
            let read = Snapshot::read_templates(&formula, Start::Input).map_err(failed)?;
            let read = read.ok_or("no formula")?;
            let mut line = EditBuffer::new();
            line.insert_fragment(&read, read.line()).map_err(failed)?;
            let drawn = drawn_on(&line, ROOM, &mut fonts)?;
            assert_eq!(drawn.is_a_line_of_text(), is_text, "{levels} of {before}");
            assert!(drawn.items() <= MAX_INPUT_ITEMS, "{levels} of {before}");
            drawn.cursor()?;
        }
    }
    Ok(())
}

/// A root draws a line and, when it is high, a sign that is put together, so it
/// is the one node with two commands of its own. The others that such formulas
/// have draw none for each root, and the bound of the nodes keeps the commands
/// below theirs.
#[test]
fn a_formula_has_no_more_commands_than_nodes_and_some_for_its_glyphs() -> Checked {
    let mut fonts = font_set()?;
    let high = format!("{}1/1/1/1", "S".repeat(12));
    for one in ["S", "N", "A", "P", &high] {
        let one = keyed(one)?;
        let mut measure = |count: usize| -> Checked<[usize; 3]> {
            let line = side_by_side(&one, count)?;
            let drawn = drawn_on(&line, ROOM, &mut fonts)?;
            assert!(!drawn.is_a_line_of_text(), "{count} of {}", text_of(&one));
            Ok([nodes_of(&line)?, drawn.items(), drawn.commands.len()])
        };
        let ([nodes, items, _], [more_nodes, more_items, _]) = (measure(1)?, measure(2)?);
        // As many as both bounds have room for.
        let count = 1
            + ((MAX_INPUT_NODES - nodes) / (more_nodes - nodes))
                .min((MAX_INPUT_ITEMS - items) / (more_items - items));
        let [nodes, items, commands] = measure(count)?;
        let what = format!("{count} of {}: {nodes} {items} {commands}", text_of(&one));
        assert!(commands <= nodes + 64, "{what}");
        assert!(
            nodes <= MAX_INPUT_NODES && items <= MAX_INPUT_ITEMS,
            "{what}"
        );
    }
    Ok(())
}

#[test]
fn a_formula_as_a_line_of_text_keeps_its_cursor_its_selection_and_its_holes() -> Checked {
    // More than 40 characters of Fira Mono.
    const WIDE: (u32, u32) = (400, 24);
    let mut fonts = font_set()?;
    let mut line = empty_fractions(2_049)?;
    // From the end to the start, also where the characters that are laid out
    // change, which is at every 2,048th: a fraction has brackets around it and,
    // but for the first, a missing sign before it, six characters in all.
    for target in [2_049, 1_366, 1_365, 1_025, 1_024, 684, 683, 342, 341, 1, 0] {
        while line.cursor().index > target || line.cursor().block != line.root() {
            line.move_left();
        }
        let drawn = drawn_on(&line, WIDE, &mut fonts)?;
        assert!(drawn.is_a_line_of_text());
        let cursor = edges(drawn.cursor()?)?;
        let [left, top, right, bottom] = cursor;
        assert!(left >= 0 && right <= 400, "{target}: {cursor:?}");
        assert!(top >= 0 && bottom <= 24, "{target}: {cursor:?}");
        assert_eq!((right - left, bottom - top), (2, 16));
        // A frame for each hole without a sign and a bar for a missing sign.
        let bars = drawn.filled(ColorToken::TextSecondary);
        let holes = (drawn.frames().len(), bars.len());
        assert!(holes.0 >= 1_024 && holes.1 >= 512, "{target}: {holes:?}");

        let mut selecting = line.clone();
        if target == 0 {
            selecting.extend_right();
        } else {
            selecting.extend_left();
        }
        let drawn = drawn_on(&selecting, WIDE, &mut fonts)?;
        let [selection] = drawn.filled(ColorToken::Selection)[..] else {
            return Err(format!("{target}: not one selection"));
        };
        let [left, _, right, _] = edges(selection)?;
        // Each character is 0.6 em wide. As in two dimensions, the missing
        // sign at the cursor before a fraction is selected with it.
        let expected = if target <= 1 { 48 } else { 58 };
        assert!(
            (right - left - expected).abs() <= 1,
            "{target}: {left} {right}"
        );
        assert!(left < 400 && right > 0, "{target}: {left} {right}");
    }
    Ok(())
}

#[test]
fn the_marks_of_a_line_of_text_are_on_the_baseline_and_in_their_cells() -> Checked {
    let mut fonts = font_set()?;
    // A left bracket without its partner in front of the fractions.
    let mut line = keyed("(")?;
    let fractions = empty_fractions(2_049)?.snapshot();
    line.insert_fragment(&fractions, fractions.line())
        .map_err(failed)?;
    let drawn = drawn_on(&line, ROOM, &mut fonts)?;
    assert!(drawn.is_a_line_of_text());
    // The missing bracket is at the end, and it is not drawn as a typed one.
    let typed = drawn.glyphs(ColorToken::Text);
    let missing = drawn.glyphs(ColorToken::TextSecondary);
    let [last, baseline] = *typed.last().ok_or("no glyph")?;
    assert_eq!(missing.len(), 1);
    assert!(missing[0][0] > last && missing[0][1] == baseline);

    // A cell is 0.6 em wide, 9.6 pixels, and a mark is in the middle of one. A
    // typed character follows each: the sign or the right bracket of a
    // fraction, or the left bracket of the next one.
    let in_its_cell = |left: i32, right: i32| {
        let middle = (left + right) / 2;
        let next = typed.partition_point(|glyph| glyph[0] <= middle);
        let next = typed.get(next).map(|glyph| glyph[0] - middle);
        next.is_some_and(|next| (next - 307).abs() < 70)
    };
    let frames = drawn.frames();
    let bars = drawn.filled(ColorToken::TextSecondary);
    assert!(!frames.is_empty() && !bars.is_empty());
    for [left, top, right, bottom] in frames {
        assert!(in_its_cell(left, right), "{left} {right}");
        // The line of a frame is a pixel wide, and its outer edge is there.
        assert!((baseline - 64..=baseline).contains(&bottom), "{bottom}");
        assert!(right - left < 614 && (7 * 64..=9 * 64).contains(&(bottom - top)));
    }
    for bar in bars {
        let (left, top) = (bar.origin().x.units(), bar.origin().y.units());
        assert!(in_its_cell(left, left + bar.size().width().units()));
        let bottom = top + bar.size().height().units();
        assert!((bottom - baseline).abs() <= 32, "{bottom} {baseline}");
    }
    Ok(())
}

#[test]
fn a_formula_is_set_in_the_font_of_formulas() -> Checked {
    /// The 77 characters of the character set of a line.
    const CHARACTERS: &str =
        "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_.,+-*/^=<>!() ";
    let mut fonts = font_set()?;
    let mut characters = EditBuffer::new();
    characters.insert_text(CHARACTERS).map_err(failed)?;
    // All of the first but its rule, and all of the second but the space.
    for (line, drawn) in [(keyed("x+1/2")?, 4), (characters, 76)] {
        let mut glyphs = 0;
        for command in drawn_on(&line, (1_280, 80), &mut fonts)?.commands {
            if let Command::Glyphs {
                font, glyphs: run, ..
            } = command
            {
                assert_eq!(font, MATH);
                // The glyph 0 is the one for a character that a font lacks.
                assert!(run.iter().all(|glyph| glyph.id.get() != 0));
                glyphs += run.len();
            }
        }
        assert_eq!(glyphs, drawn);
    }
    Ok(())
}

/// A key that is pressed: `↑`, `↓`, `←`, `→` and `⌫`, `⎋` for the one that
/// cancels, `>` and `<` for the next and the previous hole, and any other
/// character for itself.
fn pressed(c: char) -> Event {
    // Bit 0 of the HID modifiers is the left Ctrl key.
    let with_ctrl = |c| key(KeyMeaning::Char(c), 0x0001, KeyAction::Press);
    let named = |named| press(KeyMeaning::Named(named));
    match c {
        '↑' => named(NamedKey::UP),
        '↓' => named(NamedKey::DOWN),
        '←' => named(NamedKey::LEFT),
        '→' => named(NamedKey::RIGHT),
        '⌫' => named(NamedKey::DELETE),
        '⎋' => named(NamedKey::CANCEL),
        '>' => with_ctrl('.'),
        '<' => with_ctrl(','),
        c => press(KeyMeaning::Char(c)),
    }
}

/// The control over what `keys` of [`keyed`] type, read from `start`, after its
/// first round.
fn editing(keys: &str, start: Start, fonts: &mut FontSet) -> Checked<Ran> {
    let app = Calc {
        start: Some(start),
        ..Calc::over(keyed(keys)?)
    };
    Ok(Ran::first(app, fonts)?.0)
}

/// Presses `keys`, each in a round of its own.
fn press_all(ran: &mut Ran, keys: &str, fonts: &mut FontSet) -> Checked {
    for c in keys.chars() {
        ran.round(vec![pressed(c)], fonts)?;
    }
    Ok(())
}

#[test]
fn up_and_down_go_to_what_is_above_and_below() -> Checked {
    let mut fonts = font_set()?;
    for (typed, keys, expected) in [
        // From the numerator to the denominator, and back.
        ("1/2←←", "↓", "1/2"),
        ("1/2", "↑", "1/2←←"),
        // Out of an exponent to the line that it belongs to.
        ("x^2", "↓", "x^2→"),
        // Beside a fraction into it.
        ("1/2→", "↑", "1/2←←"),
        ("1/2→", "↓", "1/2"),
        // From one fraction to the next over the sign between them.
        ("1/2→+3/4", "↑", "1/2→+3/4←←"),
        // The cursor aims at the place where it started, over a slot that ends
        // before it.
        (
            &format!("{LAYERS}{TO_THE_TOP}"),
            "↓↓",
            &format!("{LAYERS}←"),
        ),
        (LAYERS, "↑↑", &format!("{LAYERS}{TO_THE_TOP}")),
    ] {
        let mut ran = editing(typed, Start::Input, &mut fonts)?;
        press_all(&mut ran, keys, &mut fonts)?;
        let cursor = ran.app.line.cursor();
        assert_eq!(cursor, keyed(expected)?.cursor(), "{typed} {keys}");
        assert!(ran.app.commands.is_empty());
        let moves = ran.app.edits();
        assert_eq!(moves.last(), Some(&Edit::MoveTo(cursor)));
        assert_eq!(moves.len(), keys.chars().count());
    }
    Ok(())
}

/// A long numerator at the top, a short denominator below it and a long one at
/// the bottom.
const LAYERS: &str = "123456/7→/123456";

/// From the end of it to the end of the numerator at the top.
const TO_THE_TOP: &str = "←←←←←←←←←←";

#[test]
fn another_key_ends_the_place_that_the_cursor_aims_at() -> Checked {
    let mut fonts = font_set()?;
    let from = format!("{LAYERS}{TO_THE_TOP}");
    let bottom = |keys: &str, fonts: &mut FontSet| -> Checked<usize> {
        let mut ran = editing(&from, Start::Input, fonts)?;
        press_all(&mut ran, keys, fonts)?;
        assert_eq!(ran.app.line.cursor().block, keyed(LAYERS)?.cursor().block);
        Ok(ran.app.line.cursor().index)
    };
    assert_eq!(bottom("↓↓", &mut fonts)?, 5);
    // Between the two the cursor comes back to behind the 7, but now it aims at
    // that place, which is close to the middle.
    // The control leaves the last one to the application.
    for keys in ["↓←→↓", "↓8⌫↓", "↓>↓", "↓⎋↓"] {
        assert_eq!(bottom(keys, &mut fonts)?, 3, "{keys}");
    }

    // An edit that comes from elsewhere ends it too, wherever it leaves the
    // cursor.
    let mut ran = editing(&from, Start::Input, &mut fonts)?;
    press_all(&mut ran, "↓", &mut fonts)?;
    let place = ran.app.line.cursor();
    ran.app.line.type_char('8').map_err(failed)?;
    ran.app.line.delete_backward().map_err(failed)?;
    assert_eq!(ran.app.line.cursor(), place);
    ran.runtime.mark_view_dirty();
    ran.round(Vec::new(), &mut fonts)?;
    press_all(&mut ran, "↓", &mut fonts)?;
    assert_eq!(ran.app.line.cursor().index, 3);

    // So does a cursor that is moved from elsewhere in a line that stays as it
    // is: the key does what it does in a control that is new.
    let mut ran = editing(&from, Start::Input, &mut fonts)?;
    press_all(&mut ran, "↓", &mut fonts)?;
    let version = ran.app.line.version();
    ran.app.line.move_left();
    assert_eq!(ran.app.line.version(), version);
    let (mut new, _) = Ran::first(Calc::over(ran.app.line.clone()), &mut fonts)?;
    ran.runtime.mark_view_dirty();
    ran.round(Vec::new(), &mut fonts)?;
    for ran in [&mut ran, &mut new] {
        press_all(ran, "↓", &mut fonts)?;
    }
    assert_eq!(ran.app.line.cursor(), new.app.line.cursor());
    assert_ne!(ran.app.line.cursor().index, 5);
    Ok(())
}

#[test]
fn a_key_with_no_line_above_or_below_goes_on_to_the_application() -> Checked {
    let mut fonts = font_set()?;
    let mut goes_on = |line: EditBuffer, keys: &str, expected: &[CommandId]| -> Checked {
        let before = line.clone();
        let (mut ran, _) = Ran::first(Calc::over(line), &mut fonts)?;
        press_all(&mut ran, keys, &mut fonts)?;
        assert!(ran.app.edits.is_empty());
        assert_eq!(ran.app.line, before);
        assert_eq!(ran.app.commands, expected);
        Ok(())
    };
    goes_on(keyed("1/2")?, "↓", &[MOVE_DOWN])?;
    goes_on(keyed("1/2←←")?, "↑", &[MOVE_UP])?;
    goes_on(keyed("1+2")?, "↑↓", &[MOVE_UP, MOVE_DOWN])?;
    // The cursor is not beside the superscript.
    goes_on(keyed("x^2←←←")?, "↑", &[MOVE_UP])?;
    goes_on(EditBuffer::new(), "↑↓", &[MOVE_UP, MOVE_DOWN])?;
    // One line of text, although the cursor is in a denominator.
    let mut beyond = empty_fractions(MAX_INPUT_NODES / 4 + 1)?;
    assert!(nodes_of(&beyond)? > MAX_INPUT_NODES);
    beyond.move_left();
    assert_ne!(beyond.cursor().block, beyond.root());
    goes_on(beyond, "↑↓", &[MOVE_UP, MOVE_DOWN])
}

#[test]
fn a_key_waits_for_the_layout_of_what_was_typed_before_it() -> Checked {
    let mut fonts = font_set()?;
    let mut ran = editing("", Start::Input, &mut fonts)?;
    ran.round(vec![pressed('/'), pressed('↓')], &mut fonts)?;
    assert_eq!(ran.app.edits(), [Edit::TypeChar('/')]);
    ran.round(Vec::new(), &mut fonts)?;
    let denominator = keyed("/→")?.cursor();
    assert_eq!(ran.app.line.cursor(), denominator);
    assert_eq!(ran.app.edits().last(), Some(&Edit::MoveTo(denominator)));
    // The application, which would scroll, has not seen the key.
    assert!(ran.app.commands.is_empty());
    Ok(())
}

#[test]
fn the_keys_for_the_holes_go_by_what_the_line_is_read_as() -> Checked {
    let mut fonts = font_set()?;
    for (typed, start, keys, expected) in [
        // A condition needs a comparison, an input does not.
        ("x^2←←←", Start::Condition, ">", "x^2→"),
        ("x^2←←←", Start::Input, ">", "x^2←←←"),
        // From the hole of one slot to that of the next, and back. There is
        // none after the last, nor before the first.
        ("/", Start::Input, ">", "/→"),
        ("/", Start::Input, "><", "/"),
        ("/", Start::Input, ">>", "/→"),
        ("/", Start::Input, "<", "/"),
    ] {
        let mut ran = editing(typed, start, &mut fonts)?;
        press_all(&mut ran, keys, &mut fonts)?;
        let cursor = ran.app.line.cursor();
        assert_eq!(cursor, keyed(expected)?.cursor(), "{typed} {keys}");
        let edits = keys.chars().map(|key| match key {
            '>' => Edit::MoveToNextHole(start),
            _ => Edit::MoveToPreviousHole(start),
        });
        assert_eq!(ran.app.edits(), edits.collect::<Vec<Edit>>());
    }
    Ok(())
}

#[test]
fn only_a_key_that_moves_the_cursor_leaves_the_denominator() -> Checked {
    let mut fonts = font_set()?;
    for (keys, expected) in [("1/2+1/3", "1/(2+1/3)"), ("1/2→+1/3", "1/2+1/3")] {
        let mut ran = editing("", Start::Input, &mut fonts)?;
        press_all(&mut ran, keys, &mut fonts)?;
        let line = ran.app.line.snapshot();
        let text = linear_text(&line.content(), Start::Input, Writing::Shown);
        assert_eq!(text.text(), expected, "{keys}");
    }
    Ok(())
}

/// What the first frame over the line that is `text` draws in the design tokens
/// of `tier`, without an error and with one at the last `part` of the text.
fn drawn_with_error(
    text: &str,
    part: &str,
    tier: FontTier,
    fonts: &mut FontSet,
) -> Checked<[Drawn; 2]> {
    let read = Snapshot::read_templates(text, Start::Input).map_err(failed)?;
    let read = read.ok_or("the text is complete")?;
    let mut line = EditBuffer::new();
    line.insert_fragment(&read, read.line()).map_err(failed)?;
    let place = place_of(&line, part)?;
    let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
    let mut draw = |error| {
        let app = Calc {
            error,
            ..Calc::over(line.clone())
        };
        let (_, output) = Ran::first_with_tokens(app, 400, 200, tokens, fonts)?;
        Drawn::of(&output)
    };
    Ok([draw(None)?, draw(Some((place, "wrong")))?])
}

/// Where `rect` is on the surface: its left, top, right and bottom end in 1/64
/// pixel.
fn ends(rect: Rect) -> [i32; 4] {
    let (corner, size) = (rect.origin(), rect.size());
    let (left, top) = (corner.x.units(), corner.y.units());
    let (width, height) = (size.width().units(), size.height().units());
    [left, top, left + width, top + height]
}

#[test]
fn an_error_is_drawn_in_its_colour_with_a_line_below_it_and_moves_nothing() -> Checked {
    let mut fonts = font_set()?;
    // The text, its wrong part, and how many glyphs and lines that has.
    for (text, part, glyphs, rules) in [
        ("x/(1/0)", "1/0", 2, 1),
        ("x/(1/0)", "0", 1, 0),
        ("sqrt(1/0)", "1/0", 2, 1),
        ("2+rootn(8, 0)", "rootn(8, 0)", 3, 1),
        ("piecewise(1/0 > 1, 1, 2)", "1/0", 2, 1),
        ("1+2*x", "2*x", 3, 0),
        ("1+2*x", "1+2*x", 5, 0),
    ] {
        let [plain, marked] = drawn_with_error(text, part, FontTier::Standard, &mut fonts)?;
        let error = marked.glyphs(ColorToken::Error);
        assert_eq!(error.len(), glyphs, "{text}: {part}");
        // Every glyph and every line is where it is without the error.
        let sorted = |drawn: &Drawn| {
            let mut glyphs = drawn.glyphs(ColorToken::Text);
            glyphs.extend(drawn.glyphs(ColorToken::Error));
            glyphs.sort_unstable();
            glyphs
        };
        assert_eq!(sorted(&marked), sorted(&plain), "{text}: {part}");
        assert_eq!(marked.cursor()?, plain.cursor()?, "{text}: {part}");
        let lines = |drawn: &Drawn, token| -> Vec<[i32; 4]> {
            drawn.filled(token).into_iter().map(ends).collect()
        };
        let still = lines(&marked, ColorToken::Text);
        let red = lines(&marked, ColorToken::Error);
        let (kept, new): (Vec<_>, Vec<_>) = red
            .into_iter()
            .partition(|line| lines(&plain, ColorToken::Text).contains(line));
        assert_eq!(kept.len(), rules, "{text}: {part}");
        assert_eq!(still.len() + rules, lines(&plain, ColorToken::Text).len());
        // The new line is below the glyphs and at least from the first of them
        // to the last.
        let [[left, top, right, _]] = new[..] else {
            return Err(format!("{text}: {part}: not one line: {new:?}"));
        };
        for [x, y] in error {
            assert!(left <= x + 32 && x < right && y < top, "{text}: {part}");
        }
    }
    Ok(())
}

/// The colour of an error has too little contrast on that of a selection.
#[test]
fn an_error_under_a_selection_keeps_its_line_and_not_its_colour() -> Checked {
    let mut fonts = font_set()?;
    // The root is so high that its sign is put together of parts.
    let mut root = keyed("sqrt(1/2/3/4/5/6/7/8/9/0")?;
    let mut text = keyed("1+")?;
    let fractions = empty_fractions(2_049)?.snapshot();
    text.insert_fragment(&fractions, fractions.line())
        .map_err(failed)?;
    for (line, is_text) in [(&mut root, false), (&mut text, true)] {
        let mut draw = |line: &EditBuffer| {
            let app = Calc {
                error: Some((Place::Line, "wrong")),
                ..Calc::over(line.clone())
            };
            let (_, output) = Ran::first_on(app, 400, 200, &mut fonts)?;
            Drawn::of(&output)
        };
        let plain = draw(line)?;
        assert_eq!(plain.is_a_line_of_text(), is_text);
        line.select_all();
        let selected = draw(line)?;
        assert!(!plain.glyphs(ColorToken::Error).is_empty());
        assert!(selected.glyphs(ColorToken::Error).is_empty());
        assert_eq!(
            selected.glyphs(ColorToken::Text),
            plain.glyphs(ColorToken::Error)
        );
        let signs = |drawn: &Drawn, token| {
            let sign = |command: &&Command| matches!(command, Command::FillPath { color, .. } if *color == TOKENS.color(token));
            drawn.commands.iter().filter(sign).count()
        };
        assert_eq!(signs(&plain, ColorToken::Error), usize::from(!is_text));
        assert_eq!(signs(&selected, ColorToken::Text), usize::from(!is_text));
        assert_eq!(signs(&selected, ColorToken::Error), 0);
        let lines = |drawn: &Drawn| drawn.filled(ColorToken::Error).len();
        assert!(lines(&selected) > 0);
        assert_eq!(lines(&selected), lines(&plain));
    }
    Ok(())
}

/// The line below a letter that goes below the baseline is close to the fraction
/// line in a small fraction, but each has a row of pixels that is more its own
/// than of the other.
#[test]
fn a_line_below_a_small_numerator_is_told_from_the_fraction_line() -> Checked {
    let mut fonts = font_set()?;
    /// How much of the row `row` of pixels is between the top and the bottom
    /// end of `line`, in 1/64.
    fn covered([_, top, _, bottom]: [i32; 4], row: i32) -> i32 {
        (bottom.min(64 * row + 64) - top.max(64 * row)).max(0)
    }
    for tier in TIERS {
        for letter in ["g", "j", "p", "q", "y"] {
            for text in [
                format!("piecewise(x > 0, {letter}/2, 1)"),
                format!("piecewise(x > 0, 1, {letter}/2)"),
            ] {
                let [_, marked] = drawn_with_error(&text, letter, tier, &mut fonts)?;
                let [below] = marked.filled(ColorToken::Error)[..] else {
                    return Err(format!("{text}: not one line below the letter"));
                };
                let below = ends(below);
                let [fraction] = marked.filled(ColorToken::Text)[..] else {
                    return Err(format!("{text}: not one fraction line"));
                };
                let fraction = ends(fraction);
                for (own, other) in [(below, fraction), (fraction, below)] {
                    let mut rows = own[1].div_euclid(64)..=own[3].div_euclid(64);
                    assert!(
                        rows.any(|row| covered(own, row) > 32 && covered(other, row) < 32),
                        "{text} at {tier:?}: {below:?} {fraction:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn a_formula_as_a_line_of_text_shows_an_error_in_the_characters_of_its_part() -> Checked {
    const WIDE: (u32, u32) = (400, 24);
    let mut fonts = font_set()?;
    let mut line = keyed("12")?;
    let fractions = empty_fractions(2_049)?.snapshot();
    line.insert_fragment(&fractions, fractions.line())
        .map_err(failed)?;
    let root = line.root();
    let at_the_end = line.clone();
    line.move_to_start();
    let mut draw = |line: &EditBuffer, error| {
        let app = Calc {
            error,
            ..Calc::over(line.clone())
        };
        let (_, output) = Ran::first_on(app, WIDE.0, WIDE.1, &mut fonts)?;
        Drawn::of(&output)
    };
    let plain = draw(&line, None)?;
    assert!(plain.is_a_line_of_text());
    assert!(plain.filled(ColorToken::Error).is_empty());
    let digits = Fragment::new(root, 0..2).ok_or("a forward range")?;
    let digits = Place::Fragment(digits);
    let nothing = |index| Place::Position(Position { block: root, index });
    let [_, _, _, foot] = edges(plain.cursor()?)?;
    // The place of the error, and the cells that it is in.
    for (place, cells) in [
        (digits, 0..2),
        // A position is about what comes after it.
        (nothing(0), 0..2),
        // The missing sign after the digits, and the bracket around the first
        // fraction.
        (nothing(2), 2..3),
    ] {
        let marked = draw(&line, Some((place, "wrong")))?;
        assert!(marked.is_a_line_of_text());
        let mut glyphs = marked.glyphs(ColorToken::Error);
        glyphs.extend(marked.glyphs(ColorToken::Text));
        glyphs.sort_unstable();
        assert_eq!(glyphs, plain.glyphs(ColorToken::Text), "{place:?}");
        let [below] = marked.filled(ColorToken::Error)[..] else {
            return Err(format!("{place:?}: not one line below"));
        };
        let [left, top, right, bottom] = edges(below)?;
        // The text begins a pixel from the left, and each character is 0.6 em
        // wide, 9.6 pixels.
        let expected = [cells.start, cells.end].map(|cell| 1 + (cell * 96 + 5) / 10);
        assert_eq!([left, right], expected, "{place:?}");
        // It is the last row of pixels of the cursor, below every letter.
        assert_eq!([top, bottom], [foot - 1, foot], "{place:?}");
        assert!(top * 64 > glyphs[0][1], "{place:?}");
    }
    // Everything, and a part that is not among the characters that are laid out.
    let whole = draw(&line, Some((Place::Line, "wrong")))?;
    assert!(whole.glyphs(ColorToken::Text).is_empty());
    assert_eq!(
        whole.glyphs(ColorToken::Error).len(),
        plain.glyphs(ColorToken::Text).len()
    );
    // At the end of the line nothing comes after the position, so the last part
    // is marked: the empty denominator, which is one cell.
    let end = Place::Position(at_the_end.cursor());
    let last = draw(&at_the_end, Some((end, "wrong")))?;
    let [below] = last.filled(ColorToken::Error)[..] else {
        return Err("not one line below the last part".to_string());
    };
    let [left, _, right, _] = edges(below)?;
    assert!((9..=10).contains(&(right - left)), "{left}..{right}");
    let far = draw(&at_the_end, Some((digits, "wrong")))?;
    assert!(far.glyphs(ColorToken::Error).is_empty());
    assert!(far.filled(ColorToken::Error).is_empty());
    Ok(())
}

/// The mark of an error adds nodes and a line. A formula that is as large as can
/// be without them is still drawn in two dimensions.
#[test]
fn a_formula_that_only_the_mark_takes_beyond_a_bound_is_drawn_without_it() -> Checked {
    let mut fonts = font_set()?;
    for (count, marks) in [(2_047, 1), (2_048, 0)] {
        let line = empty_fractions(count)?;
        let app = Calc {
            error: Some((Place::Line, "wrong")),
            ..Calc::over(line)
        };
        let (_, output) = Ran::first_on(app, ROOM.0, ROOM.1, &mut fonts)?;
        let drawn = Drawn::of(&output)?;
        assert!(!drawn.is_a_line_of_text(), "{count}");
        assert!(drawn.items() <= MAX_INPUT_ITEMS, "{count}");
        // The fraction lines and the bars for the missing signs between them are
        // in the colour of an error too then.
        let lines = drawn.filled(ColorToken::Error).len();
        assert_eq!(lines, marks * 2 * count, "{count}");
    }
    Ok(())
}
