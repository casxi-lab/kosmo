use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use skrifa::raw::{FontData, ReadError};

use super::table::LIST;
use super::*;
use crate::fonts::tests::with_table;
use crate::fonts::{FontSetError, MATH_BYTES, MONO, MONO_BYTES, SANS_BYTES};

/// The characters of formulas, as the file describes them.
const CHARACTERS: &str = include_str!("../../tests/data/math-characters.tsv");

/// `values` as the 16-bit words of a table.
fn words(values: &[i32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| (*value as u16).to_be_bytes())
        .collect()
}

/// The table `tag` of the bundled math font.
fn table_of_the_font(tag: &[u8; 4]) -> Vec<u8> {
    let font = FontRef::new(MATH_BYTES).unwrap();
    font.table_data(Tag::new(tag)).unwrap().as_bytes().to_vec()
}

/// The 16-bit word of `table` at the byte `at`.
fn word(table: &[u8], at: usize) -> usize {
    u16::from_be_bytes([table[at], table[at + 1]]).into()
}

fn read(table: &[u8]) -> Result<MathTable, ReadError> {
    MathTable::read(FontData::new(table))
}

/// A `MATH` table with constants of 0, the glyph information `info` and the
/// variants `variants`. The longer of the two is the last one, so that a
/// list at its end can reach out of the table.
fn math(info: &[u8], variants: &[u8]) -> Vec<u8> {
    let constants = [0; 214];
    let first = 10 + constants.len();
    let (at_info, at_variants) = if info.len() > variants.len() {
        (first + variants.len(), first)
    } else {
        (first, first + info.len())
    };
    let mut table = words(&[1, 0, 10, at_info as i32, at_variants as i32]);
    table.extend(constants);
    if at_info < at_variants {
        table.extend([info, variants].concat());
    } else {
        table.extend([variants, info].concat());
    }
    table
}

/// Glyph information without a table, and variants without a glyph.
const NO_INFO: [i32; 4] = [0; 4];
const NO_VARIANTS: [i32; 5] = [0; 5];

/// The table of `math` with the glyph information `info`.
fn read_info(info: &[i32]) -> Result<MathTable, ReadError> {
    read(&math(&words(info), &words(&NO_VARIANTS)))
}

/// The table of `math` with the variants `variants`.
fn read_variants(variants: &[i32]) -> Result<MathTable, ReadError> {
    read(&math(&words(&NO_INFO), &words(variants)))
}

/// The kern table of two glyphs, `glyph` and the one after it: two heights
/// above on the right, none below on the right and one below on the left of
/// `glyph`, and nothing else.
fn kerns(glyph: i32) -> Vec<u8> {
    words(&[
        20,
        2, // the coverage and the count
        28,
        0,
        50,
        56, // the corners of the first glyph
        0,
        0,
        0,
        0, // and of the second one
        1,
        2,
        glyph,
        glyph + 1, // the coverage, at 20
        2,
        100,
        0,
        300,
        0,
        -10,
        0,
        20,
        0,
        30,
        0, // above on the right, at 28
        0,
        5,
        0, // below on the right, at 50
        1,
        -50,
        0,
        1,
        0,
        -2,
        0, // below on the left, at 56
    ])
}

/// The `MATH` table of the bundled math font with `kerns` at its end.
fn with_kerns(kerns: &[u8]) -> Vec<u8> {
    let mut table = table_of_the_font(b"MATH");
    let info = word(&table, 6);
    assert_eq!(word(&table, info + 6), 0, "the font has no kerns");
    let offset = (table.len() - info) as u16;
    table[info + 6..info + 8].copy_from_slice(&offset.to_be_bytes());
    table.extend(kerns);
    table
}

/// The font set with `math` as its math font.
fn set_of(math: &[u8]) -> Result<FontSet, FontSetError> {
    FontSet::new(SANS_BYTES, MONO_BYTES, math)
}

