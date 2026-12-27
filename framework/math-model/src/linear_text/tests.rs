use std::collections::BTreeSet;

use super::*;
use crate::Completeness;
use crate::structure::Content;
use crate::test_notation::{expand, formulas, read, results, rows};

const WRITINGS: [Writing; 3] = [Writing::Shown, Writing::Copied, Writing::Converted];

fn characters(text: &str) -> Vec<Item> {
    text.chars().map(Item::Char).collect()
}

/// Checks that `text` reads as the operations of `items`, and in the same
/// state.
fn assert_reads_back(items: &Items<'_>, text: &str) {
    let back = characters(text);
    let back = parse(&Items::of_characters(NodeId::ROOT, &back), Start::Input);
    let tree = parse(items, Start::Input);
    assert!(tree.same_operations(&back), "{text}: {tree:?} {back:?}");
    let state = |tree: &crate::OperationTree| core::mem::discriminant(&tree.completeness());
    assert_eq!(state(&tree), state(&back), "{text}");
}

#[test]
fn the_shown_texts_of_the_table() {
    let rows = rows("display");
    assert_eq!(rows.len(), 35);
    for [case, before, _, after, _] in rows {
        let formula = read(before);
        let text = linear_text(&formula.items(), Start::Input, Writing::Shown);
        assert_eq!(text.text(), after, "{case}: {before}");
    }
}

#[test]
fn the_converted_texts_of_the_table_read_back() {
    let rows = rows("convert");
    assert_eq!(rows.len(), 79);
    for [case, before, _, after, outcome] in rows {
        let formula = read(before);
        let complete = parse(&formula.items(), Start::Input).completeness();
        assert_eq!(
            complete == Completeness::Complete,
            outcome == "text",
            "{case}: {before}"
        );
        if outcome == "text" {
            let text = linear_text(&formula.items(), Start::Input, Writing::Converted);
            assert_eq!(text.text(), after, "{case}: {before}");
            assert_reads_back(&formula.items(), after);
            // Read into templates, it has the same operations again, and no
            // division and no power is left as a character.
            let back = with_templates(&characters(after), Start::Input).unwrap();
            let content = back.content();
            let items = Items::of(content, NodeId::ROOT, content.root_items());
            let back = parse(&items, Start::Input);
            let tree = parse(&formula.items(), Start::Input);
            assert!(tree.same_operations(&back), "{case}: {after}");
            let sign = |item: &Item| matches!(item, Item::Char('/' | '^'));
            assert!(!content.all_items().any(sign), "{case}: {after}");
        }
    }
}

#[test]
fn a_text_is_read_into_templates_as_the_table_says() {
    let mut read_rows = 0;
    for [case, before, text, after, _] in rows("read") {
        if before != "@" {
            continue;
        }
        read_rows += 1;
        // Only a complete text is read. The others go in as they are.
        let written = characters(text);
        let written = Items::of_characters(NodeId::ROOT, &written);
        let complete = parse(&written, Start::Input).completeness() == Completeness::Complete;
        let line = with_templates(&characters(text), Start::Input);
        assert_eq!(line.is_some(), complete, "{case}: {text}");
        match line {
            Some(line) => assert_eq!(line, read(after).structure, "{case}: {text}"),
            None => assert_eq!(after, format!("{text}@"), "{case}"),
        }
    }
    assert_eq!(read_rows, 24);
}

