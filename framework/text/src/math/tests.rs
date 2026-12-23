use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use skrifa::raw::{FontData, ReadError};

use super::table::{ENTRIES, LIST, MAX_ENTRIES};
use super::*;
use crate::fonts::tests::with_table;
use crate::fonts::{FontSetError, MATH_BYTES, MONO, MONO_BYTES, SANS_BYTES};

/// The table that another program exported from the bundled math font.
const EXPORTED: &str = include_str!("../../tests/data/fira-math.tsv");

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

/// The table `table` of a font with `glyphs` glyphs.
fn read_of(table: &[u8], glyphs: u16) -> Result<MathTable, ReadError> {
    MathTable::read(FontData::new(table), glyphs)
}

fn read(table: &[u8]) -> Result<MathTable, ReadError> {
    read_of(table, u16::MAX)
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
    // A font without a letter x states a height of 0.
    for height in [[0, 0], [0xff, 0xff]] {
        let mut os2 = table_of_the_font(b"OS/2");
        os2[86..88].copy_from_slice(&height);
        refused(b"OS/2", Some(&os2));
    }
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
    // a range with another index or the format for glyphs of 24 bits.
    for coverage in [
        &[1, 1, 5][..],
        &[1, 3, 5, 6, 7],
        &[1, 2, 6, 5],
        &[2, 1, 5, 6, 1],
        &[3, 0, 0x200, 5, 0, 0x600],
    ] {
        let mut info = [8, 0, 0, 0, 12, 2, 10, 0, 20, 0].to_vec();
        info.extend(coverage);
        assert_eq!(read_info(&info).err(), Some(LIST), "{coverage:?}");
    }
    let info = [8, 0, 0, 0, 12, 2, 10, 0, 20, 0, 2, 1, 5, 6, 0];
    let found = read_info(&info).unwrap().italics;
    assert_eq!(found, BTreeMap::from([(5, 10), (6, 20)]));

    // No corrections, but a coverage of either format that is cut.
    assert!(read_info(&[8, 0, 0, 0, 4, 0, 1, 0]).is_ok());
    for format in [1, 2] {
        let cut = [8, 0, 0, 0, 4, 0, format, 5];
        assert_eq!(read_info(&cut).err(), Some(LIST), "{format}");
    }

    // The heights of a kern descend.
    let kern = |first, second| {
        let corners = [0, 0, 0, 8, 12, 1, 18, 0, 0, 0, 1, 1, 5];
        let kern = [2, first, 0, second, 0, -10, 0, 20, 0, 30, 0];
        read_info(&[&corners[..], &kern].concat())
    };
    assert!(kern(100, 300).is_ok() && kern(300, 300).is_ok());
    assert_eq!(kern(300, 100).err(), Some(LIST));

    // A count without a coverage, and variants and parts that are cut.
    assert_eq!(read_variants(&[0, 0, 0, 1, 0, 12, 0, 0]).err(), Some(LIST));
    // Every length has a value beyond 15 bits, as none has a sign.
    let variants = [
        40_020, 12, 0, 1, 0, 18, // one construction, at 18
        1, 1, 5, // the coverage, at 12
        8, 1, 5, 40_900, // a variant and the parts, 8 bytes on
        0, 0, 2, 6, 0, 40_150, 40_700, 0, 7, 40_250, 0, 600, 3,
    ];
    let found = read_variants(&variants).unwrap();
    assert_eq!(found.min_connector_overlap, 40_020);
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
                    advance: 40_900
                }]
                .to_vec(),
                parts: [
                    part(6, 0, 40_150, 40_700, false),
                    part(7, 40_250, 0, 600, true)
                ]
                .to_vec(),
            }
        )])
    );
    assert_eq!(
        read_variants(&variants[..variants.len() - 1]).err(),
        Some(LIST)
    );
    let alone = [20, 12, 0, 1, 0, 18, 1, 1, 5, 0, 2, 5, 900, 6];
    assert_eq!(read_variants(&alone).err(), Some(LIST));

    // Offsets out of the table to what a font may leave out.
    let out = Some(ReadError::OutOfBounds);
    assert_eq!(read_info(&[60_000, 0, 0, 0]).err(), out);
    let parts = [20, 12, 0, 1, 0, 18, 1, 1, 5, 60_000, 1, 5, 900];
    assert_eq!(read_variants(&parts).err(), out);
    let construction = [20, 12, 0, 1, 0, 60_000, 1, 1, 5];
    assert_eq!(read_variants(&construction).err(), out);

    // Variants and parts are glyphs of the font: here the greatest variant
    // is glyph 5 and the greatest part glyph 7.
    let table = math(&words(&NO_INFO), &words(&variants));
    assert!(read_of(&table, 8).is_ok());
    assert_eq!(read_of(&table, 7).err(), Some(LIST));
    let variant = [20, 12, 0, 1, 0, 18, 1, 1, 5, 0, 1, 5, 900];
    let table = math(&words(&NO_INFO), &words(&variant));
    assert!(read_of(&table, 6).is_ok());
    assert_eq!(read_of(&table, 5).err(), Some(LIST));
}