/// Checks that a math font with `data` as its table `tag`, or without one,
/// is refused.
fn refused(tag: &[u8; 4], data: Option<&[u8]>) {
    let set = set_of(&with_table(MATH_BYTES, tag, data));
    assert_eq!(set.err(), Some(FontSetError::NoMathTable(MATH)));
}

#[test]
fn a_cut_table_a_wrong_offset_and_another_version_are_refused() {
    let table = table_of_the_font(b"MATH");
    assert!(read(&table).is_ok());

    // The coverage of the constructions is the last list that is read. Cut
    // in its middle, every offset still leads into the table.
    let variants = word(&table, 8);
    let coverage = variants + word(&table, variants + 2);
    let glyphs = word(&table, coverage + 2);
    assert_eq!((word(&table, coverage), glyphs), (1, 40));
    let cut = &table[..coverage + 4 + glyphs];
    assert_eq!(read(cut).err(), Some(LIST));
    refused(b"MATH", Some(cut));

    let mut offset = table.clone();
    let info = word(&table, 6);
    let italics = info + word(&table, info);
    offset[italics..italics + 2].fill(0xff);
    assert_eq!(read(&offset).err(), Some(ReadError::OutOfBounds));
    refused(b"MATH", Some(&offset));

    for version in [[0, 1, 0, 1], [0, 2, 0, 0], [0, 0, 0, 0]] {
        let mut other = table.clone();
        other[..4].copy_from_slice(&version);
        assert!(read(&other).is_err(), "{version:?}");
        refused(b"MATH", Some(&other));
    }
}

#[test]
fn a_font_without_a_math_table_or_an_x_height_is_refused() {
    refused(b"MATH", None);
    // Version 1 of the table ends before `sxHeight`.
    let mut os2 = table_of_the_font(b"OS/2");
    os2[..2].copy_from_slice(&[0, 1]);
    refused(b"OS/2", Some(&os2[..86]));
    refused(b"OS/2", None);
    assert_eq!(
        alloc::format!("{}", FontSetError::NoMathTable(MATH)),
        "font 2 has no MATH table that can be read or no x-height"
    );
}

#[test]
fn a_table_cut_at_any_length_is_refused_or_read_whole() {
    let table = table_of_the_font(b"MATH");
    let whole = read(&table).unwrap();
    let mut complete = Vec::new();
    for length in 0..=table.len() {
        if let Ok(cut) = read(&table[..length]) {
            assert_eq!(cut, whole, "{length} bytes");
            complete.push(length);
        }
    }
    // What is not read is the coverage of the constructions to a width, at
    // the end.
    let coverage = word(&table, 8) + word(&table, word(&table, 8) + 4);
    assert_eq!(complete, (coverage..=table.len()).collect::<Vec<_>>());

    let table = with_kerns(&kerns(1226));
    assert!(read(&table).is_ok());
    for length in 0..table.len() {
        assert!(read(&table[..length]).is_err(), "{length} bytes");
    }
}

