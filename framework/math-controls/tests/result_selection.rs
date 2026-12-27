//! The part of a result that is selected: what the arrow keys go to, the ground
//! behind it on one line and on several, over a mark, in a cell of a piecewise
//! value and behind text, how it comes into view, and what it becomes when the
//! result changes. Then the five looks of a result, and an exact result with an
//! approximate one below it.

mod support;

use kosmo_controls::ScrollStep;
use kosmo_math_controls::{Exact, OmissionStep, ResultReading, ResultView};
use kosmo_math_model::display::{Answer, Content, DisplayItem, ErrorKind, ValueKind};
use kosmo_math_model::presentation::ResultRole;
use kosmo_math_model::version::{SettingsVersion, Versions};
use kosmo_math_model::{Origin, Place, Start};
use kosmo_platform::accesskit::{NodeId, Role};
use kosmo_render::{Color, Command, FontId};
use kosmo_text::{FontSet, MATH, SANS};
use kosmo_types::{Fx, KeyMeaning, NamedKey, Point, Rect};
use kosmo_ui::{
    Appearance, ColorToken, ContrastMode, Event, FontTier, Locale, Output, Shown, TOKENS, Tokens,
};
use support::results::{conditioned, division_by_zero, iteration_limit, one_half};
use support::{Calc, Checked, Ran, SURFACE, Shows, font_set, grounds, press};

const INNER: NamedKey = NamedKey::DOWN;
const OUTER: NamedKey = NamedKey::UP;
const NEXT: NamedKey = NamedKey::RIGHT;
const PREVIOUS: NamedKey = NamedKey::LEFT;

/// The value `text` of the versions (0, 0, 0).
fn value(text: impl Into<String>) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Value(text.into()),
    }
}

/// The value `text` of the kind `kind`.
fn of_kind(kind: ValueKind, text: &str) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind,
            text: text.to_string(),
            condition: None,
            assumptions: None,
        }),
    }
}

/// A window that shows a result with the focus in it.
struct Window {
    ran: Ran,
    output: Output,
    fonts: FontSet,
    item: DisplayItem,
}

impl Window {
    /// The window of `width` × `height` pixels that shows `item` with the whole
    /// value selected.
    fn new(item: DisplayItem, [width, height]: [u32; 2]) -> Checked<Window> {
        let mut app = Calc::with_result(item.clone(), Versions::default(), Shows::ResultInScrolls)?;
        app.reads = true;
        if !app.reading.select_value(&item) {
            return Err("no value".to_string());
        }
        let mut fonts = font_set()?;
        let (ran, output) = Ran::first_on(app, width, height, &mut fonts)?;
        Ok(Window {
            ran,
            output,
            fonts,
            item,
        })
    }

    /// Presses `key` and draws the window.
    fn press(&mut self, key: NamedKey) -> Checked {
        self.round(vec![press(KeyMeaning::Named(key))])
    }

    /// Draws the window again after the application changed.
    fn draw(&mut self) -> Checked {
        self.ran.runtime.mark_view_dirty();
        self.round(Vec::new())
    }

    /// Runs a round with `events`, and keeps what it drew if anything changed.
    fn round(&mut self, events: Vec<Event>) -> Checked {
        let output = self.ran.round(events, &mut self.fonts)?;
        if !output.frames.is_empty() {
            self.output.frames = output.frames;
        }
        if !output.accessibility.is_empty() {
            self.output.accessibility = output.accessibility;
        }
        Ok(())
    }

    /// What is selected: which part of the result, and its text.
    fn selected(&self) -> Checked<(ResultRole, String)> {
        let range = self.ran.app.reading.selected().ok_or("nothing selected")?;
        let parts = self.item.parts().map_err(support::failed)?;
        let part = parts.iter().find(|part| part.role() == range.role);
        let text = part.and_then(|part| part.block().text_of(range.fragment));
        Ok((range.role, text.ok_or("no text")?.to_string()))
    }

    fn text(&self) -> Checked<String> {
        Ok(self.selected()?.1)
    }

    fn grounds(&self) -> Checked<Vec<Rect>> {
        grounds(&self.output, &self.ran.tokens)
    }

    /// The places of the glyphs of the font `font`, moved by the clips around them.
    fn glyphs(&self, font: FontId) -> Checked<Vec<Point>> {
        let [(_, list, _)] = self.output.frames.as_slice() else {
            return Err(format!("{} frames", self.output.frames.len()));
        };
        let mut at = vec![Point::default()];
        let mut places = Vec::new();
        for command in list.commands() {
            let last = at.last().copied().unwrap_or_default();
            match command {
                Command::PushClip { offset, .. } => {
                    at.push(last.translated(offset.x, offset.y).ok_or("an offset")?);
                }
                Command::PopClip => {
                    at.pop();
                }
                Command::Glyphs {
                    font: own, glyphs, ..
                } if *own == font => {
                    for glyph in glyphs {
                        let place = glyph.origin.translated(last.x, last.y);
                        places.push(place.ok_or("a place")?);
                    }
                }
                _ => {}
            }
        }
        Ok(places)
    }