#[test]
fn a_list_that_glyphs_share_counts_for_each_of_them() {
    // A construction with `count` variants, which `glyphs` glyphs share: the
    // offsets, a range of glyphs, the glyphs and their variants count.
    let constructions = |glyphs: usize, count: usize| {
        let (coverage, shared) = (10 + 2 * glyphs, 20 + 2 * glyphs);
        let mut variants = [0, coverage, 0, glyphs, 0].to_vec();
        variants.extend(core::iter::repeat_n(shared, glyphs));
        variants.extend([2, 1, 0, glyphs - 1, 0]);
        variants.extend([0, count]);
        variants.extend(core::iter::repeat_n([7, 900], count).flatten());
        let variants = variants.into_iter().map(|word| word as i32);
        variants.collect::<Vec<i32>>()
    };
    assert_eq!(1387 + 1 + 1387 + 1387 * 187, MAX_ENTRIES);
    let most = constructions(1387, 187);
    let table = read_variants(&most).unwrap();
    assert_eq!(table.constructions.len(), 1387);
    assert!(
        table
            .constructions
            .values()
            .all(|c| c.variants.len() == 187)
    );
    let more = constructions(1387, 188);
    assert_eq!(read_variants(&more).err(), Some(ENTRIES));
    // The lists of a table count together: here an italic correction or the
    // kerns of two glyphs more.
    let italics = words(&[8, 0, 0, 0, 8, 1, 10, 0, 1, 1, 5]);
    let kerns = [words(&[0, 0, 0, 8]), kerns(5)].concat();
    for info in [italics, kerns] {
        assert!(read(&math(&info, &words(&NO_VARIANTS))).is_ok());
        assert_eq!(read(&math(&info, &words(&most))).err(), Some(ENTRIES));
    }

    // A kern with 100 heights, which the four corners of 1,000 glyphs share.
    let (coverage, shared) = (4 + 8 * 1000, 14 + 8 * 1000);
    let mut info = [0, 0, 0, 8, coverage, 1000].to_vec();
    info.extend([shared; 4000]);
    info.extend([2, 1, 0, 999, 0]);
    info.push(100);
    info.extend((0..201).flat_map(|value| [value, 0]));
    assert_eq!(read_info(&info).err(), Some(ENTRIES));
}

