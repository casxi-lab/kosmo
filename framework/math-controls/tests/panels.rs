//! The panels of templates and of functions, in an application that shows an
//! open panel alone and puts what is chosen into its line: what goes in and
//! where the cursor is then, with and without a selection; why an entry cannot
//! be chosen; what a query finds; which entry the keys select, in a list that is
//! lower than its entries too; the accessibility nodes; and that no text is cut
//! off, in each language and at each text size.

mod support;

use std::collections::BTreeSet;
use std::mem;

use kosmo_math_controls::{
    FUNCTIONS, InsertPanel, OPERATIONS, PanelAction, PanelChoice, PanelEntry, PanelOutcome,
};
use kosmo_math_model::{EditBuffer, Insertion, MAX_ITEMS, MAX_PARSE_DEPTH, TemplateKind};
use kosmo_platform::accesskit::{Node, NodeId, Role, TreeUpdate};
use kosmo_render::{MAX_COMMANDS, MAX_ITEMS as MAX_DRAWN_ITEMS};
use kosmo_text::{FontSet, MONO, SANS};
use kosmo_types::{KeyAction, KeyMeaning, MAX_BUFFER_SIDE, MonoTime, NamedKey};
use kosmo_ui::{
    Appearance, DEFAULT_SCROLL_LINE_STEP, FontTier, Locale, Output, TOKENS, Tokens, TreeBox,
};
use support::script::run;
use support::{
    Calc, Checked, OPERATIONS_HERE, Ran, SURFACE, failed, font_set, key, keyed, list_of_panel,
    press, text_of,
};

/// The size of a panel over a window of 480 by 200 pixels.
const PANEL: (u32, u32) = (360, 184);

/// The control key.
const CTRL: u16 = 1;

/// The application over `line`, in which the panel that `letter` opens is open.
fn opened(line: EditBuffer, letter: char, fonts: &mut FontSet) -> Checked<Ran> {
    opened_as(Calc::over(line), letter, PANEL, TOKENS, fonts).map(|(ran, _)| ran)
}

/// The same for `app` on a surface of `size` with `tokens`, and the output of the
/// round that opened the panel.
fn opened_as(
    app: Calc,
    letter: char,
    size: (u32, u32),
    tokens: Tokens,
    fonts: &mut FontSet,
) -> Checked<(Ran, Output)> {
    let (mut ran, _) = Ran::first_with_tokens(app, size.0, size.1, tokens, fonts)?;
    let open = key(KeyMeaning::Char(letter), CTRL, KeyAction::Press);
    let output = ran.round(vec![open], fonts)?;
    if ran.app.panel.is_none() {
        return Err("no panel is open".to_string());
    }
    Ok((ran, output))
}

/// Types `query` into the open panel.
fn search(ran: &mut Ran, query: &str, fonts: &mut FontSet) -> Checked {
    let keys = query.chars().map(|c| press(KeyMeaning::Char(c)));
    ran.round(keys.collect(), fonts).map(|_| ())
}

fn press_named(ran: &mut Ran, named: NamedKey, fonts: &mut FontSet) -> Checked<Output> {
    ran.round(vec![press(KeyMeaning::Named(named))], fonts)
}

/// The titles of the entries that `panel` shows.
fn titles(panel: &InsertPanel) -> Vec<&str> {
    panel.matches().map(PanelEntry::title).collect()
}

/// A panel in the language `locale` over the empty line, with the query `query`.
fn searched(locale: Locale, query: &str) -> Checked<InsertPanel> {
    let line = EditBuffer::new();
    let mut panel = InsertPanel::functions(locale, Some(&line), &[]).map_err(failed)?;
    panel.edit_query(|text| text.set_text(query));
    Ok(panel)
}

