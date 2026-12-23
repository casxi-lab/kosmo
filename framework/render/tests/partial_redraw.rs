//! Redrawing only the damage over the previous frame gives the bytes of a
//! whole redraw: the composite scene under random damage regions of 1 to
//! 16 rectangles, and random changes of random scenes under the update
//! region of the two display lists, both from fixed seeds.

pub mod support;

use kosmo_render::{
    Cap, Color, Command, DisplayList, Glyph, GlyphKey, ImageStore, Join, ListBuilder, Path,
    PathElement, Rasterizer, RenderTarget, Step, VelloRasterizer, update_region,
};
use kosmo_types::{BufferDesc, Damage, Fx, Point, Rect, Size};
use support::glyphs::{self, FONT, GLYPHS, SIZE, TestGlyphs};
use support::{Checked, failed, scenes};

/// The groups of random damage; lower it in this one place if the check
/// needs less time.
const GROUPS: u64 = 1_000;

/// The seed of group `n` is `SEED + n`.
const SEED: u64 = 0x6B6F_736D_6F00_0000;

/// The most rectangles of one group.
const MAX_RECTS: u64 = 16;

/// SplitMix64, written out here so that the sequence depends on no crate.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value from `low` to `high`, both included.
    fn between(&mut self, low: u32, high: u32) -> u32 {
        low + (self.next() % u64::from(high - low + 1)) as u32
    }
}

#[test]
fn split_mix_64_gives_its_published_sequence() {
    let mut random = SplitMix64(0);
    assert_eq!(random.next(), 0xE220_A839_7B1D_CDAF);
    assert_eq!(random.next(), 0x6E78_9E6A_A1B9_65F4);
}

#[test]
fn redrawing_random_damage_over_the_previous_frame_equals_a_whole_redraw() -> Checked {
    let mut rasterizer = VelloRasterizer::new();
    let scene = scenes::composite(&mut rasterizer)?;
    let whole = scene.draw(&mut rasterizer)?;
    let (width, height) = (scene.desc.width(), scene.desc.height());
    // A previous frame that differs from the new one at every pixel.
    let previous: Vec<u8> = whole.bytes().iter().map(|byte| byte ^ 0x5A).collect();
    for group in 0..GROUPS {
        let seed = SEED + group;
        let mut random = SplitMix64(seed);
        let count = random.between(1, MAX_RECTS as u32);
        let mut damage = Damage::new(scene.desc);
        let mut expected = previous.clone();
        for _ in 0..count {
            let x = random.between(0, width - 1);
            let y = random.between(0, height - 1);
            let w = random.between(1, width - x);
            let h = random.between(1, height - y);
            damage.add(x, y, w, h);
            for row in y..y + h {
                let start = (row * width + x) as usize * 4;
                let end = start + w as usize * 4;
                expected[start..end].copy_from_slice(&whole.bytes()[start..end]);
            }
        }
        let mut target = RenderTarget::from_bytes(scene.desc, previous.clone()).unwrap();
        rasterizer
            .render(
                &scene.list,
                &damage,
                &scene.glyphs,
                &ImageStore::EMPTY,
                &mut target,
            )
            .unwrap();
        let first = target
            .bytes()
            .iter()
            .zip(&expected)
            .position(|(a, b)| a != b);
        assert!(
            first.is_none(),
            "seed {seed:#x}, group {group}: byte {first:?} differs from a whole redraw"
        );
    }
    Ok(())
}

/// The canvas of the random scenes. vello_cpu keeps what opaque fills hide
/// in steps of 128 pixels: the canvas crosses three of them and ends inside
/// the fourth, and inside a tile of 4 pixels.
const WIDTH: i32 = 390;
const HEIGHT: i32 = 50;

/// The groups of random changes; lower it in this one place if the check
/// needs less time.
const CHANGE_GROUPS: u64 = 1_000;

/// The groups that change one scene, one after the other.
const GROUPS_PER_SCENE: u64 = 20;

/// The seed of scene `n` and of its changes is `SCENE_SEED + n`.
const SCENE_SEED: u64 = 0x6B6F_736D_6F01_0000;

/// The groups whose update region is smaller than the canvas, and those of
/// them whose region is empty, as one run counted them. The seeds decide
/// them, so other numbers mean that `update_region` or the scenes changed.
const PARTIAL_GROUPS: (usize, usize) = (994, 95);

/// The color of `red`, `green`, `blue` and `alpha`, premultiplied.
const fn translucent(red: u8, green: u8, blue: u8, alpha: u8) -> Color {
    match Color::premultiplied(red, green, blue, alpha) {
        Some(color) => color,
        None => Color::TRANSPARENT,
    }
}

