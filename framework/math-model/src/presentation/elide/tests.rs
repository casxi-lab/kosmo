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
fn a_condition_does_not_make_its_value_too_deep() {
    // Nine levels around the value, and nine more in the condition beside it.
    let of = |roots: usize| {
        let condition = nested(9, "(", "x", ")") + " > 0";
        let value = format!("piecewise({condition}, x, 0)");
        read(&nested(roots, "sqrt(", &value, ")"))
    };
    assert_eq!(short(&of(8)).tree(), &of(8));
    assert_eq!(short(&of(15)).tree(), &of(15));
    // The seventeenth level is that of the cells.
    let counts: Vec<usize> = short(&of(16))
        .omissions()
        .iter()
        .map(Omission::count)
        .collect();
    assert_eq!(counts, [9]);
}

#[test]
fn a_sum_ends_at_a_relation_in_the_same_row() {
    // The line of an input can have all its signs in one row.
    let of = |sign: Symbol| {
        let name = |text: &str| leaf(NodeKind::Identifier(text.into()), Origin::Frame).unwrap();
        let infix = |sign| {
            let sign = NodeKind::Operator(Operator::infix(sign));
            leaf(sign, Origin::Frame).unwrap()
        };
        let sum = |text: &str, count: usize| {
            let mut nodes = vec![name(text)];
            for _ in 1..count {
                nodes.extend([infix(Symbol::Plus), name(text)]);
            }
            nodes
        };
        let nodes = [sum("a", 12), vec![infix(sign)], sum("b", 22)].concat();
        PresentationTree::new(Node::new(NodeKind::Row(nodes), Origin::Frame).unwrap())
    };
    let ends = [
        Symbol::Equal,
        Symbol::NotEqual,
        Symbol::Less,
        Symbol::LessOrEqual,
        Symbol::Greater,
        Symbol::GreaterOrEqual,
        Symbol::Binding,
        Symbol::AlmostEqual,
        Symbol::Comma,
        Symbol::And,
        Symbol::Or,
    ];
    for sign in Symbol::ALL {
        let is_end = ends.contains(sign);
        let counts: Vec<usize> = short(&of(*sign))
            .omissions()
            .iter()
            .map(Omission::count)
            .collect();
        // Twelve and twenty-two terms: both together with a plus or a minus, and
        // one less with another sign.
        let expected = match sign {
            Symbol::Plus | Symbol::Minus => 34 - 10,
            _ if is_end => 22 - 10,
            _ => 33 - 10,
        };
        assert_eq!(counts, [expected], "{sign:?}");
    }
    let equal = short(&of(Symbol::Equal)).tree().linear_text();
    let whole = format!("{} == b", ["a"; 12].join(" + "));
    assert!(equal.starts_with(&whole), "{equal}");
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
        assert!(shown.omissions().iter().all(|place| !place.is_full()));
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
    assert_eq!((opened.close(), opened.steps()), (None, 0));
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
        let Some(first) = shown.omissions().first() else {
            return shown;
        };
        assert!(!first.is_full());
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
    assert_eq!(steps, 8);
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

    // Arguments are not left out: this many have as many nodes as there may be.
    let call = |count| read(&format!("f({})", names(count, ", ")));
    assert_eq!(call(2_046).root().count(), Bounds::SHOWN.nodes);
    assert_eq!(short(&call(2_046)).tree(), &call(2_046));
    assert_eq!(call(2_047).shortened(&Opened::new(), Bounds::SHOWN), None);
}