/// Each template goes from the panel into the line at its place, and typing goes
/// on in the slot that has nothing yet.
#[test]
fn each_template_is_inserted_with_the_cursor_in_the_first_empty_slot() -> Checked {
    // What a `1` makes of it that is typed next, without and with a selected
    // `x+1`.
    let expected = [
        (TemplateKind::Fraction, "1/□", "(x+1)/1"),
        (TemplateKind::Superscript, "□^1", "(x+1)^1"),
        (TemplateKind::SquareRoot, "sqrt(1)", "sqrt(x+11)"),
        (TemplateKind::NthRoot, "rootn(1, □)", "rootn(x+1, 1)"),
        (TemplateKind::Absolute, "abs(1)", "abs(x+11)"),
        (
            TemplateKind::Piecewise,
            // The condition misses what it compares with.
            "piecewise(1□, □, □)",
            "piecewise(x+1□, 1, □)",
        ),
    ];
    assert_eq!(
        expected.map(|(kind, ..)| kind).as_slice(),
        TemplateKind::ALL
    );
    let mut fonts = font_set()?;
    for (number, (kind, empty, selected)) in expected.into_iter().enumerate() {
        for (keys, after) in [("", empty), ("x+1⇔", selected)] {
            let mut ran = opened(keyed(keys)?, 't', &mut fonts)?;
            let before = ran.app.line.version().get();
            for _ in 0..number {
                press_named(&mut ran, NamedKey::DOWN, &mut fonts)?;
            }
            press_named(&mut ran, NamedKey::EXECUTE, &mut fonts)?;
            assert!(ran.app.panel.is_none(), "{kind:?}");
            assert_eq!(ran.app.line.version().get(), before + 1, "{kind:?}");
            ran.round(vec![press(KeyMeaning::Char('1'))], &mut fonts)?;
            assert_eq!(text_of(&ran.app.line), after, "{kind:?}");
        }
    }
    Ok(())
}

/// A function goes in from its panel, one with a template as this template.
#[test]
fn a_function_is_inserted_with_its_brackets() -> Checked {
    let mut fonts = font_set()?;
    for (query, keys, expected) in [
        ("derivative", "", "derivative(□, □, □)"),
        ("sin", "2*", "2*sin(□)"),
        ("sqrt", "2*", "2*sqrt(□)"),
        ("root", "x⇔", "root(x, □)"),
        ("pi", "2*", "2*pi"),
    ] {
        let mut ran = opened(keyed(keys)?, 'f', &mut fonts)?;
        search(&mut ran, query, &mut fonts)?;
        press_named(&mut ran, NamedKey::EXECUTE, &mut fonts)?;
        assert_eq!(text_of(&ran.app.line), expected, "{query}");
    }
    Ok(())
}

#[test]
fn escape_closes_a_panel_and_leaves_the_line_as_it_was() -> Checked {
    let mut fonts = font_set()?;
    let line = keyed("x+1⇐")?;
    for letter in ['t', 'f'] {
        let mut ran = opened(line.clone(), letter, &mut fonts)?;
        search(&mut ran, "s", &mut fonts)?;
        press_named(&mut ran, NamedKey::DOWN, &mut fonts)?;
        press_named(&mut ran, NamedKey::CANCEL, &mut fonts)?;
        assert!(ran.app.panel.is_none());
        assert_eq!(ran.app.line, line);
        // The formula has the focus again, with its selection.
        ran.round(vec![press(KeyMeaning::Char('7'))], &mut fonts)?;
        assert_eq!(text_of(&ran.app.line), "x+7");
    }
    Ok(())
}

/// The reasons of the entries of `panel` that insert something, without repeats.
fn reasons(panel: &InsertPanel) -> Vec<Option<&str>> {
    let inserts = |entry: &&PanelEntry| matches!(entry.choice(), PanelChoice::Insert(_));
    let mut reasons: Vec<_> = panel
        .matches()
        .filter(inserts)
        .map(PanelEntry::reason)
        .collect();
    reasons.dedup();
    reasons
}

#[test]
fn what_does_not_go_in_says_why_and_cannot_be_chosen() -> Checked {
    let mut fonts = font_set()?;
    let mut deep = EditBuffer::new();
    deep.insert_text(&"(".repeat(MAX_PARSE_DEPTH))
        .map_err(failed)?;
    let mut full = EditBuffer::new();
    full.insert_text(&"1".repeat(MAX_ITEMS)).map_err(failed)?;
    for (line, reason) in [
        (&deep, "The formula is nested too deep"),
        (&full, "The line would be too long"),
    ] {
        let mut ran = opened(line.clone(), 't', &mut fonts)?;
        let panel = ran.app.panel.as_ref().ok_or("no panel")?;
        assert_eq!(reasons(panel), [Some(reason)]);
        press_named(&mut ran, NamedKey::EXECUTE, &mut fonts)?;
        assert!(ran.app.panel.is_some(), "{reason}");
        assert_eq!(&ran.app.line, line);
    }
    // The brackets of the selection do not pair. A slot has ends of its own.
    let unpaired = keyed("(x⇐⇐")?;
    let panel = InsertPanel::functions(Locale::En, Some(&unpaired), &[]).map_err(failed)?;
    let unpaired = "Bracket without a partner: add one or delete it first";
    for entry in panel.matches().take(FUNCTIONS.len()) {
        let has_template = ["sqrt(", "abs(", "rootn(", "piecewise("]
            .iter()
            .any(|name| entry.title().starts_with(name));
        assert_eq!(entry.reason(), (!has_template).then_some(unpaired));
    }
    // Without a formula nothing can go in, but an operation can be chosen.
    let nowhere = Some("The cursor is not in a formula");
    let panel = InsertPanel::templates(Locale::En, None).map_err(failed)?;
    assert_eq!(reasons(&panel), [nowhere]);
    let mut panel = InsertPanel::functions(Locale::En, None, &["diff"]).map_err(failed)?;
    assert_eq!(reasons(&panel), [nowhere]);
    panel.edit_query(|query| query.set_text("diff"));
    let chosen = panel.apply(PanelAction::Choose, MonoTime::ZERO);
    let diff = PanelOutcome::Chosen(PanelChoice::Operation("diff"));
    assert_eq!(chosen, Some(diff));
    Ok(())
}