#[test]
fn a_list_that_is_not_what_its_table_states_is_an_error() {
    let empty = read(&math(&words(&NO_INFO), &words(&NO_VARIANTS))).unwrap();
    assert!(empty.italics.is_empty() && empty.kerns.is_empty() && empty.constructions.is_empty());

    // Each list below reaches out of the table by its last word, while its
    // coverage, which overlaps it, does not.
    let italics = [8, 0, 0, 0, 4, 3, 1, 3, 5, 6, 7, 0];
    let found = read_info(&italics).unwrap().italics;
    assert_eq!(found, BTreeMap::from([(5, 1), (6, 5), (7, 7)]));
    assert_eq!(read_info(&italics[..11]).err(), Some(LIST));
    assert_eq!(read_info(&[0, 0, 0, 8, 4, 1, 1, 1, 5]).err(), Some(LIST));
    assert_eq!(
        read_variants(&[0, 10, 0, 6, 0, 2, 1, 5, 10, 0]).err(),
        Some(LIST)
    );

    // The coverage has a glyph too few or too many, two in the wrong order,
    // a range with another index or a glyph beyond 16 bits.
    for coverage in [
        &[1, 1, 5][..],
        &[1, 3, 5, 6, 7],
        &[1, 2, 6, 5],
        &[2, 1, 5, 6, 1],
        &[3, 0, 0x200, 5, 0x100, 0x600],
    ] {
        let mut info = [8, 0, 0, 0, 12, 2, 10, 0, 20, 0].to_vec();
        info.extend(coverage);
        assert_eq!(read_info(&info).err(), Some(LIST), "{coverage:?}");
    }
    let info = [8, 0, 0, 0, 12, 2, 10, 0, 20, 0, 2, 1, 5, 6, 0];
    let found = read_info(&info).unwrap().italics;
    assert_eq!(found, BTreeMap::from([(5, 10), (6, 20)]));

    // A count without a coverage, and variants and parts that are cut.
    assert_eq!(read_variants(&[0, 0, 0, 1, 0, 12, 0, 0]).err(), Some(LIST));
    let variants = [
        20, 12, 0, 1, 0, 18, // one construction, at 18
        1, 1, 5, // the coverage, at 12
        8, 1, 5, 900, // a variant and the parts, 8 bytes on
        0, 0, 2, 6, 0, 150, 700, 0, 7, 150, 0, 600, 3,
    ];
    let found = read_variants(&variants).unwrap();
    assert_eq!(found.min_connector_overlap, 20);
    let part = |id, start, end, advance, extender| GlyphPart {
        glyph: FontGlyph::math(id),
        start,
        end,
        advance,
        extender,
    };
    assert_eq!(
        found.constructions,
        BTreeMap::from([(
            5,
            Construction {
                variants: [GlyphVariant {
                    glyph: FontGlyph::math(5),
                    advance: 900
                }]
                .to_vec(),
                parts: [part(6, 0, 150, 700, false), part(7, 150, 0, 600, true)].to_vec(),
            }
        )])
    );
    assert_eq!(
        read_variants(&variants[..variants.len() - 1]).err(),
        Some(LIST)
    );
    let alone = [20, 12, 0, 1, 0, 18, 1, 1, 5, 0, 2, 5, 900, 6];
    assert_eq!(read_variants(&alone).err(), Some(LIST));
}

#[test]
fn kerns_are_those_of_the_corner_and_the_height() {
    let table = with_kerns(&kerns(1226));
    let mut set = set_of(&with_table(MATH_BYTES, b"MATH", Some(&table))).unwrap();
    let math = set.math();
    let x = math.glyph('\u{1d465}', 0);
    assert_eq!(x, FontGlyph::math(1226));
    let next = FontGlyph::math(1227);
    for (glyph, corner, heights) in [
        (
            x,
            Corner::TopRight,
            &[
                (i32::MIN, -10),
                (99, -10),
                (100, 20),
                (299, 20),
                (300, 30),
                (i32::MAX, 30),
            ][..],
        ),
        (x, Corner::TopLeft, &[(0, 0)]),
        (x, Corner::BottomRight, &[(-1000, 5), (1000, 5)]),
        (x, Corner::BottomLeft, &[(-51, 1), (-50, -2), (0, -2)]),
        (next, Corner::TopRight, &[(0, 0)]),
        (FontGlyph::math(1228), Corner::TopRight, &[(0, 0)]),
        (FontGlyph { font: SANS, ..x }, Corner::TopRight, &[(0, 0)]),
    ] {
        for &(height, kern) in heights {
            assert_eq!(
                math.kern(glyph, corner, height),
                kern,
                "{glyph:?} {corner:?} {height}"
            );
        }
    }
    // The rest of the table is that of the font.
    let font = read(&table_of_the_font(b"MATH")).unwrap();
    assert_eq!(math.data.table.italics, font.italics);
    assert_eq!(math.data.table.constructions, font.constructions);
    // The font itself has no kerns.
    let mut set = set_of(MATH_BYTES).unwrap();
    for height in [-500, 0, 500] {
        assert_eq!(set.math().kern(x, Corner::TopRight, height), 0);
    }
}