#[test]
fn every_constant_is_read_from_its_place() {
    // Four whole words, 51 values with an offset each and another word, all
    // different, the two least heights without a sign.
    let value = |index: usize| match index {
        0 | 1 | 55 => 100 + index as i32,
        2 | 3 => 40_000 + index as i32,
        _ => -(index as i32),
    };
    let mut constants = words(&[0, 1, 2, 3].map(value));
    for index in 4..55 {
        constants.extend(words(&[value(index), 0]));
    }
    constants.extend(words(&[value(55)]));
    let mut table = math(&words(&NO_INFO), &words(&NO_VARIANTS));
    table[10..10 + constants.len()].copy_from_slice(&constants);
    assert_eq!(word(&table, 6), 10 + constants.len());

    // The names are those of the exported table, in its order.
    let snake = |name: &str| {
        let mut snake = alloc::string::String::new();
        for c in name.chars() {
            if c.is_uppercase() && !snake.is_empty() {
                snake.push('_');
            }
            snake.push(c.to_ascii_lowercase());
        }
        snake
    };
    let fields: Vec<_> = EXPORTED
        .lines()
        .filter_map(|line| line.strip_prefix("constant\t")?.split('\t').next())
        .enumerate()
        .map(|(index, name)| alloc::format!("{}: {}", snake(name), value(index)))
        .collect();
    assert_eq!(fields.len(), 56);
    let expected = alloc::format!("MathConstants {{ {} }}", fields.join(", "));
    let found = read(&table).unwrap().constants;
    assert_eq!(alloc::format!("{found:?}"), expected);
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
    let lookups: Vec<Vec<u8>> = lookups
        .iter()
        .map(|(kind, subtables)| list_of(&[*kind, 0], subtables))
        .collect();
    gsub_of(features, &list_of(&[], &lookups))
}

/// A `GSUB` table with `features` and the list `lookups` of lookups.
fn gsub_of(features: &[(&[u8; 4], &[i32])], lookups: &[u8]) -> Vec<u8> {
    let mut list = words(&[features.len() as i32]);
    let mut tables = Vec::new();
    for (tag, indices) in features {
        list.extend(*tag);
        let at = 2 + 6 * features.len() + tables.len();
        list.extend(words(&[at as i32]));
        tables.extend(words(&[&[0, indices.len() as i32], *indices].concat()));
    }
    list.extend(tables);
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

/// The script glyphs of a font with `glyphs` glyphs that has the `GSUB`
/// table `gsub` alone.
fn scripts_in(gsub: &[u8], glyphs: u16) -> Result<BTreeMap<u16, [u16; 2]>, ReadError> {
    let font = with_table(&[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], b"GSUB", Some(gsub));
    scripts::read(&FontRef::new(&font).unwrap(), glyphs)
}

fn scripts_of(gsub: &[u8]) -> Result<BTreeMap<u16, [u16; 2]>, ReadError> {
    scripts_in(gsub, u16::MAX)
}

#[test]
fn script_glyphs_are_those_of_the_feature_by_the_kind_of_its_lookups() {
    let ligature = words(&[1, 6, 0, 1, 1, 90]);
    // The formats of fonts with more glyphs: a single substitution of glyph
    // 70 by the next one and one of glyph 71 by one alternate.
    let wide = [
        words(&[3, 0, 10, 0, 0x100, 1, 1, 70]),
        words(&[2, 0, 12, 0, 0x100, 18, 1, 1, 71, 1, 72, 0]),
    ];
    let table = gsub(
        &[
            (b"dtls", &[0]),
            (b"ssty", &[5, 1]),
            (b"ssty", &[2, 3, 4, 6, 7, 8, 9]),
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
                    extended(3, alternates(&[20, 50], &[&[420], &[250, 350]])),
                    extended(3, alternates(&[51], &[&[251]])),
                ]
                .to_vec(),
            ),
            (7, [extended(1, replaced(&[52], &[252]))].to_vec()),
            (1, wide[..1].to_vec()),
            (3, wide[1..].to_vec()),
            // A glyph number wraps at 16 bits.
            (1, [shifted(&[65_000], 1000)].to_vec()),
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
            (65_000, [464, 464]),
        ])
    );
    let other = gsub(&[(b"dtls", &[0])], &[(1, [shifted(&[10], 1)].to_vec())]);
    assert_eq!(scripts_of(&other), Ok(BTreeMap::new()));
    // The feature is read whole or not at all.
    for length in 0..table.len() {
        assert!(scripts_of(&table[..length]).is_err(), "{length} bytes");
    }
}