    /// How many glyphs of `font` stand on the ground, each a pixel above its
    /// baseline.
    fn on_ground(&self, font: FontId) -> Checked<usize> {
        let grounds = self.grounds()?;
        let is_on = |place: &Point| {
            let place = place.translated(Fx::ZERO, Fx::from_units(-64));
            let holds = |rect: &Rect| place.and_then(|place| rect.contains(place)) == Some(true);
            grounds.iter().filter(|rect| holds(rect)).count()
        };
        Ok(self.glyphs(font)?.iter().map(is_on).sum())
    }

    /// How far the scroll views are scrolled: down and to the side.
    fn scrolled(&self) -> Checked<[Fx; 2]> {
        let laid = self.ran.runtime.layout(SURFACE).ok_or("no layout")?;
        let [below, aside, _] = laid.boxes() else {
            return Err(format!("{} boxes", laid.boxes().len()));
        };
        Ok([below.scroll.y, aside.scroll.x])
    }

    /// Whether the whole ground is in the window.
    fn is_in_view(&self) -> Checked<bool> {
        let (width, height) = (self.ran.width as i32 * 64, self.ran.height as i32 * 64);
        let grounds = self.grounds()?;
        let is_inside = |rect: &Rect| {
            let (x, y) = (rect.origin().x.units(), rect.origin().y.units());
            let (right, bottom) = (rect.size().width().units(), rect.size().height().units());
            x >= 0 && y >= 0 && x + right <= width && y + bottom <= height
        };
        Ok(!grounds.is_empty() && grounds.iter().all(is_inside))
    }

    /// The role, the name and the value of the node of the result, and the colour of
    /// its text.
    fn look(&self) -> Checked<(Role, String, String, Option<ColorToken>)> {
        let id = self.ran.result()?;
        let tree = self.ran.runtime.tree();
        let Some(support::Part::Result(view)) = tree.control(id) else {
            return Err("no result view".to_string());
        };
        let nodes = self
            .output
            .accessibility
            .iter()
            .flat_map(|(_, update)| &update.nodes);
        let mut nodes = nodes.filter(|(own, _)| *own == NodeId(id.to_bits()));
        let (_, node) = nodes.next().ok_or("no node")?;
        let text = |text: Option<&str>| text.unwrap_or_default().to_string();
        Ok((
            node.role(),
            text(node.label()),
            text(node.value()),
            view.color(),
        ))
    }
}

/// The width of `rect`.
fn width(rect: &Rect) -> i32 {
    rect.size().width().units()
}

#[test]
fn a_part_on_several_lines_has_a_ground_on_each_of_them() -> Checked {
    // Ten factors, and one more term.
    let letters: Vec<String> = ('a'..='j').map(String::from).collect();
    let text = format!("{} + z", letters.join("*"));
    let mut window = Window::new(value(&text), [90, 400])?;
    assert_eq!(window.text()?, text);
    let whole = window.grounds()?;
    assert_eq!(whole.len(), 3, "{whole:?}");
    // The rectangles are below each other, and the whole formula stands on them.
    let ends = |rect: &Rect| {
        let top = rect.origin().y.units();
        (top, top + rect.size().height().units())
    };
    assert!(
        whole
            .windows(2)
            .all(|two| ends(&two[0]).1 <= ends(&two[1]).0)
    );
    let glyphs = window.glyphs(MATH)?.len();
    assert_eq!(window.on_ground(MATH)?, glyphs);

    // The product goes over the same lines, without the sum's sign and last term.
    window.press(INNER)?;
    assert_eq!(window.text()?, letters.join("*"));
    let product = window.grounds()?;
    assert!(product.len() >= 2, "{product:?}");
    assert!(window.on_ground(MATH)? < glyphs);
    assert_eq!(product[0], whole[0]);
    // One factor of it is on one line.
    window.press(INNER)?;
    assert_eq!(window.text()?, "a");
    assert_eq!((window.grounds()?.len(), window.on_ground(MATH)?), (1, 1));
    Ok(())
}

#[test]
fn a_part_on_very_many_lines_has_one_ground_behind_those_in_the_middle() -> Checked {
    // Each of the 40 terms, which are all shown, fills a line.
    let item = value(vec!["abcdefgh"; 40].join(" + "));
    let mut window = Window::new(item.clone(), [80, 400])?;
    while window.ran.app.reading.step(&item, OmissionStep::More) {}
    window.draw()?;
    assert_eq!(window.ran.app.reading.omissions(&item), []);
    let grounds = window.grounds()?;
    assert_eq!(grounds.len(), 32);
    // Each of them but the one in the middle is a line high.
    let height = |rect: &Rect| rect.size().height().units();
    let middle = height(&grounds[30]);
    for (at, rect) in grounds.iter().enumerate() {
        assert!(at == 30 || 3 * height(rect) < middle, "{at}: {rect:?}");
    }
    assert_eq!(window.on_ground(MATH)?, window.glyphs(MATH)?.len());
    Ok(())
}

