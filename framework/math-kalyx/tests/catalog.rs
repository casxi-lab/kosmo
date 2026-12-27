//! The table of functions, constants and operations of `kosmo-math-controls`
//! against the locked kalyx 0.2.0.
//!
//! kalyx reports neither its functions nor its constants, so one that the
//! table lacks shows only when the version of kalyx changes: then
//! `the_heads_were_checked_against_the_locked_kalyx` in `typed_lines.rs`
//! fails until the table was checked again.

mod support;

use std::collections::BTreeSet;

use kalyx::{ErrorKind, FaultKind, Limits, Request, execute};
use kosmo_math_kalyx::convert;
use kosmo_math_model::{EditBuffer, Insertion, Start, TemplateKind};
use support::heads::{Form, SYNTAX, VALUE_HEADS, call, reading};
use support::{Checked, context};
use table::{CONSTANTS, FUNCTIONS, Function, OPERATIONS, Presence};

// The crate of the table is of a higher layer, so this crate cannot depend on
// it.
#[path = "../../math-controls/src/catalog/table.rs"]
#[allow(dead_code, reason = "the domains and the terminal are not kalyx's")]
mod table;

/// The index of the operations in the contract of kalyx 0.2.0;
/// `data/README.md` gives its source.
const INDEX: &str = include_str!("data/operation-index-0.2.0.txt");

const UNSUPPORTED: ErrorKind = ErrorKind::Fault(FaultKind::Unsupported);

/// The forms of the parameters of `function`, by their names.
fn forms(function: &Function) -> Vec<Form> {
    let form = |name: &&str| match *name {
        "condition" => Form::Condition,
        "variable" => Form::Name,
        "name = value" => Form::Binding,
        _ => Form::Value,
    };
    function.parameters.iter().map(form).collect()
}

/// Whether `text` is a syntax error for kalyx as a value. A text that is none
/// is read, also when it has no value.
fn is_syntax_error(text: &str) -> bool {
    reading(text, Form::Value).is_err_and(|(kind, _)| kind == SYNTAX)
}

#[test]
fn the_functions_are_the_checked_heads_with_the_same_parameters() {
    // A head that repeats its last argument has a second row there.
    let mut heads: Vec<(&str, Vec<Form>, bool)> = Vec::new();
    for (name, forms) in VALUE_HEADS {
        match heads.last_mut() {
            Some((last, _, repeats)) if *last == name => *repeats = true,
            _ => heads.push((name, forms.to_vec(), false)),
        }
    }
    let functions = FUNCTIONS.map(|function| (function.name, forms(&function), function.repeats));
    assert_eq!(functions.to_vec(), heads);
}

#[test]
fn kalyx_reads_each_function_with_its_parameters_and_no_other_number() {
    for function in &FUNCTIONS {
        let forms = forms(function);
        let typed = call(function.name, &forms);
        assert!(!is_syntax_error(&typed), "{typed}");

        let typed = call(function.name, &forms[..forms.len() - 1]);
        assert!(is_syntax_error(&typed), "{typed}");

        let mut more = forms.clone();
        more.extend(forms.last());
        let typed = call(function.name, &more);
        assert_eq!(is_syntax_error(&typed), !function.repeats, "{typed}");
    }
}

/// kalyx reads every other name as a symbol, so only its refusal as a
/// variable shows that a name is a constant.
#[test]
fn kalyx_reads_each_constant_as_a_value_and_reserves_its_name() {
    for constant in &CONSTANTS {
        let name = constant.name;
        assert_eq!(reading(name, Form::Value), Ok(()), "{name}");

        // `Unsupported`, at the name when it stands in a text.
        let before = "derivative(1, ";
        let span = before.len()..before.len() + name.len();
        let typed = format!("{before}{name}, 1)");
        let reserved = Err((UNSUPPORTED, Some(span)));
        assert_eq!(reading(&typed, Form::Value), reserved, "{typed}");
        let request = Request::new("expand", name, "1");
        assert_eq!(refusal(&request), Some((UNSUPPORTED, None)), "{name}");
    }
}

#[test]
fn kalyx_reads_each_template_that_is_inserted_and_filled_in() -> Checked {
    for &kind in TemplateKind::ALL {
        let mut line = EditBuffer::new();
        line.insert(Insertion::Template(kind))?;
        // The base of a superscript is a hole too.
        while line.move_to_first_hole(Start::Input) {
            line.insert_text(match line.start_at_cursor(Start::Input) {
                Start::Condition => "x > 0",
                _ => "2",
            })?;
        }
        let text = convert(&line.snapshot())?;
        assert!(!is_syntax_error(&text), "{kind:?}: {text}");
    }
    Ok(())
}

/// The parts of `text` that are written as code.
fn code(text: &'static str) -> impl Iterator<Item = &'static str> {
    text.split('`').skip(1).step_by(2)
}

/// The rows of the index: the name of an operation, and its signature.
fn index() -> Checked<Vec<(&'static str, &'static str)>> {
    let mut lines = INDEX.lines();
    assert_eq!(
        lines.next(),
        Some("| Operation | Contract | Signature | Result | Since |")
    );
    let row = |line: &'static str| {
        let cells: Vec<&str> = line.split(" | ").collect();
        let &[name, _, signature, _, _] = cells.as_slice() else {
            return Err(format!("not five cells: {line:?}").into());
        };
        let name = code(name).next().ok_or("a row starts with a name")?;
        Ok((name, signature))
    };
    lines.skip(1).map(row).collect()
}