const OPAQUE: [Color; 4] = [
    Color::opaque(240, 240, 236),
    Color::opaque(200, 40, 30),
    Color::opaque(30, 90, 200),
    Color::opaque(20, 20, 60),
];

const TRANSLUCENT: [Color; 4] = [
    translucent(120, 24, 18, 160),
    translucent(16, 64, 140, 176),
    translucent(0, 64, 16, 128),
    translucent(7, 3, 11, 13),
];

/// A drawing command, or a group with its clip, its offset and its nodes.
#[derive(Clone, Debug)]
enum Node {
    Shape(Command),
    Group {
        rect: Rect,
        offset: Point,
        nodes: Vec<Node>,
    },
}

/// The kinds of change, each made at one random place.
#[derive(Clone, Copy, Debug)]
enum Change {
    Add,
    Remove,
    Recolor,
    Move,
    Swap,
    Group,
    Glyphs,
}

impl Change {
    const ALL: [Change; 7] = [
        Change::Add,
        Change::Remove,
        Change::Recolor,
        Change::Move,
        Change::Swap,
        Change::Group,
        Change::Glyphs,
    ];
}

/// Where the nodes of one list start, in whole pixels of its coordinates.
#[derive(Clone, Copy)]
struct Span {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// The nodes of a scene, some of which start or end beyond the canvas.
const CANVAS: Span = Span {
    left: -12,
    top: -8,
    right: WIDTH - 8,
    bottom: HEIGHT - 6,
};

impl Span {
    /// The nodes of a group, around the part of its coordinates that the
    /// clip shows.
    fn of_group(rect: Rect, offset: Point) -> Span {
        let left = (rect.origin().x.units() - offset.x.units()) / 64 - 8;
        let top = (rect.origin().y.units() - offset.y.units()) / 64 - 8;
        Span {
            left,
            top,
            right: left + rect.size().width().units() / 64 + 8,
            bottom: top + rect.size().height().units() / 64 + 8,
        }
    }
}

/// The path to a list of nodes, or to a node: the index in each list.
type Place = Vec<usize>;

/// Adds the places of the nodes under `nodes` for which `wanted` holds.
fn find(nodes: &[Node], wanted: fn(&Node) -> bool, at: &mut Place, found: &mut Vec<Place>) {
    for (index, node) in nodes.iter().enumerate() {
        at.push(index);
        if wanted(node) {
            found.push(at.clone());
        }
        if let Node::Group { nodes, .. } = node {
            find(nodes, wanted, at, found);
        }
        at.pop();
    }
}

/// The places of the nodes of `scene` for which `wanted` holds.
fn places(scene: &[Node], wanted: fn(&Node) -> bool) -> Vec<Place> {
    let mut found = Vec::new();
    find(scene, wanted, &mut Place::new(), &mut found);
    found
}

fn is_group(node: &Node) -> bool {
    matches!(node, Node::Group { .. })
}

fn is_run(node: &Node) -> bool {
    matches!(node, Node::Shape(Command::Glyphs { .. }))
}

/// The list at `place`, and where its nodes start.
fn list_at<'n>(scene: &'n mut Vec<Node>, place: &[usize]) -> Checked<(&'n mut Vec<Node>, Span)> {
    let mut nodes = scene;
    let mut span = CANVAS;
    for &index in place {
        let Some(Node::Group {
            rect,
            offset,
            nodes: inner,
        }) = nodes.get_mut(index)
        else {
            return Err(format!("no group at {place:?}"));
        };
        span = Span::of_group(*rect, *offset);
        nodes = inner;
    }
    Ok((nodes, span))
}

/// The node at `place`.
fn node_at<'n>(scene: &'n mut Vec<Node>, place: &[usize]) -> Checked<&'n mut Node> {
    let (&index, list) = place.split_last().ok_or("a place without an index")?;
    let (nodes, _) = list_at(scene, list)?;
    nodes
        .get_mut(index)
        .ok_or_else(|| format!("no node at {place:?}"))
}

/// The color of a drawing command.
fn color_of(command: &mut Command) -> Checked<&mut Color> {
    match command {
        Command::FillRect { color, .. }
        | Command::FillRoundedRect { color, .. }
        | Command::FillPath { color, .. }
        | Command::StrokePath { color, .. }
        | Command::Glyphs { color, .. } => Ok(color),
        other => Err(format!("{other:?} has no color")),
    }
}

