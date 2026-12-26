//! What is kept between rounds, counted: one glyph, one control and one step of
//! a text more are counted as just that much more, layouts and steps stay
//! within their byte limits, dropped layouts are made again with the same
//! drawing, and the table of stores names every place in the source that keeps
//! something, and no other.

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use kosmo_platform::PixelSize;
use kosmo_render::{
    Command, DisplayList, Glyph, GlyphCoverage, GlyphKey, ListBuilder, Rasterizer, VelloRasterizer,
    place_glyph,
};
use kosmo_text::{FontSet, MAX_GLYPH_BYTES, MAX_GLYPH_ENTRIES, SANS, TextStyle};
use kosmo_types::{Fx, MonoTime, Point, Rect, Size};
use kosmo_ui::{
    App, ColorToken, Column, Control, DEFAULT_UNDO_BYTES, DrawContext, Event, Font, FontSize,
    Input, Key, Kind, LayoutInput, Leaf, MAX_LAYOUT_BYTES, Measure, MeasureContext, Measured,
    Message, Node, Out, Output, Reading, Runtime, STORES, Store, StoreClass, SurfaceId, TOKENS,
    Text, TextModel, View,
};
use support::SURFACE;
use support::layout::{Checked, NoJobs, failed, font_set};

/// `after` counts `entries` and `bytes` more than `before`, with the same
/// limits.
fn grew(before: Reading, after: Reading, entries: usize, bytes: usize) {
    let expected = Reading {
        entries: before.entries + entries,
        bytes: before.bytes + bytes,
        ..before
    };
    assert_eq!(after, expected);
}

// Glyphs.

/// The reading of the glyph masks of `fonts`.
fn masks(fonts: &FontSet) -> Reading {
    let glyphs = fonts.glyphs();
    Reading {
        entries: glyphs.entries(),
        bytes: glyphs.bytes(),
        most_entries: glyphs.most_entries(),
        most_bytes: glyphs.most_bytes(),
    }
}

#[test]
fn a_new_glyph_counts_one_entry_and_the_pixels_of_its_mask() -> Checked {
    let mut fonts = font_set()?;
    let size = TOKENS.font_size(FontSize::Body);
    let style = TextStyle::new(SANS, size).map_err(failed)?;
    let mut rasterizer = VelloRasterizer::new();
    let mut prepare = |fonts: &mut FontSet, text: &str| -> Checked<Vec<Glyph>> {
        let line = fonts.layout(text, style, None).map_err(failed)?;
        let color = TOKENS.color(ColorToken::Text);
        let run = line.run(Point::default(), color).map_err(failed)?;
        let Command::Glyphs { glyphs, .. } = &run else {
            return Err(format!("no glyphs: {run:?}"));
        };
        let glyphs = glyphs.to_vec();
        let mut list = ListBuilder::new();
        list.push(run).map_err(failed)?;
        let list: DisplayList = list.finish().map_err(failed)?;
        let rasterizer: &mut dyn Rasterizer = &mut rasterizer;
        fonts.prepare(&list, rasterizer).map_err(failed)?;
        Ok(glyphs)
    };
    let none = masks(&fonts);
    assert_eq!(
        none,
        Reading {
            entries: 0,
            bytes: 0,
            most_entries: MAX_GLYPH_ENTRIES,
            most_bytes: MAX_GLYPH_BYTES,
        }
    );
    prepare(&mut fonts, "o")?;
    let one = masks(&fonts);
    let glyphs = prepare(&mut fonts, "oM")?;
    let [_, new] = glyphs.as_slice() else {
        return Err(format!("not two glyphs: {glyphs:?}"));
    };
    let key = GlyphKey {
        font: SANS,
        glyph: new.id,
        size,
        step: place_glyph(new.origin.x, new.origin.y).step,
    };
    let mask = fonts
        .glyphs()
        .coverage(key)
        .ok_or("no mask of the new glyph")?;
    let pixels = mask.width() as usize * mask.height() as usize;
    assert!(pixels > 0);
    grew(one, masks(&fonts), 1, pixels);
    // It is there now, so the same text counts nothing more.
    let two = masks(&fonts);
    prepare(&mut fonts, "oM")?;
    grew(two, masks(&fonts), 0, 0);
    fonts.clear_glyphs();
    assert_eq!(masks(&fonts), none);
    Ok(())
}

