use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::buffer::{LINE_START, line_tree, most_levels};
use crate::test_notation::{expand, formulas, read, results, rows, write};
use crate::version::SourceVersion;
use crate::{SlotRole, Snapshot};

/// A buffer with a formula, its cursor and its selection.
fn buffer(formula: &str) -> EditBuffer {
    let formula = read(&expand(formula));
    EditBuffer {
        structure: formula.structure,
        cursor: formula.cursor.unwrap_or(LINE_START),
        anchor: formula.anchor.map(|anchor| anchor.index),
        version: SourceVersion::default(),
    }
}

fn written(buffer: &EditBuffer) -> String {
    write(buffer.structure.content(), buffer.cursor, buffer.anchor)
}

/// What `edit` makes of a formula.
fn after(formula: &str, edit: impl Fn(&mut EditBuffer) -> Result<(), Rejected>) -> String {
    let mut line = buffer(formula);
    edit(&mut line).unwrap_or_else(|rejected| panic!("{formula}: {rejected}"));
    written(&line)
}

fn type_all(line: &mut EditBuffer, keys: &str) {
    for key in keys.chars() {
        match key {
            '>' => line.move_right(),
            key => {
                line.type_char(key).unwrap();
                if key == '(' {
                    line.complete_function().unwrap();
                }
            }
        }
    }
}

fn copy_of(formula: &str) -> Snapshot {
    let mut line = EditBuffer::new();
    line.structure = read(formula).structure;
    line.snapshot()
}

/// Does what the row says and checks everything that its outcome promises.
fn check_row(
    [case, before, argument, expected, outcome]: [&str; 5],
    edit: impl Fn(&mut EditBuffer, &str) -> Result<(), Rejected>,
) {
    let start = buffer(before);
    assert_eq!(written(&start), expand(before), "{case}");
    let mut line = start.clone();
    let result = edit(&mut line, argument);
    assert_eq!(written(&line), expand(expected), "{case}: {before}");
    let same_content = line.structure.content() == start.structure.content();
    let versions = line.version().get() - start.version().get();
    match outcome {
        "edit" => {
            assert_eq!(
                (result, same_content, versions),
                (Ok(()), false, 1),
                "{case}"
            );
            assert_eq!(line.selection(), None, "{case}");
            // One step back gives the formula, its cursor and its selection,
            // with the same identities.
            assert_eq!(line.restore(&start.state()), Ok(true), "{case}");
            assert_eq!(line.state(), start.state(), "{case}");
        }
        // Two edits, which leave no selection.
        "edit2" => {
            assert_eq!(
                (result, same_content, versions),
                (Ok(()), false, 2),
                "{case}"
            );
            assert_eq!(line.selection(), None, "{case}");
        }
        "move" => {
            assert_eq!(
                (result, same_content, versions),
                (Ok(()), true, 0),
                "{case}"
            );
            assert_ne!(line.state(), start.state(), "{case}");
        }
        "none" => assert_eq!((result, line), (Ok(()), start), "{case}"),
        "rejected" => {
            let why = if before.starts_with("deep") || before.starts_with("mixed") {
                Rejected::TooDeep
            } else {
                Rejected::UnpairedBracket
            };
            assert_eq!((result, line), (Err(why), start), "{case}");
        }
        other => panic!("{case}: no outcome is called {other}"),
    }
}

fn check_rows(
    action: &str,
    count: usize,
    edit: impl Fn(&mut EditBuffer, &str) -> Result<(), Rejected>,
) {
    let rows = rows(action);
    assert_eq!(rows.len(), count, "{action}");
    for row in rows {
        check_row(row, &edit);
    }
}

fn type_one(line: &mut EditBuffer, key: &str) -> Result<(), Rejected> {
    line.type_char(key.chars().next().unwrap())
}

#[test]
fn the_keys_of_the_table() {
    check_rows("type", 138, type_one);
}