#[test]
fn the_ground_of_very_many_lines_is_not_behind_what_stands_beside_the_part() -> Checked {
    // The product begins behind `z +` and ends before `+ y`, in the same lines.
    let factors = vec!["abcdefgh"; 40].join("*");
    let product = format!("a*{factors}*b");
    let item = value(format!("z + {product} + y"));
    let mut window = Window::new(item.clone(), [100, 400])?;
    while window.ran.app.reading.step(&item, OmissionStep::More) {}
    window.ran.app.reading.select_value(&item);
    window.press(INNER)?;
    window.press(NEXT)?;
    window.press(NEXT)?;
    assert_eq!(window.text()?, product);
    let grounds = window.grounds()?;
    assert_eq!(grounds.len(), 32);
    let glyphs = window.glyphs(MATH)?;
    let (first, last) = (glyphs[0], glyphs[glyphs.len() - 1]);
    for (beside, line) in [(first, grounds[0]), (last, grounds[31])] {
        let top = line.origin().y;
        let bottom = top.checked_add(line.size().height()).ok_or("an edge")?;
        assert!(top < beside.y && beside.y <= bottom, "{beside:?} {line:?}");
    }
    // The letters `z` and `y` and the two signs are on no ground, all others are.
    assert_eq!(window.on_ground(MATH)?, glyphs.len() - 4);
    Ok(())
}

#[test]
fn a_mark_is_a_part_that_opens_where_it_is_selected() -> Checked {
    let sum: Vec<String> = (0..41).map(|k| format!("x{k}")).collect();
    let item = value(sum.join(" + "));
    let mut window = Window::new(item.clone(), [2_000, 100])?;
    window.press(INNER)?;
    // Beside the mark another part has no name of a place, and it stays selected when
    // the place opens and closes.
    assert_eq!(window.text()?, "x0");
    for step in [OmissionStep::More, OmissionStep::Less] {
        assert!(window.ran.app.reading.step(&item, step));
        window.draw()?;
        assert_eq!(window.text()?, "x0");
        assert_eq!(window.ran.app.reading.omission(), None);
    }
    // Five terms with the signs behind them, and then the mark.
    for _ in 0..10 {
        assert_eq!(window.ran.app.reading.omission(), None);
        window.press(NEXT)?;
    }
    let left_out = |window: &Window| -> Vec<usize> {
        let omissions = window.ran.app.reading.omissions(&item);
        omissions.iter().map(|omission| omission.count()).collect()
    };
    assert_eq!(left_out(&window), [31]);
    let first = &window.ran.app.reading.omissions(&item)[0];
    assert_eq!(window.ran.app.reading.omission(), Some(first.id()));
    // It is the same as with the key that goes to the marks.
    let mut other = ResultReading::new();
    other.step(&item, OmissionStep::Next);
    assert_eq!(window.ran.app.reading.selected(), other.selected());
    assert_eq!(window.text()?, sum[5..36].join(" + "));
    // The ground is behind the mark and the number beside it.
    let mark = window.grounds()?;
    assert_eq!(mark.len(), 1);
    assert!(window.on_ground(MATH)? + window.on_ground(SANS)? >= "31 terms".len());

    // The step to the next part leads away from the mark, and so does the whole value.
    let at_mark = window.ran.app.reading.clone();
    window.press(NEXT)?;
    assert_eq!(window.text()?, "+");
    assert_eq!(window.ran.app.reading.omission(), None);
    window.ran.app.reading = at_mark.clone();
    assert!(window.ran.app.reading.select_value(&item));
    assert_eq!(window.ran.app.reading.omission(), None);
    window.ran.app.reading = at_mark;
    window.draw()?;

    // While anything is left out there, the mark stays selected.
    let more = |window: &mut Window, step| -> Checked<bool> {
        let done = window.ran.app.reading.step(&item, step);
        window.draw()?;
        Ok(done)
    };
    assert!(more(&mut window, OmissionStep::More)?);
    assert_eq!(left_out(&window), [21]);
    assert_eq!(window.text()?, sum[10..31].join(" + "));
    assert_ne!(window.grounds()?, mark);
    // Then what it left out is a part of the sum alone.
    assert!(more(&mut window, OmissionStep::More)?);
    assert!(left_out(&window).is_empty());
    assert_eq!(window.text()?, sum.join(" + "));
    assert_eq!(window.ran.app.reading.omission(), None);

    // Another part that is selected stays so.
    window.press(INNER)?;
    window.press(NEXT)?;
    window.press(NEXT)?;
    assert_eq!(window.text()?, "x1");
    let ground = window.grounds()?;
    for (step, rest) in [
        (OmissionStep::Less, vec![21]),
        (OmissionStep::Less, vec![31]),
        (OmissionStep::More, vec![21]),
        (OmissionStep::More, vec![]),
    ] {
        assert!(more(&mut window, step)?);
        assert_eq!(
            (left_out(&window), window.text()?),
            (rest, "x1".to_string())
        );
        assert_eq!(window.grounds()?, ground);
    }
    // The steps that go to the marks lead away from it.
    let at_x1 = window.ran.app.reading.clone();
    for step in [OmissionStep::Next, OmissionStep::Previous] {
        assert!(more(&mut window, OmissionStep::Less)?);
        assert_eq!(window.text()?, "x1");
        assert!(more(&mut window, step)?);
        assert_eq!(window.text()?, sum[10..31].join(" + "));
        let place = &window.ran.app.reading.omissions(&item)[0];
        assert_eq!(window.ran.app.reading.omission(), Some(place.id()));
        window.ran.app.reading = at_x1.clone();
    }
    window.draw()?;
    // One that is no longer shown gives way to the mark.
    for _ in 0..30 {
        window.press(NEXT)?;
    }
    assert_eq!(window.text()?, "x16");
    assert!(more(&mut window, OmissionStep::Less)?);
    assert_eq!(window.text()?, sum[10..31].join(" + "));
    let place = &window.ran.app.reading.omissions(&item)[0];
    assert_eq!(window.ran.app.reading.omission(), Some(place.id()));
    // Selecting nothing selects no mark either.
    window.ran.app.reading.deselect();
    window.draw()?;
    let reading = &window.ran.app.reading;
    assert_eq!((reading.selected(), reading.omission()), (None, None));
    assert_eq!(window.grounds()?, []);
    Ok(())
}