/// Moves `command` by `dx` and `dy`.
fn shift(command: &mut Command, dx: Fx, dy: Fx) -> Checked {
    let by = |point: Point| {
        point
            .translated(dx, dy)
            .ok_or_else(|| failed("a point does not fit"))
    };
    match command {
        Command::FillRect { rect, .. } | Command::FillRoundedRect { rect, .. } => {
            *rect = Rect::new(by(rect.origin())?, rect.size());
        }
        Command::FillPath { path, .. } | Command::StrokePath { path, .. } => {
            let mut moved: Option<Path> = None;
            for element in path.elements() {
                match (*element, &mut moved) {
                    (PathElement::MoveTo(to), None) => moved = Some(Path::new(by(to)?)),
                    (PathElement::MoveTo(to), Some(path)) => {
                        path.move_to(by(to)?);
                    }
                    (PathElement::LineTo(to), Some(path)) => {
                        path.line_to(by(to)?);
                    }
                    (PathElement::QuadTo(control, to), Some(path)) => {
                        path.quad_to(by(control)?, by(to)?);
                    }
                    (PathElement::CubicTo(first, second, to), Some(path)) => {
                        path.cubic_to(by(first)?, by(second)?, by(to)?);
                    }
                    (PathElement::Close, Some(path)) => {
                        path.close();
                    }
                    (_, None) => return Err(failed("a path without a start")),
                }
            }
            *path = moved.ok_or_else(|| failed("an empty path"))?;
        }
        Command::Glyphs { glyphs, .. } => {
            for glyph in glyphs {
                glyph.origin = by(glyph.origin)?;
            }
        }
        other => return Err(format!("{other:?} does not move")),
    }
    Ok(())
}

/// The random scenes and their changes.
impl SplitMix64 {
    /// An index below `count`, which is not 0.
    fn index(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }

    fn one_of<T: Clone>(&mut self, values: &[T]) -> T {
        values[self.index(values.len())].clone()
    }

    /// Whether 1 of `count` draws holds.
    fn once_in(&mut self, count: usize) -> bool {
        self.index(count) == 0
    }

    /// A value from `low` to `high`, both included.
    fn signed(&mut self, low: i32, high: i32) -> i32 {
        low + self.index((high - low + 1) as usize) as i32
    }

    /// `pixels`, and in half of the draws a part of a pixel more.
    fn about(&mut self, pixels: i32) -> Fx {
        if self.once_in(2) {
            scenes::fx(pixels, 0)
        } else {
            self.between_pixels(pixels)
        }
    }

    /// Between `pixels` and the next whole pixel, and on neither.
    fn between_pixels(&mut self, pixels: i32) -> Fx {
        let units = self.signed(1, 63);
        scenes::fx(pixels, units)
    }

    /// A point in the box of `width` by `height` pixels at `x`, `y`.
    fn point(&mut self, (x, y): (i32, i32), (width, height): (i32, i32)) -> Point {
        let (dx, dy) = (self.signed(0, width), self.signed(0, height));
        Point::new(self.about(x + dx), self.about(y + dy))
    }

    fn color(&mut self) -> Color {
        self.one_of(&[OPAQUE, TRANSLUCENT].concat())
    }

    /// A shape of one of four kinds that starts in `span`.
    fn shape(&mut self, kind: usize, span: Span, color: Color) -> Command {
        let at = (
            self.signed(span.left, span.right),
            self.signed(span.top, span.bottom),
        );
        let size = (self.signed(4, 56), self.signed(4, 28));
        let rect = Rect::new(
            Point::new(self.about(at.0), self.about(at.1)),
            Size::new(self.about(size.0), self.about(size.1)).unwrap_or_default(),
        );
        match kind {
            0 => Command::FillRect { rect, color },
            1 => {
                let pixels = self.signed(0, 12);
                let radius = self.about(pixels);
                Command::FillRoundedRect {
                    rect,
                    radius,
                    color,
                }
            }
            2 => {
                let mut path = Path::new(self.point(at, size));
                path.line_to(self.point(at, size))
                    .quad_to(self.point(at, size), self.point(at, size))
                    .cubic_to(
                        self.point(at, size),
                        self.point(at, size),
                        self.point(at, size),
                    );
                if self.once_in(2) {
                    // A second subpath that may cut a hole into the first.
                    path.move_to(self.point(at, size))
                        .line_to(self.point(at, size))
                        .line_to(self.point(at, size))
                        .close();
                }
                Command::FillPath { path, color }
            }
            _ => {
                let pixels = self.signed(0, 5);
                Command::StrokePath {
                    path: self.line(at, size),
                    width: self.about(pixels),
                    join: self.one_of(&[Join::Miter, Join::Round, Join::Bevel]),
                    cap: self.one_of(&[Cap::Butt, Cap::Round, Cap::Square]),
                    color,
                }
            }
        }
    }

