use super::*;
use crate::presentation::{Identifier, MAX_NODES, Operator};
use crate::{Item, Items, NodeId, Start};

/// The tree of `text`, which may be longer than a line of input.
fn read(text: &str) -> PresentationTree {
    let items: Vec<Item> = text.chars().map(Item::Char).collect();
    let tree =
        PresentationTree::of_line(&Items::of_characters(NodeId::new(3), &items), Start::Input);
    let is_text = matches!(tree.root().kind(), NodeKind::Text(_));
    assert!(!is_text, "{text} is no formula");
    tree
}

/// `tree` with nothing opened.
fn short(tree: &PresentationTree) -> Shortened {
    tree.shortened(&Opened::new(), Bounds::SHOWN).unwrap()
}

/// `tree` with the first place opened `steps` times.
fn after(tree: &PresentationTree, steps: usize) -> Shortened {
    let mut opened = Opened::new();
    for _ in 0..steps {
        let next = tree.shortened(&opened, Bounds::SHOWN).unwrap();
        opened.open(next.omissions()[0].id());
    }
    tree.shortened(&opened, Bounds::SHOWN).unwrap()
}

/// What is left out of `short`: how many parts of which kind, and the
/// characters of `text` that they show.
fn omitted<'a>(short: &Shortened, text: &'a str) -> Vec<(usize, Elided, &'a str)> {
    let shown = |origin| match origin {
        Origin::Fragment(items) => text.get(items.start()..items.end()).unwrap(),
        other => panic!("{other:?}"),
    };
    let omissions = short.omissions().iter();
    omissions
        .map(|omission| (omission.count(), omission.what(), shown(omission.origin())))
        .collect()
}

/// `count` names, each other than the one before it.
fn names(count: usize, sign: &str) -> String {
    let names: Vec<String> = (0..count).map(|k| format!("x{k}")).collect();
    names.join(sign)
}

/// `count` times `open` around `inner`, closed with `close`.
fn nested(count: usize, open: &str, inner: &str, close: &str) -> String {
    [&open.repeat(count), inner, &close.repeat(count)].concat()
}

#[test]
fn a_sum_of_more_than_twenty_terms_shows_five_at_each_end() {
    let text = names(20, "+");
    let tree = read(&text);
    assert_eq!(short(&tree).tree(), &tree);
    assert_eq!(short(&tree).omissions(), []);

    let text = names(21, "-");
    let one_more = short(&read(&text));
    assert_eq!(
        one_more.tree().linear_text(),
        "x0 - x1 - x2 - x3 - x4 - ... (11 terms) - x16 - x17 - x18 - x19 - x20"
    );
    let hidden = "x5-x6-x7-x8-x9-x10-x11-x12-x13-x14-x15";
    assert_eq!(omitted(&one_more, &text), [(11, Elided::Terms, hidden)]);
}

#[test]
fn a_product_of_more_than_twenty_factors_shows_five_at_each_end() {
    let tree = read(&names(20, "*"));
    assert_eq!(short(&tree).tree(), &tree);

    let text = names(21, "*");
    let one_more = short(&read(&text));
    assert_eq!(
        one_more.tree().linear_text(),
        "x0*x1*x2*x3*x4*... (11 factors)*x16*x17*x18*x19*x20"
    );
    let hidden = "x5*x6*x7*x8*x9*x10*x11*x12*x13*x14*x15";
    assert_eq!(omitted(&one_more, &text), [(11, Elided::Factors, hidden)]);
}

