//! The glyphs of the script levels: the feature `ssty` of a `GSUB` table.

use alloc::collections::{BTreeMap, BTreeSet};

use skrifa::raw::tables::gsub::{
    AlternateSubst, AlternateSubstFormat1, SingleSubst, SubstitutionSubtables,
};
use skrifa::raw::{ReadError, TableProvider};
use skrifa::{FontRef, Tag};

use super::table::covered;

/// The glyphs of `font` at the script levels 1 and 2 by the glyph at level
/// 0, for the glyphs that the feature `ssty` replaces.
///
/// The value of the feature is the level: an alternate substitution gives
/// its first glyph for level 1 and its second one, or the first when it has
/// no more, for level 2, and a single substitution gives its glyph for both.
/// The lookups are those of every script and language that lists the
/// feature, and the first one that covers a glyph replaces it. The formats
/// for fonts of more than 65,536 glyphs are left out. A glyph without another
/// one is no fault of a font, so a list that ends before its count only gives
/// fewer glyphs.
pub(super) fn read(font: &FontRef<'_>) -> Result<BTreeMap<u16, [u16; 2]>, ReadError> {
    let gsub = font.gsub()?;
    let features = gsub.feature_list()?;
    let mut lookups = BTreeSet::new();
    for record in features.feature_records() {
        if record.feature_tag() == Tag::new(b"ssty") {
            let feature = record.feature(features.offset_data())?;
            lookups.extend(
                feature
                    .lookup_list_indices()
                    .iter()
                    .map(|index| index.get()),
            );
        }
    }
    let list = gsub.lookup_list()?;
    let mut scripts = BTreeMap::new();
    for index in lookups {
        match list.lookups().get(index.into())?.subtables()? {
            SubstitutionSubtables::Single(tables) => {
                for table in tables.iter() {
                    single(&table?, &mut scripts)?;
                }
            }
            SubstitutionSubtables::Alternate(tables) => {
                for table in tables.iter() {
                    if let AlternateSubst::Format1(table) = table? {
                        alternate(&table, &mut scripts)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(scripts)
}

/// Adds the glyphs of a single substitution to `scripts`.
fn single(table: &SingleSubst<'_>, scripts: &mut BTreeMap<u16, [u16; 2]>) -> Result<(), ReadError> {
    match table {
        SingleSubst::Format1(table) => {
            let coverage = table.coverage()?;
            let count = u16::try_from(coverage.population()).unwrap_or(u16::MAX);
            for glyph in covered(&coverage, count)? {
                let to = glyph.wrapping_add_signed(table.delta_glyph_id());
                scripts.entry(glyph).or_insert([to, to]);
            }
        }
        SingleSubst::Format2(table) => {
            let glyphs = covered(&table.coverage()?, table.glyph_count())?;
            for (glyph, to) in glyphs.into_iter().zip(table.substitute_glyph_ids()) {
                let to = to.get().to_u16();
                scripts.entry(glyph).or_insert([to, to]);
            }
        }
        _ => {}
    }
    Ok(())
}

/// Adds the glyphs of an alternate substitution to `scripts`.
fn alternate(
    table: &AlternateSubstFormat1<'_>,
    scripts: &mut BTreeMap<u16, [u16; 2]>,
) -> Result<(), ReadError> {
    let glyphs = covered(&table.coverage()?, table.alternate_set_count())?;
    for (glyph, set) in glyphs.into_iter().zip(table.alternate_sets().iter()) {
        let set = set?;
        let mut alternates = set.alternate_glyph_ids().iter().map(|id| id.get().to_u16());
        if let Some(first) = alternates.next() {
            let second = alternates.next().unwrap_or(first);
            scripts.entry(glyph).or_insert([first, second]);
        }
    }
    Ok(())
}
