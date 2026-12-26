//! The pixel goldens of `kosmo-math-controls`: the scene of each golden,
//! its drawing by the first round of a new runtime, the comparison of a
//! drawing with its golden, and the writer of the goldens.
//!
//! The golden `<name>` is the file `tests/golden/<name>.px`, which holds
//! the round's frame drawn on the canvas of its scene as [`draw`] encodes
//! it. `cargo xtask golden` runs the writers and lists the digests of the
//! files in `tests/golden/MANIFEST`; the other tests only read the
//! goldens.
//!
//! The scenes of the formula editing control, each the application over a
//! line built directly, on a surface of [`WIDTH`](super::WIDTH) ×
//! [`HEIGHT`](super::HEIGHT) pixels: the five scenes with holes over the
//! line in which the event script of their incomplete input ends, and
//! `formula-cursor` over `1+2` after the cursor moved left twice:
//!
//! - `formula-operand-hole`: `1/` with the cursor in front of its missing
//!   operand, at 2;
//! - `formula-two-holes`: `+` with a missing operand on each side and the
//!   cursor at 1, in front of the second;
//! - `formula-bracket-hole`: `(` with a missing operand and a missing right
//!   bracket at 1, and the cursor in front of both;
//! - `formula-operator-hole`: `2x` with a missing operator at 1 and the
//!   cursor in front of it;
//! - `formula-empty-line`: the empty line with the cursor at 0;
//! - `formula-cursor`: `1+2` without a hole and the cursor at 1, after
//!   `1+2` was typed and the cursor moved left twice.
//!
//! The scenes of the same control in two dimensions, each over the line in
//! which keys were pressed and in an appearance, on a surface with a little
//! room around the formula, but for the last one:
//!
//! - `formula-edit-empty-fraction`: a fraction of two holes with the cursor
//!   in its numerator;
//! - `formula-edit-numerator`: `1+(x+1)/2` with the cursor behind the `+` in
//!   the numerator, at 125 %;
//! - `formula-edit-denominator`: `1/(2x)`, which misses an operator, with the
//!   cursor at the end of the denominator, at 150 %;
//! - `formula-edit-exponent`: `x^2+1` with the cursor behind the exponent,
//!   still in it, at 200 %;
//! - `formula-edit-selection`: `1/2+1/3` after the selection was extended to
//!   the right from the end of the first denominator, which selects the whole
//!   fraction;
//! - `formula-edit-selection-contrast`: `((x+1)/2)^2` with everything
//!   selected, in high contrast; the base gets brackets that are only drawn;
//! - `formula-edit-nested`: a left bracket without its partner and a fraction
//!   of three levels, with the cursor in the innermost denominator, in high
//!   contrast at 200 %;
//! - `formula-edit-scrolled`: a formula wider and higher than the surface,
//!   with the cursor in a denominator in its middle, in high contrast.
//!
//! The scenes of the result view, each the application whose view is the
//! result view alone over a slot that holds a result, on a surface of
//! [`RESULT_WIDTH`] pixels by [`VALUE_HEIGHT`] for a value and
//! [`HEIGHT`](super::HEIGHT) for an error:
//!
//! - `result-value`: the current value `1/2` of the versions (1, 0, 0), a
//!   fraction behind its head;
//! - `result-error`: the current division by zero at the items 3..6 of the
//!   versions (0, 0, 0), a line of text;
//! - `result-stale`: the value `1/2` of the versions (1, 0, 0), stale since
//!   the settings version of the region became 1.
//!
//! The scenes of the read-only formula control, each a formula at [`CORNER`]
//! of a surface that has room for it, in an appearance. The formulas are
//! those of `formulas`, but for `math-tall-signs`:
//!
//! - `math-half`: `1/2`;
//! - `math-wide-fraction`: `(x + 1)/(x + y + 2)` in high contrast;
//! - `math-four-levels`: `2^(2^(2^2))` at 200 %, with all three sizes;
//! - `math-square-root`: `sqrt(2)` at 200 %, with the rule and the hook;
//! - `math-degree`: `rootn((x + 1)/2, n)` in high contrast at 125 %;
//! - `math-nested-roots`: `sqrt(1 + sqrt(1 + sqrt(x)))` at 150 %;
//! - `math-absolute`: `abs(a/b)` at 125 %;
//! - `math-piecewise`: `piecewise(x > 0, x, -x)`;
//! - `math-conditions`: the conditions `x > 0`, `y != 0` and `x^2 <= 2` in
//!   high contrast;
//! - `math-tall-signs`: a fraction of [`TALL`] levels in brackets, between
//!   bars and under a root, each sign assembled from parts;
//! - `math-holes`: a hole, a plus sign and a fraction of two holes;
//! - `math-errors`: `x/(y - 1)` with an error in the denominator, in high
//!   contrast at 150 %.

