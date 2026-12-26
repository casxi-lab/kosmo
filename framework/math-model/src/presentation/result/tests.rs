use super::*;
use crate::display::{Answer, ErrorKind, Freshness, TextPlace, Unreadable};
use crate::presentation::MAX_NODES;
use crate::version::Versions;
use crate::{NodeId, Place};

fn item(content: Content) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content,
    }
}

/// A value with functions, its condition and its assumptions.
fn answer(text: &str, condition: Option<&str>, assumptions: Option<&str>) -> DisplayItem {
    item(Content::Answer(Answer {
        kind: ValueKind::FunctionValue,
        text: text.to_owned(),
        condition: condition.map(str::to_owned),
        assumptions: assumptions.map(str::to_owned),
    }))
}

/// The only part, or the part after the value `x`.
fn last(item: &DisplayItem) -> ResultPart {
    item.parts().unwrap().pop().unwrap()
}

/// The characters that `node` shows, by its origin.
fn shown<'a>(part: &'a ResultPart, node: &Node) -> &'a str {
    let Origin::Fragment(items) = node.origin() else {
        panic!("{node:?}");
    };
    part.block().text_of(items).unwrap()
}

/// What each row of a list shows, after a check that the list shows the
/// whole text and that nothing of it is lost but what stands between the
/// rows.
fn rows<'a>(part: &'a ResultPart, between: &str) -> Vec<&'a str> {
    let root = part.tree().root();
    let NodeKind::ConditionList(nodes) = root.kind() else {
        panic!("{root:?}");
    };
    assert_eq!(shown(part, root), part.block().text());
    let rows: Vec<&str> = nodes.iter().map(|node| shown(part, node)).collect();
    let text = part.block().text();
    let inside = text.strip_prefix("and(").and_then(|t| t.strip_suffix(')'));
    assert_eq!(rows.join(between), inside.unwrap_or(text));
    rows
}

#[test]
fn a_part_for_each_line_in_their_order() {
    let roles = |item: &DisplayItem| -> Vec<ResultRole> {
        let parts = item.parts().unwrap();
        // Each part has the text of its line, and a block of its own.
        let lines = item.lines(Freshness::Current);
        assert_eq!(parts.len(), lines.len());
        for (part, line) in parts.iter().zip(&lines) {
            assert!(line.ends_with(&format!("): {}", part.block().text())));
            assert_eq!(shown(part, part.tree().root()), part.block().text());
            assert_eq!(part.block().items().block(), NodeId::new(0));
            assert_eq!(part.cut_from(), None);
        }
        parts.iter().map(ResultPart::role).collect()
    };
    let function = ResultRole::Value(ValueKind::FunctionValue);
    assert_eq!(
        roles(&item(Content::Value("x/2".into()))),
        [ResultRole::Value(ValueKind::Term)]
    );
    assert_eq!(roles(&answer("log(x)", None, None)), [function]);
    assert_eq!(
        roles(&answer("log(x)", Some("x != 0"), None)),
        [function, ResultRole::Condition]
    );
    assert_eq!(
        roles(&answer("log(x)", None, Some("x: real"))),
        [function, ResultRole::Assumptions]
    );
    assert_eq!(
        roles(&answer("log(x)", Some("x != 0"), Some("x: real"))),
        [function, ResultRole::Condition, ResultRole::Assumptions]
    );
}

#[test]
fn what_is_no_value_has_no_parts() {
    let location = crate::display::Location {
        operand: 0,
        frames: Vec::new(),
    };
    for content in [
        Content::State("Undecided".into()),
        Content::Error {
            kind: ErrorKind::DivisionByZero,
            place: Place::Line,
            characters: None,
        },
        Content::ErrorAt {
            kind: ErrorKind::Syntax,
            location,
            place: TextPlace::Input(Place::Line),
            characters: None,
        },
        Content::Unreadable(Unreadable::Malformed),
    ] {
        assert_eq!(item(content).parts(), Ok(Vec::new()));
    }
}