// Layouts.

/// A control: a column, a bar that fills its box, a line of text, or a leaf
/// with a [`Weight`].
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Column,
    Bar,
    Line(String),
    Leaf(Leaf),
}

/// Content that draws nothing and says that it takes up this many bytes.
#[derive(Debug, PartialEq, Eq)]
struct Weight(usize);

impl Measure for Weight {
    type Boxes = ();

    fn measure(&self, _: FontSize, _: &mut MeasureContext<'_>) -> Measured<()> {
        Measured {
            size: Size::ZERO,
            baseline: Fx::ZERO,
            boxes: (),
        }
    }

    fn bytes(&self, (): &()) -> usize {
        self.0
    }
}

impl Control<Page> for Piece {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Piece::Column => "column",
            Piece::Bar => "bar",
            Piece::Line(_) => "line",
            Piece::Leaf(_) => "leaf",
        })
    }

    fn layout(&self, (): &()) -> Node<'_> {
        match self {
            Piece::Column => Node::Column(Column::new()),
            Piece::Bar => Node::Fixed(Size::new(BAR, BAR).unwrap_or(Size::ZERO)),
            Piece::Line(text) => Node::Text(Text::new(text, Font::Sans, FontSize::Body)),
            Piece::Leaf(leaf) => Node::Measured {
                leaf,
                size: FontSize::Body,
            },
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        match self {
            Piece::Column | Piece::Leaf(_) => {}
            Piece::Bar => cx.fill_rect(Rect::new(Point::default(), cx.size()), ColorToken::Accent),
            Piece::Line(_) => {
                let run = cx.text().map(|text| {
                    let color = cx.color(ColorToken::Text);
                    text.paragraph.run(Point::default(), color)
                });
                if let Some(Ok(run)) = run {
                    cx.draw(run);
                }
            }
        }
    }
}

/// The side of a bar: 4 pixels.
const BAR: Fx = Fx::from_units(4 * 64);

/// The application: a column of these controls.
struct Page(Vec<Piece>);

impl App for Page {
    type Message = ();
    type Control = Piece;
    type Port = NoJobs;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Piece> {
        let mut column = View::new(Key::new(0), Piece::Column);
        for (key, piece) in (0..).zip(&self.0) {
            column.push(View::new(Key::new(key), piece.clone()));
        }
        column
    }
}

/// A round of `runtime` with `events`, which lays the page out on the surfaces
/// `surfaces` and draws it.
fn round(
    runtime: &mut Runtime<Page>,
    app: &mut Page,
    surfaces: &[SurfaceId],
    events: Vec<Event>,
    fonts: &mut FontSet,
) -> Checked<Output> {
    let size = PixelSize::new(200, 100).ok_or("no size")?;
    let mut layout = LayoutInput::new(fonts, 0, TOKENS);
    for surface in surfaces {
        layout = layout.surface(*surface, size);
    }
    let mut input = Input::new(MonoTime::ZERO);
    input.events = events;
    runtime.mark_view_dirty();
    let output = runtime.round(app, input).finish_with(app, layout);
    if output.paint_errors.is_empty() {
        Ok(output)
    } else {
        Err(format!("{:?}", output.paint_errors))
    }
}

/// The reading after a page of `pieces` was drawn once by a new runtime.
fn drawn_once(pieces: Vec<Piece>, fonts: &mut FontSet) -> Checked<Reading> {
    let mut runtime = Runtime::new();
    round(
        &mut runtime,
        &mut Page(pieces),
        &[SURFACE],
        Vec::new(),
        fonts,
    )?;
    Ok(runtime.layout_reading())
}

/// The bytes of a box in the two layouts that are kept of a surface, the one
/// that the next is compared with and the one that was drawn.
const BOXES: usize = 2 * 640;