#[test]
fn a_template_gets_brackets_where_its_neighbours_would_run_into_it() {
    for (formula, text) in [
        ("{1|2}3", "(1/2)3"),
        ("{1|2}x", "1/2x"),
        ("{1|x}2", "(1/x)2"),
        ("{1|x}(2)", "(1/x)(2)"),
        ("{1|x} (2)", "(1/x) (2)"),
        ("{1|f(x)}(2)", "1/f(x)(2)"),
        ("{1|{sqrt:x}}(2)", "1/sqrt(x)(2)"),
        ("{1|2}{3|4}", "1/2(3/4)"),
        ("{1|x}{3|4}", "(1/x)(3/4)"),
        ("{1|}3", "(1/)3"),
        ("{1|}-3", "(1/)-3"),
        ("x[2]3", "(x^2)3"),
        ("x[2](3)", "x^2(3)"),
        ("x[y](3)", "(x^y)(3)"),
        ("x[2]x[3]", "x^2x^3"),
        ("{1|{2|3}[x]}", "1/(2/3)^x"),
        ("-{1|2}[2]", "-(1/2)^2"),
        ("{-1|2}", "(-1)/2"),
        ("{2x|y}", "(2x)/y"),
        ("{1|2}+{3|4}", "1/2+3/4"),
        ("{ 1 |2}", " 1 /2"),
        ("sin({1|2})", "sin(1/2)"),
        ("2^{1|2}", "2^(1/2)"),
        ("{1|x[2]}3", "(1/x^2)3"),
        ("{1|2}.5", "(1/2).5"),
        ("{1|}(2)", "(1/)(2)"),
        // A space keeps numbers and names apart, but no call.
        ("{1|2 }3", "1/2 3"),
        ("x[2 ]3", "x^2 3"),
        ("{1|x }2", "1/x 2"),
        ("{1|x }(2)", "(1/x )(2)"),
        // The name of a function is no bracket.
        ("{1|x} {sqrt:3}", "1/x sqrt(3)"),
        // A comma and an equals sign keep operands apart.
        ("x = {1|2}", "x = 1/2"),
        ("1,!{1|2}", "1,!1/2"),
        // A lone `!` is passed over, but it joins an equals sign.
        ("x[]!1", "(x^)!1"),
        ("{1|}!3", "(1/)!3"),
        ("{1|x^!}=2", "1/(x^!)=2"),
        ("{1|x^! }3", "(1/x^! )3"),
        ("{1|! }x", "1/(! )x"),
        ("{1|x}!(2)", "1/x!(2)"),
        (
            "piecewise({true|2}*3 == x, 1, 2)",
            "piecewise((true/2)*3 == x, 1, 2)",
        ),
        (
            "piecewise({true(x)|2} == x, 1, 2)",
            "piecewise(true(x)/2 == x, 1, 2)",
        ),
        (
            "piecewise(x == {true|2}, 1, 2)",
            "piecewise(x == true/2, 1, 2)",
        ),
        (
            "{piecewise({false|2} > 0, 1, 2)|x}",
            "piecewise((false/2) > 0, 1, 2)/x",
        ),
        (
            "piecewise({true+1|2} == x, 1, 2)",
            "piecewise((true+1)/2 == x, 1, 2)",
        ),
        (
            "piecewise({true[2][3]|4} == x, 1, 2)",
            "piecewise((true^2)^3/4 == x, 1, 2)",
        ),
        (
            "piecewise({not(x>0)|2}, 1, 2)",
            "piecewise((not(x>0)/2), 1, 2)",
        ),
        (
            "piecewise({f(x)|2} == 1, 1, 2)",
            "piecewise(f(x)/2 == 1, 1, 2)",
        ),
    ] {
        let formula = read(formula);
        let written = linear_text(&formula.items(), Start::Input, Writing::Copied);
        assert_eq!(written.text(), text);
        assert_reads_back(&formula.items(), text);
    }
}

#[test]
fn a_slot_whose_brackets_do_not_pair_gets_no_brackets_around_its_template() {
    for (formula, text) in [
        ("{(1|2}[x]", "((1)/2^x"),
        ("2{1|(2}3", "21/((2)3"),
        ("-{{1|2)}|3}", "-(1/(2)))/3"),
        ("x[(2]3", "x^((2)3"),
        ("x{sqrt:(3}", "xsqrt((3)"),
    ] {
        let formula = read(formula);
        let written = linear_text(&formula.items(), Start::Input, Writing::Copied);
        assert_eq!(written.text(), text);
    }
}