/// The offsets of `parts`, which follow each other from the byte `first`,
/// and then the parts.
fn offsets(first: usize, parts: &[Vec<u8>]) -> (Vec<i32>, Vec<u8>) {
    let mut offsets = Vec::new();
    let mut bytes = Vec::new();
    for part in parts {
        offsets.push((first + bytes.len()) as i32);
        bytes.extend(part);
    }
    (offsets, bytes)
}

/// `head`, the number of `parts`, their offsets and the parts.
fn list_of(head: &[i32], parts: &[Vec<u8>]) -> Vec<u8> {
    let start = 2 * (head.len() + 1 + parts.len());
    let (offsets, bytes) = offsets(start, parts);
    let mut table = words(&[head, &[parts.len() as i32], &offsets].concat());
    table.extend(bytes);
    table
}

/// A `GSUB` table with `features`, each with the indices of its lookups, and
/// `lookups`, each with its type and its subtables.
fn gsub(features: &[(&[u8; 4], &[i32])], lookups: &[(i32, Vec<Vec<u8>>)]) -> Vec<u8> {
    let mut list = words(&[features.len() as i32]);
    let mut tables = Vec::new();
    for (tag, indices) in features {
        list.extend(*tag);
        let at = 2 + 6 * features.len() + tables.len();
        list.extend(words(&[at as i32]));
        tables.extend(words(&[&[0, indices.len() as i32], *indices].concat()));
    }
    list.extend(tables);
    let lookups: Vec<Vec<u8>> = lookups
        .iter()
        .map(|(kind, subtables)| list_of(&[*kind, 0], subtables))
        .collect();
    let lookups = list_of(&[], &lookups);
    let mut table = words(&[1, 0, 10, 12, 12 + list.len() as i32, 0]);
    table.extend(list);
    table.extend(lookups);
    table
}

/// The coverage of `glyphs`.
fn coverage(glyphs: &[i32]) -> Vec<i32> {
    [&[1, glyphs.len() as i32], glyphs].concat()
}

/// A single substitution of `glyphs` by the glyphs `delta` after them.
fn shifted(glyphs: &[i32], delta: i32) -> Vec<u8> {
    words(&[&[1, 6, delta], &coverage(glyphs)[..]].concat())
}

/// A single substitution of `glyphs` by the glyphs `by`.
fn replaced(glyphs: &[i32], by: &[i32]) -> Vec<u8> {
    let head = [2, 6 + 2 * by.len() as i32, by.len() as i32];
    words(&[&head, by, &coverage(glyphs)].concat())
}

/// A substitution of `glyphs` by one of the alternates `by`.
fn alternates(glyphs: &[i32], by: &[&[i32]]) -> Vec<u8> {
    let sets: Vec<Vec<u8>> = by
        .iter()
        .map(|set| words(&[&[set.len() as i32], *set].concat()))
        .collect();
    let start = 6 + 2 * sets.len();
    let (mut offsets, sets) = offsets(start, &sets);
    offsets.splice(0..0, [1, (start + sets.len()) as i32, by.len() as i32]);
    let mut table = words(&offsets);
    table.extend(sets);
    table.extend(words(&coverage(glyphs)));
    table
}

/// The subtable `table` of the type `kind` behind an extension.
fn extended(kind: i32, table: Vec<u8>) -> Vec<u8> {
    let mut extension = words(&[1, kind, 0, 8]);
    extension.extend(table);
    extension
}