#[test]
fn a_formula_is_shown_with_more_and_more_left_out() {
    // Numbers of more than 20 digits show 10 of them, 5 at each end, although a
    // mark in a number makes more nodes of it. Then they show fewer, and the sum
    // has too many terms too.
    let tree = read(&vec!["1".repeat(36); 8].join("+"));
    let shown: Vec<Shortened> = tree.shortenings(Bounds::SHOWN).collect();
    assert_eq!(shown[0], short(&tree));
    assert_eq!(shown[0].tree(), &tree);
    let counts: Vec<Vec<usize>> = shown[1..]
        .iter()
        .map(|shown| shown.omissions().iter().map(Omission::count).collect())
        .collect();
    assert_eq!(counts[0], [26; 8]);
    assert!(shown[2..].iter().all(|shown| !shown.omissions().is_empty()));
    let nodes: Vec<usize> = shown.iter().map(|s| s.tree().root().count()).collect();
    assert!(nodes[1] > nodes[0] && nodes[2] < nodes[1], "{nodes:?}");
    // Nothing comes twice, and nothing beyond the bounds.
    let small = read("x + 1");
    assert_eq!(small.shortenings(Bounds::SHOWN).count(), 1);
    let most = nodes[2];
    let bounds = Bounds {
        nodes: most + 2 * shown[2].omissions().len(),
        ..Bounds::SHOWN
    };
    let first = tree.shortenings(bounds).next();
    assert_eq!(first, tree.shortened(&Opened::new(), bounds));
}

#[test]
fn the_note_beside_each_mark_counts_too() {
    // Each argument is a row of three nodes with a note of two, and a comma.
    let call = |count| read(&format!("f({})", vec!["1".repeat(41); count].join(", ")));
    let shown = short(&call(584));
    let noted = shown.with_notes(|_| "21 digits".into());
    assert_eq!(noted.root().count(), 584 * 7 + 4);
    assert_eq!(call(585).shortened(&Opened::new(), Bounds::SHOWN), None);
}