#[test]
fn the_names_of_functions_of_the_table() {
    check_rows("name", 27, |line, key| {
        type_one(line, key)?;
        line.complete_function()
    });
}

#[test]
fn the_insertions_of_the_table() {
    check_rows("insert", 64, |line, what| {
        let kind = match what {
            "fraction" => Some(TemplateKind::Fraction),
            "superscript" => Some(TemplateKind::Superscript),
            name => TemplateKind::ALL
                .iter()
                .copied()
                .find(|kind| kind.function() == Some(name)),
        };
        match kind {
            Some(kind) => line.insert_template(kind),
            None => line.insert_text(what),
        }
    });
    check_rows("fragment", 16, |line, formula| {
        let copy = copy_of(formula);
        line.insert_fragment(&copy, copy.line())
    });
    // A text that is complete goes in with its templates, and any other text
    // as its characters.
    check_rows("read", 29, read_text);
}

/// Inserts `text` with its templates when it is complete, read from the start
/// symbol at the cursor or as an input, and else as its characters.
fn read_text(line: &mut EditBuffer, text: &str) -> Result<(), Rejected> {
    for start in [line.start_at_cursor(Start::Input), Start::Input] {
        if let Some(copy) = Snapshot::read_templates(text, start)? {
            return line.insert_fragment(&copy, copy.line());
        }
    }
    line.insert_text(text)
}

#[test]
fn the_deletions_of_the_table() {
    check_rows("backspace", 132, |line, _| line.delete_backward());
    check_rows("delete", 52, |line, _| line.delete_forward());
}

#[test]
fn the_arrow_keys_of_the_table() {
    type Move = fn(&mut EditBuffer);
    for (key, count, go) in [
        ("left", 16, EditBuffer::move_left as Move),
        ("right", 22, EditBuffer::move_right),
        ("home", 2, EditBuffer::move_to_start),
        ("end", 2, EditBuffer::move_to_end),
        ("select all", 2, EditBuffer::select_all),
        ("extend left", 18, EditBuffer::extend_left),
        ("extend right", 26, EditBuffer::extend_right),
        ("next hole", 18, |line| {
            line.move_to_next_hole(Start::Input);
        }),
        ("previous hole", 15, |line| {
            line.move_to_previous_hole(Start::Input);
        }),
    ] {
        check_rows(key, count, |line, _| {
            go(line);
            Ok(())
        });
    }
}

#[test]
fn a_selection_of_the_table_can_be_copied_alone() {
    let actions = ["select all", "extend left", "extend right"];
    let mut copied = 0;
    for [case, _, _, after, _] in actions.into_iter().flat_map(rows) {
        let line = buffer(after);
        let Some(selection) = line.selection() else {
            continue;
        };
        let mut alone = EditBuffer::new();
        let copy = alone.insert_fragment(&line.snapshot(), selection.fragment());
        copy.unwrap();
        // Both ends stand in one block, so a whole formula is between them.
        let selected = after.split(['#', '@']).nth(1).unwrap();
        assert_eq!(written(&alone), format!("{selected}@"), "{case}");
        copied += 1;
    }
    assert_eq!(copied, 39);
}