#[test]
fn a_name_before_brackets_and_a_word_in_them_read_differently() {
    let written = |formula, start| {
        let formula = read(formula);
        linear_text(&formula.items(), start, Writing::Copied).into_text()
    };
    // A product without its sign becomes a call, and an invalid condition a
    // complete one.
    assert_eq!(written("x{2|3}", Start::Input), "x(2/3)");
    assert_eq!(
        written("true[2][3] == x", Start::Condition),
        "(true^2)^3 == x"
    );
    assert_eq!(written("true[2] == x", Start::Condition), "true^2 == x");
}

#[test]
fn holes_and_brackets_stand_where_what_they_are_about_is_written() {
    for (formula, shown) in [
        // The missing base of a superscript stands in the brackets.
        ("[2][3]", "(□^2)^3"),
        // The bracket of the slot closes after the hole of a missing one.
        ("{x^(2|3}", "(x^(2□)/3"),
    ] {
        let formula = read(formula);
        let written = linear_text(&formula.items(), Start::Input, Writing::Shown);
        assert_eq!(written.text(), shown);
    }
    // Brackets that open at one place come with the outermost first.
    let formula = read("x[2][3][4]");
    let written = linear_text(&formula.items(), Start::Input, Writing::Copied);
    assert_eq!(written.text(), "((x^2)^3)^4");
    let ends: Vec<usize> = written
        .parts()
        .iter()
        .filter(|part| part.kind == PartKind::Bracket)
        .map(|part| part.items.end())
        .collect();
    assert_eq!(ends, [3, 2, 2, 3]);
}

#[test]
fn the_brackets_and_the_spaces_around_a_slot_are_dropped() {
    for (text, formula) in [
        ("1 / 2", "{1|2}"),
        ("(x+1) / (2)", "{x+1|2}"),
        ("( 1 )/2", "{ 1 |2}"),
        ("x ^ 2", "x[2]"),
        ("(x) ^ (2) + 1", "(x)[2] + 1"),
        ("1 / 2 / 3", "{{1|2}|3}"),
    ] {
        let line = with_templates(&characters(text), Start::Input);
        assert_eq!(line, Some(read(formula).structure), "{text}");
    }
}

#[test]
fn a_line_of_characters_is_its_own_text() {
    for line in [
        "",
        "   ",
        "  x_1 +  y2 ",
        "1.2.3)",
        "piecewise(x>=.5, 1.,!= = )",
        "(true)/2 ; ((1",
    ] {
        let items = characters(line);
        let items = Items::of_characters(NodeId::ROOT, &items);
        let text = linear_text(&items, Start::Input, Writing::Copied);
        assert_eq!(text.into_text(), line);
    }
    let items = characters(" .5 +f(1.)*..5");
    let items = Items::of_characters(NodeId::ROOT, &items);
    let text = linear_text(&items, Start::Input, Writing::Converted);
    assert_eq!(text.text(), " 0.5 +f(1)*0..5");
}

/// Formulas in every state.
const FORMULAS: [&str; 20] = [
    "",
    "  ",
    " .5 +f(1.)",
    "piecewise(x>=.5, 1.,!= = )",
    "{1|2}",
    "2{1|3}",
    "{ | }",
    "x[2][{a+b|}]",
    "[2]",
    "{(1|2}*3",
    "{2)|3}+1)",
    "{1|{2|{3|x[4]}}}",
    "piecewise({true|2} == x, 1, 2)",
    "(x+1)[{-1|2}](3)",
    "{.5|1.}2",
    "2{sqrt:x+1}[2]",
    "{rootn: 8 |{abs:3}}",
    "{sqrt:}{rootn:|}{abs:}",
    "{piecewise:x > 0|.5|{sqrt:x}}",
    "{piecewise:||4,1}",
];