/// The application can choose some operations. Another one runs in the terminal,
/// or not at all.
#[test]
fn an_operation_says_where_it_runs() -> Checked {
    let line = EditBuffer::new();
    let panel = InsertPanel::functions(Locale::En, Some(&line), &OPERATIONS_HERE);
    let panel = panel.map_err(failed)?;
    let mut counts = [0; 3];
    for entry in panel.matches() {
        let PanelChoice::Operation(name) = entry.choice() else {
            continue;
        };
        let operation = OPERATIONS.iter().find(|row| row.name == name);
        let is_typed = operation.is_some_and(|row| row.terminal.is_some());
        let (number, expected) = match entry.reason() {
            None => (0, OPERATIONS_HERE.contains(&name)),
            Some("It runs only in the terminal") => (1, is_typed),
            Some(reason) => (2, !is_typed && reason == "This version cannot run it"),
        };
        assert!(expected, "{name}: {:?}", entry.reason());
        counts[number] += 1;
    }
    assert_eq!(counts, [2, 10, 53]);
    Ok(())
}

#[test]
fn a_query_finds_names_first_and_then_words_of_the_explanations() -> Checked {
    let panel = searched(Locale::En, "root")?;
    let found = titles(&panel);
    assert_eq!(
        found[..10],
        [
            "root(polynomial, index)",
            "rootn(x, n)",
            "roots <variable> <input>",
            "croot(polynomial, index)",
            "count-roots <variable> <input> [<lower>] [<upper>]",
            "alg-root <variable> <input> <index>",
            "complex-roots <variable> <input>",
            "complex-root <variable> <input> <index>",
            "principal-root <input> <degree>",
            "sqrt(z)",
        ]
    );
    for (locale, query, expected) in [
        // Words of an explanation, from their beginnings, whatever their case.
        (Locale::En, "PARTIAL frac", "apart <variable> <input>"),
        (Locale::De, "partialbr", "apart <variable> <input>"),
        // The word that matches worst counts: both are in this name, and only
        // one is in that of `root`, which is counted from 0.
        (
            Locale::En,
            "root count",
            "count-roots <variable> <input> [<lower>] [<upper>]",
        ),
        // The names of the parameters.
        (
            Locale::En,
            "otherwise",
            "piecewise(condition, value, otherwise)",
        ),
        (
            Locale::De,
            " monomial_order ",
            "poly-ring <variables> <monomial_order>",
        ),
        // A call, whatever the parameter of the function is called.
        (Locale::En, "sin(x)", "sin(z)"),
        (Locale::En, "cos(x)", "cos(z)"),
        (Locale::En, "tan(x)", "tan(z)"),
        (Locale::En, "sqrt(x)", "sqrt(z)"),
        // Other names of a function.
        (Locale::En, "ln", "log(z)"),
        (Locale::De, "ln", "log(z)"),
        (Locale::En, "arcsin", "asin(x)"),
        (Locale::De, "arcsin", "asin(x)"),
        (Locale::En, "arccos", "acos(x)"),
        (Locale::De, "arccos", "acos(x)"),
        (Locale::En, "arctan", "atan(x)"),
        (Locale::De, "arctan", "atan(x)"),
        (Locale::De, "wurzel", "sqrt(z)"),
        (Locale::En, "nth root", "rootn(x, n)"),
        (Locale::De, "n-te wurzel", "rootn(x, n)"),
        // A constant is explained too.
        (Locale::En, "circumference", "pi"),
    ] {
        let panel = searched(locale, query)?;
        let first = panel.selected().map(PanelEntry::title);
        assert_eq!(first, Some(expected), "{query}");
    }
    // The names of the templates.
    let line = EditBuffer::new();
    for (locale, query, expected) in [
        (Locale::En, "squ", "Square root"),
        (Locale::En, "absolute value", "Absolute value"),
        (Locale::En, "power", "Superscript (power)"),
        (Locale::En, "nth root", "Nth root"),
        (Locale::De, "potenz", "Hochstellung (Potenz)"),
        // How they are typed.
        (Locale::En, "a/b", "Fraction"),
        (Locale::En, "x^", "Superscript (power)"),
        (Locale::En, "otherwise", "Two cases"),
        (Locale::De, "BRUCH", "Bruch"),
        (Locale::De, "wurzel", "Quadratwurzel"),
    ] {
        let mut panel = InsertPanel::templates(locale, Some(&line)).map_err(failed)?;
        panel.edit_query(|text| text.set_text(query));
        assert_eq!(titles(&panel).first(), Some(&expected), "{query}");
    }
    // Inside a word nothing begins.
    let panel = searched(Locale::En, "artial")?;
    assert_eq!(titles(&panel), Vec::<&str>::new());
    Ok(())
}