#[test]
fn extending_a_selection_keeps_superscripts_with_their_bases() {
    type Extend = fn(&mut EditBuffer);
    for (before, extend, expected) in [
        // The left end passes a base of several items in one step.
        ("@12[3]#", EditBuffer::extend_right as Extend, "12[3]@"),
        ("@(x+1)[2]#", EditBuffer::extend_right, "(x+1)[2]@"),
        ("{1|2}@[3]", EditBuffer::extend_right, "#{1|2}[3]@"),
        ("(#x[2]+1)@[3]", EditBuffer::extend_right, "#(x[2]+1)[3]@"),
        // Each superscript has its own base.
        ("x[2]@+y[2]#", EditBuffer::extend_left, "@x[2]+y[2]#"),
        ("x[2]+y[3]@", EditBuffer::extend_left, "x[2]+@y[3]#"),
        // One beside the selection or in another block has no say.
        ("12@[3]", EditBuffer::extend_left, "1@2#[3]"),
        (
            "1+@2+{x|12[3]}",
            EditBuffer::extend_right,
            "1+#2@+{x|12[3]}",
        ),
        // Out of a slot the anchor in the slot goes too.
        ("{1|@23#}", EditBuffer::extend_left, "@{1|23}#"),
        // A surplus bracket is no base.
        ("1+)@[2]", EditBuffer::extend_right, "1+)#[2]@"),
        ("1+)[2@]", EditBuffer::extend_right, "1+)#[2]@"),
        ("1+)[2]@", EditBuffer::extend_left, "1+)@[2]#"),
        ("1+)[2][3]@", EditBuffer::extend_left, "1+)@[2][3]#"),
    ] {
        let mut line = buffer(before);
        extend(&mut line);
        assert_eq!(written(&line), expected, "{before}");
    }
}

#[test]
fn the_next_and_the_previous_hole_are_the_nearest_ones() {
    type Go = fn(&mut EditBuffer, Start) -> bool;
    let next: Go = EditBuffer::move_to_next_hole;
    let previous: Go = EditBuffer::move_to_previous_hole;
    for (before, go, expected) in [
        ("@{|}", next, Some("{@|}")),
        ("{|@}", previous, Some("{@|}")),
        // From the active end of a selection, which ends.
        ("#+@+", next, Some("++@")),
        ("+@+#", previous, Some("@++")),
        // In an invalid line too.
        ("@+)", next, Some("+@)")),
        ("+)@", previous, Some("+@)")),
        // Holes of the other kinds: an empty line, a missing bracket in the
        // line and in a slot, a missing argument and a missing comparison.
        ("@  ", next, Some("  @")),
        ("@(1", next, Some("(1@")),
        ("{(1|2@}", previous, Some("{(1@|2}")),
        ("@rootn(8)", next, Some("rootn(8@)")),
        ("@piecewise(x, 1, 2)", next, Some("piecewise(x@, 1, 2)")),
        // Without such a hole the selection stays, and none is looked for from
        // the other end.
        ("#1@+2", next, None),
        ("@1+", previous, None),
    ] {
        let mut line = buffer(before);
        assert_eq!(go(&mut line, Start::Input), expected.is_some(), "{before}");
        assert_eq!(written(&line), expected.unwrap_or(before), "{before}");
    }
    // `x[2]` is a complete input, but a condition needs a comparison.
    for (before, go, expected) in [
        ("@x[2]", next, "x[2]@"),
        ("x[2]+{|1}@", previous, "x[2]+{@|1}"),
        ("x[2]@>", next, "x[2]>@"),
    ] {
        let mut line = buffer(before);
        assert!(go(&mut line, Start::Condition), "{before}");
        assert_eq!(written(&line), expected, "{before}");
    }
    let mut line = buffer("@x[2]");
    assert!(!next(&mut line, Start::Input));
    assert_eq!(written(&line), "@x[2]");
}