use std::fs;

use kosmo_math_model::presentation::{Node, NodeKind, Operator, PresentationTree, Symbol};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{EditBuffer, Origin, Rejected};
use kosmo_render::{Command, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer};
use kosmo_text::FontSet;
use kosmo_types::{BufferDesc, Fx, PixelFormat, Point, Rect, Size};
use kosmo_ui::{Appearance, ColorToken, ContrastMode, FontTier, Output, Tokens};

use super::formulas::{self, FORMULAS};
use super::results::{after_one_insertion, division_by_zero, one_half};
use super::{Calc, Checked, HEIGHT, Ran, Shows, WIDTH, failed, font_set, keyed};

/// The directory of the goldens.
pub const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

/// The directory, in the workspace's default build directory `target/`,
/// into which `cargo xtask golden --verify` writes the goldens again.
pub const REDRAWN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../target/golden/kosmo-math-controls"
);

/// The width of the surface of the scenes of the result view, in pixels:
/// each of their results fits on one line.
pub const RESULT_WIDTH: u32 = 440;

/// The height of the surface of a scene of a value, in pixels, which has room
/// for a fraction.
pub const VALUE_HEIGHT: u32 = 48;

/// Where the formulas of the read-only formula control are on their
/// surfaces, in pixels from the left and from the top.
pub const CORNER: i32 = 8;

/// The levels of the fractions of the scene `math-tall-signs`.
pub const TALL: usize = 7;

/// A scene: the name of its golden, the size of its surface, the appearance
/// and its application.
pub struct Case {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    pub appearance: Appearance,
    pub app: fn() -> Checked<Calc>,
}

