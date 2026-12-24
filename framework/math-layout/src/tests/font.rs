//! A math font that exists only here, whose values are easy to add up: at
//! the size 1000, in 1/64 pixel, a design unit is 1/64 pixel. The unit
//! tests and the goldens both include this file.

use kosmo_math_layout::{Corner, MathConstant, MathGlyph, MathMetrics};
use kosmo_types::{Fx, Point, Rect, Size};

/// The signs of the font, each with its advance width, the bottom and the
/// top of its ink. The glyph of a sign is its place here, from 1.
const SIGNS: [(char, [i32; 3]); 30] = [
    (' ', [250, 0, 0]),
    ('.', [240, 0, 100]),
    (',', [240, -150, 100]),
    ('+', [600, 0, 500]),
    ('−', [600, 220, 280]),
    ('±', [600, -20, 520]),
    ('⋅', [280, 200, 300]),
    ('×', [600, 30, 470]),
    ('∧', [560, 0, 540]),
    ('∨', [560, 0, 540]),
    ('¬', [560, 150, 400]),
    ('=', [600, 150, 350]),
    ('≠', [600, 60, 440]),
    ('<', [600, 20, 480]),
    ('≤', [600, -40, 480]),
    ('>', [600, 20, 480]),
    ('≥', [600, -40, 480]),
    ('≈', [600, 120, 380]),
    ('!', [280, 0, 700]),
    ('/', [400, -100, 750]),
    ('^', [500, 400, 700]),
    ('\\', [400, -100, 750]),
    ('(', [340, -150, 750]),
    (')', [340, -150, 750]),
    ('{', [340, -150, 750]),
    ('}', [340, -150, 750]),
    ('[', [340, -150, 750]),
    (']', [340, -150, 750]),
    ('|', [200, -300, 800]),
    // A glyph without an outline.
    ('☐', [300, 0, 0]),
];

/// The first glyphs of the digits, of the letters and of the letters in
/// math italic. Capital letters follow the small ones, and then π.
const DIGITS: u16 = 50;
const UPRIGHT: u16 = 100;
const ITALIC: u16 = 200;

/// The f in math italic, which has kerns, as the a has, the first letter.
const ITALIC_F: u16 = ITALIC + 5;

/// How far the glyphs of the next script level are.
const LEVEL: u16 = 1000;

/// The glyph of the font of the fallback, which has 2048 units in its em. It
/// leans and has a kern, though the glyphs of a fallback mostly do not.
const FALLBACK: MathGlyph = MathGlyph {
    font: 1,
    id: 7,
    missing: false,
};

/// The font, with the constants of [`constant`] but for one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Font {
    /// A constant with another value.
    pub changed: Option<(MathConstant, i32)>,
}

/// The constants of the font, no two of them equal.
pub const fn constant(constant: MathConstant) -> i32 {
    match constant {
        MathConstant::ScriptPercentScaleDown => 70,
        MathConstant::ScriptScriptPercentScaleDown => 55,
        MathConstant::AxisHeight => 250,
        MathConstant::SubscriptShiftDown => 150,
        MathConstant::SubscriptTopMax => 340,
        MathConstant::SubscriptBaselineDropMin => 160,
        MathConstant::SuperscriptShiftUp => 360,
        MathConstant::SuperscriptShiftUpCramped => 290,
        MathConstant::SuperscriptBottomMin => 110,
        MathConstant::SuperscriptBaselineDropMax => 230,
        MathConstant::SubSuperscriptGapMin => 190,
        MathConstant::SuperscriptBottomMaxWithSubscript => 345,
        MathConstant::SpaceAfterScript => 45,
        MathConstant::FractionNumeratorShiftUp => 400,
        MathConstant::FractionNumeratorDisplayStyleShiftUp => 680,
        MathConstant::FractionDenominatorShiftDown => 380,
        MathConstant::FractionDenominatorDisplayStyleShiftDown => 690,
        MathConstant::FractionNumeratorGapMin => 60,
        MathConstant::FractionNumDisplayStyleGapMin => 130,
        MathConstant::FractionRuleThickness => 50,
        MathConstant::FractionDenominatorGapMin => 75,
        MathConstant::FractionDenomDisplayStyleGapMin => 140,
    }
}

/// The advance width of a glyph of the math font, the bottom and the top of
/// its ink and its italic correction. The glyphs of the script levels are
/// 20 units wider and 10 higher for each level.
fn values(id: u16) -> [i32; 4] {
    let level = i32::from(id / LEVEL);
    let id = id % LEVEL;
    let [advance, bottom, top, italic] = match id {
        DIGITS..60 => [560, 0, 700, 0],
        UPRIGHT..ITALIC => letter(id - UPRIGHT, [520, 620, 560], [0, 0, 0]),
        ITALIC.. => letter(id - ITALIC, [540, 640, 580], [30, 40, 20]),
        _ => {
            let place = usize::from(id).checked_sub(1);
            match place.and_then(|place| SIGNS.get(place)) {
                Some((_, [advance, bottom, top])) => [*advance, *bottom, *top, 0],
                // The glyph 0, for a character that is missing.
                None => [500, 0, 700, 0],
            }
        }
    };
    [advance + 20 * level, bottom, top + 10 * level, italic]
}