/// The names that only `table` has, and those that only `index` has.
fn differences<'a>(table: &[&'a str], index: &[&'a str]) -> (Vec<&'a str>, Vec<&'a str>) {
    let only = |names: &[&'a str], others: &[&'a str]| {
        let names = names.iter().copied();
        names.filter(|name| !others.contains(name)).collect()
    };
    (only(table, index), only(index, table))
}

#[test]
fn the_operations_are_those_of_the_index_in_its_order() -> Checked {
    let table = OPERATIONS.map(|operation| operation.name);
    let rows = index()?;
    let index: Vec<&str> = rows.iter().map(|&(name, _)| name).collect();
    let (surplus, missing) = differences(&table, &index);
    assert!(
        surplus.is_empty() && missing.is_empty(),
        "only in the table: {surplus:?}, only in the index: {missing:?}"
    );
    assert_eq!(table.as_slice(), index);

    // The operands stand in the order in which the signature names them.
    for (operation, (_, signature)) in OPERATIONS.iter().zip(rows) {
        let roles: Vec<&str> = operation.operands.iter().map(|&(role, _)| role).collect();
        let mut named: Vec<&str> = Vec::new();
        for word in code(signature) {
            if roles.contains(&word) && !named.contains(&word) {
                named.push(word);
            }
        }
        assert_eq!(roles, named, "{}", operation.name);
    }
    Ok(())
}

#[test]
fn an_operation_too_many_or_too_few_is_named() -> Checked {
    let index: Vec<&str> = index()?.into_iter().map(|(name, _)| name).collect();
    let mut table = index.clone();
    table.insert(3, "solve");
    assert_eq!(differences(&table, &index), (vec!["solve"], vec![]));

    let mut table = index.clone();
    let removed = table.remove(3);
    assert_eq!(differences(&table, &index), (vec![], vec![removed]));
    Ok(())
}

/// The error of `request`, with the operand at which kalyx reports it: 0 is
/// the input, and the others count from 1.
fn refusal(request: &Request) -> Option<(ErrorKind, Option<u64>)> {
    let outcome = execute(request, &mut context(Limits::new()));
    let error = outcome.into_result().err()?;
    let operand = error.frames().first().map(|frame| frame.operand_index());
    Some((error.kind(), operand))
}

/// The error of `operation` in `variable`, with an empty input and an operand
/// of each of `roles`. The operands are empty too, except those that give the
/// ring of a polynomial, which kalyx reads before the input.
fn refusal_of(operation: &str, variable: &str, roles: &[&str]) -> Option<(ErrorKind, Option<u64>)> {
    let mut request = Request::new(operation, variable, "");
    for role in roles {
        let text = match *role {
            "variables" => "x",
            "monomial_order" => "lex",
            _ => "",
        };
        request = request.with_operand(role, text);
    }
    refusal(&request)
}

/// What an operation reads: whether its variable, whether its input, and the
/// roles of its operands, sorted.
type Signature<'a> = (bool, bool, Vec<(&'a str, Presence)>);

/// What kalyx reads for `operation`, of whose roles all are in `words`.
///
/// kalyx checks the name of the operation, the roles, the variable and the
/// texts of the operands in this order, so the kind and the operand of the
/// first error tell what it reads, and nothing is computed.
fn signature<'a>(operation: &str, words: &BTreeSet<&'a str>) -> Signature<'a> {
    let is_read = |role: &&str| refusal_of(operation, "x", &[role]) != UNKNOWN_ROLE;
    let roles: Vec<&str> = words.iter().copied().filter(is_read).collect();
    let presence = |role: &'a str| {
        let others: Vec<&str> = roles.iter().copied().filter(|&r| r != role).collect();
        let required = refusal_of(operation, "x", &others) == Some((SYNTAX, None));
        let once = refusal_of(operation, "x", &[role, role]) == Some((SYNTAX, Some(2)));
        let presence = match (required, once) {
            (true, true) => Presence::One,
            (false, true) => Presence::Optional,
            (false, false) => Presence::Any,
            (true, false) => Presence::Several,
        };
        (role, presence)
    };
    (
        refusal_of(operation, "!", &roles) == Some((SYNTAX, None)),
        refusal_of(operation, "x", &roles) == Some((SYNTAX, Some(0))),
        roles.iter().copied().map(presence).collect(),
    )
}

/// The refusal of a single operand whose role the operation does not read.
const UNKNOWN_ROLE: Option<(ErrorKind, Option<u64>)> = Some((UNSUPPORTED, Some(1)));

/// This relies on the order in which kalyx 0.2.0 checks a request and on the
/// errors that it reports, not on a list that a program can ask for. Another
/// version can change them, and then this test can fail for a table that is
/// right: the index in the contract decides.
#[test]
fn each_operation_reads_what_its_row_says_and_nothing_else() -> Checked {
    // An unknown operation is refused before its operands.
    let unknown = refusal_of("solve", "x", &["no-role"]);
    assert_eq!(unknown, Some((UNSUPPORTED, None)));

    let words: BTreeSet<&str> = index()?.into_iter().flat_map(|row| code(row.1)).collect();
    let mut without_input = Vec::new();
    for operation in &OPERATIONS {
        let name = operation.name;
        assert_eq!(refusal_of(name, "x", &["no-role"]), UNKNOWN_ROLE, "{name}");
        let mut operands = operation.operands.to_vec();
        operands.sort_by_key(|&(role, _)| role);
        let row = (operation.variable, operation.input, operands);
        assert_eq!(row, signature(name, &words), "{name}");
        if !operation.input {
            without_input.push((name, operation.variable));
        }
    }
    // It makes a ring of its operands alone.
    assert_eq!(without_input, [("poly-ring", false)]);
    Ok(())
}