/// The nodes of the panel that is laid out last in `output`.
struct Nodes(TreeUpdate);

impl Nodes {
    fn of(output: &Output) -> Checked<Nodes> {
        let update = output.accessibility.last().ok_or("no accessibility tree")?;
        Ok(Nodes(update.1.clone()))
    }

    fn with(&self, role: Role) -> Vec<&Node> {
        let nodes = self.0.nodes.iter().map(|(_, node)| node);
        nodes.filter(|node| node.role() == role).collect()
    }

    fn one(&self, role: Role) -> Checked<&Node> {
        match self.with(role)[..] {
            [node] => Ok(node),
            ref nodes => Err(format!("{} nodes of {role:?}", nodes.len())),
        }
    }

    fn selected(&self) -> Vec<&str> {
        let options = self.with(Role::ListBoxOption).into_iter();
        let selected = options.filter(|node| node.is_selected() == Some(true));
        selected.filter_map(Node::label).collect()
    }
}

#[test]
fn a_panel_is_a_dialog_with_a_query_and_a_list_of_options() -> Checked {
    let mut fonts = font_set()?;
    let app = Calc::over(keyed("(x⇐⇐")?);
    let (ran, output) = opened_as(app, 'f', PANEL, TOKENS, &mut fonts)?;
    let nodes = Nodes::of(&output)?;
    let dialog = nodes.one(Role::Dialog)?;
    assert_eq!(dialog.label(), Some("Functions and Operations"));
    assert!(dialog.is_modal());
    assert_eq!(nodes.one(Role::TextInput)?.label(), Some("Search"));
    // The empty query says what can be typed.
    let boxes = ran.runtime.layout(SURFACE).ok_or("no layout")?.boxes();
    let query = boxes.iter().find(|b| b.kind.name() == "text-input");
    let text = query.and_then(|query| query.text.as_ref());
    assert!(text.is_some_and(|text| text.paragraph.width().units() > 0));
    // What can be typed is in the font of what is typed.
    let option = boxes.iter().position(|b| b.kind.name() == "palette-option");
    let lines = boxes
        .iter()
        .filter(|b| option.is_some() && b.parent == option);
    let texts = lines.filter_map(|line| line.text.as_ref());
    let fonts: Vec<_> = texts.map(|text| text.paragraph.style().font()).collect();
    assert_eq!(fonts, [MONO, SANS, SANS, SANS]);
    let list = nodes.one(Role::ListBox)?;
    assert_eq!(list.label(), Some("Matching entries"));
    assert_eq!(list.size_of_set(), Some(83));
    // Those out of view are there too.
    let options = nodes.with(Role::ListBoxOption);
    assert_eq!(options.len(), 83);
    for (number, option) in options.iter().enumerate() {
        assert_eq!(option.position_in_set(), Some(number));
        assert_eq!(option.size_of_set(), None);
    }
    let described = |number: usize| {
        let option = options[number];
        (option.label(), option.is_disabled(), option.description())
    };
    assert_eq!(
        described(0),
        (
            Some("sin(z)"),
            true,
            Some(
                "The sine of an angle in radians. Every number, real or complex. Bracket \
                 without a partner: add one or delete it first"
            )
        )
    );
    assert_eq!(
        described(8),
        (
            Some("sqrt(z)"),
            false,
            Some("The principal square root. Every number, real or complex")
        )
    );
    let differentiates = options.iter();
    let mut differentiates =
        differentiates.filter(|node| node.label() == Some("diff <variable> <input>"));
    assert_eq!(
        differentiates.next().and_then(|node| node.description()),
        Some(
            "Differentiates a polynomial. A polynomial in the variable with rational \
             coefficients. In the terminal: :diff <variable> <expression>"
        )
    );
    // The query has the focus.
    let focus = ran.runtime.tree().focused().ok_or("no focus")?;
    assert_eq!(
        output.accessibility.last().map(|(_, update)| update.focus),
        Some(NodeId(focus.to_bits()))
    );
    Ok(())
}