#[test]
fn the_parts_cover_the_text_and_every_item() {
    for formula in FORMULAS {
        let read = read(formula);
        for writing in WRITINGS {
            let text = linear_text(&read.items(), Start::Input, writing);
            let mut end = 0;
            let mut items = BTreeSet::new();
            let mut signs = BTreeSet::new();
            for part in text.parts() {
                assert_eq!(part.bytes.start, end, "{formula}: {part:?}");
                assert!(part.bytes.end > end, "{formula}: {part:?}");
                end = part.bytes.end;
                match part.kind {
                    PartKind::Token(_) | PartKind::Space => {
                        for index in part.items.range() {
                            let new = items.insert((part.items.block(), index));
                            assert!(new, "{formula}: {part:?}");
                        }
                    }
                    // Each part of the writing of a template stands for it.
                    PartKind::Sign => {
                        assert_eq!(part.items.len(), 1, "{formula}: {part:?}");
                        signs.insert((part.items.block(), part.items.start()));
                    }
                    PartKind::Hole(_) => assert!(part.items.is_empty()),
                    PartKind::Bracket => {}
                }
            }
            assert_eq!(end, text.text().len(), "{formula}");
            assert!(items.is_disjoint(&signs), "{formula}");
            let content = read.structure.content();
            assert_eq!(signs.len(), content.count_templates(), "{formula}");
            assert_eq!(items.len() + signs.len(), content.count(), "{formula}");
        }
    }
}

#[test]
fn every_position_has_its_place_in_the_text() {
    for (formula, shown) in [
        ("@1+{2|3}", "@1+2/3"),
        ("1+@{2|3}", "1+@2/3"),
        ("1+{@2|3}", "1+@2/3"),
        ("1+{2@|3}", "1+2@/3"),
        ("1+{2|@3}", "1+2/@3"),
        ("1+{2|3@}", "1+2/3@"),
        ("1+{2|3}@", "1+2/3@"),
        ("2@{1|3}", "2@□(1/3)"),
        ("2{@1|3}", "2□(@1/3)"),
        ("2{1|3@}", "2□(1/3@)"),
        ("2{1|3}@", "2□(1/3)@"),
        ("{@1+x|3}", "(@1+x)/3"),
        ("{1+x@|3}", "(1+x@)/3"),
        ("{@|}", "@□/□"),
        ("{|@}", "□/@□"),
        ("12@3", "12@3"),
        ("x@[2]", "x@^2"),
        ("x[@2]", "x^@2"),
        ("x[@]", "x^@□"),
        ("@[2]", "@□^2"),
        ("@{1|2}[x]", "@(1/2)^x"),
        ("{1|2}@[x]", "(1/2)@^x"),
        ("@x[2]3", "@(x^2)□3"),
        ("x[2]@3", "(x^2)@□3"),
    ] {
        let read = read(formula);
        let text = linear_text(&read.items(), Start::Input, Writing::Shown);
        let at = text.offset(read.cursor.unwrap()).unwrap();
        let mut marked = text.into_text();
        marked.insert(at, '@');
        assert_eq!(marked, shown, "{formula}");
    }
    let empty = linear_text(&read("").items(), Start::Input, Writing::Copied);
    let nowhere = Position {
        block: NodeId::new(7),
        index: 0,
    };
    assert_eq!(empty.offset(nowhere), None);
    assert_eq!(empty.characters(Place::Position(nowhere)), None);
}