#[test]
fn a_number_of_more_than_forty_digits_shows_ten_at_each_end() {
    let digits = "1234567890".repeat(5);
    let tree = read(&digits[..40]);
    assert_eq!(short(&tree).tree(), &tree);

    let text = &digits[..41];
    let one_more = short(&read(text));
    let NodeKind::Row(nodes) = one_more.tree().root().kind() else {
        panic!("{one_more:?}");
    };
    let [head, mark, tail] = &nodes[..] else {
        panic!("{nodes:?}");
    };
    assert_eq!(head.kind(), &NodeKind::Number("1234567890".into()));
    assert_eq!(
        mark.kind(),
        &NodeKind::Ellipsis(Ellipsis::new(21, Elided::Digits))
    );
    assert_eq!(tail.kind(), &NodeKind::Number("2345678901".into()));
    assert_eq!(
        omitted(&one_more, text),
        [(21, Elided::Digits, "123456789012345678901")]
    );
    // The row is where the number was, and its nodes lie end to end.
    let items = |node: &Node| match node.origin() {
        Origin::Fragment(items) => (items.start(), items.end()),
        other => panic!("{other:?}"),
    };
    assert_eq!(items(one_more.tree().root()), (0, 41));
    assert_eq!(
        [items(head), items(mark), items(tail)],
        [(0, 10), (10, 31), (31, 41)]
    );

    // A point is no digit, and what stands around it is not cut.
    let tree = read(&format!("{digits}.{digits}"));
    assert_eq!(short(&tree).tree(), &tree);
}

#[test]
fn a_formula_of_more_than_sixteen_levels_shows_the_outer_eight() {
    let shapes: [fn(usize) -> String; 7] = [
        |count| nested(count, "sqrt(", "x", ")"),
        |count| nested(count, "rootn(", "x", ", 3)"),
        |count| nested(count, "1/(1 + ", "x", ")"),
        |count| nested(count, "x^(", "x", ")"),
        |count| nested(count, "(", "x", ")"),
        |count| nested(count, "abs(1 + ", "x", ")"),
        |count| nested(count, "piecewise(x > 0, ", "x", ", 0)"),
    ];
    for of in shapes {
        let tree = read(&of(16));
        assert_eq!(short(&tree).tree(), &tree, "{}", of(16));

        let text = of(17);
        let one_more = short(&read(&text));
        let [(9, Elided::Levels, hidden)] = omitted(&one_more, &text)[..] else {
            panic!("{one_more:?}");
        };
        // What is left out nests nine levels itself, and eight are around it.
        let inner = of(9);
        let inner = inner.strip_prefix('(').unwrap_or(&inner);
        assert!(hidden.contains(inner.trim_end_matches(')')), "{hidden}");
        assert!(!hidden.contains(of(10).trim_end_matches(')')), "{hidden}");
        assert_eq!(short(&read(&text)), one_more);
    }
}

#[test]
fn only_brackets_that_are_typed_count_as_a_level() {
    // The brackets of a denominator are not drawn, and the ones around a
    // piecewise base are only added.
    let count = |text: &str| Outline::of(read(text).root()).entries[0].levels;
    assert_eq!(count("x"), 0);
    assert_eq!(count("(x)"), 1);
    assert_eq!(count("f(x)"), 1);
    assert_eq!(count("1/(x)"), 1);
    assert_eq!(count("(x)^2"), 1);
    assert_eq!(count("piecewise(x > 0, x, 0)^2"), 1);
    assert_eq!(count("-(-(x))"), 2);
}

#[test]
fn a_part_that_is_left_out_is_not_looked_into() {
    // Each term has a long number in it, and only the ones that are shown have
    // an omission of their own.
    let long = "7".repeat(41);
    let text = vec![format!("{long}*x"); 21].join("+");
    let whats: Vec<Elided> = short(&read(&text))
        .omissions()
        .iter()
        .map(Omission::what)
        .collect();
    let digits = [Elided::Digits; 5];
    assert_eq!(whats, [&digits[..], &[Elided::Terms], &digits].concat());
}

#[test]
fn a_condition_beside_a_value_is_never_left_out() {
    let long = names(30, " + ");
    let text = format!("piecewise({long} > 0, {long}, {long})");
    let shown = short(&read(&text));
    // The value and the value otherwise, but not the condition.
    let counts: Vec<usize> = shown.omissions().iter().map(Omission::count).collect();
    assert_eq!(counts, [20, 20]);
    assert!(shown.tree().linear_text().contains(&format!("{long} > 0")));

    // Nor are the conditions of a list.
    let one = read(&long).root().clone();
    let list = Node::new(NodeKind::ConditionList(vec![one; 30]), Origin::Frame).unwrap();
    let list = PresentationTree::new(list);
    assert_eq!(short(&list).tree(), &list);
}