/// How many lists of conditions there are at `node` and below it.
fn lists(node: &Node) -> usize {
    let here = usize::from(matches!(node.kind(), NodeKind::ConditionList(_)));
    here + node.children().map(lists).sum::<usize>()
}

#[test]
fn only_the_outermost_and_is_a_list() {
    let condition = |text: &str| last(&answer("x", Some(text), None));
    let listed = condition("and(x != 0, y > 0, z == 1)");
    assert_eq!(rows(&listed, ", "), ["x != 0", "y > 0", "z == 1"]);

    // One condition is itself, and so is an outermost `or`.
    let one = condition("-1 + x != 0");
    assert!(matches!(one.tree().root().kind(), NodeKind::Row(_)));
    assert_eq!(one.tree().linear_text(), "-1 + x != 0");
    let either = condition("or(x > 0, and(y > 0, z > 0))");
    assert_eq!(either.tree().root().children().count(), 3);
    assert!(matches!(either.tree().root().kind(), NodeKind::Row(_)));
    assert_eq!(lists(either.tree().root()), 0);

    // An `and` or `or` inside is a row with its sign, which needs no brackets
    // on a line of its own.
    let nested = condition("and(or(x > 0, y > 0), not(and(x > 1, y > 1)))");
    assert_eq!(
        rows(&nested, ", "),
        ["or(x > 0, y > 0)", "not(and(x > 1, y > 1))"]
    );
    let NodeKind::ConditionList(nodes) = nested.tree().root().kind() else {
        panic!("{nested:?}");
    };
    assert_eq!(nodes[0].children().count(), 3);
    assert_eq!(nodes[0].linear_text(), "or(x > 0, y > 0)");
    assert_eq!(nodes[1].linear_text(), "not(and(x > 1, y > 1))");
    assert_eq!(lists(nested.tree().root()), 1);
}

#[test]
fn a_condition_that_is_not_read_is_a_text() {
    for text in ["x", "x >", "even(x)?"] {
        let part = last(&answer("x", Some(text), None));
        assert_eq!(part.tree().root().kind(), &NodeKind::Text(text.into()));
    }
}

#[test]
fn each_assumption_is_a_text() {
    let assumptions = |text: &str| last(&answer("x", None, Some(text)));
    let several = assumptions("n: integer, n: positive, \u{3b1}: real");
    assert_eq!(
        rows(&several, ", "),
        ["n: integer", "n: positive", "\u{3b1}: real"]
    );
    let nodes = several.tree().root().children();
    assert!(nodes.zip(rows(&several, ", ")).all(|(node, row)| {
        let text = NodeKind::Text(row.into());
        node.kind() == &text
    }));
    assert_eq!(several.tree().root().levels(), 2);
    let one = assumptions("x: positive");
    assert_eq!(one.tree().root().levels(), 1);
    assert_eq!(
        one.tree().root().kind(),
        &NodeKind::Text("x: positive".into())
    );
}

/// A sum of ones with `bytes` bytes, the first number of which is longer when
/// the number of bytes is even.
fn sum(bytes: usize) -> String {
    let first = if bytes.is_multiple_of(2) { "10" } else { "1" };
    let text = first.to_owned() + &"+1".repeat((bytes - first.len()) / 2);
    assert_eq!(text.len(), bytes);
    text
}