/// The scene of each golden, in the order of the names.
pub const SCENES: [Case; 29] = [
    Case {
        name: "formula-bracket-hole",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        app: bracket_hole,
    },
    Case {
        name: "formula-cursor",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        app: cursor,
    },
    Case {
        name: "formula-edit-denominator",
        width: 48,
        height: 64,
        appearance: Appearance::new(ContrastMode::Standard, FontTier::ExtraLarge),
        app: || edited("1/2x"),
    },
    Case {
        name: "formula-edit-empty-fraction",
        width: 24,
        height: 44,
        appearance: Appearance::STANDARD,
        app: || edited("/"),
    },
    Case {
        name: "formula-edit-exponent",
        width: 88,
        height: 48,
        appearance: Appearance::new(ContrastMode::Standard, FontTier::Double),
        app: || edited("x^2→+1←←←"),
    },
    Case {
        name: "formula-edit-nested",
        width: 134,
        height: 116,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::Double),
        app: || edited("(1/1+1/1+1/x"),
    },
    Case {
        name: "formula-edit-numerator",
        width: 84,
        height: 52,
        appearance: Appearance::new(ContrastMode::Standard, FontTier::Large),
        app: || edited("1+(x+1)/2←←←"),
    },
    Case {
        name: "formula-edit-scrolled",
        width: 96,
        height: 40,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::Standard),
        app: || edited("a+b+c+d+1/1+1/1+1/2→→→+w+x+y+z←←←←←←←←←←←"),
    },
    Case {
        name: "formula-edit-selection",
        width: 48,
        height: 44,
        appearance: Appearance::STANDARD,
        app: || edited("1/2→+1/3←←←←←←⇒"),
    },
    Case {
        name: "formula-edit-selection-contrast",
        width: 64,
        height: 48,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::Standard),
        app: || edited("(x+1)/2→^2⇔"),
    },
    Case {
        name: "formula-empty-line",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        app: empty_line,
    },
    Case {
        name: "formula-operand-hole",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        app: operand_hole,
    },
    Case {
        name: "formula-operator-hole",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        app: operator_hole,
    },
    Case {
        name: "formula-two-holes",
        width: WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        app: two_holes,
    },
    Case {
        name: "math-absolute",
        width: 50,
        height: 63,
        appearance: Appearance::new(ContrastMode::Standard, FontTier::Large),
        app: || formula("absolute-fraction"),
    },
    Case {
        name: "math-conditions",
        width: 59,
        height: 79,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::Standard),
        app: || formula("three-conditions"),
    },
    Case {
        name: "math-degree",
        width: 84,
        height: 70,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::Large),
        app: || formula("degree-over-fraction"),
    },
    Case {
        name: "math-errors",
        width: 72,
        height: 74,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::ExtraLarge),
        app: || formula("marked-denominator"),
    },
    Case {
        name: "math-four-levels",
        width: 71,
        height: 69,
        appearance: Appearance::new(ContrastMode::Standard, FontTier::Double),
        app: || formula("four-levels"),
    },
    Case {
        name: "math-half",
        width: 29,
        height: 54,
        appearance: Appearance::STANDARD,
        app: || formula("half"),
    },
    Case {
        name: "math-holes",
        width: 55,
        height: 54,
        appearance: Appearance::STANDARD,
        app: || formula("holes"),
    },
    Case {
        name: "math-nested-roots",
        width: 153,
        height: 62,
        appearance: Appearance::new(ContrastMode::Standard, FontTier::ExtraLarge),
        app: || formula("nested-roots"),
    },
    Case {
        name: "math-piecewise",
        width: 130,
        height: 54,
        appearance: Appearance::STANDARD,
        app: || formula("piecewise"),
    },
    Case {
        name: "math-square-root",
        width: 57,
        height: 60,
        appearance: Appearance::new(ContrastMode::Standard, FontTier::Double),
        app: || formula("square-root"),
    },
    Case {
        name: "math-tall-signs",
        width: 399,
        height: 166,
        appearance: Appearance::STANDARD,
        app: tall_signs,
    },
    Case {
        name: "math-wide-fraction",
        width: 78,
        height: 54,
        appearance: Appearance::new(ContrastMode::HighContrast, FontTier::Standard),
        app: || formula("wide-fraction"),
    },
    Case {
        name: "result-error",
        width: RESULT_WIDTH,
        height: HEIGHT,
        appearance: Appearance::STANDARD,
        app: result_error,
    },
    Case {
        name: "result-stale",
        width: RESULT_WIDTH,
        height: VALUE_HEIGHT,
        appearance: Appearance::STANDARD,
        app: result_stale,
    },
    Case {
        name: "result-value",
        width: RESULT_WIDTH,
        height: VALUE_HEIGHT,
        appearance: Appearance::STANDARD,
        app: result_value,
    },
];

/// The line of `keys`, each typed at the cursor, after `before` was typed
/// and the cursor moved to the start of the line, when `before` is not
/// empty.
fn line(before: &str, keys: &str) -> Result<EditBuffer, Rejected> {
    let mut line = EditBuffer::new();
    before.chars().try_for_each(|c| line.insert_char(c))?;
    if !before.is_empty() {
        line.move_to_start();
    }
    keys.chars().try_for_each(|c| line.insert_char(c))?;
    Ok(line)
}

/// The application of the scene `formula-operand-hole`.
fn operand_hole() -> Checked<Calc> {
    Ok(Calc::over(line("", "1/").map_err(failed)?))
}

/// The application of the scene `formula-two-holes`.
fn two_holes() -> Checked<Calc> {
    Ok(Calc::over(line("", "+").map_err(failed)?))
}

/// The application of the scene `formula-bracket-hole`.
fn bracket_hole() -> Checked<Calc> {
    Ok(Calc::over(line("", "(").map_err(failed)?))
}

/// The application of the scene `formula-operator-hole`.
fn operator_hole() -> Checked<Calc> {
    Ok(Calc::over(line("x", "2").map_err(failed)?))
}

/// The application of the scene `formula-empty-line`.
fn empty_line() -> Checked<Calc> {
    let mut line = line("", "1").map_err(failed)?;
    line.delete_backward().map_err(failed)?;
    Ok(Calc::over(line))
}

/// The application of the scene `formula-cursor`.
fn cursor() -> Checked<Calc> {
    let mut line = line("", "1+2").map_err(failed)?;
    line.move_left();
    line.move_left();
    Ok(Calc::over(line))
}

/// The application of a scene in two dimensions, over the line in which
/// `keys` were pressed, as [`keyed`] reads them.
fn edited(keys: &str) -> Checked<Calc> {
    Ok(Calc::editing(keyed(keys)?))
}