/// The script glyphs of a font that has the `GSUB` table `gsub` alone.
fn scripts_of(gsub: &[u8]) -> Result<BTreeMap<u16, [u16; 2]>, ReadError> {
    let font = with_table(&[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], b"GSUB", Some(gsub));
    scripts::read(&FontRef::new(&font).unwrap())
}

#[test]
fn script_glyphs_are_those_of_the_feature_by_the_kind_of_its_lookups() {
    let ligature = words(&[1, 6, 0, 1, 1, 90]);
    let table = gsub(
        &[
            (b"dtls", &[0]),
            (b"ssty", &[5, 1]),
            (b"ssty", &[2, 3, 4, 6, 7]),
        ],
        &[
            // Not in the feature.
            (1, [shifted(&[10], 1)].to_vec()),
            // The first one that covers a glyph, in the order of the list
            // and then of the subtables, replaces it.
            (
                1,
                [shifted(&[20, 21], 100), shifted(&[21, 22], -2)].to_vec(),
            ),
            (1, [replaced(&[20, 30, 31], &[1, 230, 130])].to_vec()),
            (
                3,
                [alternates(
                    &[30, 40, 41, 42, 43],
                    &[&[1, 2], &[240, 340], &[241], &[], &[243, 343, 443]],
                )]
                .to_vec(),
            ),
            (4, [ligature].to_vec()),
            (
                7,
                [
                    extended(3, alternates(&[50], &[&[250, 350]])),
                    extended(3, alternates(&[51], &[&[251]])),
                ]
                .to_vec(),
            ),
            (7, [extended(1, replaced(&[52], &[252]))].to_vec()),
            // A glyph number wraps at 16 bits.
            (1, [shifted(&[60], -61)].to_vec()),
        ],
    );
    assert_eq!(
        scripts_of(&table).unwrap(),
        BTreeMap::from([
            (20, [120, 120]),
            (21, [121, 121]),
            (22, [20, 20]),
            (30, [230, 230]),
            (31, [130, 130]),
            (40, [240, 340]),
            (41, [241, 241]),
            (43, [243, 343]),
            (50, [250, 350]),
            (51, [251, 251]),
            (52, [252, 252]),
            (60, [65535, 65535]),
        ])
    );
    let other = gsub(&[(b"dtls", &[0])], &[(1, [shifted(&[10], 1)].to_vec())]);
    assert_eq!(scripts_of(&other), Ok(BTreeMap::new()));
    // A table cut at any length gives none, or some of them.
    let whole = scripts_of(&table).unwrap();
    for length in 0..table.len() {
        let cut = scripts_of(&table[..length]).unwrap_or_default();
        assert!(
            cut.iter().all(|(glyph, by)| whole.get(glyph) == Some(by)),
            "{length} bytes"
        );
    }
}

#[test]
fn a_script_level_gives_the_glyph_of_the_feature() {
    let glyphs: Vec<i32> = FontRef::new(MATH_BYTES)
        .map(|font| {
            "abc"
                .chars()
                .map(|c| font.charmap().map(c).unwrap().to_u32() as i32)
                .collect()
        })
        .unwrap();
    let table = gsub(
        &[(b"ssty", &[0])],
        &[(3, [alternates(&glyphs[..2], &[&[7, 8], &[9]])].to_vec())],
    );
    let id = |glyph: usize| glyphs[glyph] as u16;
    let mut set = set_of(&with_table(MATH_BYTES, b"GSUB", Some(&table))).unwrap();
    for (c, levels) in [
        ('a', [id(0), 7, 8, 8]),
        ('b', [id(1), 9, 9, 9]),
        ('c', [id(2); 4]),
    ] {
        for (level, glyph) in [0, 1, 2, 255].into_iter().zip(levels) {
            let found = set.math().glyph(c, level);
            assert_eq!(found, FontGlyph::math(glyph), "{c} {level}");
        }
    }
    // Without the table, or with one that cannot be read, every level has
    // the glyph of level 0.
    for gsub in [None, Some(&table[..20])] {
        let mut set = set_of(&with_table(MATH_BYTES, b"GSUB", gsub)).unwrap();
        for level in 0..=2 {
            assert_eq!(set.math().glyph('a', level), FontGlyph::math(id(0)));
        }
    }
}