    /// The path of a stroke: through random points, a sharp corner, which a
    /// miter join extends far, or a cubic segment that turns back on itself.
    fn line(&mut self, at: (i32, i32), size: (i32, i32)) -> Path {
        let start = self.point(at, size);
        let mut path = Path::new(start);
        let units = |value: i32| Fx::from_units(value);
        let (x, y) = (start.x.units(), start.y.units());
        match self.index(3) {
            0 => {
                path.line_to(self.point(at, size))
                    .quad_to(self.point(at, size), self.point(at, size))
                    .cubic_to(
                        self.point(at, size),
                        self.point(at, size),
                        self.point(at, size),
                    );
                if self.once_in(2) {
                    path.close();
                }
            }
            1 => {
                // The corner has 14 to 32 degrees; below 29 a miter would
                // reach too far and is a bevel.
                let (long, rise) = (size.0 * 64, size.0 * self.signed(16, 40));
                path.line_to(Point::new(units(x + long), units(y)))
                    .line_to(Point::new(units(x), units(y + rise)));
            }
            _ => {
                let turn = |part: i32| Point::new(units(x + size.0 * part), units(y));
                path.cubic_to(turn(96), turn(-32), turn(64));
            }
        }
        path
    }

    /// A run of test glyphs that starts in `span`.
    fn run(&mut self, span: Span) -> Node {
        let left = self.signed(span.left, span.right);
        let base = self.signed(span.top + 8, span.bottom + 8);
        let glyphs = (0..self.signed(2, 5))
            .map(|index| Glyph {
                id: self.one_of(&GLYPHS),
                origin: Point::new(self.about(left + 9 * index), self.about(base)),
            })
            .collect();
        Node::Shape(Command::Glyphs {
            font: FONT,
            size: SIZE,
            color: self.color(),
            glyphs,
        })
    }

    /// The clip and the offset of a group that starts in `span`. No edge of
    /// the clip lies on a whole pixel.
    fn frame(&mut self, span: Span) -> (Rect, Point) {
        let (x, y) = (
            self.signed(span.left, span.right),
            self.signed(span.top, span.bottom),
        );
        let (left, top) = (self.between_pixels(x), self.between_pixels(y));
        let (right, bottom) = (x + self.signed(24, 90), y + self.signed(12, 36));
        let (right, bottom) = (self.between_pixels(right), self.between_pixels(bottom));
        let size = Size::new(
            Fx::from_units(right.units() - left.units()),
            Fx::from_units(bottom.units() - top.units()),
        );
        let (dx, dy) = (self.signed(-20, 20), self.signed(-10, 10));
        (
            Rect::new(Point::new(left, top), size.unwrap_or_default()),
            Point::new(self.about(dx), self.about(dy)),
        )
    }

    /// A group with glyphs, some shapes and, when it is not `nested`, a
    /// nested group.
    fn group(&mut self, span: Span, nested: bool) -> Node {
        let (rect, offset) = self.frame(span);
        let inside = Span::of_group(rect, offset);
        let mut nodes = Vec::new();
        for _ in 0..self.signed(2, 4) {
            let (kind, color) = (self.index(4), self.color());
            nodes.push(Node::Shape(self.shape(kind, inside, color)));
        }
        nodes.push(self.run(inside));
        if !nested {
            nodes.push(self.group(inside, true));
        }
        Node::Group {
            rect,
            offset,
            nodes,
        }
    }

    /// A node for the list of `span` inside `depth` groups. Glyphs are only
    /// drawn in groups, since a changed run outside every group gives the
    /// whole canvas.
    fn node(&mut self, span: Span, depth: usize) -> Node {
        match (self.index(6), depth) {
            (5, 0) => self.group(span, false),
            (5, _) => self.run(span),
            (kind, _) => {
                let color = self.color();
                Node::Shape(self.shape(kind % 4, span, color))
            }
        }
    }