#[test]
fn a_value_is_whole_up_to_65536_bytes() {
    let fits = last(&item(Content::Value(sum(MAX_DISPLAY_BYTES))));
    assert_eq!(fits.cut_from(), None);
    assert_eq!(fits.block().text().len(), 65_536);
    // Every number and every sign is a node, and the row: as many as a tree
    // may have.
    assert_eq!(fits.tree().root().count(), MAX_NODES);
    assert_eq!(fits.tree().root().levels(), 2);

    // With one byte more only the beginning is there. It is another sum, the
    // one above, so it is not read.
    let long = item(Content::Value(sum(MAX_DISPLAY_BYTES) + "1"));
    let cut = last(&long);
    assert_eq!(cut.cut_from(), Some(65_537));
    let text = cut.block().text();
    assert_eq!(text, sum(MAX_DISPLAY_BYTES));
    assert_eq!(cut.tree().root().kind(), &NodeKind::Text(text.into()));
    let line = long.lines(Freshness::Current).remove(0);
    assert!(line.ends_with(&format!("): {text} ... (65537 bytes)")));

    // The beginning of a condition is another condition here. The value takes
    // one of the bytes.
    let condition = "0 != 10".to_owned() + &"+1".repeat(32_765);
    let cut = last(&answer("x", Some(&condition), None));
    assert_eq!(cut.cut_from(), Some(65_537));
    let text = cut.block().text();
    assert_eq!(text, &condition[..65_535]);
    assert_eq!(cut.tree().root().kind(), &NodeKind::Text(text.into()));

    // More nodes than a tree may have, in fewer bytes than a text may have.
    let products = vec!["(-x)"; 12_000].join("*");
    let many = last(&item(Content::Value(products.clone())));
    assert_eq!(many.cut_from(), None);
    assert_eq!(many.tree().root().kind(), &NodeKind::Text(products));
}

#[test]
fn the_parts_share_the_bytes_as_the_lines_do() {
    // `and(x > 0, x > 0, …)` and `x: real, x: real, …` of at least some bytes.
    let condition = |bytes: usize| {
        let conditions = vec!["x > 0"; bytes / 7 + 1].join(", ");
        format!("and({conditions})")
    };
    let assumptions = |bytes: usize| vec!["x: real"; bytes / 9 + 1].join(", ");
    for [value, under, given] in [
        [70_000, 70_000, 70_000],
        [70_000, 100, 30_000],
        [101, 70_000, 40_000],
        [30_001, 20_000, 70_000],
        [21_845, 21_845, 21_845],
    ] {
        let long = answer(
            &sum(value),
            Some(&condition(under)),
            Some(&assumptions(given)),
        );
        let parts = long.parts().unwrap();
        let mut bytes = 0;
        for (part, line) in parts.iter().zip(long.lines(Freshness::Current)) {
            let text = part.block().text();
            let end = match part.cut_from() {
                Some(length) => format!("): {text} ... ({length} bytes)"),
                None => format!("): {text}"),
            };
            assert!(line.ends_with(&end), "{value} {under} {given}");
            let one = matches!(part.tree().root().kind(), NodeKind::Text(_));
            assert_eq!(one, part.cut_from().is_some());
            bytes += text.len();
        }
        assert_eq!(parts.len(), 3);
        assert!(bytes <= MAX_DISPLAY_BYTES);
    }
}

#[test]
fn a_character_is_not_cut_in_two() {
    let long = item(Content::Value("\u{e9}".repeat(32_768) + "\u{e9}"));
    assert_eq!(last(&long).block().text().len(), 65_536);
    let odd = item(Content::Value("x".to_owned() + &"\u{e9}".repeat(32_768)));
    let part = last(&odd);
    assert_eq!(part.block().text().len(), 65_535);
    assert_eq!(part.cut_from(), Some(65_537));
}

#[test]
fn a_control_character_in_any_part_is_an_error() {
    let refused = |byte| Err(DisplayBlockError::Control { byte });
    assert_eq!(item(Content::Value("x\n".into())).parts(), refused(1));
    assert_eq!(answer("x", Some("y\t"), None).parts(), refused(1));
    assert_eq!(answer("x", None, Some("\u{7f}")).parts(), refused(0));
    // The end of a text that is cut is in no part.
    let long = item(Content::Value(sum(MAX_DISPLAY_BYTES) + "\n"));
    assert_eq!(last(&long).cut_from(), Some(65_537));
}