#[test]
fn the_glyphs_and_their_advances_are_those_of_the_character_maps() {
    let set = set_of(MATH_BYTES).unwrap();
    for (bytes, face, least) in [
        (MATH_BYTES, &set.math_data.math, 1200),
        (SANS_BYTES, &set.math_data.sans, 1500),
    ] {
        let font = FontRef::new(bytes).unwrap();
        let charmap = font.charmap();
        let mut glyphs = BTreeMap::new();
        for c in '\0'..=char::MAX {
            if let Some(glyph) = charmap.map(c).filter(|glyph| glyph.to_u32() != 0) {
                glyphs.insert(u32::from(c), glyph.to_u32() as u16);
            }
        }
        assert!(glyphs.len() >= least, "{} characters", glyphs.len());
        assert_eq!(face.glyphs, glyphs);
        let hmtx = font.hmtx().unwrap();
        let count = font.maxp().unwrap().num_glyphs();
        assert_eq!(face.advances.len(), usize::from(count));
        for (glyph, advance) in (0..count).zip(&face.advances) {
            assert_eq!(hmtx.advance(glyph.into()), Some(*advance), "{glyph}");
        }
        assert_eq!(face.units_per_em, 1000);
    }
}

#[test]
fn a_character_mapped_to_glyph_0_is_not_in_the_font() {
    // Format 12 with a group for each character: a has glyph 0, b glyph 7.
    let mut cmap = words(&[0, 1, 3, 10, 0, 12, 12, 0, 0, 40, 0, 0, 0, 2]);
    cmap.extend(words(&[0, 0x61, 0, 0x61, 0, 0, 0, 0x62, 0, 0x62, 0, 7]));
    let mut set = set_of(&with_table(MATH_BYTES, b"cmap", Some(&cmap))).unwrap();
    let math = set.math();
    assert_eq!(math.glyph('b', 0), FontGlyph::math(7));
    let sans = FontRef::new(SANS_BYTES)
        .unwrap()
        .charmap()
        .map('a')
        .unwrap();
    let fallback = FontGlyph {
        font: SANS,
        ..FontGlyph::math(sans.to_u32() as u16)
    };
    assert_eq!(math.glyph('a', 0), fallback);
    assert!(math.glyph('\u{1d465}', 0).missing);
}

#[test]
fn the_order_of_registration_changes_no_glyph() {
    let characters: Vec<char> = CHARACTERS
        .lines()
        .skip(1)
        .map(|line| u32::from_str_radix(&line[2..line.find('\t').unwrap()], 16).unwrap())
        .map(|code| char::from_u32(code).unwrap())
        .chain(['\u{1d465}', '\u{108}', '\u{4e2d}'])
        .collect();
    assert_eq!(characters.len(), 165);
    let glyphs = |set: &mut FontSet| -> Vec<FontGlyph> {
        let math = set.math();
        characters.iter().map(|c| math.glyph(*c, 0)).collect()
    };
    let expected = glyphs(&mut set_of(MATH_BYTES).unwrap());
    let fonts = [(SANS, SANS_BYTES), (MONO, MONO_BYTES), (MATH, MATH_BYTES)];
    let mut orders = BTreeSet::new();
    for first in 0..3 {
        for second in (0..3).filter(|second| *second != first) {
            let order = [first, second, 3 - first - second];
            orders.insert(order);
            let mut set = FontSet::registered(order.map(|index| fonts[index])).unwrap();
            assert_eq!(glyphs(&mut set), expected, "{order:?}");
        }
    }
    assert_eq!(orders.len(), 6);
}