#[test]
fn script_glyphs_are_glyphs_of_the_font_within_the_limit() {
    // The greatest glyph is number 15.
    for (kind, table) in [
        (1, shifted(&[5], 10)),
        (1, replaced(&[5], &[15])),
        (3, alternates(&[5], &[&[15, 6]])),
        (3, alternates(&[5], &[&[6, 15]])),
        (7, extended(1, shifted(&[5], 10))),
        (7, extended(3, alternates(&[5], &[&[15]]))),
    ] {
        let table = gsub(&[(b"ssty", &[0])], &[(kind, [table].to_vec())]);
        assert_eq!(scripts_in(&table, 16).unwrap().len(), 1);
        assert_eq!(scripts_in(&table, 15), Err(LIST));
        for length in 0..table.len() {
            assert!(scripts_of(&table[..length]).is_err(), "{length} bytes");
        }
    }

    // 40 lookups at one place, each with 40 subtables at one place, which
    // covers a range of 200 glyphs.
    let (list, lookup) = (2 + 2 * 40, 6 + 2 * 40);
    let mut lookups = [40].to_vec();
    lookups.extend([list; 40]);
    lookups.extend([1, 0, 40]);
    lookups.extend([lookup; 40]);
    lookups.extend([1, 6, 1000, 2, 1, 0, 199, 0]);
    let indices: Vec<i32> = (0..40).collect();
    let shared = gsub_of(&[(b"ssty", &indices)], &words(&lookups));
    assert_eq!(scripts_of(&shared), Err(ENTRIES));
    let one = gsub_of(&[(b"ssty", &[0])], &words(&lookups));
    assert_eq!(scripts_of(&one).unwrap().len(), 200);
}

#[test]
fn a_list_of_the_feature_with_fewer_entries_than_its_count_is_an_error() {
    // The last word of each list is not there, while its coverage is whole:
    // it overlaps the list of a single substitution and that of the sets of
    // an alternate one, and lies before the alternates of a set.
    for (kind, table) in [
        (1, words(&[2, 6, 6, 2, 1, 5, 10, 0])),
        (3, words(&[1, 6, 6, 2, 1, 5, 10, 0])),
        (3, words(&[1, 8, 1, 14, 1, 1, 5, 2, 7])),
    ] {
        let table = gsub(&[(b"ssty", &[0])], &[(kind, [table].to_vec())]);
        assert_eq!(scripts_of(&table), Err(LIST));
    }
    // An extension with no subtable gives nothing, but one with a subtable
    // out of the table is no such extension.
    let kept = || (1, [shifted(&[20], 100)].to_vec());
    let table = gsub(&[(b"ssty", &[0, 1])], &[kept(), (7, Vec::new())]);
    assert_eq!(scripts_of(&table).unwrap().len(), 1);
    let list = [list_of(&[1, 0], &kept().1), words(&[7, 0, 1, 0xffff])];
    let table = gsub_of(&[(b"ssty", &[0, 1])], &list_of(&[], &list));
    let out = Err(ReadError::OutOfBounds);
    assert_eq!(scripts_of(&table), out);
    // Subtables of an extension of two types, and one of another format.
    let mixed = |other: Vec<u8>| {
        let tables = [extended(1, shifted(&[20], 100)), other].to_vec();
        scripts_of(&gsub(&[(b"ssty", &[0])], &[(7, tables)]))
    };
    let same = extended(1, shifted(&[50], 1));
    assert_eq!(mixed(same.clone()).unwrap().len(), 2);
    let alternate = extended(3, alternates(&[50], &[&[250, 350]]));
    assert_eq!(mixed(alternate), Err(LIST));
    assert_eq!(mixed([&words(&[2]), &same[2..]].concat()), Err(LIST));
    // The offset of a set of alternates.
    let sets = words(&[1, 10, 2, 18, 60_000, 1, 2, 5, 6, 1, 15]);
    let table = gsub(&[(b"ssty", &[0])], &[(3, [sets].to_vec())]);
    assert_eq!(scripts_of(&table), out);
    // The numbers of features and of the lookups of the first one.
    let table = gsub(&[(b"ssty", &[0])], &[(1, [shifted(&[5], 1)].to_vec())]);
    assert_eq!(scripts_of(&table).unwrap().len(), 1);
    for at in [12, 22] {
        assert_eq!(word(&table, at), 1);
        let mut more = table.clone();
        more[at..at + 2].fill(0xff);
        assert_eq!(scripts_of(&more), Err(LIST), "{at}");
    }
    // The offset of the feature, after its tag, and the versions 0.0 and 2.0.
    assert_eq!(table[14..18], *b"ssty");
    let mut other = table.clone();
    other[18..20].fill(0xff);
    assert_eq!(scripts_of(&other), out);
    for major in [0, 2] {
        let mut other = table.clone();
        other[1] = major;
        assert!(scripts_of(&other).is_err(), "{major}");
    }
}