#[test]
fn a_mark_in_a_value_that_is_drawn_as_text_has_its_ground_behind_the_value() -> Checked {
    // The condition is too much to draw, so the whole result is text.
    let text = vec!["x"; 41].join(" + ");
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::Term,
            text: text.clone(),
            condition: Some(format!("{} != 0", "1".repeat(16_384))),
            assumptions: None,
        }),
    };
    let mut window = Window::new(item.clone(), [2_000, 100])?;
    assert_eq!(window.glyphs(MATH)?.len(), 0);
    let ground = window.grounds()?;
    assert_eq!(window.on_ground(SANS)?, text.len());
    assert!(window.ran.app.reading.step(&item, OmissionStep::Next));
    assert!(window.ran.app.reading.omission().is_some());
    window.draw()?;
    assert_eq!(window.grounds()?, ground);
    Ok(())
}

#[test]
fn a_part_of_a_condition_is_no_mark_and_stays_while_the_value_opens() -> Checked {
    // The second condition has the same place in its text as the mark in that of the
    // value: the items 20 to 140.
    let second = format!("{} != 0", "y".repeat(116));
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::FunctionValue,
            text: ["x"; 41].join(" + "),
            condition: Some(format!("and(aaaaaaaaa != 0, {second})")),
            assumptions: None,
        }),
    };
    let mut window = Window::new(item.clone(), [2_000, 200])?;
    let mark = window.ran.app.reading.omissions(&item)[0].origin();
    for key in [NEXT, INNER, NEXT] {
        window.press(key)?;
    }
    let condition = (ResultRole::Condition, second);
    assert_eq!(window.selected()?, condition);
    let range = window.ran.app.reading.selected().ok_or("a condition")?;
    assert_eq!(Origin::Fragment(range.fragment), mark);
    assert_eq!(window.ran.app.reading.omission(), None);
    let ground = window.grounds()?;
    for (step, rest) in [(OmissionStep::More, 21), (OmissionStep::Less, 31)] {
        assert!(window.ran.app.reading.step(&item, step));
        window.draw()?;
        assert_eq!(window.ran.app.reading.omissions(&item)[0].count(), rest);
        assert_eq!(window.selected()?, condition);
        assert_eq!(window.grounds()?, ground);
    }
    Ok(())
}

#[test]
fn what_is_left_out_of_a_result_is_in_its_copy() -> Checked {
    let sum: Vec<String> = (0..41).map(|k| format!("x{k}")).collect();
    let item = value(sum.join(" + "));
    let whole = item.copied().ok_or("a value")?;
    assert_eq!(whole.text(), sum.join(" + "));
    assert_eq!(whole.start(), Some(Start::Input));
    // The screen leaves out 31 terms, and the mark there is a part that is selected.
    let mut reading = ResultReading::new();
    assert_eq!(reading.omissions(&item)[0].count(), 31);
    assert!(reading.step(&item, OmissionStep::Next));
    let copy = |reading: &ResultReading| {
        let part = reading.selected().ok_or("a part")?;
        item.copied_part(part).ok_or("a copy")
    };
    let mark = copy(&reading)?;
    assert_eq!(
        (mark.text(), mark.start()),
        (&*sum[5..36].join(" + "), None)
    );
    // What is open does not change the copy of the whole value.
    assert!(reading.select_value(&item));
    assert_eq!(copy(&reading)?, whole);
    assert!(reading.step(&item, OmissionStep::More));
    assert_eq!(
        (copy(&reading)?, item.copied()),
        (whole.clone(), Some(whole))
    );
    Ok(())
}

#[test]
fn each_cell_of_a_piecewise_value_has_a_ground_of_its_own() -> Checked {
    let mut window = Window::new(value("piecewise(x > 0, x + y, 1)"), [900, 100])?;
    let whole = window.grounds()?;
    window.press(INNER)?;
    // The value of a case is before its condition, row by row.
    let mut cells = Vec::new();
    for (text, glyphs) in [("x + y", 3), ("x > 0", 3), ("1", 1)] {
        assert_eq!(window.text()?, text);
        assert_eq!(window.on_ground(MATH)?, glyphs, "{text}");
        cells.extend(window.grounds()?);
        window.press(NEXT)?;
    }
    // There is nothing after the last one.
    assert_eq!(window.text()?, "1");
    assert_eq!(cells.len(), 3);
    for (at, cell) in cells.iter().enumerate() {
        assert_eq!(cell.intersection(whole[0]), Some(*cell));
        for other in &cells[at + 1..] {
            let common = cell.intersection(*other).ok_or("an edge")?;
            let size = common.size();
            assert!(
                size.width().min(size.height()) == Fx::ZERO,
                "{cell:?} {other:?}"
            );
        }
    }
    window.press(OUTER)?;
    assert_eq!(window.grounds()?, whole);
    Ok(())
}