#[test]
fn a_new_control_counts_one_box_and_what_it_draws() -> Checked {
    let mut fonts = font_set()?;
    let empty = Runtime::<Page>::new().layout_reading();
    assert_eq!((empty.entries, empty.bytes), (0, 0));
    assert_eq!(empty.most_entries, 8 * 4_096);
    assert_eq!(empty.most_bytes, MAX_LAYOUT_BYTES);
    let bars = |count: usize| vec![Piece::Bar; count];
    let one = drawn_once(bars(1), &mut fonts)?;
    let two = drawn_once(bars(2), &mut fonts)?;
    // The bar draws one rectangle, a command without items, and a group around
    // it, which is two commands.
    grew(one, two, 1, BOXES + 3 * 64);

    // A letter more in a line is a glyph more in both layouts, a byte more of
    // text in the one that the next is compared with, and an item more in the
    // list.
    let line = |text: &str| vec![Piece::Line(text.to_string())];
    let short = drawn_once(line("oo"), &mut fonts)?;
    let long = drawn_once(line("ooo"), &mut fonts)?;
    let style = TextStyle::new(SANS, TOKENS.font_size(FontSize::Body)).map_err(failed)?;
    let mut bytes = |text| -> Checked<usize> {
        let laid = fonts.layout(text, style, None).map_err(failed)?;
        Ok(laid.bytes())
    };
    let more = bytes("ooo")? - bytes("oo")?;
    assert!(more > 0);
    grew(short, long, 0, 2 * more + 1 + 32);

    // A measured leaf says how much it takes up. Both layouts share it.
    let leaf = |bytes| vec![Piece::Leaf(Leaf::new(Weight(bytes)))];
    let light = drawn_once(leaf(1), &mut fonts)?;
    grew(light, drawn_once(leaf(1_001), &mut fonts)?, 0, 1_000);
    Ok(())
}