/// The values of the letter `index`, with the advance widths and the italic
/// corrections of small letters, of capital letters and of π.
fn letter(index: u16, advances: [i32; 3], italics: [i32; 3]) -> [i32; 4] {
    let (class, bottom, top) = match index {
        // b, d, f, h, k and l.
        1 | 3 | 5 | 7 | 10 | 11 => (0, 0, 720),
        // g, p, q and y.
        6 | 15 | 16 | 24 => (0, -210, 500),
        0..26 => (0, 0, 500),
        26..52 => (1, 0, 700),
        _ => (2, 0, 480),
    };
    [advances[class], bottom, top, italics[class]]
}

/// The glyph of `c` at level 0.
fn id_of(c: char) -> Option<u16> {
    let from = |first: char, id: u16| {
        let offset = u16::try_from(u32::from(c) - u32::from(first)).ok()?;
        Some(id + offset)
    };
    match c {
        '0'..='9' => from('0', DIGITS),
        'a'..='z' => from('a', UPRIGHT),
        'A'..='Z' => from('A', UPRIGHT + 26),
        'π' => Some(UPRIGHT + 52),
        'ℎ' => Some(ITALIC + 7),
        // The place of the h is empty in every font.
        '\u{1d455}' => None,
        '\u{1d44e}'..='\u{1d467}' => from('\u{1d44e}', ITALIC),
        '\u{1d434}'..='\u{1d44d}' => from('\u{1d434}', ITALIC + 26),
        '\u{1d70b}' => Some(ITALIC + 52),
        _ => {
            let place = SIGNS.iter().position(|(sign, _)| *sign == c)?;
            u16::try_from(place + 1).ok()
        }
    }
}

/// `length` of `units` in an em at the size `size`, to the nearest unit.
fn scaled(length: i32, size: Fx, units: i64) -> i32 {
    let length = i64::from(length) * i64::from(size.units());
    ((2 * length + units).div_euclid(2 * units)) as i32
}

impl MathMetrics for Font {
    fn units_per_em(&self, font: u8) -> u16 {
        if font == 0 { 1000 } else { 2048 }
    }

    fn constant(&self, name: MathConstant) -> i32 {
        match self.changed {
            Some((changed, value)) if changed == name => value,
            _ => constant(name),
        }
    }

    fn glyph(&self, c: char, level: u8) -> MathGlyph {
        match id_of(c) {
            Some(id) => MathGlyph {
                font: 0,
                id: id + LEVEL * u16::from(level),
                missing: false,
            },
            None if c == 'é' => FALLBACK,
            None => MathGlyph {
                font: 0,
                id: 0,
                missing: true,
            },
        }
    }

    fn advance(&self, glyph: MathGlyph) -> i32 {
        if glyph == FALLBACK {
            return 1024;
        }
        values(glyph.id)[0]
    }

    fn italics_correction(&self, glyph: MathGlyph) -> i32 {
        if glyph == FALLBACK {
            return 256;
        }
        values(glyph.id)[3]
    }

    fn kern(&self, glyph: MathGlyph, corner: Corner, height: i32) -> i32 {
        if glyph == FALLBACK {
            return match corner {
                Corner::TopRight if height < 1024 => 128,
                Corner::TopRight => 512,
                _ => 0,
            };
        }
        match (glyph.id % LEVEL, corner) {
            (ITALIC_F, Corner::TopRight) if height < 300 => -80,
            (ITALIC_F, Corner::TopRight) if height < 600 => 20,
            (ITALIC_F, Corner::TopRight) => 90,
            (ITALIC_F, Corner::BottomRight) if height < -100 => -30,
            (ITALIC_F, Corner::BottomRight) => -70,
            (ITALIC, Corner::BottomLeft) if height < 0 => -40,
            (ITALIC, Corner::BottomLeft) => 10,
            (ITALIC, Corner::TopLeft) if height < 300 => 5,
            (ITALIC, Corner::TopLeft) => 25,
            _ => 0,
        }
    }

    fn ink(&mut self, glyph: MathGlyph, size: Fx) -> Rect {
        let (units, [advance, bottom, top, _]) = if glyph == FALLBACK {
            (2048, [1024, 0, 1536, 0])
        } else {
            (1000, values(glyph.id))
        };
        // The ink of every glyph starts 40 units after its origin and ends
        // 40 units before the next one.
        let [left, right, bottom, top] =
            [40, advance - 40, bottom, top].map(|length| scaled(length, size, units));
        let corner = Point::new(Fx::from_units(left), Fx::from_units(-top));
        let size = Size::new(Fx::from_units(right - left), Fx::from_units(top - bottom));
        Rect::new(corner, size.unwrap_or_default())
    }
}