#[test]
fn a_place_is_so_many_characters_of_the_text() {
    // The hole of the first slot is one character of three bytes.
    let fraction = read("{|1+x}+2");
    let text = linear_text(&fraction.items(), Start::Input, Writing::Shown);
    assert_eq!(text.text(), "□/(1+x)+2");
    let root = fraction.items().block();
    let slot = |place: Range<usize>| {
        let Some(Place::Fragment(fragment)) = text.place(&place) else {
            panic!("no fragment");
        };
        fragment
    };
    let denominator = slot(5..8).block();
    assert_ne!(denominator, root);
    let items = |block, range| Place::Fragment(Fragment::new(block, range).unwrap());
    let position = |block, index| Place::Position(Position { block, index });
    for (place, characters) in [
        (items(root, 0..1), Some(0..7)),
        (items(root, 0..3), Some(0..9)),
        (items(denominator, 0..3), Some(3..6)),
        (items(denominator, 2..3), Some(5..6)),
        (position(root, 1), Some(7..7)),
        (position(denominator, 0), Some(3..3)),
        (Place::Line, None),
        (items(root, 2..4), None),
    ] {
        assert_eq!(text.characters(place), characters, "{place:?}");
    }

    // The power is the base of another one, so the text has brackets around it.
    // A fragment can start and end within a number.
    let power = read("120[2][34]+567");
    let text = linear_text(&power.items(), Start::Input, Writing::Shown);
    assert_eq!(text.text(), "(120^2)^34+567");
    let root = power.items().block();
    for (range, characters) in [
        (0..4, 0..7),
        (0..3, 1..4),
        (1..3, 2..4),
        (3..4, 4..6),
        (0..5, 0..10),
        (7..9, 12..14),
        (4..8, 7..13),
        (0..0, 0..0),
    ] {
        let place = items(root, range.clone());
        assert_eq!(text.characters(place), Some(characters), "{range:?}");
    }
}

/// The positions of a block and of the slots in it, those of a template in the
/// order of the arguments.
fn positions_as_written(content: &Content, block: NodeId) -> Vec<Position> {
    let mut positions = Vec::new();
    let items = content.block(block).unwrap();
    for (index, item) in items.iter().enumerate() {
        positions.push(Position { block, index });
        if let Item::Template(template, _) = *item {
            for &slot in content.slots(template) {
                positions.extend(positions_as_written(content, slot));
            }
        }
    }
    let index = items.len();
    positions.push(Position { block, index });
    positions
}

#[test]
fn every_formula_of_the_table_has_its_holes_and_positions_in_the_text() {
    let mut states = [0; 3];
    for formula in formulas().chain(results()) {
        let read = read(&expand(formula));
        let text = linear_text(&read.items(), Start::Input, Writing::Shown);
        // The text goes through every position, the slots of a template in the
        // order of the arguments.
        let content = read.structure.content();
        let positions = positions_as_written(content, NodeId::ROOT);
        assert_eq!(positions.len(), content.positions().len(), "{formula}");
        let places = positions.into_iter().map(|at| text.offset(at));
        let places: Option<Vec<usize>> = places.collect();
        assert!(places.unwrap().is_sorted(), "{formula}");
        let hole = |part: &&TextPart| matches!(part.kind, PartKind::Hole(_));
        let written = text.parts().iter().filter(hole).count();
        match parse(&read.items(), Start::Input).completeness() {
            Completeness::Complete => {
                assert_eq!(written, 0, "{formula}");
                states[0] += 1;
            }
            Completeness::Incomplete(holes) => {
                assert_eq!(written, holes.len(), "{formula}");
                states[1] += 1;
            }
            Completeness::Invalid(_) => states[2] += 1,
        }
    }
    assert_eq!(states, [649, 563, 34]);
}

