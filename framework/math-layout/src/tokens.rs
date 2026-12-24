//! Numbers, names, signs and text: glyphs one after the other.

use kosmo_math_model::presentation::{is_invisible, visible_form};

use crate::sizes::{bound, fx};
use crate::tree::{Drawn, Edge, Engine, Reach, Shape, TooLarge};

/// The letter `c` in math italic, in which a name of one letter is drawn.
/// Only the letters that kosmo reads as names have one here.
fn italic(c: char) -> char {
    let (first, start) = match c {
        // The block of the math alphabets leaves the place of the h empty;
        // the letter was there before as the Planck constant.
        'h' => return '\u{210e}',
        'a'..='z' => ('a', '\u{1d44e}'),
        'A'..='Z' => ('A', '\u{1d434}'),
        'π' => return '\u{1d70b}',
        _ => return c,
    };
    char::from_u32(u32::from(start) + u32::from(c) - u32::from(first)).unwrap_or(c)
}

impl Engine<'_> {
    /// A name: one letter in math italic, more of them upright.
    pub(crate) fn name(&mut self, index: usize, name: &str) -> Result<Shape, TooLarge> {
        let mut letters = name.chars();
        if let (Some(letter), None) = (letters.next(), letters.next()) {
            let mut buffer = [0; 4];
            return self.token(index, italic(letter).encode_utf8(&mut buffer));
        }
        Ok(Shape {
            name: !name.is_empty(),
            ..self.token(index, name)?
        })
    }

    /// Text that is no formula. Text of spaces alone is not drawn and has no
    /// width. A character that cannot be seen is drawn as its code point.
    pub(crate) fn text(&mut self, index: usize, text: &str) -> Result<Shape, TooLarge> {
        if text.chars().all(|c| c == ' ') {
            return self.token(index, "");
        }
        if !text.chars().any(is_invisible) {
            return self.token(index, text);
        }
        let mut shown = String::with_capacity(text.len());
        for c in text.chars() {
            if is_invisible(c) {
                shown.push_str(&visible_form(c));
            } else {
                shown.push(c);
            }
        }
        self.token(index, &shown)
    }

    /// The glyphs of `text` one after the other. A space keeps the width
    /// that the font gives it and is not drawn.
    pub(crate) fn token(&mut self, index: usize, text: &str) -> Result<Shape, TooLarge> {
        let (size, level) = (self.size(index), self.cells[index].style.level);
        let from = self.lists.lefts.len();
        let mut shape = Shape {
            blank: text.is_empty(),
            ..Shape::default()
        };
        for c in text.chars() {
            let glyph = self.glyph(c, level);
            self.lists.lefts.push(shape.width);
            if c != ' ' {
                let left = shape.width;
                self.draw(Drawn::Glyph {
                    glyph,
                    left,
                    rise: 0,
                })?;
                shape.reach = Reach::joined(shape.reach, self.reach(glyph, size));
            }
            let advance = self.metrics.advance(glyph).into();
            let advance = fx(advance, size, self.units(glyph.font)).max(0);
            shape.width = bound(shape.width + advance);
            let edge = Some(Edge {
                glyph,
                size,
                rise: 0,
            });
            shape.first = shape.first.or(edge);
            shape.last = edge;
        }
        if let Some(Edge { glyph, .. }) = shape.last {
            let italic = self.metrics.italics_correction(glyph).into();
            shape.italic = fx(italic, size, self.units(glyph.font));
        }
        shape.lefts = (from, self.lists.lefts.len());
        Ok(shape)
    }
}