/// After each key exactly one entry is selected while any matches, and the keys
/// go round at the ends but pages do not.
#[test]
fn the_keys_select_one_entry() -> Checked {
    let mut fonts = font_set()?;
    let mut ran = opened(EditBuffer::new(), 't', &mut fonts)?;
    let shift = |named| key(KeyMeaning::Named(named), 2, KeyAction::Press);
    let plain = |named| press(KeyMeaning::Named(named));
    let typed = |c| press(KeyMeaning::Char(c));
    let mut before = Some("Fraction");
    for (event, expected) in [
        (plain(NamedKey::DOWN), Some("Superscript (power)")),
        (plain(NamedKey::UP), Some("Fraction")),
        (plain(NamedKey::UP), Some("Two cases")),
        (plain(NamedKey::DOWN), Some("Fraction")),
        (plain(NamedKey::PAGE_DOWN), Some("Two cases")),
        (plain(NamedKey::PAGE_DOWN), Some("Two cases")),
        (plain(NamedKey::PAGE_UP), Some("Fraction")),
        (shift(NamedKey::DOWN), Some("Two cases")),
        (shift(NamedKey::UP), Some("Fraction")),
        (plain(NamedKey::DOWN), Some("Superscript (power)")),
        // A page that reaches beyond an end stops there.
        (plain(NamedKey::PAGE_DOWN), Some("Two cases")),
        (plain(NamedKey::UP), Some("Absolute value")),
        (plain(NamedKey::PAGE_UP), Some("Fraction")),
        (plain(NamedKey::DOWN), Some("Superscript (power)")),
        // Moving in the query leaves the entry.
        (typed('s'), Some("Superscript (power)")),
        (plain(NamedKey::DOWN), Some("Square root")),
        (plain(NamedKey::LEFT), Some("Square root")),
        (plain(NamedKey::RIGHT), Some("Square root")),
        (plain(NamedKey::DELETE), Some("Fraction")),
        // Another query starts from its first entry.
        (typed('q'), Some("Square root")),
        (typed('z'), None),
        (plain(NamedKey::DOWN), None),
        (plain(NamedKey::EXECUTE), None),
        (plain(NamedKey::DELETE), Some("Square root")),
    ] {
        let output = ran.round(vec![event], &mut fonts)?;
        let panel = ran.app.panel.as_ref().ok_or("the panel is closed")?;
        assert_eq!(
            panel.selected().map(PanelEntry::title),
            expected,
            "{event:?}"
        );
        // An update has only the nodes that changed: those of the old and of the
        // new entry, if there is another one.
        if mem::replace(&mut before, expected) == expected {
            continue;
        }
        let nodes = Nodes::of(&output)?;
        assert_eq!(nodes.selected(), Vec::from_iter(expected), "{event:?}");
        let labels = nodes.with(Role::Label);
        let says = labels
            .iter()
            .any(|node| node.label() == Some("Nothing matches"));
        assert_eq!(says, expected.is_none(), "{event:?}");
    }
    Ok(())
}

/// The tokens of the text size `font_tier`.
fn tokens(font_tier: FontTier) -> Tokens {
    Tokens::for_appearance(Appearance {
        font_tier,
        ..Appearance::default()
    })
}

/// Where the box `index` starts on the surface, down from its top.
fn top(boxes: &[TreeBox], index: usize) -> i32 {
    let mut at = 0;
    let mut next = Some(index);
    while let Some(index) = next {
        at += boxes[index].position.y.units();
        next = boxes[index].parent;
    }
    at
}

/// Where the box `index` ends on the surface.
fn bottom(boxes: &[TreeBox], index: usize) -> i32 {
    top(boxes, index) + boxes[index].size.height().units()
}

/// The title of the selected entry.
fn selected(ran: &Ran) -> Option<String> {
    let panel = ran.app.panel.as_ref();
    let title = panel.and_then(InsertPanel::selected).map(PanelEntry::title);
    title.map(str::to_owned)
}

/// The numbers of the boxes of the list and of the selected entry.
fn boxes_of_selected(ran: &Ran) -> Checked<(usize, usize)> {
    let panel = ran.app.panel.as_ref().ok_or("no panel")?;
    let place = titles(panel)
        .iter()
        .position(|&title| Some(title) == selected(ran).as_deref());
    let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
    let of_kind = |kind| {
        let boxes = laid.boxes().iter().enumerate();
        boxes
            .filter(move |(_, b)| b.kind.name() == kind)
            .map(|(at, _)| at)
    };
    let list = of_kind("palette-list").next().ok_or("no list")?;
    let option = of_kind("palette-option").nth(place.ok_or("nothing is selected")?);
    Ok((list, option.ok_or("no option")?))
}