#[test]
fn a_value_that_is_text_is_one_part_without_its_head() -> Checked {
    let text = "[1/2, 3; x, y + 1]";
    let item = of_kind(ValueKind::Query, text);
    let mut window = Window::new(item, [900, 60])?;
    let head = "query (source 0, settings 0): ";
    let ground = window.grounds()?;
    assert_eq!(ground.len(), 1);
    let glyphs = window.glyphs(SANS)?;
    assert_eq!(glyphs.len(), head.len() + text.len());
    assert_eq!(window.on_ground(SANS)?, text.len());
    assert_eq!(ground[0].origin().x, glyphs[head.len()].x);
    for key in [INNER, OUTER, NEXT, PREVIOUS] {
        window.press(key)?;
        assert_eq!(
            (window.text()?, window.grounds()?),
            (text.to_string(), ground.clone())
        );
    }

    // On several lines each has its own, and only the first is behind the head.
    let long = vec!["word"; 30].join(" ");
    let window = Window::new(of_kind(ValueKind::Query, &long), [300, 200])?;
    let grounds = window.grounds()?;
    assert!(grounds.len() > 3, "{grounds:?}");
    let left: Vec<Fx> = grounds.iter().map(|rect| rect.origin().x).collect();
    assert!(
        left[0] > left[1] && left[1..].iter().all(|x| *x == left[1]),
        "{left:?}"
    );
    assert_eq!(
        window.on_ground(SANS)?,
        long.len() - (grounds.len() - 1),
        "all but the spaces at the ends of the lines"
    );

    // When all of it is text, the condition has the line below.
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::Query,
            text: text.to_string(),
            condition: Some("x != 0 and more".to_string()),
            assumptions: None,
        }),
    };
    let mut window = Window::new(item, [900, 60])?;
    assert_eq!(window.glyphs(MATH)?.len(), 0);
    let value = window.grounds()?;
    assert_eq!(value, ground);
    window.press(NEXT)?;
    let below = window.grounds()?;
    assert_eq!(
        (window.text()?, below.len()),
        ("x != 0 and more".to_string(), 1)
    );
    assert_eq!(window.on_ground(SANS)?, "x != 0 and more".len());
    let head = "query (source 0, settings 0): ".len() + text.len();
    let own = head + "condition (source 0, settings 0): ".len();
    assert_eq!(below[0].origin().x, window.glyphs(SANS)?[own].x);
    let bottom = value[0].origin().y.units() + value[0].size().height().units();
    assert_eq!(below[0].origin().y.units(), bottom);

    // Below a formula two texts have lines of their own, each with its own ground.
    let (condition, assumptions) = ("x != 0 and more", "x: real");
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::FunctionValue,
            text: "log(x)".to_string(),
            condition: Some(condition.to_string()),
            assumptions: Some(assumptions.to_string()),
        }),
    };
    let mut window = Window::new(item, [900, 90])?;
    assert_eq!((window.on_ground(MATH)?, window.on_ground(SANS)?), (6, 0));
    for text in [condition, assumptions] {
        window.press(NEXT)?;
        assert_eq!(window.text()?, text);
        let on_ground = (window.on_ground(MATH)?, window.on_ground(SANS)?);
        assert_eq!(on_ground, (0, text.len()));
    }
    Ok(())
}

#[test]
fn the_value_its_condition_and_its_assumptions_are_beside_each_other() -> Checked {
    let kind = ResultRole::Value(ValueKind::FunctionValue);
    let mut window = Window::new(conditioned(), [900, 200])?;
    let step = |window: &mut Window, key| {
        window.press(key)?;
        window.selected()
    };
    let part = |role, text: &str| Ok((role, text.to_string()));
    assert_eq!(window.selected(), part(kind, "log(x)"));
    assert_eq!(step(&mut window, PREVIOUS), part(kind, "log(x)"));
    let condition = part(ResultRole::Condition, "x != 0");
    assert_eq!(step(&mut window, NEXT), condition);
    let ground = window.grounds()?;
    assert_eq!(window.on_ground(MATH)?, 3);
    // Inside the condition the keys stay in it.
    for (key, text) in [
        (INNER, "x"),
        (NEXT, "!="),
        (NEXT, "0"),
        (NEXT, "0"),
        (PREVIOUS, "!="),
    ] {
        assert_eq!(step(&mut window, key), part(ResultRole::Condition, text));
        assert!(width(&window.grounds()?[0]) < width(&ground[0]));
    }
    assert_eq!(step(&mut window, OUTER), condition);
    assert_eq!(window.grounds()?, ground);
    // The assumptions are text.
    let assumptions = part(ResultRole::Assumptions, "x: real");
    assert_eq!(step(&mut window, NEXT), assumptions);
    assert_eq!(window.on_ground(SANS)?, "x: real".len());
    assert_eq!(step(&mut window, INNER), assumptions);
    assert_eq!(step(&mut window, NEXT), assumptions);
    assert_eq!(step(&mut window, PREVIOUS), condition);
    assert_eq!(step(&mut window, PREVIOUS), part(kind, "log(x)"));
    Ok(())
}