#[test]
fn each_step_doubles_what_is_shown() {
    let hidden = |tree: &PresentationTree, steps| -> Vec<usize> {
        let shown = after(tree, steps);
        shown.omissions().iter().map(Omission::count).collect()
    };
    for sign in ["+", "*"] {
        let tree = read(&names(41, sign));
        assert_eq!(hidden(&tree, 0), [31]);
        assert_eq!(hidden(&tree, 1), [21]);
        assert_eq!(after(&tree, 2).tree(), &tree);
    }
    let tree = read(&"1234567890".repeat(9));
    assert_eq!(hidden(&tree, 0), [70]);
    assert_eq!(hidden(&tree, 1), [50]);
    assert_eq!(after(&tree, 2).tree(), &tree);

    // What is opened of a nested formula is shown as one of its own.
    let tree = read(&nested(30, "sqrt(", "x", ")"));
    assert_eq!(hidden(&tree, 0), [22]);
    assert_eq!(hidden(&tree, 1), [14]);
    assert_eq!(after(&tree, 2).tree(), &tree);
}

#[test]
fn closing_goes_back_step_by_step() {
    let sum = names(50, "+");
    let tree = read(&format!("({sum})/({sum})"));
    let shorten = |opened: &Opened| tree.shortened(opened, Bounds::SHOWN).unwrap();
    let mut opened = Opened::new();
    let mut seen = Vec::new();
    for place in [1, 0, 0] {
        let shown = shorten(&opened);
        assert_eq!(shown.applied(), opened.steps());
        opened.open(shown.omissions()[place].id());
        seen.push(shown);
    }
    // The numerator is whole after two steps, and one more changes nothing.
    assert_eq!(shorten(&opened).omissions().len(), 1);
    assert_eq!(opened.steps(), 3);
    while let Some(before) = seen.pop() {
        assert!(opened.close().is_some());
        assert_eq!(shorten(&opened), before);
    }
    assert_eq!(opened.close(), None);

    let id = shorten(&opened).omissions()[0].id();
    opened.open(id);
    opened.open(id);
    opened.keep(1);
    assert_eq!(opened.steps(), 1);
    opened.keep(1);
    assert_eq!(opened.steps(), 1);
}

/// `tree` with every place opened until nothing is left out.
fn opened_wide(tree: &PresentationTree) -> Shortened {
    let bounds = Bounds {
        nodes: MAX_NODES,
        characters: MAX_NODES,
        levels: 1_000,
    };
    let mut opened = Opened::new();
    loop {
        let shown = tree.shortened(&opened, bounds).unwrap();
        assert_eq!(shown.applied(), opened.steps());
        let Some(first) = shown.omissions().first() else {
            return shown;
        };
        opened.open(first.id());
    }
}

#[test]
fn a_formula_that_is_opened_everywhere_is_the_whole_one() {
    let long = "9".repeat(100);
    let product = names(25, "*");
    let deep = nested(40, "sqrt(1 + ", &long, ")");
    let term = format!("{long}/{long}*({product} + {deep})^{long}");
    for text in [
        names(100, "+"),
        product.clone(),
        long.clone(),
        deep.clone(),
        vec![term; 22].join(" - "),
    ] {
        let tree = read(&text);
        assert!(!short(&tree).omissions().is_empty());
        let whole = opened_wide(&tree);
        assert_eq!(whole.tree(), &tree);
        assert_eq!(whole.tree().linear_text(), tree.linear_text());
    }
}

#[test]
fn a_sum_that_nearly_fills_a_display_text_is_shown_within_the_bounds() {
    let text = vec!["1"; 32_600].join("+");
    assert!(text.len() > 65_000);
    let tree = read(&text);
    let mut opened = Opened::new();
    let mut steps = 0;
    let full = loop {
        let shown = tree.shortened(&opened, Bounds::SHOWN).unwrap();
        assert!(shown.tree().root().count() + 2 <= Bounds::SHOWN.nodes);
        let [omission] = shown.omissions() else {
            panic!("{:?}", shown.omissions());
        };
        // What is shown and what is left out are all terms.
        let shown_terms = shown.tree().root().children().count() / 2;
        assert_eq!(shown_terms + omission.count(), 32_600);
        if omission.is_full() {
            break shown;
        }
        opened.open(omission.id());
        steps += 1;
    };
    // The last step does not fit: 2,560 terms have 5,119 nodes.
    assert_eq!((steps, full.applied()), (8, 7));
    assert_eq!(full.omissions()[0].count(), 32_600 - 1_280);
    opened.close();
    assert!(!tree.shortened(&opened, Bounds::SHOWN).unwrap().omissions()[0].is_full());

    assert_eq!(opened_wide(&tree).tree(), &tree);
}