/// Where the selected entry starts on the surface.
fn top_of_selected(ran: &Ran) -> Checked<i32> {
    let (_, option) = boxes_of_selected(ran)?;
    let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
    Ok(top(laid.boxes(), option))
}

/// Whether the start and the end of the selected entry are in view.
fn in_view(ran: &Ran) -> Checked<(bool, bool)> {
    let (list, option) = boxes_of_selected(ran)?;
    let boxes = ran.runtime.layout(SURFACE).ok_or("no layout")?.boxes();
    let mut lines = (0..boxes.len()).filter(|&at| boxes[at].parent == Some(option));
    let last = lines.next_back().ok_or("no line")?;
    let starts = top(boxes, option) >= top(boxes, list);
    Ok((starts, bottom(boxes, last) <= bottom(boxes, list)))
}

/// In a list that is lower than its entries each key shows the end of the entry
/// from which one reads on: another query, a page and going round to the first
/// entry its start, and going round to the last entry its end.
#[test]
fn a_key_shows_the_start_of_an_entry_that_is_higher_than_the_list() -> Checked {
    let mut fonts = font_set()?;
    let double = tokens(FontTier::Double);
    let (start, end) = ((true, false), (false, true));
    for query in ["root", "abs", "angle"] {
        let (mut ran, _) = opened_as(Calc::default(), 'f', (464, 184), double, &mut fonts)?;
        for letter in query.chars() {
            ran.round(vec![press(KeyMeaning::Char(letter))], &mut fonts)?;
            assert_eq!(in_view(&ran)?, start, "{letter} of {query}");
        }
    }
    let (mut ran, _) = opened_as(Calc::default(), 'f', (464, 184), double, &mut fonts)?;
    let last = Some("field-value <input> <field>");
    for (named, title, shows) in [
        (NamedKey::UP, last, end),
        (NamedKey::DOWN, Some("sin(z)"), start),
        (NamedKey::PAGE_DOWN, Some("atan(x)"), start),
        (NamedKey::PAGE_UP, Some("sin(z)"), start),
        (NamedKey::UP, last, end),
        // There is no entry further down.
        (NamedKey::PAGE_DOWN, last, start),
    ] {
        press_named(&mut ran, named, &mut fonts)?;
        assert_eq!(selected(&ran).as_deref(), title, "{named:?}");
        assert_eq!(in_view(&ran)?, shows, "{named:?}");
    }
    Ok(())
}

/// Keys that come together do what they do one after another: one that goes through
/// an entry waits for the layout after the key before it.
#[test]
fn keys_that_come_together_go_through_an_entry_too() -> Checked {
    let mut fonts = font_set()?;
    let double = tokens(FontTier::Double);
    let up = [NamedKey::UP; 14];
    let down = [NamedKey::DOWN; 6];
    // From the end of the last entry round to the first one and on by a page.
    let page = [NamedKey::UP, NamedKey::DOWN, NamedKey::PAGE_DOWN];
    for (keys, shows) in [
        (&up[..], None),
        (&down[..], None),
        (&page[..], Some("atan(x)")),
    ] {
        let keys: Vec<_> = keys
            .iter()
            .map(|&key| press(KeyMeaning::Named(key)))
            .collect();
        let (mut first, mut ends) = (None, Vec::new());
        for at_once in [1, 2, keys.len()] {
            let (mut ran, _) = opened_as(Calc::default(), 'f', (464, 184), double, &mut fonts)?;
            // The first key alone, so that the others come where it led.
            ran.round(vec![keys[0]], &mut fonts)?;
            first = selected(&ran);
            for keys in keys[1..].chunks(at_once) {
                ran.round(keys.to_vec(), &mut fonts)?;
                // Those that were put off come first in the next rounds.
                for _ in 1..at_once {
                    ran.round(Vec::new(), &mut fonts)?;
                }
            }
            if let Some(title) = shows {
                assert_eq!(selected(&ran).as_deref(), Some(title));
                assert_eq!(in_view(&ran)?, (true, false), "{at_once} at once");
            }
            ends.push((selected(&ran), top_of_selected(&ran)?));
        }
        // They led out of an entry, not only through it.
        assert_ne!(ends[0].0, first);
        assert_eq!(ends[1], ends[0]);
        assert_eq!(ends[2], ends[0]);
    }
    Ok(())
}

