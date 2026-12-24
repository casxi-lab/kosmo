//! The characters that cannot be seen, and how they are shown.

use core::ops::RangeInclusive;

/// The characters of Unicode 16.0 with the general category `Cf`, `Zl` or
/// `Zp`: format characters, which have no glyph or change the order in which
/// text is shown, and the line and paragraph separators.
const INVISIBLE: [RangeInclusive<char>; 21] = [
    '\u{ad}'..='\u{ad}',
    '\u{600}'..='\u{605}',
    '\u{61c}'..='\u{61c}',
    '\u{6dd}'..='\u{6dd}',
    '\u{70f}'..='\u{70f}',
    '\u{890}'..='\u{891}',
    '\u{8e2}'..='\u{8e2}',
    '\u{180e}'..='\u{180e}',
    '\u{200b}'..='\u{200f}',
    '\u{2028}'..='\u{202e}',
    '\u{2060}'..='\u{2064}',
    '\u{2066}'..='\u{206f}',
    '\u{feff}'..='\u{feff}',
    '\u{fff9}'..='\u{fffb}',
    '\u{110bd}'..='\u{110bd}',
    '\u{110cd}'..='\u{110cd}',
    '\u{13430}'..='\u{1343f}',
    '\u{1bca0}'..='\u{1bca3}',
    '\u{1d173}'..='\u{1d17a}',
    '\u{e0001}'..='\u{e0001}',
    '\u{e0020}'..='\u{e007f}',
];

/// Whether `c` cannot be seen, or changes how the text around it is shown:
/// one of the 172 characters of Unicode 16.0 with the general category `Cf`,
/// `Zl` or `Zp`, such as a zero-width space or a right-to-left override.
///
/// Whoever draws a character of a formula or of a source line draws
/// [`visible_form`] in the place of such a character, which stays one item
/// of its block and is copied as it is. The control characters, of the
/// category `Cc`, are not among them.
pub fn is_invisible(c: char) -> bool {
    INVISIBLE.iter().any(|range| range.contains(&c))
}

/// The code point of `c` as text that can be seen, such as `\u{202e}`: in
/// lowercase hexadecimal digits without leading zeros, as the results of a
/// terminal write such a character.
///
/// ```
/// use kosmo_math_model::presentation::{is_invisible, visible_form};
///
/// assert!(is_invisible('\u{202e}'));
/// assert_eq!(visible_form('\u{202e}'), "\\u{202e}");
/// assert!(!is_invisible('x'));
/// ```
pub fn visible_form(c: char) -> String {
    format!("\\u{{{:x}}}", u32::from(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_has_172_characters_in_21_ranges() {
        let table = INVISIBLE.iter().cloned().flatten().count();
        assert_eq!((INVISIBLE.len(), table), (21, 172));
        // The ranges are in order and do not overlap.
        assert!(INVISIBLE.is_sorted_by(|one, two| one.end() < two.start()));
    }

    #[test]
    fn each_range_ends_where_the_table_says() {
        for range in &INVISIBLE {
            let (start, end) = (u32::from(*range.start()), u32::from(*range.end()));
            let found = |code: u32| char::from_u32(code).is_some_and(is_invisible);
            assert!(found(start) && found(end), "{range:?}");
            // The characters on each side can be seen.
            assert!(!found(start - 1) && !found(end + 1), "{range:?}");
        }
    }

    #[test]
    fn an_invisible_character_is_shown_by_its_code_point() {
        for (c, shown) in [
            ('\u{ad}', "\\u{ad}"),
            ('\u{200b}', "\\u{200b}"),
            ('\u{2029}', "\\u{2029}"),
            ('\u{e007f}', "\\u{e007f}"),
        ] {
            assert!(is_invisible(c));
            assert_eq!(visible_form(c), shown);
        }
        for c in ['x', ' ', '\t', '\u{a0}', '\u{25a1}', '\u{2065}'] {
            assert!(!is_invisible(c), "{c:?}");
        }
    }
}