#[test]
fn only_the_value_is_shortened() {
    let sum = vec!["x"; 30].join(" + ");
    let conditions = format!("and({sum} > 0, {})", vec!["x > 0"; 29].join(", "));
    let assumptions = vec!["x: real"; 50].join(", ");
    let long = answer(&sum, Some(&conditions), Some(&assumptions));
    let parts = long.parts().unwrap();
    let shown = shorten_value(&parts, &Opened::new()).unwrap();
    assert_eq!(shown.omissions()[0].count(), 20);
    // The conditions and the assumptions have no shorter form.
    for part in &parts[1..] {
        let whole = part.tree().shortened(&Opened::new(), Bounds::SHOWN);
        assert_eq!(whole.unwrap().tree(), part.tree());
    }
    let rows = |part: &ResultPart| part.tree().root().children().count();
    assert_eq!([rows(&parts[1]), rows(&parts[2])], [30, 50]);

    // A single condition could be shortened like a value, but the value is.
    let single = answer(&sum, Some(&format!("{sum} > 0")), None);
    let parts = single.parts().unwrap();
    let shown = shorten_value(&parts, &Opened::new()).unwrap();
    let value = parts[0].tree().shortened(&Opened::new(), Bounds::SHOWN);
    assert_eq!(Some(shown), value);
    assert_ne!(value.unwrap().tree(), parts[0].tree());
}

#[test]
fn a_state_and_an_error_have_nothing_to_shorten() {
    let long = format!("IterationLimit({})", vec!["x"; 1_000].join(" + "));
    let error = Content::Error {
        kind: ErrorKind::OutsideDomain,
        place: Place::Line,
        characters: None,
    };
    for content in [Content::State(long.clone()), error] {
        let shown = item(content);
        let before = shown.lines(Freshness::Current);
        assert_eq!(shorten_value(&shown.parts().unwrap(), &Opened::new()), None);
        assert_eq!(shown.lines(Freshness::Current), before);
    }
    // The state is written with the whole of its name.
    let lines = item(Content::State(long.clone())).lines(Freshness::Current);
    assert!(lines[0].ends_with(&long), "{lines:?}");
}

#[test]
fn the_condition_takes_its_nodes_first() {
    // A condition of `count` comparisons, four nodes each, in a list.
    let of = |count: usize| {
        let condition = format!("and({})", vec!["x > 0"; count].join(", "));
        let result = answer("a + b", Some(&condition), None);
        shorten_value(&result.parts().unwrap(), &Opened::new())
    };
    assert_eq!(of(1_022).unwrap().tree().linear_text(), "a + b");
    // The sum has four nodes, and 4 * 1,023 + 1 are 4,093.
    assert_eq!(of(1_023), None);
    assert_eq!(of(1_024), None);

    // So do the assumptions, each a node: these and the sum are 4,096.
    let of = |count: usize| {
        let assumptions = vec!["x: real"; count].join(", ");
        let result = answer("a + b", None, Some(&assumptions));
        shorten_value(&result.parts().unwrap(), &Opened::new())
    };
    assert_eq!(of(4_091).unwrap().tree().linear_text(), "a + b");
    assert_eq!(of(4_092), None);

    // More characters or levels than a value may have are no reason: that is
    // up to whoever draws the condition.
    let digits = format!("x > {}", "1".repeat(20_000));
    let brackets = format!("{}x{} > 0", "(".repeat(70), ")".repeat(70));
    for condition in [digits, brackets] {
        let result = answer("a + b", Some(&condition), None);
        let shown = shorten_value(&result.parts().unwrap(), &Opened::new());
        assert_eq!(shown.unwrap().tree().linear_text(), "a + b");
    }

    // A value without structure is shown as text, whatever stands beside it.
    let text = "?".repeat(20_000);
    let result = answer(&text, Some("x > 0"), None);
    let shown = shorten_value(&result.parts().unwrap(), &Opened::new()).unwrap();
    assert_eq!(shown.tree().root().kind(), &NodeKind::Text(text));
}