#[test]
fn the_selected_part_comes_into_view_once_after_each_step() -> Checked {
    // A sum on many lines, and a numerator that no line can break.
    let tall = value(vec!["x"; 20].join(" + "));
    let wide = value(format!("({})/7", vec!["x"; 20].join(" + ")));
    for (item, size, axis, inner) in [(tall, [60, 40], 0, 1), (wide, [120, 200], 1, 2)] {
        let mut window = Window::new(item, size)?;
        let far = |window: &Window| Ok::<Fx, String>(window.scrolled()?[axis]);
        for _ in 0..inner {
            window.press(INNER)?;
        }
        assert!(window.is_in_view()?);
        let mut places = vec![far(&window)?];
        for _ in 0..38 {
            window.press(NEXT)?;
            assert!(window.is_in_view()?, "{:?}", window.grounds()?);
            places.push(far(&window)?);
        }
        assert!(places.is_sorted() && places[0] < places[38], "{places:?}");
        // The reader scrolls away, and the part does not come back by itself, also
        // when the window changes.
        window.ran.app.scrolls[axis].push((1, ScrollStep::Start));
        for more in [0, 1] {
            window.ran.height += more;
            window.draw()?;
            assert_eq!(far(&window)?, Fx::ZERO);
        }
        // The next step shows it again, and the way back scrolls back.
        window.press(PREVIOUS)?;
        assert!(window.is_in_view()? && far(&window)? > Fx::ZERO);
        let mut places = vec![far(&window)?];
        for _ in 0..37 {
            window.press(PREVIOUS)?;
            assert!(window.is_in_view()?);
            places.push(far(&window)?);
        }
        assert!(places.is_sorted_by(|one, next| one >= next), "{places:?}");
        assert!(places[37] < places[0], "{places:?}");
    }
    Ok(())
}

#[test]
fn all_lines_of_the_selected_part_come_into_view() -> Checked {
    // Four products, each on more than one line, and room for about four lines.
    let letters: Vec<String> = ('a'..='j').map(String::from).collect();
    let sum = vec![letters.join("*"); 4].join(" + ");
    let mut window = Window::new(value(sum), [90, 100])?;
    window.press(INNER)?;
    let mut lines = vec![window.grounds()?.len()];
    for step in [NEXT; 6].into_iter().chain([PREVIOUS; 6]) {
        window.press(step)?;
        assert!(window.is_in_view()?, "{:?}", window.grounds()?);
        lines.push(window.grounds()?.len());
        if lines.len() == 7 {
            assert!(window.scrolled()?[0] > Fx::ZERO);
        }
    }
    assert!(lines.iter().step_by(2).all(|lines| *lines > 1), "{lines:?}");
    Ok(())
}

#[test]
fn a_place_that_opens_scrolls_back_to_its_mark_and_to_no_other_part() -> Checked {
    let sum: Vec<String> = (0..200).map(|k| format!("x{k}")).collect();
    let item = value(sum.join(" + "));
    let mut window = Window::new(item.clone(), [90, 100])?;
    let step = |window: &mut Window, step| -> Checked {
        let scrolls = &mut window.ran.app.scrolls[0];
        scrolls.push((scrolls.len() as u64 + 1, ScrollStep::Start));
        window.draw()?;
        assert_eq!(window.scrolled()?[0], Fx::ZERO);
        assert!(window.ran.app.reading.step(&item, step));
        window.draw()
    };
    // The last term is far below, and stays selected while a place opens.
    window.press(INNER)?;
    while window.text()? != "x199" {
        window.press(NEXT)?;
    }
    assert!(window.scrolled()?[0] > Fx::ZERO);
    step(&mut window, OmissionStep::More)?;
    assert_eq!(
        (window.text()?, window.scrolled()?[0]),
        ("x199".into(), Fx::ZERO)
    );
    // The mark comes into view with each step.
    window.ran.app.reading.step(&item, OmissionStep::Next);
    window.draw()?;
    step(&mut window, OmissionStep::More)?;
    assert!(window.ran.app.reading.omission().is_some());
    assert!(window.scrolled()?[0] > Fx::ZERO);
    Ok(())
}

#[test]
fn a_key_behind_another_one_goes_on_from_where_that_one_leads() -> Checked {
    let mut window = Window::new(value("1/(x + 1)"), [600, 100])?;
    // The second key of a round waits until the part of the first one is laid out.
    let keys = [INNER, NEXT].map(|key| press(KeyMeaning::Named(key)));
    window.round(keys.to_vec())?;
    assert_eq!(window.text()?, "1");
    window.round(Vec::new())?;
    assert_eq!(window.text()?, "(x + 1)");
    assert_eq!(window.on_ground(MATH)?, 3);
    Ok(())
}