/// Where another entry was laid out says nothing about the selected one.
#[test]
fn a_panel_does_not_take_the_place_of_another_entry() -> Checked {
    let mut fonts = font_set()?;
    let double = tokens(FontTier::Double);
    let (mut ran, _) = opened_as(Calc::default(), 'f', (464, 184), double, &mut fonts)?;
    // At the end of the last entry.
    press_named(&mut ran, NamedKey::UP, &mut fonts)?;
    let (list, place) = list_of_panel(&ran.runtime).ok_or("no list")?;
    let last = selected(&ran);
    let panel = ran.app.panel.as_mut().ok_or("no panel")?;
    for tells_again in [false, true] {
        // Round to the first entry, and back without going through it.
        panel.apply(PanelAction::Next, MonoTime::ZERO);
        assert_eq!(panel.selected().map(PanelEntry::title), Some("sin(z)"));
        if tells_again {
            panel.laid_out(&list, &place);
        }
        panel.apply(PanelAction::Previous, MonoTime::ZERO);
        assert_eq!(panel.selected().map(PanelEntry::title), last.as_deref());
    }
    Ok(())
}

/// In a list that is lower than an entry the arrow keys go through the entry
/// first, so that its last line, the reason, comes into view.
#[test]
fn the_arrow_keys_scroll_through_an_entry_that_is_higher_than_the_list() -> Checked {
    let mut fonts = font_set()?;
    let app = Calc::default();
    let (mut ran, _) = opened_as(app, 'f', (464, 184), tokens(FontTier::Double), &mut fonts)?;
    search(&mut ran, "refine", &mut fonts)?;
    let first = selected(&ran);
    assert_eq!(first.as_deref(), Some("refine <variable> <input> <width>"));
    assert_eq!(in_view(&ran)?, (true, false));
    let mut steps = 0;
    let step = DEFAULT_SCROLL_LINE_STEP.units();
    while !in_view(&ran)?.1 {
        let before = top_of_selected(&ran)?;
        press_named(&mut ran, NamedKey::DOWN, &mut fonts)?;
        assert_eq!(selected(&ran), first);
        // A line at a time, so that nothing is passed over.
        let moved = before - top_of_selected(&ran)?;
        assert!(0 < moved && moved <= step, "{moved}");
        steps += 1;
        assert!(steps < 40, "the reason does not come into view");
    }
    assert!(steps > 1);
    assert!(!in_view(&ran)?.0);
    // At its end the next key goes on.
    while selected(&ran) == first {
        press_named(&mut ran, NamedKey::DOWN, &mut fonts)?;
        steps += 1;
        assert!(steps < 40, "the next entry is not selected");
    }
    let next = selected(&ran);
    assert_eq!(next.as_deref(), Some("f-refine <input> [<scope>]"));
    // The way back starts at the end, and goes through the entry too.
    press_named(&mut ran, NamedKey::UP, &mut fonts)?;
    assert_eq!(in_view(&ran)?, (false, true));
    steps = 0;
    while !in_view(&ran)?.0 {
        assert_eq!(selected(&ran), first);
        press_named(&mut ran, NamedKey::UP, &mut fonts)?;
        steps += 1;
        assert!(steps < 40, "the title does not come into view");
    }
    assert_eq!(selected(&ran), first);
    press_named(&mut ran, NamedKey::UP, &mut fonts)?;
    assert_ne!(selected(&ran), first);
    Ok(())
}

/// In a list that has room for an entry, an arrow key moves the list only when the
/// entry is not in view as a whole.
#[test]
fn an_arrow_key_moves_a_list_no_further_than_it_has_to() -> Checked {
    let mut fonts = font_set()?;
    let mut ran = opened(EditBuffer::new(), 'f', &mut fonts)?;
    let tops = |ran: &Ran| -> Checked<Vec<i32>> {
        let boxes = ran.runtime.layout(SURFACE).ok_or("no layout")?.boxes();
        let options = (0..boxes.len()).filter(|&at| boxes[at].kind.name() == "palette-option");
        Ok(options.map(|at| top(boxes, at)).collect())
    };
    // Two entries fit, and the third one only in part.
    for (named, moves) in [
        (NamedKey::DOWN, false),
        (NamedKey::DOWN, true),
        (NamedKey::UP, false),
    ] {
        let before = tops(&ran)?;
        press_named(&mut ran, named, &mut fonts)?;
        assert_eq!(tops(&ran)? != before, moves, "{named:?}");
    }
    Ok(())
}