#[test]
fn a_cursor_in_a_slot_has_a_path_from_the_line() {
    for (formula, path, role) in [
        ("1+@2", "2", None),
        ("1+{2|3}@", "3", None),
        ("1+{2@|3}", "2.numerator.1", Some(SlotRole::Numerator)),
        ("1+{2|@}", "2.denominator.0", Some(SlotRole::Denominator)),
        ("x[23@]", "1.exponent.2", Some(SlotRole::Exponent)),
        (
            "1+{2|3+x[45@]}",
            "2.denominator.3.exponent.2",
            Some(SlotRole::Exponent),
        ),
        ("{sqrt:@}", "0.radicand.0", Some(SlotRole::Radicand)),
        ("{rootn:8|3@}", "0.degree.1", Some(SlotRole::Degree)),
        ("{abs:x@}", "0.content.1", Some(SlotRole::Content)),
        (
            "{piecewise:@||}",
            "0.condition.0",
            Some(SlotRole::Condition),
        ),
        ("{piecewise:|@|}", "0.value.0", Some(SlotRole::Value)),
        (
            "{piecewise:||@}",
            "0.otherwise.0",
            Some(SlotRole::Otherwise),
        ),
    ] {
        let line = buffer(formula);
        assert_eq!(line.cursor_path(), path, "{formula}");
        let slot = line.slot(line.cursor().block);
        assert_eq!(slot.map(|slot| slot.role), role, "{formula}");
        // Only the line itself is read from the start symbol that is given.
        for start in [Start::Input, Start::Binding] {
            let expected = match role {
                None => start,
                Some(SlotRole::Condition) => Start::Condition,
                Some(_) => Start::Input,
            };
            assert_eq!(line.start_at_cursor(start), expected, "{formula}");
        }
    }
    let line = buffer("1+{2|3}@");
    assert_eq!(line.slot(NodeId::new(99)), None);
}

#[test]
fn the_cursor_goes_to_any_position_of_the_line_and_to_no_other() {
    let mut line = buffer("1+#2@+{x|12[3]}");
    let positions = line.structure.content().positions();
    assert_eq!(positions.len(), 14);
    let blocks: BTreeSet<NodeId> = positions.iter().map(|place| place.block).collect();
    for &place in &positions {
        line.select_all();
        assert!(line.move_to(place));
        assert_eq!((line.cursor(), line.selection()), (place, None));
    }
    line.select_all();
    let before = (line.cursor(), line.selection());
    let behind = blocks.iter().map(|&block| {
        let index = positions.iter().filter(|at| at.block == block).count();
        Position { block, index }
    });
    let elsewhere = Position {
        block: NodeId::new(1_000),
        index: 0,
    };
    for place in behind.chain([elsewhere]) {
        assert!(!line.move_to(place), "{place:?}");
        assert_eq!((line.cursor(), line.selection()), before);
    }
}

#[test]
fn the_first_hole_is_that_of_the_start_symbol() {
    for (before, start, expected) in [
        // The first one and not the nearest, in a line that is invalid too.
        ("1+{|}+@", Start::Input, Some("1+{@|}+")),
        ("+{|2}@", Start::Input, Some("@+{|2}")),
        ("@1)+", Start::Input, Some("1)+@")),
        // `x+1` is a complete input, but a condition needs a comparison.
        ("@x+1", Start::Condition, Some("x+1@")),
        ("@x+1", Start::Input, None),
        // Without a hole the selection stays.
        ("#x@+1", Start::Input, None),
        ("1+#2@", Start::Input, None),
        ("#1@+", Start::Input, Some("1+@")),
    ] {
        let mut line = buffer(before);
        assert_eq!(line.move_to_first_hole(start), expected.is_some());
        assert_eq!(written(&line), expected.unwrap_or(before), "{before}");
    }
}

#[test]
fn formulas_are_typed_key_by_key() {
    // `>` is the right arrow key.
    for (keys, formula) in [
        ("1/2+1/3", "{1|2+{1|3@}}"),
        ("1/2>+1/3", "{1|2}+{1|3@}"),
        ("(1/2)^x", "({1|2})[x@]"),
        ("(1/)", "({1|})@"),
        ("(1/(2+3))", "({1|(2+3)})@"),
        ("(1/(1/2)", "({1|({1|2})@}"),
        ("1/2)", "{1|2)@}"),
        ("f(1/2,3)", "f({1|2},3)@"),
        ("f(g(x^2),1/x)", "f(g(x[2]),{1|x})@"),
        ("x^2>/3", "{x[2]|3@}"),
        ("-x^2/3", "-x[{2|3@}]"),
        ("2^-1>", "2[-1]@"),
        // A function is typed as its call, with its bracket and its commas.
        ("sqrt(b^2)", "{sqrt:b[2]}@"),
        ("rootn(x/2, 3)", "{rootn:{x|2}| 3}@"),
        ("piecewise(x < 0, -x, x)", "{piecewise:x < 0| -x| x}@"),
        ("sqrt((1+2)/4)", "{sqrt:{1+2|4}}@"),
        ("abs(x-1)/2", "{{abs:x-1}|2@}"),
        ("abs(-1/2)", "{abs:-{1|2}}@"),
        ("1/sqrt(x)>+1", "{1|{sqrt:x}}+1@"),
        ("sin(sqrt(x))", "sin({sqrt:x})@"),
        ("absx(1)", "absx(1)@"),
    ] {
        let mut line = EditBuffer::new();
        type_all(&mut line, keys);
        assert_eq!(written(&line), formula, "{keys}");
    }
}

