//! The glyphs of the script levels: the feature `ssty` of a `GSUB` table.

use alloc::collections::{BTreeMap, BTreeSet};

use skrifa::raw::tables::gsub::{
    AlternateSubst, AlternateSubstFormat1, ExtensionSubstFormat1, ExtensionSubtable, SingleSubst,
    SubstitutionLookup, SubstitutionSubtables,
};
use skrifa::raw::tables::layout::Lookup;
use skrifa::raw::types::GlyphId16;
use skrifa::raw::{ReadError, ResolveOffset, TableProvider};
use skrifa::{FontRef, Tag};

use super::table::{LIST, Limits};

/// The glyphs of `font`, which has `glyphs` glyphs, at the script levels 1
/// and 2 by the glyph at level 0, for those that the feature `ssty` replaces.
///
/// The value of the feature is the level: an alternate substitution gives
/// its first glyph for level 1 and its second one, or the first when it has
/// no more, for level 2, and a single substitution gives its glyph for both.
/// The lookups are those of every script and language that lists the
/// feature, and the first one that covers a glyph replaces it. A shaper
/// would hand the new glyph on to the later lookups, which is left out, as
/// the feature of Fira Math has one lookup. So are the formats for fonts of
/// more than 65,536 glyphs.
///
/// The feature is read whole or not at all: it is an error when the major
/// version of the table is not 1, when an offset leads out of the table, when
/// a list is not what the table states or the lists have too many entries, as
/// [`Limits`] describes, when the subtables of an extension differ in their
/// type, or when a glyph that replaces another one is not in the font.
pub(super) fn read(font: &FontRef<'_>, glyphs: u16) -> Result<BTreeMap<u16, [u16; 2]>, ReadError> {
    let mut limits = Limits::new(glyphs);
    let gsub = font.gsub()?;
    if gsub.version().major != 1 {
        return Err(ReadError::MalformedData("the major version is not 1"));
    }
    let features = gsub.feature_list()?;
    let mut lookups = BTreeSet::new();
    for record in limits.list(features.feature_records(), features.feature_count())? {
        if record.feature_tag() == Tag::new(b"ssty") {
            let feature = record.feature(features.offset_data())?;
            let count = feature.lookup_index_count();
            let indices = limits.list(feature.lookup_list_indices(), count)?;
            lookups.extend(indices.iter().map(|index| index.get()));
        }
    }
    let list = gsub.lookup_list()?;
    let mut scripts = BTreeMap::new();
    for index in lookups {
        let lookup = list.lookups().get(index.into())?;
        let count = match &lookup {
            SubstitutionLookup::Single(lookup) => lookup.sub_table_count(),
            SubstitutionLookup::Alternate(lookup) => lookup.sub_table_count(),
            SubstitutionLookup::Extension(lookup) => {
                extension(lookup, &mut limits)?;
                lookup.sub_table_count()
            }
            _ => continue,
        };
        match lookup.subtables()? {
            SubstitutionSubtables::Single(tables) => {
                limits.count(tables.len(), count.into())?;
                for table in tables.iter() {
                    single(&table?, &mut limits, &mut scripts)?;
                }
            }
            SubstitutionSubtables::Alternate(tables) => {
                limits.count(tables.len(), count.into())?;
                for table in tables.iter() {
                    if let AlternateSubst::Format1(table) = table? {
                        alternate(&table, &mut limits, &mut scripts)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(scripts)
}

/// Checks the heads of the subtables of an extension: that each can be read,
/// is of format 1 and names the same type of lookup as the first one. The
/// library reads all of them as the type that the first readable head names.
fn extension(
    lookup: &Lookup<'_, ExtensionSubtable<'_>>,
    limits: &mut Limits,
) -> Result<(), ReadError> {
    let mut first = None;
    for offset in limits.list(lookup.subtable_offsets(), lookup.sub_table_count())? {
        let head: ExtensionSubstFormat1<'_> = offset.get().resolve(lookup.offset_data())?;
        let kind = head.extension_lookup_type();
        if head.subst_format() != 1 || *first.get_or_insert(kind) != kind {
            return Err(LIST);
        }
    }
    Ok(())
}

/// Adds the glyphs of a single substitution to `scripts`.
fn single(
    table: &SingleSubst<'_>,
    limits: &mut Limits,
    scripts: &mut BTreeMap<u16, [u16; 2]>,
) -> Result<(), ReadError> {
    match table {
        SingleSubst::Format1(table) => {
            let coverage = table.coverage()?;
            let count = u16::try_from(coverage.population()).unwrap_or(u16::MAX);
            for glyph in limits.covered(&coverage, count)? {
                let to = glyph.wrapping_add_signed(table.delta_glyph_id());
                let to = limits.glyph(GlyphId16::new(to))?;
                scripts.entry(glyph).or_insert([to, to]);
            }
        }
        SingleSubst::Format2(table) => {
            let count = table.glyph_count();
            let by = limits.list(table.substitute_glyph_ids(), count)?;
            for (glyph, to) in limits
                .covered(&table.coverage()?, count)?
                .into_iter()
                .zip(by)
            {
                let to = limits.glyph(to.get())?;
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
    limits: &mut Limits,
    scripts: &mut BTreeMap<u16, [u16; 2]>,
) -> Result<(), ReadError> {
    let (sets, count) = (table.alternate_sets(), table.alternate_set_count());
    limits.count(sets.len(), count.into())?;
    let glyphs = limits.covered(&table.coverage()?, count)?;
    for (glyph, set) in glyphs.into_iter().zip(sets.iter()) {
        let set = set?;
        let by = limits.list(set.alternate_glyph_ids(), set.glyph_count())?;
        if let Some(first) = by.first() {
            let second = by.get(1).unwrap_or(first);
            let levels = [limits.glyph(first.get())?, limits.glyph(second.get())?];
            scripts.entry(glyph).or_insert(levels);
        }
    }
    Ok(())
}