/// A list says how many entries match, and each entry which of them it is.
#[test]
fn a_filtered_list_counts_the_entries_that_match() -> Checked {
    let mut fonts = font_set()?;
    let mut ran = opened(EditBuffer::new(), 't', &mut fonts)?;
    let output = ran.round(vec![press(KeyMeaning::Char('q'))], &mut fonts)?;
    // The third of six is the only one now.
    let nodes = Nodes::of(&output)?;
    assert_eq!(nodes.one(Role::ListBox)?.size_of_set(), Some(1));
    let option = nodes.one(Role::ListBoxOption)?;
    assert_eq!(option.label(), Some("Square root"));
    assert_eq!(option.position_in_set(), Some(0));
    Ok(())
}

/// Every entry of both panels fits across, in each language, with the text that
/// is a third longer too, and at each text size, and the largest frame is far
/// from what a display list holds.
#[test]
fn no_text_is_cut_off_across() -> Checked {
    let mut fonts = font_set()?;
    let mut most = (0, 0);
    for tier in FontTier::ALL {
        for locale in [Locale::En, Locale::De, Locale::QpsPloc] {
            for letter in ['t', 'f'] {
                let app = Calc {
                    locale,
                    ..Calc::default()
                };
                let width = if tier == FontTier::Standard { 360 } else { 464 };
                let size = (width, MAX_BUFFER_SIDE);
                let (mut ran, mut output) = opened_as(app, letter, size, tokens(tier), &mut fonts)?;
                // The entries that no round has laid out yet. The surface is as high
                // as one can be, and some pages further down are the others.
                let panel = ran.app.panel.as_ref().ok_or("no panel")?;
                let mut left: BTreeSet<usize> = (0..panel.matches().len()).collect();
                for _ in 0..4 {
                    let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
                    let cut = laid.boxes().iter().find(|b| b.overflow.x);
                    assert_eq!(cut.map(|b| b.kind), None, "{tier:?} {locale:?} {letter}");
                    let options = laid.boxes().iter();
                    let options = options.filter(|b| b.kind.name() == "palette-option");
                    for (number, option) in options.enumerate() {
                        if !option.skipped {
                            left.remove(&number);
                            // The highlight goes from side to side.
                            let list = option.parent.ok_or("no list")?;
                            let list = laid.boxes()[list].size;
                            assert_eq!(option.size.width(), list.width());
                        }
                    }
                    let (_, list, _) = output.frames.last().ok_or("no frame")?;
                    most.0 = most.0.max(list.commands().len());
                    most.1 = most.1.max(list.items());
                    if left.is_empty() {
                        break;
                    }
                    let page = press(KeyMeaning::Named(NamedKey::PAGE_DOWN));
                    output = ran.round(vec![page; 6], &mut fonts)?;
                }
                assert_eq!(left, BTreeSet::new(), "{tier:?} {locale:?} {letter}");
            }
        }
    }
    assert!(
        most.0 < MAX_COMMANDS && most.1 < MAX_DRAWN_ITEMS,
        "{most:?}"
    );
    Ok(())
}

/// The event script opens both panels, filters, moves, inserts and closes, and
/// two runs of it write the same record.
#[test]
fn a_script_inserts_from_the_panels() -> Checked {
    let (driver, first) = run("insert-from-panels", EditBuffer::new())?;
    let (_, second) = run("insert-from-panels", EditBuffer::new())?;
    assert_eq!(first.text(), second.text());
    let app = driver.shell.app();
    assert!(app.panel.is_none());
    assert_eq!(text_of(&app.line), "rootn(x, □)");
    let text = first.text();
    for line in [
        "matches 6 selected Some(\"Fraction\")",
        "query \"ro\"",
        "matches 2 selected Some(\"Square root\")",
        "matches 2 selected Some(\"Nth root\")",
        "matches 83 selected Some(\"atan(x)\")",
        "matches 83 selected Some(\"field-value <input> <field>\")",
    ] {
        assert!(text.contains(line), "{line} is not in\n{text}");
    }
    Ok(())
}

/// What the constants of the tables stand for in a panel.
#[test]
fn the_entries_stand_for_the_rows_of_the_tables() -> Checked {
    let panel = searched(Locale::En, "")?;
    let mut choices = panel.matches().map(PanelEntry::choice);
    for function in FUNCTIONS {
        let insertion = PanelChoice::Insert(Insertion::Function(function.name));
        assert_eq!(choices.next(), Some(insertion));
    }
    for name in ["pi", "i"] {
        let insertion = PanelChoice::Insert(Insertion::Name(name));
        assert_eq!(choices.next(), Some(insertion));
    }
    for operation in OPERATIONS {
        assert_eq!(choices.next(), Some(PanelChoice::Operation(operation.name)));
    }
    assert_eq!(choices.next(), None);
    Ok(())
}