#[test]
fn layouts_beyond_the_limit_are_dropped_and_made_again_with_the_same_drawing() -> Checked {
    let mut fonts = font_set()?;
    let pieces = vec![Piece::Line("a line".to_string()); 4];
    let need = drawn_once(pieces.clone(), &mut fonts)?;
    let style = TextStyle::new(SANS, TOKENS.font_size(FontSize::Body)).map_err(failed)?;
    let paragraph = fonts.layout("a line", style, None).map_err(failed)?;
    let boxes = 5 * 640 + 4 * paragraph.bytes();
    // What the next layout is compared with holds the texts as well. What was
    // drawn holds the boxes and the list: a run of six glyphs for each line, a
    // group around it, and one around the children of the column.
    let layout = boxes + 4 * "a line".len();
    let list = 4 * (3 * 64 + 6 * 32) + 2 * 64;
    assert_eq!(need.bytes, layout + boxes + list);

    let frame = |output: &Output| match output.frames.as_slice() {
        [(_, list, _)] => Ok(Some(list.commands().to_vec())),
        [] => Ok(None),
        more => Err(format!("{} frames", more.len())),
    };
    let mut shown: [Option<Vec<Command>>; 2] = [None, None];
    let other = vec![Piece::Line("a lime".to_string()); 4];
    // All of it fits, the drawing does not, and the layout does not either.
    for (most, kept) in [
        (need.bytes, need.bytes),
        (need.bytes - 1, layout),
        (layout, layout),
        (layout - 1, 0),
    ] {
        let mut runtime = Runtime::new().with_layout_byte_limit(most);
        // Each page is shown for three rounds, and the first one again.
        for (turn, page) in [0, 0, 0, 1, 1, 1, 0].into_iter().enumerate() {
            let mut app = Page(if page == 0 { &pieces } else { &other }.clone());
            let output = round(&mut runtime, &mut app, &[SURFACE], Vec::new(), &mut fonts)?;
            let reading = runtime.layout_reading();
            assert_eq!((reading.bytes, reading.most_bytes), (kept, most), "{turn}");
            let boxes = if kept == 0 { 0 } else { 5 };
            assert_eq!(reading.entries, boxes, "{most}");
            // Also without the last drawing at hand a round that changes nothing
            // gives no frame, so a window that shows it comes to rest.
            let drawn = frame(&output)?;
            assert_eq!(drawn.is_some(), turn % 3 == 0, "{most} {turn}");
            if let Some(drawn) = drawn {
                let shown = shown[page].get_or_insert_with(|| drawn.clone());
                assert_eq!(shown, &drawn, "{most}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_closed_surface_counts_nothing() -> Checked {
    let mut fonts = font_set()?;
    let mut runtime = Runtime::new();
    let mut app = Page(vec![Piece::Bar; 3]);
    let second = SurfaceId::new(2);
    let surfaces = [SURFACE, second];
    round(
        &mut runtime,
        &mut app,
        &surfaces[..1],
        Vec::new(),
        &mut fonts,
    )?;
    let one = runtime.layout_reading();
    round(&mut runtime, &mut app, &surfaces, Vec::new(), &mut fonts)?;
    grew(one, runtime.layout_reading(), one.entries, one.bytes);
    round(
        &mut runtime,
        &mut app,
        &surfaces[..1],
        Vec::new(),
        &mut fonts,
    )?;
    assert_eq!(runtime.layout_reading(), one);
    round(&mut runtime, &mut app, &[], Vec::new(), &mut fonts)?;
    let none = runtime.layout_reading();
    assert_eq!((none.entries, none.bytes), (0, 0));
    Ok(())
}

// The steps of a text.

#[test]
fn a_step_of_a_text_counts_its_text_before_and_after() {
    let mut query: TextModel = TextModel::new();
    let none = query.undo_reading();
    assert_eq!(
        none,
        Reading {
            entries: 0,
            bytes: 0,
            most_entries: 100,
            most_bytes: DEFAULT_UNDO_BYTES,
        }
    );
    // Each state counts 64 bytes and its text.
    query.insert("abc", MonoTime::ZERO);
    let one = query.undo_reading();
    grew(none, one, 1, 64 + (64 + 3));
    query.close_group();
    query.insert("de", MonoTime::ZERO);
    let two = query.undo_reading();
    grew(one, two, 1, (64 + 3) + (64 + 5));
    // A step that was undone can be made again, so it counts on.
    query.undo();
    assert_eq!(query.undo_reading(), two);
    query.set_text("");
    assert_eq!(query.undo_reading(), none);
}

#[test]
fn the_steps_of_a_text_stay_within_their_bytes() {
    // The first step ends with the text of half the limit, and the second one
    // begins with it.
    let half = DEFAULT_UNDO_BYTES / 2 - 2 * 64 - 8;
    let steps = |last: usize| {
        let mut query: TextModel = TextModel::new();
        query.insert(&"a".repeat(half), MonoTime::ZERO);
        query.close_group();
        query.select_all();
        query.insert(&"b".repeat(last), MonoTime::ZERO);
        query.undo_reading()
    };
    let full = steps(0);
    assert_eq!(full.entries, 1, "an empty text is no insertion");
    // Two steps with four states: one empty, two of half the limit and the new
    // text.
    let full = steps(1);
    assert_eq!((full.entries, full.bytes), (2, 2 * half + 4 * 64 + 1));
    assert!(full.bytes < full.most_bytes);
    let left = full.most_bytes - full.bytes;
    let full = steps(1 + left);
    assert_eq!((full.entries, full.bytes), (2, DEFAULT_UNDO_BYTES));
    let over = steps(2 + left);
    assert_eq!(over.entries, 1);
    assert_eq!(over.bytes, half + (2 + left) + 2 * 64);
}

// The table of stores and the source.

/// A place that keeps something: its class, the type and the file.
type Place = (StoreClass, String, String);

/// The class that the beginning of a name stands for, as `undo` in
/// `undo_reading` and `Glyph` in `GlyphCache`.
fn class_of(name: &str) -> Checked<StoreClass> {
    match name.to_lowercase().as_str() {
        "glyph" => Ok(StoreClass::Glyphs),
        "layout" => Ok(StoreClass::Layouts),
        "history" => Ok(StoreClass::History),
        "undo" => Ok(StoreClass::Undo),
        _ => Err(format!("a store of no class: {name}")),
    }
}

/// The name that `text` begins with.
fn name(text: &str) -> &str {
    let end = text.find(|c: char| !c.is_alphanumeric() && c != '_');
    &text[..end.unwrap_or(text.len())]
}

/// The type that `line` begins to declare, with the rest of the line, if it does.
fn declared(line: &str) -> Option<(&str, &str)> {
    // Past `pub` and `pub(crate)`.
    let line = match line.strip_prefix("pub") {
        Some(rest) => rest.split_once(' ')?.1,
        None => line,
    };
    let kinds = ["struct ", "enum ", "type "];
    let rest = kinds.iter().find_map(|kind| line.strip_prefix(kind))?;
    Some(rest.split_at(name(rest).len()))
}

/// The type of an `impl` or of a declaration, which `line` begins, if it does.
fn owner(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("impl") {
        // Past the parameters in angle brackets, and past the trait.
        let mut depth = 0_usize;
        let start = rest.find(|c: char| {
            depth = match c {
                '<' => depth + 1,
                '>' => depth.saturating_sub(1),
                _ => depth,
            };
            depth == 0 && c == ' '
        })?;
        let rest = &rest[start + 1..];
        let subject = rest.split_once(" for ").map_or(rest, |(_, of)| of);
        return Some(name(subject));
    }
    declared(line).map(|(owner, _)| owner)
}

/// The places in the source text `text` of `file` that keep something: a type
/// whose name ends in `Cache`, a method without arguments that gives a
/// [`Reading`], and a type with an undo stack.
fn places_in(file: &str, text: &str) -> Checked<Vec<Place>> {
    let mut places = Vec::new();
    // The type whose lines these are, and whether they declare it.
    let (mut within, mut declares) = ("", false);
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line == "#[cfg(test)]" {
            // Unit tests in this file end where a line closes their module.
            // Those in another file are one line here.
            let module = lines.clone().next();
            if module.is_some_and(|line| line.starts_with("mod ") && line.ends_with('{')) {
                lines.by_ref().find(|line| *line == "}");
            }
            continue;
        }
        if let Some(owner) = owner(line) {
            within = owner;
            declares = false;
        }
        // What the line says about the type that it declares.
        let mut says = line;
        if let Some((owner, rest)) = declared(line) {
            if let Some(class) = owner.strip_suffix("Cache") {
                places.push((class_of(class)?, owner.to_string(), file.to_string()));
            }
            (declares, says) = (true, rest);
        }
        let is_comment = line.trim_start().starts_with("//");
        if declares && !is_comment && says.contains("UndoStack<") {
            places.push((StoreClass::Undo, within.to_string(), file.to_string()));
        }
        // The declaration ends in its first line, or in one that closes it.
        if line.ends_with(';') || line.starts_with(['}', ')']) {
            declares = false;
        }
        let method = line.trim_start().strip_suffix("(&self) -> Reading {");
        if let Some(method) = method {
            let method = method.rsplit(' ').next().unwrap_or(method);
            let class = method.strip_suffix("_reading");
            let class = class_of(class.ok_or_else(|| format!("{file}: {method}"))?)?;
            places.push((class, within.to_string(), file.to_string()));
        }
    }
    Ok(places)
}

/// The source files below `folder`, without files and folders of unit tests.
fn sources(folder: &Path, files: &mut Vec<PathBuf>) -> Checked {
    for entry in fs::read_dir(folder).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        let is_named = |name: &str| path.file_stem().is_some_and(|stem| stem == name);
        if is_named("tests") {
            continue;
        }
        if path.is_dir() {
            sources(&path, files)?;
        } else if path.extension().is_some_and(|end| end == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

/// The places of the libraries and of the applications.
fn places() -> Checked<BTreeSet<Place>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut places = BTreeSet::new();
    let mut read = 0;
    for workspace in ["framework", "desktop"] {
        for entry in fs::read_dir(root.join(workspace)).map_err(failed)? {
            let source = entry.map_err(failed)?.path().join("src");
            if !source.is_dir() {
                continue;
            }
            let mut files = Vec::new();
            sources(&source, &mut files)?;
            for file in files {
                let text = fs::read_to_string(&file).map_err(failed)?;
                let file = file.strip_prefix(&root).map_err(failed)?;
                let file = file.to_str().ok_or("a path that is no text")?;
                places.extend(places_in(&file.replace('\\', "/"), &text)?);
                read += 1;
            }
        }
    }
    // Enough that a moved folder is noticed.
    assert!(read > 100, "{read} files");
    Ok(places)
}

/// Compares the table `stores` with `places`; the error names what only one of
/// them has.
fn compare(stores: &[Store], places: &BTreeSet<Place>) -> Checked {
    let table: BTreeSet<Place> = stores
        .iter()
        .map(|store| (store.class, store.owner.to_string(), store.file.to_string()))
        .collect();
    assert_eq!(table.len(), stores.len(), "a line twice");
    let missing: Vec<&Place> = places.difference(&table).collect();
    let extra: Vec<&Place> = table.difference(places).collect();
    if missing.is_empty() && extra.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "not in the table: {missing:?}, not in the source: {extra:?}"
        ))
    }
}

#[test]
fn the_table_of_stores_names_every_place_in_the_source_that_keeps_something() -> Checked {
    let places = places()?;
    compare(&STORES, &places)?;
    // Every class has a place, and the table without a class or without a line
    // does not pass.
    for class in StoreClass::ALL {
        let others = STORES.iter().filter(|store| store.class != class);
        let others: Vec<Store> = others.copied().collect();
        assert!(others.len() < STORES.len(), "{class:?}");
        assert!(compare(&others, &places).is_err(), "{class:?}");
    }
    for index in 0..STORES.len() {
        let mut others = STORES.to_vec();
        others.remove(index);
        assert!(compare(&others, &places).is_err(), "{index}");
    }
    Ok(())
}

#[test]
fn a_new_store_in_the_source_is_not_in_the_table() -> Checked {
    let places = places()?;
    let file = "framework/controls/src/spare.rs";
    for text in [
        "pub struct GlyphCache {\n",
        "impl<T: App> Spare<T> {\n    pub fn layout_reading(&self) -> Reading {\n",
        "impl From<u8> for Spare {\n    fn history_reading(&self) -> Reading {\n",
        "pub(crate) struct Spare {\n    steps: UndoStack<u8>,\n",
        "pub(super) struct Spare {\n    pub(crate) steps: UndoStack<u8>,\n",
        "struct Spare<T>\nwhere\n    T: Clone,\n{\n    steps: (UndoStack<T>, usize),\n",
        "struct Spare(UndoStack<u8>);\n",
        "pub struct Spare(\n    pub UndoStack<u8>,\n);\n",
        "#[cfg(test)]\nmod tests;\n\npub struct GlyphCache {\n",
        "#[cfg(test)]\nmod tests {\n    use super::*;\n}\npub struct GlyphCache {\n",
        "enum Spare {\n    Steps(u8),\n}\nstruct Other {\n    steps: Option<UndoStack<u8>>,\n",
    ] {
        let new = places_in(file, text)?;
        assert_eq!(new.len(), 1, "{text}");
        let more = places.iter().cloned().chain(new).collect();
        assert!(compare(&STORES, &more).is_err(), "{text}");
    }
    // What has the name of no class cannot be added to the table as it is.
    assert!(places_in(file, "struct ImageCache {\n").is_err());
    assert!(places_in(file, "impl Spare {\n    fn size(&self) -> Reading {\n").is_err());
    // Neither tests nor parameters keep anything.
    for text in [
        "#[cfg(test)]\nmod tests {\n    struct GlyphCache {\n",
        "impl Spare {\n    fn of(steps: UndoStack<u8>) -> usize {\n",
        "struct Spare(u8);\nfn of(\n    steps: UndoStack<u8>,\n) -> usize {\n",
        "struct Spare {\n    /// As `UndoStack<u8>`.\n    steps: u8,\n",
        "impl Spare {\n    fn reading(&self, class: StoreClass) -> Reading {\n",
    ] {
        assert_eq!(places_in(file, text)?, [], "{text}");
    }
    Ok(())
}