#[test]
fn a_fraction_takes_in_the_operand_before_the_cursor() {
    for (before, expected) in [
        // An exponent that is written as characters goes with its base.
        ("x^2^3@", "{x^2^3|@}"),
        ("2*x^-2@", "2*{x^-2|@}"),
        ("-x^2@", "-{x^2|@}"),
        // A bracket that is not closed holds the cursor.
        ("x^(2@", "x^({2|@}"),
        ("f(x, 2 @", "f(x, {2|@}"),
        ("(1+2)*(3@", "(1+2)*({3|@}"),
        // An argument may miss a comparison or be followed by missing ones.
        ("rootn((x)@", "rootn({x|@}"),
        ("derivative(x^2@", "derivative({x^2|@}"),
        ("piecewise(2*x@", "piecewise(2*{x|@}"),
        ("and(x > 1, y@", "and(x > 1, {y|@}"),
        ("substitute(x, y@", "substitute(x, {y|@}"),
        ("substitute(x, y = 2@", "substitute(x, y = {2|@}"),
        ("f(g(x, 2), (x)@", "f(g(x, 2), {x|@}"),
        // A condition that misses its comparison ends with an operand too.
        ("{piecewise:x@||}", "{piecewise:{x|@}||}"),
        ("{piecewise:2*(x+1)@||}", "{piecewise:2*{x+1|@}||}"),
        // Nothing is an operand here.
        ("x^@", "x^{@|}"),
        ("1- @", "1- {@|}"),
        ("x!@", "x!{@|}"),
        ("x)@", "x){@|}"),
        ("f(x,@", "f(x,{@|}"),
        // Brackets around the whole go, others stay.
        ("( x+1 ) @", "{ x+1 |@}"),
        ("(x)(y)@", "(x){y|@}"),
        ("(x)^2@", "{(x)^2|@}"),
        ("({1|2})[3]@", "{({1|2})[3]|@}"),
        ("( )@", "{ @|}"),
        ("sin(rootn(x@", "sin(rootn({x|@}"),
        // A selection goes in as it is, with its spaces.
        ("# x @", "{ x |@}"),
        ("1.2.3@", "{1.2.3|@}"),
        ("x > 1@", "x > {1|@}"),
    ] {
        let typed = after(before, |line| line.type_char('/'));
        assert_eq!(typed, expected, "{before}");
    }
}

#[test]
fn a_closing_sign_leaves_the_nearest_slot_that_it_cannot_close() {
    for (before, expected) in [
        // The bracket in the slot comes first, then the one around it.
        ("({1|(2+3@}", "({1|(2+3)@}"),
        ("({1|(2+3)@}", "({1|(2+3)})@"),
        // The nearest template with an open bracket before it.
        ("({1|({1|2@}}", "({1|({1|2})@}"),
        // The bracket stands before the template, not behind it.
        ("{1|2@}*(3", "{1|2)@}*(3"),
        ("({1|2@}*(3", "({1|2})@*(3"),
        // What is selected goes, and the cursor is not at the end of a slot.
        ("({1|#2@}", "({1|)@}"),
        // A function takes it before a bracket further out.
        ("({sqrt:{1|2@}}", "({sqrt:{1|2}}@"),
        ("{rootn:8|{1|3[2@]}}", "{rootn:8|{1|3[2]}}@"),
        ("{abs:{1|2@}x}", "{abs:{1|2)@}x}"),
    ] {
        let typed = after(before, |line| line.type_char(')'));
        assert_eq!(typed, expected, "{before}");
    }
}