/// The application of the scene `result-value`.
fn result_value() -> Checked<Calc> {
    Calc::with_result(one_half()?, after_one_insertion(0, 0)?, Shows::Result)
}

/// The application of the scene `result-error`.
fn result_error() -> Checked<Calc> {
    Calc::with_result(division_by_zero()?, Versions::default(), Shows::Result)
}

/// The application of the scene `result-stale`.
fn result_stale() -> Checked<Calc> {
    Calc::with_result(one_half()?, after_one_insertion(0, 1)?, Shows::Result)
}

/// The application that shows the formula `tree` at [`CORNER`].
fn shown(tree: Node) -> Checked<Calc> {
    let corner = Fx::from_pixels(CORNER).ok_or("no corner")?;
    let at = Point::new(corner, corner);
    Ok(Calc::with_math(PresentationTree::new(tree), at))
}

/// The formula `name` of [`FORMULAS`].
pub fn tree(name: &str) -> Checked<Node> {
    FORMULAS
        .iter()
        .find(|formula| formula.name == name)
        .map(|formula| (formula.tree)())
        .ok_or_else(|| format!("no formula has the name {name}"))
}

/// The application of the scene of the formula `name`.
fn formula(name: &str) -> Checked<Calc> {
    shown(tree(name)?)
}

/// A fraction of `levels` levels, `1/(1+1/(1+...1/x))`.
pub fn tall_fraction(levels: usize) -> Node {
    let one = || formulas::number("1", Origin::Frame);
    let mut below = formulas::name("x", Origin::Frame);
    for level in 0..levels {
        if level > 0 {
            let plus = formulas::infix(Symbol::Plus, Origin::Frame);
            below = formulas::row(vec![one(), plus, below], Origin::Frame);
        }
        below = formulas::fraction(one(), below, Origin::Frame);
    }
    below
}

/// The application of the scene `math-tall-signs`.
fn tall_signs() -> Checked<Calc> {
    let sign = |operator| formulas::node(NodeKind::Operator(operator), Origin::Frame);
    let within = |left, right| {
        let nodes = vec![
            sign(Operator::opening(left)),
            tall_fraction(TALL),
            sign(Operator::closing(right)),
        ];
        formulas::row(nodes, Origin::Frame)
    };
    shown(formulas::row(
        vec![
            within(Symbol::LeftBracket, Symbol::RightBracket),
            formulas::infix(Symbol::Plus, Origin::Frame),
            within(Symbol::Bar, Symbol::Bar),
            formulas::infix(Symbol::Plus, Origin::Frame),
            formulas::root(tall_fraction(TALL), Origin::Frame),
        ],
        Origin::Frame,
    ))
}

/// The scene of the golden `name`.
pub fn scene(name: &str) -> Checked<&'static Case> {
    SCENES
        .iter()
        .find(|case| case.name == name)
        .ok_or_else(|| format!("no scene has the golden {name}"))
}

/// The file of the golden `name` in `dir`.
pub fn file_in(dir: &str, name: &str) -> String {
    format!("{dir}/{name}.px")
}

/// The scene `case`, drawn by the first round of a new runtime with
/// `fonts`, as [`draw`] encodes it.
pub fn drawn(case: &Case, fonts: &mut FontSet) -> Checked<Vec<u8>> {
    let tokens = Tokens::for_appearance(case.appearance);
    let (width, height) = (case.width, case.height);
    let (_, output) = Ran::first_with_tokens((case.app)()?, width, height, tokens, fonts)?;
    draw(&output, width, height, tokens, fonts)
}

/// Compares the encoding `drawn` of a canvas `width` pixels wide with
/// `golden`, the golden `name`, byte for byte. A difference fails with the
/// first pixel that differs, its position and its bytes in both, or with
/// the lengths when one encoding is the start of the other.
pub fn compare(name: &str, width: u32, golden: &[u8], drawn: &[u8]) -> Checked {
    if golden == drawn {
        return Ok(());
    }
    let Some(at) = golden.iter().zip(drawn).position(|(a, b)| a != b) else {
        let (drawn, golden) = (drawn.len(), golden.len());
        return Err(format!(
            "{name}: {drawn} bytes drawn, but the golden has {golden}"
        ));
    };
    let Some(offset) = at.checked_sub(HEADER) else {
        return Err(format!(
            "{name}: byte {at} of the description differs from the golden's"
        ));
    };
    let stride = width as usize * 4;
    let (x, y) = ((offset % stride) / 4, offset / stride);
    let pixel = |bytes: &[u8]| {
        let start = HEADER + y * stride + x * 4;
        match bytes.get(start..start + 4) {
            Some(pixel) => format!("{pixel:02x?}"),
            None => "cut off".to_string(),
        }
    };
    let (new, old) = (pixel(drawn), pixel(golden));
    Err(format!(
        "{name}: pixel ({x}, {y}) is {new} drawn and {old} in the golden"
    ))
}