#[test]
fn less_is_shown_when_the_formula_is_beyond_the_bounds() {
    // Twenty terms of twenty factors, each a sum of twenty names: nothing is
    // long, but all together are.
    let sum = format!("({})", names(20, "+"));
    let product = vec![sum; 20].join("*");
    let tree = read(&vec![product; 7].join("+"));
    assert!(tree.root().count() > Bounds::SHOWN.nodes);
    let shown = short(&tree);
    assert!(shown.tree().root().count() <= Bounds::SHOWN.nodes);
    // At most ten are shown of each, and five of more.
    let counts: Vec<usize> = shown.omissions().iter().map(Omission::count).collect();
    assert!(counts.iter().all(|count| *count == 15), "{counts:?}");
    assert!(shown.omissions().len() > 7);

    // Arguments are not left out.
    let call = read(&format!("f({})", names(3_000, ", ")));
    assert_eq!(call.shortened(&Opened::new(), Bounds::SHOWN), None);
}

#[test]
fn less_is_shown_when_the_characters_are_too_many() {
    // The numbers of a formula count by their characters.
    let bounds = |characters| Bounds {
        characters,
        ..Bounds::SHOWN
    };
    let number = read(&"1".repeat(30));
    let shorten = |characters| number.shortened(&Opened::new(), bounds(characters));
    assert_eq!(shorten(30).unwrap().tree(), &number);
    assert_eq!(shorten(29).unwrap().omissions()[0].count(), 20);
    assert_eq!(shorten(9).unwrap().omissions()[0].count(), 25);
    assert_eq!(shorten(4).unwrap().omissions()[0].count(), 26);
    assert_eq!(shorten(3), None);

    // Twenty terms of twenty numbers of forty digits have few nodes, and
    // 16,000 digits with 399 signs.
    let digits = |count: usize| "1".repeat(count);
    let product = vec![digits(40); 20].join("*");
    let tree = read(&vec![product; 20].join("+"));
    assert!(tree.root().count() < 1_000);
    // Half as much is shown of each: five terms of five factors, with ten
    // digits each.
    let shown = short(&tree);
    let counts: Vec<usize> = shown.omissions().iter().map(Omission::count).collect();
    assert_eq!(counts.iter().filter(|count| **count == 15).count(), 1 + 5);
    assert_eq!(counts.iter().filter(|count| **count == 30).count(), 5 * 5);
    assert_eq!(counts.len(), 31);

    // Fifteen such terms have 12,299 characters, and one with 11 digits fewer
    // than the last has as many as there may be.
    let of = |last: usize| {
        let factors = [vec![digits(40); 19], vec![digits(last)]].concat();
        let product = vec![digits(40); 20].join("*");
        let terms = [vec![product; 14], vec![factors.join("*")]].concat();
        read(&terms.join("+"))
    };
    let characters = |tree: &PresentationTree| {
        let text = tree.linear_text();
        text.chars().filter(|c| *c != ' ').count()
    };
    assert_eq!(characters(&of(29)), Bounds::SHOWN.characters);
    assert_eq!(short(&of(29)).tree(), &of(29));
    assert!(!short(&of(30)).omissions().is_empty());
}

#[test]
fn less_is_shown_when_signs_nest_too_deep_for_a_layout() {
    // Sixteen brackets, each with signs before it: these are levels for a
    // layout but not for what is long.
    let of = |signs: usize| read(&nested(16, &format!("{}(", "-".repeat(signs)), "x", ")"));
    assert_eq!(short(&of(3)).tree(), &of(3));
    let deeper = short(&of(4));
    let counts: Vec<usize> = deeper.omissions().iter().map(Omission::count).collect();
    assert_eq!(counts, [12]);
}