#[test]
fn a_selection_is_the_base_itself_or_in_brackets() {
    for (before, expected) in [
        ("1+# x @", "1+ x [@]"),
        ("#x^2@", "(x^2)[@]"),
        ("# @", "( )[@]"),
        ("#sin(x)@+1", "sin(x)[@]+1"),
        ("sin#(x)@", "sin((x))[@]"),
        ("#x)@", "(x))[@]"),
        ("@{1|2}[3]#", "{1|2}[3][@]"),
        ("2#{1|2}@", "2{1|2}[@]"),
        // Without a selection nothing before the cursor is taken in.
        ("x^2@", "x^2[@]"),
    ] {
        let typed = after(before, |line| line.type_char('^'));
        assert_eq!(typed, expected, "{before}");
        let inserted = after(before, |line| {
            line.insert_template(TemplateKind::Superscript)
        });
        assert_eq!(inserted, expected, "{before}");
    }
}

#[test]
fn what_a_template_leaves_reads_as_before() {
    let backward = |formula| after(formula, EditBuffer::delete_backward);
    for (before, expected) in [
        // The slots get the brackets of the linear text, but the templates in
        // them stay whole.
        ("{x^2|@3}", "x^2/@3"),
        ("{x[2]|@3}", "x[2]/@3"),
        ("{(1)|@(x)(y)}", "(1)/(@(x)(y))"),
        ("x[@{1|2}]", "x^@{1|2}"),
        ("x[@y^2]", "x^(@y^2)"),
        // Around the whole, also where only the state of the line would change.
        ("{1|@2}.5", "(1/@2).5"),
        (
            "piecewise({true|@} == x, 1, 2)",
            "piecewise((true@) == x, 1, 2)",
        ),
        ("f({1,2|@})", "f((1,2@))"),
        ("[@2][3]", "(^@2)[3]"),
        // The content of the only slot goes back with its spaces, without
        // those of the others.
        ("1+{ |@ 2 }", "1+@ 2 "),
        ("{1+x|@}+2", "1+x@+2"),
        ("{1+x|@}[2]", "(1+x@)[2]"),
        // A name before it: brackets make a call, a space keeps them apart.
        ("x{(3)|@}", "x((3)@)"),
        ("x {3|@}", "x 3@"),
        ("x {(3)|@}", "x ((3)@)"),
        // Brackets that are there already are enough.
        ("{(1+x)|@}", "(1+x)@"),
        // `true` alone was the condition; in the brackets it is a name.
        (
            "piecewise(true[@2]^3 == x, 1, 2)",
            "piecewise((true^@2)^3 == x, 1, 2)",
        ),
    ] {
        assert_eq!(backward(before), expected, "{before}");
    }
    // From the other end the cursor stays inside the added brackets too.
    let forward = after("{1+x@|2}", EditBuffer::delete_forward);
    assert_eq!(forward, "(1+x@)/2");
}

