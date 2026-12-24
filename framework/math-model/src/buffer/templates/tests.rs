use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::Snapshot;
use crate::test_notation::{expand, read, rows, write};
use crate::tree::Start;
use crate::version::SourceVersion;

/// A buffer with a formula, its cursor and its selection.
fn buffer(formula: &str) -> EditBuffer {
    let formula = read(&expand(formula));
    EditBuffer {
        structure: formula.structure,
        cursor: formula.cursor.unwrap(),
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
            key => line.type_char(key).unwrap(),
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
    check_rows("type", 67, type_one);
}

#[test]
fn the_insertions_of_the_table() {
    check_rows("insert", 5, |line, what| match what {
        "fraction" => line.insert_template(TemplateKind::Fraction),
        "superscript" => line.insert_template(TemplateKind::Superscript),
        text => line.insert_text(text),
    });
    check_rows("fragment", 5, |line, formula| {
        let copy = copy_of(formula);
        line.insert_fragment(&copy, copy.line())
    });
    // A text that is complete goes in with its templates, and any other text
    // as its characters.
    check_rows("read", 10, |line, text| {
        match Snapshot::read_templates(text, Start::Input)? {
            Some(copy) => line.insert_fragment(&copy, copy.line()),
            None => line.insert_text(text),
        }
    });
}

#[test]
fn the_deletions_of_the_table() {
    check_rows("backspace", 48, |line, _| line.delete_backward());
    check_rows("delete", 19, |line, _| line.delete_forward());
}

#[test]
fn the_arrow_keys_of_the_table() {
    type Move = fn(&mut EditBuffer);
    for (key, count, go) in [
        ("left", 5, EditBuffer::move_left as Move),
        ("right", 5, EditBuffer::move_right),
        ("home", 1, EditBuffer::move_to_start),
        ("end", 1, EditBuffer::move_to_end),
    ] {
        check_rows(key, count, |line, _| {
            go(line);
            Ok(())
        });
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
    for formula in ["@", "@12", "@{1+x|}", "@1+{x[2]|{|3}}[y] ", "@[[x]]"] {
        let mut line = buffer(formula);
        let mut positions = vec![line.cursor()];
        loop {
            line.move_right();
            if positions.last() == Some(&line.cursor()) {
                break;
            }
            positions.push(line.cursor());
        }
        // Each block has one position more than it has items.
        let content = line.structure.content();
        let blocks = line
            .structure
            .content()
            .all_items()
            .map(|item| match *item {
                Item::Template(template, _) => content.slots(template).len(),
                Item::Char(_) => 0,
            })
            .sum::<usize>()
            + 1;
        assert_eq!(positions.len(), content.count() + blocks, "{formula}");
        assert_eq!(line.cursor(), content.end(NodeId::ROOT), "{formula}");
        for &position in positions.iter().rev() {
            assert_eq!(line.cursor(), position, "{formula}");
            line.move_left();
        }
        assert_eq!(line.cursor(), positions[0], "{formula}");
        let unique: BTreeSet<(NodeId, usize)> = positions
            .iter()
            .map(|position| (position.block, position.index))
            .collect();
        assert_eq!(unique.len(), positions.len(), "{formula}");
    }
}