#[test]
fn the_selected_part_stays_when_only_the_look_of_the_result_changes() -> Checked {
    let mut window = Window::new(value("1/(x + 1)"), [600, 100])?;
    window.press(INNER)?;
    window.press(NEXT)?;
    let text = "(x + 1)".to_string();
    assert_eq!(window.text()?, text);
    let ground = window.grounds()?;
    assert_eq!(window.on_ground(MATH)?, 3);

    // A stale result keeps it, and the keys go on.
    window.ran.app.current.settings = SettingsVersion::new(1);
    window.draw()?;
    assert_eq!(window.look()?.3, Some(ColorToken::TextSecondary));
    assert_eq!(window.text()?, text);
    assert_eq!(window.on_ground(MATH)?, 3);
    window.press(INNER)?;
    assert_eq!(window.text()?, "x");
    window.press(OUTER)?;

    // Another size and other colours have a ground of their own.
    for tier in [FontTier::Standard, FontTier::Double] {
        for contrast in [ContrastMode::Standard, ContrastMode::HighContrast] {
            window.ran.tokens = Tokens::for_appearance(Appearance::new(contrast, tier));
            window.draw()?;
            assert_eq!((window.text()?, window.on_ground(MATH)?), (text.clone(), 3));
            let is_wider = width(&window.grounds()?[0]) > width(&ground[0]);
            assert_eq!(is_wider, tier == FontTier::Double);
        }
    }
    // A window that is as wide as before gives the same ground.
    window.ran.tokens = TOKENS;
    window.ran.app.current = Versions::default();
    window.draw()?;
    assert_eq!(window.grounds()?, ground);
    Ok(())
}

#[test]
fn another_result_starts_with_nothing_selected_or_with_its_whole_value() -> Checked {
    let mut reading = ResultReading::new();
    let sum = value(["x"; 41].join(" + "));
    reading.step(&sum, OmissionStep::More);
    assert!(reading.selected().is_some());
    reading.clear();
    assert_eq!((reading.selected(), reading.omission()), (None, None));
    assert_eq!(reading.omissions(&sum)[0].count(), 31);
    // A state and an error have nothing to select.
    for item in [iteration_limit()?, division_by_zero()?] {
        assert!(reading.select_value(&value("1/2")));
        assert!(!reading.select_value(&item));
        assert_eq!(reading.selected(), None);
    }
    assert!(reading.select_value(&conditioned()));
    let range = reading.selected().ok_or("the value")?;
    assert_eq!(range.role, ResultRole::Value(ValueKind::FunctionValue));
    assert_eq!(range.fragment.range(), 0.."log(x)".len());
    reading.deselect();
    assert_eq!(reading.selected(), None);
    Ok(())
}

/// The first round of a window over `app`, which has nothing selected.
fn shown(app: Calc) -> Checked<Window> {
    let mut fonts = font_set()?;
    let (ran, output) = Ran::first_on(app, 1_000, 100, &mut fonts)?;
    Ok(Window {
        ran,
        output,
        fonts,
        item: value("1/2"),
    })
}

/// The colours of the glyphs of `window`.
fn colors(window: &Window) -> Checked<Vec<Color>> {
    let [(_, list, _)] = window.output.frames.as_slice() else {
        return Err(format!("{} frames", window.output.frames.len()));
    };
    let mut colors = Vec::new();
    for command in list.commands() {
        if let Command::Glyphs { color, .. } = command
            && !colors.contains(color)
        {
            colors.push(*color);
        }
    }
    Ok(colors)
}

#[test]
fn each_of_the_five_looks_of_a_result_has_its_text_and_its_colour() -> Checked {
    let changed = Versions {
        settings: SettingsVersion::new(1),
        ..one_half()?.versions
    };
    let result = |item: DisplayItem, current: Option<Versions>| {
        let current = current.unwrap_or(item.versions);
        Calc::with_result(item, current, Shows::Result)
    };
    let waiting = Calc {
        shows: Shows::Result,
        current: Versions {
            settings: SettingsVersion::new(2),
            ..changed
        },
        waits: true,
        ..Calc::default()
    };
    for (app, text, color) in [
        (
            result(one_half()?, None)?,
            "value (source 1, settings 0): 1/2",
            ColorToken::Text,
        ),
        (
            result(iteration_limit()?, None)?,
            "state (source 1, settings 3): IterationLimit",
            ColorToken::Text,
        ),
        (
            result(division_by_zero()?, None)?,
            "error (source 0, settings 0): DivisionByZero at items 3..6",
            ColorToken::Error,
        ),
        (
            result(one_half()?, Some(changed))?,
            "value (source 1, settings 0, stale): 1/2",
            ColorToken::TextSecondary,
        ),
        (
            waiting,
            "pending (source 1, settings 2)",
            ColorToken::TextSecondary,
        ),
    ] {
        let window = shown(app)?;
        let expected = (
            Role::Status,
            "Result".to_string(),
            text.to_string(),
            Some(color),
        );
        assert_eq!(window.look()?, expected);
        assert_eq!(colors(&window)?, [TOKENS.color(color)], "{text}");
        assert_eq!(window.grounds()?, []);
    }
    Ok(())
}

#[test]
fn nothing_can_be_selected_while_a_result_is_waited_for() -> Checked {
    // The keys go through a value, and the result that is waited for then has no
    // ground and no parts, also when the application has not cleared the reading.
    let mut window = Window::new(value("1/(x + 1)"), [600, 100])?;
    window.press(INNER)?;
    assert_eq!((window.text()?, window.on_ground(MATH)?), ("1".into(), 1));
    let selected = window.ran.app.reading.selected();
    window.ran.app.waits = true;
    window.draw()?;
    assert_eq!(window.look()?.2, "pending (source 0, settings 0)");
    for key in [INNER, OUTER, NEXT, PREVIOUS] {
        assert_eq!(window.grounds()?, []);
        window.press(key)?;
        assert_eq!(window.ran.app.reading.selected(), selected);
    }
    // With the value the same keys go on.
    window.ran.app.waits = false;
    window.draw()?;
    window.press(NEXT)?;
    assert_eq!(window.text()?, "(x + 1)");
    Ok(())
}