/// The buffer does not know what its line is read as: a value or a condition, in
/// which `true` at the start is a condition by itself.
#[test]
fn what_a_template_leaves_at_the_start_reads_as_before_in_a_condition_too() {
    for (before, expected) in [
        ("{sqrt:@true} > x", "(@true) > x"),
        ("{true|@2} > x", "(true/@2) > x"),
        ("{true|@} > x", "(true@) > x"),
        ("{abs:@true}+1", "(@true)+1"),
        ("{sqrt:@false} == x", "(@false) == x"),
        // Nothing is added where both read as before.
        ("{sqrt:@x} > 0", "@x > 0"),
        ("1+{sqrt:@true} > x", "1+@true > x"),
        ("{sqrt:@x}+1", "@x+1"),
        // These can be conditions afterwards, whether they could before or not.
        ("{sqrt:@x > 0}", "@x > 0"),
        ("{true|@}", "true@"),
        ("{f(x)|@}", "f(x)@"),
        ("{abs:@f(x)}", "@f(x)"),
        // A slot is read in one way only, the denominator as a value and the
        // condition as a condition, also when it is invalid.
        ("{1|{abs:@true}+1}", "{1|@true+1}"),
        ("{piecewise:true > 2{3|@}||}", "{piecewise:true > 2(3@)||}"),
    ] {
        let line = buffer(before);
        let mut left = line.clone();
        left.delete_backward().unwrap();
        assert_eq!(written(&left), expected, "{before}");
        for start in [Start::Input, Start::Condition] {
            let trees = [&line, &left].map(|line| line_tree(line.structure.content(), start));
            assert!(trees[0].is_invalid() || !trees[1].is_invalid(), "{before}");
        }
    }

    // Without `true` or `false` it makes no difference that the line can be a condition.
    let mut count = 0;
    for formula in formulas().chain(results()) {
        if formula.contains("deep(") || formula.contains("mixed(") {
            continue;
        }
        let line = buffer(formula);
        let content = line.structure.content();
        for position in content.positions() {
            let end = content.block(position.block).unwrap().len();
            for (edge, index) in [(Edge::Start, 0), (Edge::End, end)] {
                if position.block == NodeId::ROOT || position.index != index {
                    continue;
                }
                let apart = |or_condition| {
                    let mut line = line.clone();
                    line.move_to(position);
                    let taken = line.take_apart_in(edge, or_condition);
                    taken.map(|()| line.state())
                };
                let either = apart(true);
                if !formula.contains("true") {
                    assert_eq!(either, apart(false), "{formula}: {position:?}");
                    count += 1;
                }
            }
        }
    }
    assert_eq!(count, 4_144);
}

#[test]
fn templates_inside_keep_their_identities() {
    let mut line = buffer("{{1|x[2]}|@y}");
    let templates = |line: &EditBuffer| {
        let items = line.structure.content().all_items();
        let templates = items.filter_map(|item| match *item {
            Item::Template(template, kind) => Some((template, format!("{kind:?}"))),
            Item::Char(_) => None,
        });
        templates.collect::<BTreeMap<NodeId, String>>()
    };
    let mut kept = templates(&line);
    let counter = line.structure.next_identity();
    kept.remove(&NodeId::new(1));
    line.delete_backward().unwrap();
    assert_eq!(written(&line), "{1|x[2]}/@y");
    assert_eq!(templates(&line), kept);
    // Nothing new was made, and what goes is not used again.
    assert_eq!(line.structure.next_identity(), counter);
    line.type_char('/').unwrap();
    assert!(line.structure.content().slots(NodeId::new(counter)).len() == 2);
}

#[test]
fn a_rejected_template_says_why() {
    assert_eq!(
        Rejected::UnpairedBracket.to_string(),
        "a bracket in the template has no partner; add the partner or delete the bracket first"
    );
    let line = buffer("@");
    for c in [';', 'π'] {
        let mut typed = line.clone();
        assert_eq!(typed.type_char(c), Err(Rejected::Character(c)));
        assert_eq!(typed, line);
    }
}