#[test]
fn a_formula_never_nests_deeper_than_the_bounds() {
    let tree = read(&nested(100, "sqrt(-", "x", ")"));
    let mut opened = Opened::new();
    let full = loop {
        let shown = tree.shortened(&opened, Bounds::SHOWN).unwrap();
        if shown.omissions()[0].is_full() {
            break shown;
        }
        opened.open(shown.omissions()[0].id());
    };
    // Each root with the sign in it is two levels, so 32 of them fit, and
    // eight are shown at a time.
    assert_eq!(full.omissions()[0].count(), 100 - 32);
}

#[test]
fn a_step_that_does_not_fit_where_the_formula_is_shown_is_refused() {
    let tree = read(&names(100, "+"));
    let mut opened = Opened::new();
    assert_eq!(opened.refusing_one_more(), None);
    let id = short(&tree).omissions()[0].id();
    opened.open(id);
    opened.open(id);
    let refused = opened.refusing_one_more().unwrap();
    let shown = tree.shortened(&refused, Bounds::SHOWN).unwrap();
    assert_eq!(shown.applied(), 1);
    assert_eq!(shown.omissions()[0].count(), 80);
    assert!(shown.omissions()[0].is_full());
    let none = refused.refusing_one_more().unwrap();
    assert_eq!(none.refusing_one_more(), None);
    let shown = tree.shortened(&none, Bounds::SHOWN).unwrap();
    assert_eq!((shown.applied(), shown.omissions()[0].count()), (0, 90));

    // The step that was refused is the first one to go.
    let mut refused = refused;
    refused.close();
    let shown = tree.shortened(&refused, Bounds::SHOWN).unwrap();
    assert_eq!(
        (shown.applied(), shown.omissions()[0].is_full()),
        (1, false)
    );
}

#[test]
fn a_note_stands_behind_each_mark() {
    let text = format!("{} + {}", names(30, "*"), "5".repeat(50));
    let shown = short(&read(&text));
    let noted = shown.with_notes(|omission| format!("{} {:?}", omission.count(), omission.what()));
    assert_eq!(
        noted.linear_text(),
        "x0*x1*x2*x3*x4*... (20 factors)[20 Factors]*x25*x26*x27*x28*x29 + \
         5555555555... (30 digits)[30 Digits]5555555555"
    );
    assert_eq!(noted.root().count(), shown.tree().root().count() + 4);

    // A mark that the formula had before is none of an omission.
    let mark = NodeKind::Ellipsis(Ellipsis::new(3, Elided::Terms));
    let nodes = vec![
        leaf(mark, Origin::Frame).unwrap(),
        leaf(
            NodeKind::Operator(Operator::infix(Symbol::Plus)),
            Origin::Frame,
        )
        .unwrap(),
        leaf(NodeKind::Identifier(Identifier::from("x")), Origin::Frame).unwrap(),
    ];
    let tree = PresentationTree::new(Node::new(NodeKind::Row(nodes), Origin::Frame).unwrap());
    assert_eq!(short(&tree).with_notes(|_| "note".into()), tree);
}

#[test]
fn every_kind_of_node_keeps_its_children() {
    // Each shape holds a long number in each of its slots.
    let long = || leaf(NodeKind::Number("8".repeat(50)), Origin::Frame).unwrap();
    let kinds = [
        NodeKind::Row(vec![long()]),
        NodeKind::Fraction {
            numerator: long(),
            denominator: long(),
        },
        NodeKind::SquareRoot(long()),
        NodeKind::NthRoot {
            radicand: long(),
            degree: long(),
        },
        NodeKind::Superscript {
            base: long(),
            exponent: long(),
        },
        NodeKind::Subscript {
            base: long(),
            subscript: long(),
        },
        NodeKind::SubSuperscript {
            base: long(),
            subscript: long(),
            exponent: long(),
        },
        NodeKind::Table(Table::new(2, vec![long(), long()]).unwrap()),
        NodeKind::ErrorMark(long()),
    ];
    for kind in kinds {
        let slots = kind.children().count();
        let tree = PresentationTree::new(Node::new(kind, Origin::Frame).unwrap());
        let shown = short(&tree);
        assert_eq!(shown.omissions().len(), slots, "{tree:?}");
        assert_eq!(shown.tree().root().kind().name(), tree.root().kind().name());
        assert_eq!(opened_wide(&tree).tree(), &tree);
    }
}