#[test]
fn the_exact_result_is_above_the_approximate_one() -> Checked {
    let near = value("0.3333333333");
    let below = "approximate (source 0, settings 0): 0.3333333333";
    let app = |item: DisplayItem| -> Checked<Calc> {
        let mut app = Calc::with_result(item, Versions::default(), Shows::Result)?;
        app.approximate = Some(near.clone());
        Ok(app)
    };
    // The exact one is a formula, and the approximate one a line of text below it.
    let third = value("1/3");
    let window = shown(app(third.clone())?)?;
    let above = "value (source 0, settings 0): 1/3";
    assert_eq!(
        window.look()?,
        (
            Role::Status,
            "Result".to_string(),
            format!("{above}\n{below}"),
            Some(ColorToken::Text)
        )
    );
    assert_eq!(colors(&window)?, [TOKENS.color(ColorToken::Text)]);
    let bottom = |places: &[Point]| places.iter().map(|place| place.y).max();
    let formula = window.glyphs(MATH)?;
    let text = window.glyphs(SANS)?;
    assert_eq!(formula.len(), 2);
    assert_eq!(
        text.len(),
        "value (source 0, settings 0):".len() + below.len()
    );
    assert!(bottom(&formula) < bottom(&text));

    // Only the exact one can be selected.
    let mut selecting = app(third.clone())?;
    selecting.reads = true;
    selecting.reading.select_value(&third);
    let mut window = shown(selecting)?;
    let ground = window.grounds()?;
    assert_eq!((window.on_ground(MATH)?, window.on_ground(SANS)?), (2, 0));
    window.press(NEXT)?;
    assert_eq!(window.grounds()?, ground);

    // The approximate one can be there first.
    let mut waiting = app(third)?;
    waiting.waits = true;
    let window = shown(waiting)?;
    let text = format!("pending (source 0, settings 0)\n{below}");
    let look = window.look()?;
    assert_eq!((look.2, look.3), (text, Some(ColorToken::TextSecondary)));
    assert_eq!(window.grounds()?, []);

    // An error, and a long approximate text, which is cut.
    let mut failed = app(division_by_zero()?)?;
    failed.approximate = Some(value("3".repeat(300)));
    let look = shown(failed)?.look()?;
    let cut = format!(
        "error (source 0, settings 0): DivisionByZero at items 3..6\n\
         approximate (source 0, settings 0): {} ... (300 bytes)",
        "3".repeat(256)
    );
    assert_eq!((look.2, look.3), (cut, Some(ColorToken::Error)));

    // Below an exact result that is text the approximate one has its lines too. It is
    // escaped like any other, and its condition stands below it.
    let text = "[1/2, 3; x, y + 1]";
    let mut both = app(of_kind(ValueKind::Query, text))?;
    both.approximate = Some(DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::Query,
            text: "0.5\u{202e}".to_string(),
            condition: Some("x != 0".to_string()),
            assumptions: None,
        }),
    });
    let window = shown(both)?;
    let lines = [
        format!("query (source 0, settings 0): {text}"),
        "approximate (source 0, settings 0): 0.5\\u{202e}".to_string(),
        "condition (source 0, settings 0): x != 0".to_string(),
    ];
    assert_eq!(window.look()?.2, lines.join("\n"));
    let drawn = window.glyphs(SANS)?.len();
    assert_eq!(drawn, lines.iter().map(String::len).sum::<usize>());

    // Without an exact one the approximate one stands alone, in its own colour.
    let slot = |shown| {
        let reading = ResultReading::new();
        let view = ResultView::with_approximate(
            "Result",
            Exact::Shown(Shown::Empty),
            shown,
            &reading,
            Locale::En,
        );
        (view.text().map(str::to_string), view.color())
    };
    assert_eq!(
        slot(Shown::Current(&near)),
        (Some(below.to_string()), Some(ColorToken::Text))
    );
    let stale = "approximate (source 0, settings 0, stale): 0.3333333333";
    assert_eq!(
        slot(Shown::Stale(&near)),
        (Some(stale.to_string()), Some(ColorToken::TextSecondary))
    );
    assert_eq!(slot(Shown::Empty), (None, None));

    // The explanation of an error stands right below it.
    let outside = DisplayItem {
        versions: Versions::default(),
        content: Content::Error {
            kind: ErrorKind::OutsideDomain,
            place: Place::Line,
            characters: None,
        },
    };
    let view = ResultView::with_approximate(
        "Result",
        Exact::Shown(Shown::Current(&outside)),
        Shown::Current(&near),
        &ResultReading::new(),
        Locale::En,
    );
    let view = view.explained(|_| "Why".to_string());
    let error = "error (source 0, settings 0): OutsideDomain on the whole line";
    assert_eq!(view.text(), Some(&*format!("{error}\nWhy\n{below}")));
    Ok(())
}