#[test]
fn as_little_as_four_parts_and_two_levels_are_shown() {
    let shorten = |text: &str, characters, levels| {
        let bounds = Bounds {
            characters,
            levels,
            ..Bounds::SHOWN
        };
        let shown = read(text).shortened(&Opened::new(), bounds)?;
        let counts = shown.omissions().iter().map(Omission::count);
        Some(counts.collect::<Vec<_>>())
    };
    // Two terms and the two signs beside the mark are four characters.
    assert_eq!(shorten("a+b+c+d+e", 9, 64), Some(vec![]));
    assert_eq!(shorten("a+b+c+d+e", 6, 64), Some(vec![3]));
    assert_eq!(shorten("a+b+c+d+e", 3, 64), None);
    // One step earlier a sum of more than five terms shows two, not three.
    assert_eq!(shorten("a+b+c+d+e+f+g+h+i+j+k+l", 9, 64), Some(vec![10]));
    let roots = |count| nested(count, "sqrt(", "x", ")");
    assert_eq!(shorten(&roots(5), 12, 5), Some(vec![]));
    assert_eq!(shorten(&roots(5), 12, 4), Some(vec![3]));
    assert_eq!(shorten(&roots(3), 12, 2), Some(vec![2]));
    assert_eq!(shorten(&roots(3), 12, 0), None);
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
    // Of five digits the odd one is at the start.
    let five = shorten(9).unwrap().tree().linear_text();
    assert_eq!(five, "111... (25 digits)11");
    assert_eq!(shorten(4).unwrap().omissions()[0].count(), 26);
    assert_eq!(shorten(3), None);
    // A name counts by its characters too, and is never cut.
    let name = |length| read(&"n".repeat(length)).shortened(&Opened::new(), Bounds::SHOWN);
    assert!(name(12_288).is_some_and(|name| name.omissions().is_empty()));
    assert_eq!(name(12_289), None);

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
    let counts = |tree: &PresentationTree| -> Vec<usize> {
        short(tree)
            .omissions()
            .iter()
            .map(Omission::count)
            .collect()
    };
    assert_eq!(counts(&of(4)), [12]);
    // These are 64 levels, and one more sign is too much.
    let one_more = read(&format!("-{}", of(3).linear_text()));
    assert_eq!(counts(&one_more), [12]);

    // The signs of a condition count, which cannot be shortened.
    let not = |count: usize| {
        let condition = nested(count, "not(", "x > 0", ")");
        read(&format!("piecewise({condition}, x, 0)"))
    };
    let shorten = |count| not(count).shortened(&Opened::new(), Bounds::SHOWN);
    // The cells are a level too.
    assert!(shorten(63).is_some_and(|shown| shown.tree() == &not(63)));
    assert!(shorten(64).is_none());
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

/// How many parts each omission stands for, and whether it is full.
fn places(shown: &Shortened) -> Vec<(usize, bool)> {
    let omissions = shown.omissions().iter();
    omissions
        .map(|omission| (omission.count(), omission.is_full()))
        .collect()
}

#[test]
fn a_step_that_does_not_fit_leaves_the_other_places_to_open() {
    let numerator = vec!["1"; 5_000].join("+");
    let tree = read(&format!("({numerator})/({})", names(30, "+")));
    let shorten = |opened: &Opened| tree.shortened(opened, Bounds::SHOWN).unwrap();
    let ids: Vec<OmissionId> = short(&tree).omissions().iter().map(Omission::id).collect();
    let mut opened = Opened::new();
    while !shorten(&opened).omissions()[0].is_full() {
        opened.open(ids[0]);
    }
    assert_eq!(opened.steps(), 8);
    let full = shorten(&opened);
    assert_eq!(places(&full), [(5_000 - 1_280, true), (20, false)]);
    // One more there changes nothing.
    opened.open(ids[0]);
    assert_eq!(shorten(&opened), full);
    opened.open(ids[1]);
    let other = shorten(&opened);
    assert_eq!(places(&other), [(5_000 - 1_280, true)]);
    assert!(other.tree().root().count() < Bounds::SHOWN.nodes);
    assert_eq!(opened.close(), Some(ids[1]));
    assert_eq!(shorten(&opened), full);
}

#[test]
fn a_number_that_is_opened_makes_no_room_for_a_step_before_it() {
    // A long number takes six nodes with its mark and its note, and one when it
    // is opened. With twenty terms of the sum the formula is one node beyond the
    // bounds.
    let numbers = vec!["1".repeat(41); 570].join(", ");
    let last = vec!["y"; 29].join(", ");
    let tree = read(&format!("f({numbers}, {}, {last})", names(100, "+")));
    let ids: Vec<OmissionId> = short(&tree).omissions().iter().map(Omission::id).collect();
    let [first, second, .., sum] = ids[..] else {
        panic!("{ids:?}");
    };
    let mut opened = Opened::new();
    for (place, numbers) in [(sum, 570), (first, 569), (sum, 569), (second, 568)] {
        opened.open(place);
        let shown = tree.shortened(&opened, Bounds::SHOWN).unwrap();
        let mut places = places(&shown);
        assert_eq!(places.pop(), Some((90, true)));
        assert_eq!(places, vec![(21, false); numbers]);
    }
}

#[test]
fn a_step_that_is_too_large_where_the_formula_is_shown_is_refused() {
    let sum = names(100, "+");
    let tree = read(&format!("({sum})/({})", names(30, "+")));
    let shorten = |opened: &Opened| tree.shortened(opened, Bounds::SHOWN).unwrap();
    let mut opened = Opened::new();
    let whole = shorten(&opened);
    assert_eq!(opened.refusing_last(&whole), None);
    let ids: Vec<OmissionId> = whole.omissions().iter().map(Omission::id).collect();
    opened.open(ids[0]);
    let once = shorten(&opened);
    opened.open(ids[0]);
    assert_eq!(places(&shorten(&opened)), [(60, false), (20, false)]);
    let mut refused = opened.refusing_last(&shorten(&opened)).unwrap();
    assert_eq!(places(&shorten(&refused)), [(80, true), (20, false)]);
    assert_eq!(shorten(&refused).tree(), once.tree());

    // What is opened later is another place, or the same one, which stays full.
    refused.open(ids[1]);
    assert_eq!(places(&shorten(&refused)), [(80, true)]);
    refused.close();
    refused.open(ids[0]);
    assert_eq!(places(&shorten(&refused)), [(80, true), (20, false)]);
    refused.close();
    refused.close();
    assert_eq!(shorten(&refused), once);

    // When that is too large as well, the step before it is refused.
    let refused = opened.refusing_last(&shorten(&opened)).unwrap();
    let refused = refused.refusing_last(&shorten(&refused)).unwrap();
    assert_eq!(places(&shorten(&refused)), [(90, true), (20, false)]);
    assert_eq!(refused.refusing_last(&shorten(&refused)), None);

    // The step to refuse can be one before the last: it is the last one of those
    // that are too large first.
    opened.open(ids[1]);
    assert_eq!(opened.first(0), Opened::new());
    assert_eq!(opened.first(3), opened);
    let two = opened.first(2);
    assert_eq!(two.steps(), 2);
    let refused = opened.refusing_last(&shorten(&two)).unwrap();
    assert_eq!(places(&shorten(&refused)), [(80, true)]);
}

#[test]
fn a_place_with_a_refused_step_stays_open_when_another_step_does_not_fit() {
    let ones = vec!["1"; 5_000].join("+");
    let tree = read(&format!("({})/({ones})", names(100, "+")));
    let shorten = |opened: &Opened| tree.shortened(opened, Bounds::SHOWN).unwrap();
    let ids: Vec<OmissionId> = short(&tree).omissions().iter().map(Omission::id).collect();
    let mut opened = Opened::new();
    opened.open(ids[0]);
    opened.open(ids[0]);
    let mut opened = opened.refusing_last(&shorten(&opened)).unwrap();
    assert_eq!(places(&shorten(&opened)), [(80, true), (4_990, false)]);
    for _ in 0..8 {
        opened.open(ids[1]);
        assert_eq!(places(&shorten(&opened))[0], (80, true));
    }
    assert_eq!(places(&shorten(&opened)), [(80, true), (3_720, true)]);
}

#[test]
fn a_step_beyond_the_bounds_is_not_the_one_to_refuse() {
    let tree = read(&vec!["1"; 32_600].join("+"));
    let shorten = |opened: &Opened| tree.shortened(opened, Bounds::SHOWN).unwrap();
    let id = short(&tree).omissions()[0].id();
    let mut opened = Opened::new();
    for _ in 0..8 {
        opened.open(id);
    }
    assert_eq!(places(&shorten(&opened)), [(32_600 - 1_280, true)]);
    let refused = opened.refusing_last(&shorten(&opened)).unwrap();
    assert_eq!(places(&shorten(&refused)), [(32_600 - 640, true)]);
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
    // The row of a mark and its note names what is left out.
    let NodeKind::Row(sum) = noted.root().kind() else {
        panic!("a sum");
    };
    let NodeKind::Row(number) = sum[2].kind() else {
        panic!("a shortened number");
    };
    assert_eq!(number[1].origin(), shown.omissions()[1].origin());

    // A mark that the formula had before is none of an omission.
    let mark = NodeKind::Ellipsis(Ellipsis::new(3, Elided::Terms));
    let mut nodes = vec![
        leaf(mark, Origin::Frame).unwrap(),
        leaf(
            NodeKind::Operator(Operator::infix(Symbol::Plus)),
            Origin::Frame,
        )
        .unwrap(),
        leaf(NodeKind::Identifier(Identifier::from("x")), Origin::Frame).unwrap(),
    ];
    let of = |nodes| PresentationTree::new(Node::new(NodeKind::Row(nodes), Origin::Frame).unwrap());
    let tree = of(nodes.clone());
    assert_eq!(short(&tree).with_notes(|_| "note".into()), tree);
    nodes.push(nodes[1].clone());
    nodes.push(leaf(NodeKind::Number("5".repeat(50)), Origin::Frame).unwrap());
    let noted = short(&of(nodes)).with_notes(|_| "note".into());
    assert_eq!(
        noted.linear_text(),
        "... (3 terms) + x + 5555555555... (30 digits)[note]5555555555"
    );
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