#[test]
fn the_tables_of_a_font_set_name_glyphs_of_their_font() {
    let a = set_of(MATH_BYTES).unwrap().math().glyph('a', 0);
    // The font has the glyphs 0 to 2,093.
    for (glyph, has) in [(2093, true), (2094, false)] {
        let variant = [20, 12, 0, 1, 0, 18, 1, 1, 5, 0, 1, glyph, 900];
        let table = math(&words(&NO_INFO), &words(&variant));
        let set = set_of(&with_table(MATH_BYTES, b"MATH", Some(&table)));
        let refused = (!has).then_some(FontSetError::NoMathTable(MATH));
        assert_eq!(set.err(), refused, "{glyph}");

        let by = [replaced(&[a.id.get() as i32], &[glyph])].to_vec();
        let table = gsub(&[(b"ssty", &[0])], &[(1, by)]);
        let mut set = set_of(&with_table(MATH_BYTES, b"GSUB", Some(&table))).unwrap();
        let script = if has { FontGlyph::math(2093) } else { a };
        assert_eq!(set.math().glyph('a', 1), script, "{glyph}");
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
fn a_character_map_that_is_cut_is_refused() {
    // The formats and the place of the low word of their length.
    const LENGTHS: [(usize, usize); 9] = [
        (0, 2),
        (2, 2),
        (4, 2),
        (6, 2),
        (8, 6),
        (10, 6),
        (12, 6),
        (13, 6),
        (14, 4),
    ];
    for bytes in [SANS_BYTES, MONO_BYTES, MATH_BYTES] {
        let font = FontRef::new(bytes).unwrap();
        let cmap = font.table_data(Tag::new(b"cmap")).unwrap().as_bytes();
        // A smaller font, without tables that no face is read from.
        let font = [b"CFF ", b"glyf", b"GPOS", b"GSUB", b"MATH"]
            .iter()
            .fold(bytes.to_vec(), |font, tag| with_table(&font, tag, None));
        let characters = |cmap: &[u8]| {
            let font = with_table(&font, b"cmap", Some(cmap));
            Face::read(&FontRef::new(&font).unwrap()).map(|face| face.glyphs)
        };
        let whole = characters(cmap);
        assert!(whole.is_some());
        for length in 0..cmap.len() {
            assert_eq!(characters(&cmap[..length]), None, "{length} bytes");
        }

        // A map may state a length up to the end of the table and no more:
        // each map of the font and, in place of the last one, which is for
        // old systems, an empty one of each format.
        let maps: BTreeSet<usize> = (0..word(cmap, 2))
            .map(|record| word(cmap, 4 + 8 * record + 6))
            .collect();
        let last = *maps.last().unwrap();
        let mut tables = Vec::new();
        for map in maps {
            tables.push((map, word(cmap, map), cmap.to_vec()));
        }
        for (format, _) in LENGTHS {
            let mut table = cmap.to_vec();
            table[last..last + 16].fill(0);
            table[last + 1] = format as u8;
            tables.push((last, format, table));
        }
        for (map, format, mut table) in tables {
            let (_, place) = LENGTHS.into_iter().find(|(of, _)| *of == format).unwrap();
            let rest = table.len() - map;
            for (length, expected) in [(rest, &whole), (rest + 1, &None)] {
                let length = (length as u16).to_be_bytes();
                table[map + place..map + place + 2].copy_from_slice(&length);
                assert_eq!(&characters(&table), expected, "format {format} at {map}");
            }
            // A length of 65,536 bytes, whose low word is 0.
            if format >= 8 {
                table[map + place - 2..map + place + 2].copy_from_slice(&[0, 1, 0, 0]);
                assert_eq!(characters(&table), None, "format {format} at {map}");
            }
        }

        // The offset of the last map, which the records of a table name, out
        // of the table and 0, which is none.
        let record = 4 + 8 * (word(cmap, 2) - 1);
        for byte in [0xff, 0] {
            let mut table = cmap.to_vec();
            table[record + 6..record + 8].fill(byte);
            assert_eq!(characters(&table), None);
        }
    }

    // A `DMAP` table of format 12 with one character.
    let map = [
        0, 1, 3, 10, 0, 12, 12, 0, 0, 28, 0, 0, 0, 1, 0, 0x4e2d, 0, 0x4e2d, 0, 7,
    ];
    let map = words(&map);
    let set = |map: &[u8]| set_of(&with_table(MATH_BYTES, b"DMAP", Some(map)));
    let glyph = set(&map).unwrap().math().glyph('\u{4e2d}', 0);
    assert_eq!(glyph, FontGlyph::math(7));
    let refused = Some(FontSetError::UnsupportedOutlines(MATH));
    for length in 0..map.len() {
        assert_eq!(set(&map[..length]).err(), refused, "{length} bytes");
    }
    // The whole table in a file that ends one byte before its end.
    let mut font = with_table(MATH_BYTES, b"DMAP", Some(&map));
    let start = (font.len() - map.len() + 1) as u32;
    let mut records = font[12..].chunks_mut(16);
    let record = records.find(|record| record[..4] == *b"DMAP").unwrap();
    record[8..12].copy_from_slice(&start.to_be_bytes());
    assert_eq!(set_of(&font).err(), refused);
}

#[test]
fn a_character_mapped_to_glyph_0_or_beyond_the_glyphs_is_not_in_the_font() {
    // The font has the glyphs 0 to 2,093.
    let map = [('a', 0), ('b', 7), ('c', 2093), ('d', 2094)];
    // Format 12 with a group for each character.
    let mut groups = words(&[0, 1, 3, 10, 0, 12, 12, 0, 0, 64, 0, 0, 0, 4]);
    // Format 4 with a segment for each character and the last one, for no
    // character: the ends, a word of 0, the starts, the differences between
    // glyph and character, and no offsets.
    let mut segments = words(&[0, 1, 3, 1, 0, 12, 4, 56, 0, 10, 8, 2, 2]);
    let codes = map.map(|(c, _)| c as i32);
    for (c, glyph) in map {
        groups.extend(words(&[0, c as i32, 0, c as i32, 0, glyph]));
    }
    segments.extend(words(&codes));
    segments.extend(words(&[0xffff, 0]));
    segments.extend(words(&codes));
    segments.extend(words(&[0xffff]));
    segments.extend(words(&map.map(|(c, glyph)| glyph - c as i32)));
    segments.extend(words(&[1, 0, 0, 0, 0, 0]));
    let sans = FontRef::new(SANS_BYTES).unwrap().charmap();
    for cmap in [groups, segments] {
        let mut set = set_of(&with_table(MATH_BYTES, b"cmap", Some(&cmap))).unwrap();
        let math = set.math();
        assert_eq!(math.glyph('b', 0), FontGlyph::math(7));
        assert_eq!(math.glyph('c', 0), FontGlyph::math(2093));
        for c in ['a', 'd'] {
            let id = sans.map(c).unwrap().to_u32() as u16;
            let fallback = FontGlyph {
                font: SANS,
                ..FontGlyph::math(id)
            };
            assert_eq!(math.glyph(c, 0), fallback, "{c}");
        }
        assert!(math.glyph('\u{1d465}', 0).missing);
    }
}

#[test]
fn the_values_of_a_glyph_are_those_of_its_font() {
    let mut head = table_of_the_font(b"head");
    head[18..20].copy_from_slice(&2000_u16.to_be_bytes());
    let mut set = set_of(&with_table(MATH_BYTES, b"head", Some(&head))).unwrap();
    let math = set.math();
    assert_eq!(
        [MATH, SANS].map(|font| math.units_per_em(font)),
        [2000, 1000]
    );
    // Every font but Fira Sans counts as the math font.
    let x = math.glyph('\u{1d465}', 0);
    let values = |glyph| (math.advance(glyph), math.italics_correction(glyph));
    assert_eq!(math.units_per_em(MONO), 2000);
    assert_eq!(values(FontGlyph { font: MONO, ..x }), values(x));
    let sans = values(FontGlyph { font: SANS, ..x });
    assert!(sans.0 != values(x).0 && sans.1 == 0 && values(x).1 != 0);
    // A number beyond 16 bits is no glyph, whatever its lower bits are.
    let beyond = FontGlyph {
        id: GlyphId::new(65_536 + x.id.get()),
        ..x
    };
    assert_eq!(values(beyond), (0, 0));
}

#[test]
fn a_glyph_whose_outline_breaks_off_draws_nothing() {
    // The outline of the left parenthesis ends with the operators of a curve
    // and of the end. In place of the curve, a call of a subroutine that the
    // font does not have breaks it off after a curve and a line.
    let mut cff = table_of_the_font(b"CFF ");
    let end = 32_910 + 51;
    assert_eq!(cff[end - 2..end], [8, 14]);
    cff[end - 2] = 29;
    let mut whole = set_of(MATH_BYTES).unwrap();
    let mut broken = set_of(&with_table(MATH_BYTES, b"CFF ", Some(&cff))).unwrap();
    let size = Fx::from_units(1024);
    let drawn = |set: &mut FontSet, c| {
        let mut math = set.math();
        let glyph = math.glyph(c, 0);
        let piece = GlyphPiece {
            glyph,
            origin: Point::default(),
            bottom: Fx::from_units(i32::MAX),
            top: Fx::from_units(i32::MIN),
        };
        (math.ink(glyph, size), math.assembly_path(&[piece], size))
    };
    assert_eq!(drawn(&mut whole, ')'), drawn(&mut broken, ')'));
    let nothing = (Rect::default(), Path::new(Point::default()));
    assert_ne!(drawn(&mut whole, '('), nothing);
    assert_eq!(drawn(&mut broken, '('), nothing);
}

#[test]
fn the_order_of_registration_changes_no_glyph() {
    let characters: Vec<char> = CHARACTERS
        .lines()
        .skip(1)
        .map(|line| u32::from_str_radix(&line[2..line.find('\t').unwrap()], 16).unwrap())
        .map(|code| char::from_u32(code).unwrap())
        .chain(['\u{1d465}', '\u{108}', '\u{4e2d}', '\u{2032}'])
        .collect();
    assert_eq!(characters.len(), 166);
    let glyphs = |set: &mut FontSet| -> Vec<[FontGlyph; 3]> {
        let math = set.math();
        let levels = |c: &char| [0, 1, 2].map(|level| math.glyph(*c, level));
        characters.iter().map(levels).collect()
    };
    let expected = glyphs(&mut set_of(MATH_BYTES).unwrap());
    // The prime, at the end, has a glyph of its own at each level.
    let [line, script, second] = expected[165];
    assert!(line != script && script != second);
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