#[test]
fn bytes_of_the_text_stand_for_items_of_the_innermost_block_around_them() {
    // The root has the number 0. A template takes one first, its slots the next
    // ones in the order of the arguments, and then the templates in them.
    let fragment = |block, items: Range<usize>| {
        Some(Place::Fragment(
            Fragment::new(NodeId::new(block), items).unwrap(),
        ))
    };
    let position = |block, index| {
        Some(Place::Position(Position {
            block: NodeId::new(block),
            index,
        }))
    };
    for (formula, text, bytes, place) in [
        ("1+{23|x}", "1+23/x", 2..4, fragment(2, 0..2)),
        ("1+{23|x}", "1+23/x", 3..4, fragment(2, 0..2)),
        ("1+{23|x}", "1+23/x", 5..6, fragment(3, 0..1)),
        ("1+{23|x}", "1+23/x", 4..5, fragment(0, 2..3)),
        ("1+{23|x}", "1+23/x", 2..6, fragment(0, 2..3)),
        ("1+{23|x}", "1+23/x", 0..4, fragment(0, 0..3)),
        ("1+{23|x}", "1+23/x", 6..6, position(0, 3)),
        ("1+{23|x}", "1+23/x", 2..2, position(2, 0)),
        ("1+{23|x}", "1+23/x", 3..3, position(2, 0)),
        ("1+{23|x}", "1+23/x", 4..4, position(2, 2)),
        ("2*{1|3}", "2*(1/3)", 2..2, position(0, 2)),
        ("2*{1|3}", "2*(1/3)", 3..3, position(2, 0)),
        ("2*{1|3}", "2*(1/3)", 4..4, position(2, 1)),
        ("2*{1|3}", "2*(1/3)", 6..6, position(3, 1)),
        ("{1+x|3}", "(1+x)/3", 0..0, position(0, 0)),
        ("{1+x|3}", "(1+x)/3", 4..4, position(2, 3)),
        ("2*{1|3}", "2*(1/3)", 2..7, fragment(0, 2..3)),
        ("2*{1|3}", "2*(1/3)", 3..4, fragment(2, 0..1)),
        ("{1+x|3}", "(1+x)/3", 0..5, fragment(2, 0..3)),
        ("{1+x|3}", "(1+x)/3", 0..7, fragment(0, 0..1)),
        ("x[ab]", "x^ab", 2..4, fragment(2, 0..2)),
        ("x[ab]", "x^ab", 0..4, fragment(0, 0..2)),
        ("{1|{2|3}}", "1/(2/3)", 3..6, fragment(3, 0..1)),
        ("{1|{2|3}}", "1/(2/3)", 0..4, fragment(0, 0..1)),
        ("{1|2}[x]", "(1/2)^x", 0..5, fragment(0, 0..1)),
        // The name, a comma and the bracket at the end stand for the template.
        ("{rootn:8|3}", "rootn(8, 3)", 0..6, fragment(0, 0..1)),
        ("{rootn:8|3}", "rootn(8, 3)", 7..9, fragment(0, 0..1)),
        ("{rootn:8|3}", "rootn(8, 3)", 10..11, fragment(0, 0..1)),
        ("{rootn:8|3}", "rootn(8, 3)", 9..10, fragment(3, 0..1)),
    ] {
        let read = read(formula);
        let written = linear_text(&read.items(), Start::Input, Writing::Copied);
        assert_eq!(written.text(), text);
        assert_eq!(written.place(&bytes), place, "{formula}: {bytes:?}");
    }
    let written = linear_text(&read("1+x").items(), Start::Input, Writing::Copied);
    let (start, end) = (2, 1);
    assert_eq!(written.place(&(start..end)), None);
    assert_eq!(written.place(&(1..4)), None);
}

#[test]
fn an_empty_range_stands_for_the_position_at_its_byte() {
    for formula in FORMULAS {
        let read = read(formula);
        for writing in WRITINGS {
            let text = linear_text(&read.items(), Start::Input, writing);
            let edges = text.parts().iter().map(|part| part.bytes.start);
            for byte in edges.chain([text.text().len()]) {
                let Some(Place::Position(position)) = text.place(&(byte..byte)) else {
                    panic!("{formula}: no position at {byte}");
                };
                let at = text.offset(position).unwrap();
                if text.places.iter().any(|&(_, place)| place == byte) {
                    assert_eq!(at, byte, "{formula}: {position:?}");
                } else {
                    // Behind a hole or a bracket.
                    assert!(at < byte, "{formula}: {position:?}");
                }
            }
        }
    }
}