#[test]
fn the_cursor_passes_every_position_once() {
    let mut read = 0;
    let others = ["@", "@12", "@1+{x[2]|{|3}}[y] ", "@[[x]]"];
    for formula in formulas().chain(results()).chain(others) {
        read += 1;
        let mut line = buffer(formula);
        line.move_to_start();
        let positions = line.structure.content().positions();
        for &position in &positions {
            assert_eq!(line.cursor(), position, "{formula}");
            line.move_right();
        }
        // At the end the cursor stays.
        assert_eq!(Some(&line.cursor()), positions.last(), "{formula}");
        for &position in positions.iter().rev() {
            assert_eq!(line.cursor(), position, "{formula}");
            line.move_left();
        }
        assert_eq!(Some(&line.cursor()), positions.first(), "{formula}");
        // Each block has one position more than it has items.
        let content = line.structure.content();
        let slots = content.all_items().map(|item| match *item {
            Item::Template(template, _) => content.slots(template).len(),
            Item::Char(_) => 0,
        });
        let blocks = 1 + slots.sum::<usize>();
        assert_eq!(positions.len(), content.count() + blocks, "{formula}");
        let unique: BTreeSet<(NodeId, usize)> = positions
            .iter()
            .map(|position| (position.block, position.index))
            .collect();
        assert_eq!(unique.len(), positions.len(), "{formula}");
    }
    assert_eq!(read, 693 + 553 + 4);
}

#[test]
fn a_function_is_completed_only_directly_behind_its_bracket() {
    for formula in [
        "sqrt@", "sqrt)@", "sqrt+@", "sqrt(x@", "sqrt((@", "sqrt (@", "(@", "@sqrt(", "#sqrt(@",
        "sqrt(@x#",
    ] {
        let mut line = buffer(formula);
        let version = line.version();
        assert_eq!(line.typed_function(), None, "{formula}");
        assert_eq!(line.complete_function(), Ok(()), "{formula}");
        assert_eq!(written(&line), formula);
        assert_eq!(line.version(), version, "{formula}");
    }
    let line = buffer("2+rootn(@x");
    assert_eq!(line.typed_function(), Some(TemplateKind::NthRoot));
}

/// A line that has at most as many of these as its limit is never read for its
/// depth, so no line may be deeper than their number.
#[test]
fn a_formula_is_no_deeper_than_its_templates_brackets_and_minus_signs() {
    let mut read = 0;
    for formula in formulas().chain(results()) {
        let line = buffer(formula);
        let content = line.structure.content();
        for start in [Start::Input, Start::Condition] {
            let depth = line_tree(content, start).depth();
            assert!(depth <= most_levels(content), "{formula}: {depth}");
        }
        read += 1;
    }
    assert_eq!(read, 693 + 553);
}

#[test]
fn a_state_counts_its_items_and_its_templates() {
    for (formula, bytes) in [
        ("", 64),
        ("1+2@", 64 + 3 * 16),
        // The fraction, the superscript, `1`, `x` and `2`.
        ("{1|x[2]}", 64 + 5 * 16 + 2 * 64),
        ("deep(64)", 64 + 64 * 16 + 64 * 64),
    ] {
        assert_eq!(buffer(formula).state().bytes(), bytes, "{formula}");
    }
}

#[test]
fn an_edit_that_only_types_stays_in_its_block_and_keeps_the_templates() {
    let backspace = '<';
    for (formula, key, only_types) in [
        ("1@", '2', true),
        ("{1|@}", '2', true),
        ("{1|23@}", backspace, true),
        // Without a bracket that it closes, `)` stays in the slot.
        ("{1|2@}", ')', true),
        ("({1|2@}", ')', false),
        ("1@", '/', false),
        ("x@", '^', false),
        ("{1|@2}", backspace, false),
        ("{1|2}@", backspace, false),
        ("1+#2@", '3', false),
        ("{1|#2@}", backspace, false),
    ] {
        let mut line = buffer(formula);
        let before = line.state();
        if key == backspace {
            line.delete_backward().unwrap();
        } else {
            line.type_char(key).unwrap();
        }
        let only = before.only_types_to(&line.state());
        assert_eq!(only, only_types, "{formula}: {key}");
    }
    // A template beside the cursor is enough, also in the same block.
    let state = |formula| buffer(formula).state();
    assert!(!state("1@").only_types_to(&state("1{2|3}@")));
}