    /// A scene: an opaque ground, whole or of two halves of which one starts
    /// at no multiple of 128 pixels, a translucent shape of each kind, a
    /// group, and more of all of them.
    fn scene(&mut self) -> Vec<Node> {
        let ground = |x, width, color| {
            let rect = scenes::rect(x, 0, width, HEIGHT);
            Node::Shape(Command::FillRect { rect, color })
        };
        let mut scene = vec![if self.once_in(2) {
            ground(0, WIDTH, self.one_of(&OPAQUE))
        } else {
            ground(0, WIDTH / 2, self.one_of(&OPAQUE))
        }];
        if self.once_in(2) {
            scene.push(ground(WIDTH / 2, WIDTH / 2, self.one_of(&OPAQUE)));
        }
        for kind in 0..4 {
            let color = self.one_of(&TRANSLUCENT);
            scene.push(Node::Shape(self.shape(kind, CANVAS, color)));
        }
        scene.push(self.group(CANVAS, false));
        for _ in 0..self.signed(6, 12) {
            scene.push(self.node(CANVAS, 0));
        }
        scene
    }

    /// Changes `scene` at one place. The first node, the ground, is only
    /// ever recolored. A scene that has lost its last group or run gets a
    /// new group.
    fn change(&mut self, scene: &mut Vec<Node>, change: Change) -> Checked {
        let ground: Place = vec![0];
        let not_ground = |place: &Place| *place != ground;
        match change {
            Change::Add => {
                let mut lists = places(scene, is_group);
                lists.push(Place::new());
                let list = self.one_of(&lists);
                let (nodes, span) = list_at(scene, &list)?;
                let node = self.node(span, list.len());
                let first = usize::from(list.is_empty());
                let index = first + self.index(nodes.len() + 1 - first);
                nodes.insert(index, node);
            }
            Change::Remove => {
                let mut nodes = places(scene, |_| true);
                nodes.retain(not_ground);
                if !nodes.is_empty() {
                    let place = self.one_of(&nodes);
                    let (&index, list) = place.split_last().ok_or("no index")?;
                    list_at(scene, list)?.0.remove(index);
                }
            }
            Change::Recolor => {
                let place = self.one_of(&places(scene, |node| !is_group(node)));
                if let Node::Shape(command) = node_at(scene, &place)? {
                    let color = color_of(command)?;
                    let all = [OPAQUE, TRANSLUCENT].concat();
                    let now = all.iter().position(|other| other == color).unwrap_or(0);
                    // Any color but the one it has.
                    *color = all[(now + 1 + self.index(all.len() - 1)) % all.len()];
                }
            }
            Change::Move => {
                let mut shapes = places(scene, |node| !is_group(node));
                shapes.retain(not_ground);
                if !shapes.is_empty() {
                    let place = self.one_of(&shapes);
                    let (dx, dy) = (self.signed(-24, 24), self.signed(-8, 8));
                    if let Node::Shape(command) = node_at(scene, &place)? {
                        shift(command, self.about(dx), self.about(dy))?;
                    }
                }
            }
            Change::Swap => {
                let mut lists = places(scene, is_group);
                lists.push(Place::new());
                let list = self.one_of(&lists);
                let (nodes, _) = list_at(scene, &list)?;
                let first = usize::from(list.is_empty());
                if nodes.len() >= first + 2 {
                    let index = first + self.index(nodes.len() - first - 1);
                    nodes.swap(index, index + 1);
                }
            }
            Change::Group => {
                let groups = places(scene, is_group);
                if groups.is_empty() {
                    scene.push(self.group(CANVAS, false));
                } else {
                    let place = self.one_of(&groups);
                    let edges = self.once_in(2);
                    let by = (self.signed(-12, 12), self.signed(-6, 6));
                    let by = Point::new(self.about(by.0), self.about(by.1));
                    if let Node::Group { rect, offset, .. } = node_at(scene, &place)? {
                        let longer =
                            |side: Fx, by: Fx| Fx::from_units((side.units() + by.units()).max(0));
                        if edges {
                            let size = Size::new(
                                longer(rect.size().width(), by.x),
                                longer(rect.size().height(), by.y),
                            );
                            *rect = Rect::new(rect.origin(), size.unwrap_or_default());
                        } else {
                            *offset = offset
                                .translated(by.x, by.y)
                                .ok_or_else(|| failed("an offset does not fit"))?;
                        }
                    }
                }
            }
            Change::Glyphs => {
                let runs = places(scene, is_run);
                if runs.is_empty() {
                    scene.push(self.group(CANVAS, false));
                } else {
                    let place = self.one_of(&runs);
                    if let Node::Shape(Command::Glyphs { glyphs, .. }) = node_at(scene, &place)? {
                        let index = self.index(glyphs.len());
                        let now = glyphs[index].id;
                        let others: Vec<_> = GLYPHS.into_iter().filter(|&id| id != now).collect();
                        glyphs[index].id = self.one_of(&others);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Appends the commands of `nodes`.
fn append(nodes: &[Node], list: &mut ListBuilder) -> Checked {
    for node in nodes {
        match node {
            Node::Shape(command) => list.push(command.clone()).map_err(failed)?,
            Node::Group {
                rect,
                offset,
                nodes,
            } => {
                let (rect, offset) = (*rect, *offset);
                list.push(Command::PushClip { rect, offset })
                    .map_err(failed)?;
                append(nodes, list)?;
                list.push(Command::PopClip).map_err(failed)?;
            }
        }
    }
    Ok(())
}

/// The display list of `nodes`.
fn listed(nodes: &[Node]) -> Checked<DisplayList> {
    let mut list = ListBuilder::new();
    append(nodes, &mut list)?;
    list.finish().map_err(failed)
}

/// Draws display lists on the canvas, with a mask of every test glyph at
/// every step.
struct Canvas {
    rasterizer: VelloRasterizer,
    glyphs: TestGlyphs,
    desc: BufferDesc,
}

impl Canvas {
    fn new() -> Checked<Canvas> {
        let mut rasterizer = VelloRasterizer::new();
        let keys: Vec<GlyphKey> = GLYPHS
            .iter()
            .flat_map(|&glyph| Step::ALL.map(|step| glyphs::key(glyph, step)))
            .collect();
        let glyphs = TestGlyphs::filled(&mut rasterizer, &keys)?;
        Ok(Canvas {
            rasterizer,
            glyphs,
            desc: scenes::canvas(WIDTH as u32, HEIGHT as u32)?,
        })
    }

    /// The bytes of `list` drawn inside `damage` over the frame `before`.
    fn over(&mut self, before: &[u8], list: &DisplayList, damage: &Damage) -> Checked<Vec<u8>> {
        let mut target = RenderTarget::from_bytes(self.desc, before.to_vec())
            .ok_or_else(|| failed("the target"))?;
        self.rasterizer
            .render(list, damage, &self.glyphs, &ImageStore::EMPTY, &mut target)
            .map_err(failed)?;
        Ok(target.into_parts().1)
    }

    /// The bytes of `list` drawn whole.
    fn whole(&mut self, list: &DisplayList) -> Checked<Vec<u8>> {
        let mut whole = Damage::new(self.desc);
        whole.add(0, 0, WIDTH as u32, HEIGHT as u32);
        // Bytes that no list draws, so that a pixel left out shows.
        let before = vec![0x5A; self.desc.byte_len() as usize];
        self.over(&before, list, &whole)
    }

    /// The update region from `old` to `new`, with nothing pending.
    fn region(&self, old: &DisplayList, new: &DisplayList) -> Damage {
        update_region(old, new, &Damage::new(self.desc), self.desc)
    }

    /// The pixel and the two values where `a` and `b` differ first, and how
    /// many bytes differ.
    fn difference(a: &[u8], b: &[u8]) -> Option<String> {
        let count = a.iter().zip(b).filter(|(a, b)| a != b).count();
        let first = a.iter().zip(b).position(|(a, b)| a != b)?;
        let pixel = first / 4;
        let (x, y) = (pixel % WIDTH as usize, pixel / WIDTH as usize);
        let (partial, whole) = (&a[pixel * 4..pixel * 4 + 4], &b[pixel * 4..pixel * 4 + 4]);
        Some(format!(
            "{count} bytes, first at ({x}, {y}): {partial:?}, whole {whole:?}"
        ))
    }
}

#[test]
fn drawing_only_the_update_region_of_random_changes_equals_a_whole_redraw() -> Checked {
    let mut canvas = Canvas::new()?;
    let area = u64::from(canvas.desc.width()) * u64::from(canvas.desc.height());
    let (mut partial, mut empty) = (0, 0);
    let mut made = [0; Change::ALL.len()];
    for number in 0..CHANGE_GROUPS / GROUPS_PER_SCENE {
        let seed = SCENE_SEED + number;
        let mut random = SplitMix64(seed);
        let mut scene = random.scene();
        let mut old = listed(&scene)?;
        let mut before = canvas.whole(&old)?;
        for group in 0..GROUPS_PER_SCENE {
            let mut changes = Vec::new();
            for _ in 0..random.signed(1, 3) {
                let kind = random.index(Change::ALL.len());
                made[kind] += 1;
                random.change(&mut scene, Change::ALL[kind])?;
                changes.push(Change::ALL[kind]);
            }
            let new = listed(&scene)?;
            let region = canvas.region(&old, &new);
            let redrawn = canvas.over(&before, &new, &region)?;
            let whole = canvas.whole(&new)?;
            assert_eq!(
                Canvas::difference(&redrawn, &whole),
                None,
                "seed {seed:#x}, group {group}, {changes:?}, {region:?}"
            );
            let drawn: u64 = region
                .rects()
                .iter()
                .map(|rect| u64::from(rect.width()) * u64::from(rect.height()))
                .sum();
            partial += usize::from(drawn < area);
            empty += usize::from(drawn == 0);
            (old, before) = (new, whole);
        }
    }
    assert!(made.iter().all(|&count| count >= 200), "{made:?}");
    assert_eq!((partial, empty), PARTIAL_GROUPS, "changes {made:?}");
    Ok(())
}

/// An opaque ground and `more` over it.
fn grounded(more: &[Command]) -> Checked<DisplayList> {
    let ground = Command::FillRect {
        rect: scenes::rect(0, 0, WIDTH, HEIGHT),
        color: OPAQUE[0],
    };
    let mut nodes = vec![Node::Shape(ground)];
    nodes.extend(more.iter().cloned().map(Node::Shape));
    listed(&nodes)
}

#[test]
fn a_region_without_the_old_box_leaves_the_old_drawing_behind() -> Checked {
    let mut canvas = Canvas::new()?;
    let at = |x| Command::FillRect {
        rect: scenes::rect(x, 10, 20, 20),
        color: OPAQUE[1],
    };
    let (old, new) = (grounded(&[at(20)])?, grounded(&[at(300)])?);
    let (before, whole) = (canvas.whole(&old)?, canvas.whole(&new)?);
    // The old list without the rectangle that moves: its old box is
    // forgotten, and the comparison with the whole redraw finds it.
    let forgotten = canvas.region(&grounded(&[])?, &new);
    let redrawn = canvas.over(&before, &new, &forgotten)?;
    assert!(Canvas::difference(&redrawn, &whole).is_some());

    let region = canvas.region(&old, &new);
    let redrawn = canvas.over(&before, &new, &region)?;
    assert_eq!(Canvas::difference(&redrawn, &whole), None);
    Ok(())
}

/// The rasterizer flattens this segment to a line that rises a small part
/// of a pixel above all four of its points, into the row above them.
#[test]
fn a_curve_that_leaves_the_box_of_its_points_is_redrawn_whole() -> Checked {
    let mut canvas = Canvas::new()?;
    let at = |x, y| Point::new(Fx::from_units(x), Fx::from_units(16 * 64 + y));
    let mut path = Path::new(at(13914, 0));
    path.cubic_to(at(8807, 0), at(11456, 0), at(21823, 897))
        .line_to(at(21823, 1024))
        .line_to(at(13914, 1024))
        .close();
    let color = Color::opaque(0, 0, 0);
    let (without, with) = (
        grounded(&[])?,
        grounded(&[Command::FillPath { path, color }])?,
    );
    // The row above all of the points is touched, so a region that began
    // with the box of the points would leave it out.
    let row = 15 * WIDTH as usize * 4..16 * WIDTH as usize * 4;
    let ground = canvas.whole(&without)?;
    assert_ne!(canvas.whole(&with)?[row.clone()], ground[row]);
    for (old, new) in [(&without, &with), (&with, &without)] {
        let region = canvas.region(old, new);
        assert_eq!(region.rects().first().map(|rect| rect.y()), Some(15));
        let (before, whole) = (canvas.whole(old)?, canvas.whole(new)?);
        let redrawn = canvas.over(&before, new, &region)?;
        assert_eq!(Canvas::difference(&redrawn, &whole), None);
    }
    Ok(())
}

/// The rasterizer rounds a translucent color differently in the last rows of
/// tiles under a clip that covers the canvas than without a clip, so the two
/// are a change.
#[test]
fn a_clip_that_covers_the_canvas_is_a_change() -> Checked {
    let mut canvas = Canvas::new()?;
    let at = |x, y| Point::new(scenes::fx(x, 21), scenes::fx(y, 43));
    let mut path = Path::new(at(100, 8));
    path.cubic_to(at(190, 2), at(150, 60), at(240, 30))
        .line_to(at(120, 60))
        .close();
    let color = TRANSLUCENT[0];
    let path = Command::FillPath { path, color };
    let clip = Command::PushClip {
        rect: scenes::rect(0, 0, WIDTH, HEIGHT),
        offset: Point::default(),
    };
    let (open, clipped) = (
        grounded(std::slice::from_ref(&path))?,
        grounded(&[clip, path, Command::PopClip])?,
    );
    assert_ne!(canvas.whole(&open)?, canvas.whole(&clipped)?);
    for (old, new) in [(&open, &clipped), (&clipped, &open)] {
        let region = canvas.region(old, new);
        assert!(!region.is_empty());
        let (before, whole) = (canvas.whole(old)?, canvas.whole(new)?);
        let redrawn = canvas.over(&before, new, &region)?;
        assert_eq!(Canvas::difference(&redrawn, &whole), None);
    }
    Ok(())
}

/// A clip inside an equal one leaves the same rectangle, so the two lists
/// are no change, and the edges inside a pixel must not count twice.
#[test]
fn a_clip_inside_an_equal_clip_is_no_change() -> Checked {
    let mut canvas = Canvas::new()?;
    let at = |x, y| Point::new(scenes::fx(x, 32), scenes::fx(y, 32));
    let size = Size::new(scenes::fx(60, 0), scenes::fx(30, 0)).ok_or_else(|| failed("a size"))?;
    let clip = Command::PushClip {
        rect: Rect::new(at(10, 6), size),
        offset: Point::default(),
    };
    let mut path = Path::new(at(4, 2));
    path.cubic_to(at(40, 2), at(30, 40), at(90, 30))
        .line_to(at(4, 45))
        .close();
    let drawn = [
        Command::FillPath {
            path,
            color: TRANSLUCENT[0],
        },
        Command::FillRect {
            rect: scenes::rect(0, 20, WIDTH, 10),
            color: TRANSLUCENT[1],
        },
    ];
    let within = |depth| {
        let mut commands = vec![clip.clone(); depth];
        commands.extend(drawn.iter().cloned());
        commands.extend(vec![Command::PopClip; depth]);
        grounded(&commands)
    };
    let (once, twice) = (within(1)?, within(2)?);
    assert!(canvas.region(&once, &twice).is_empty());
    let frame = canvas.whole(&once)?;
    assert_eq!(Canvas::difference(&canvas.whole(&twice)?, &frame), None);
    // The left edge of the clip covers half of the pixels of column 10, in
    // the row of the path alone and in the row of both.
    for y in [15, 25] {
        let pixel = |x: usize| {
            let start = (y * WIDTH as usize + x) * 4;
            &frame[start..start + 4]
        };
        assert_ne!(pixel(10), pixel(9), "row {y}");
        assert_ne!(pixel(10), pixel(12), "row {y}");
    }
    Ok(())
}

/// Scratch: which point-symmetric curves are drawn at all.
#[test]
fn scratch_curves_that_vanish() -> Checked {
    let mut canvas = Canvas::new()?;
    let ground = canvas.whole(&grounded(&[])?)?;
    // Width, first control distance and height, in 1/64 pixel.
    let mut lost = 0;
    let mut report = |canvas: &mut Canvas, name: &str, points: [(i32, i32); 4]| -> Checked<bool> {
        let at = |(x, y): (i32, i32)| Point::new(Fx::from_units(x), Fx::from_units(y));
        let mut path = Path::new(at(points[0]));
        path.cubic_to(at(points[1]), at(points[2]), at(points[3]))
            .line_to(at((points[0].0, points[3].1)))
            .close();
        let color = OPAQUE[1];
        let frame = canvas.whole(&grounded(&[Command::FillPath { path, color }])?)?;
        let drawn = frame != ground;
        println!("{name}: {points:?} drawn: {drawn}");
        Ok(drawn)
    };
    let px = |x: i32, y: i32| (x * 64, y * 64);
    for (name, points) in [
        ("the example", [px(0, 0), px(8, 0), px(8, 145), px(16, 145)]),
        (
            "one pixel lower",
            [px(0, 0), px(8, 0), px(8, 146), px(16, 146)],
        ),
        (
            "one unit lower",
            [
                px(0, 0),
                px(8, 0),
                (8 * 64, 145 * 64 + 1),
                (16 * 64, 145 * 64 + 1),
            ],
        ),
        ("0.75, 3", [(0, 0), (48, 0), (16, 192), (64, 192)]),
        ("twice", [(0, 0), (96, 0), (32, 384), (128, 384)]),
        ("4 times", [(0, 0), (192, 0), (64, 768), (256, 768)]),
        ("8 times", [(0, 0), (384, 0), (128, 1536), (512, 1536)]),
        ("16 times", [(0, 0), (768, 0), (256, 3072), (1024, 3072)]),
    ] {
        if !report(&mut canvas, name, points)? {
            lost += 1;
        }
    }
    println!("lost {lost}");
    Ok(())
}