/// The golden `name` matches its file in the golden directory byte for
/// byte: the drawing of its scene. The goldens step of `cargo xtask check`
/// finds the goldens that the tests refer to by the calls of this function
/// with a string literal.
pub fn matches_golden(name: &str) -> Checked {
    matches_file_in(GOLDENS, name)
}

/// The golden `name`, its scene drawn alone through a new font set,
/// matches its file in `dir` byte for byte.
pub fn matches_file_in(dir: &str, name: &str) -> Checked {
    let case = scene(name)?;
    let drawn = drawn(case, &mut font_set()?)?;
    let path = file_in(dir, name);
    let golden = fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
    compare(name, case.width, &golden, &drawn)
}

/// Writes the golden of each scene into `dir`, each scene drawn through a
/// new font set.
pub fn write(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(failed)?;
    for case in &SCENES {
        let drawn = drawn(case, &mut font_set()?)?;
        fs::write(file_in(dir, case.name), drawn).map_err(failed)?;
    }
    Ok(())
}

/// The bytes of the encoded description of a buffer.
pub const HEADER: usize = 16;

/// The format code of `Rgba8Premul` in the encoding.
const RGBA8_PREMUL: u32 = 1;

/// The one frame of `output`, drawn as [`draw_commands`] draws its commands.
pub fn draw(
    output: &Output,
    width: u32,
    height: u32,
    tokens: Tokens,
    fonts: &mut FontSet,
) -> Checked<Vec<u8>> {
    let [(_, frame, _)] = output.frames.as_slice() else {
        return Err(format!(
            "the scene was not drawn as one frame: {:?}",
            output.record.lines()
        ));
    };
    draw_commands(frame.commands(), width, height, tokens, fonts)
}

/// The commands `commands` of a frame, drawn by vello_cpu from the coverage
/// masks of the glyph cache of `fonts` over a rectangle of the canvas of
/// `width` × `height` pixels in `ColorToken::Background` of `tokens`, into a
/// tightly packed `Rgba8Premul` canvas, encoded as the pixel goldens of
/// `kosmo-render` are: the description of the buffer in 16 bytes, its width,
/// height, stride and format code 1 as little-endian `u32`s, followed by the
/// bytes of the buffer.
pub fn draw_commands(
    commands: &[Command],
    width: u32,
    height: u32,
    tokens: Tokens,
    fonts: &mut FontSet,
) -> Checked<Vec<u8>> {
    let canvas = Rect::new(
        Point::default(),
        Size::new(in_units(width)?, in_units(height)?).ok_or("no canvas size")?,
    );
    let mut list = ListBuilder::new();
    list.push(Command::FillRect {
        rect: canvas,
        color: tokens.color(ColorToken::Background),
    })
    .map_err(failed)?;
    for command in commands {
        list.push(command.clone()).map_err(failed)?;
    }
    let list = list.finish().map_err(failed)?;
    let mut rasterizer = VelloRasterizer::new();
    fonts.prepare(&list, &mut rasterizer).map_err(failed)?;
    let desc =
        BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut target = RenderTarget::new(desc).ok_or("no canvas")?;
    let whole = target.whole();
    rasterizer
        .render(
            &list,
            &whole,
            fonts.glyphs(),
            &ImageStore::EMPTY,
            &mut target,
        )
        .map_err(failed)?;
    let desc = target.desc();
    let mut bytes = Vec::with_capacity(HEADER + target.bytes().len());
    for field in [desc.width(), desc.height(), desc.stride(), RGBA8_PREMUL] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    bytes.extend_from_slice(target.bytes());
    Ok(bytes)
}

/// `pixels` as an `Fx`.
fn in_units(pixels: u32) -> Checked<Fx> {
    i32::try_from(pixels)
        .ok()
        .and_then(Fx::from_pixels)
        .ok_or_else(|| format!("{pixels} pixels do not fit"))
}
