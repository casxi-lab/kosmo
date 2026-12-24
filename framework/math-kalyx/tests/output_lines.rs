//! Output lines: the five kinds of lines that kalyx 0.2.0 writes, read into
//! what a result shows. A line of each kind is read, and the same line with
//! one field more or fewer is an internal error; so is any line that is not
//! written as kalyx writes one, which 20,000 random lines from a fixed seed
//! check. Every kind of value is read by its name, with its condition and
//! its assumptions, and the kinds of errors that kalyx 0.2.0 added have
//! names of their own.
//!
//! The lines marked as computed are those that kalyx 0.2.0 writes for the
//! request under its default limits; some of them need operands, which no
//! line of input gives. The others are written out.

mod support;

use std::path::Path;

use kalyx::command::serialize;
use kalyx::{Limits, Request, execute};
use kosmo_math_kalyx::read_output_line;
use kosmo_math_model::display::{
    Answer, Content, DisplayItem, ErrorKind, Freshness, TextPlace, Unreadable, ValueKind,
};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{EditBuffer, Place};
use support::{Checked, context, line};

/// One line of each kind, without its line feed, and what it shows.
const KINDS: [(&str, &str); 5] = [
    (
        "value\t0\t0\t0\t1/2 + x",
        "value (source 0, settings 0): 1/2 + x",
    ),
    (
        "state\t0\t0\t0\tNotApplicable",
        "state (source 0, settings 0): NotApplicable",
    ),
    (
        "error\t0\t0\t0\tDivisionByZero\t-\t-\t-\t-\t-\tdivision by zero",
        "error (source 0, settings 0): DivisionByZero on the whole line",
    ),
    (
        "answer\t0\t0\t0\tfunction-value\tlog(x)\tx != 0\tx: positive",
        "function-value (source 0, settings 0): log(x)\n\
         condition (source 0, settings 0): x != 0\n\
         assumptions (source 0, settings 0): x: positive",
    ),
    (
        "error-at\t0\t0\t0\tDivisionByZero\t-\t-\t-\t-\t-\tdivision by zero\t0>ineq#0",
        "error (source 0, settings 0): DivisionByZero on the whole line (location 0>ineq#0)",
    ),
];

/// The kinds of values of answer lines, each with a text of that kind as
/// kalyx 0.2.0 writes it.
const VALUES: [(&str, &str); 22] = [
    ("divrem", "quotient: -1 + t; remainder: 1"),
    ("gcdex", "left: 0; right: 1; gcd: -1 + x"),
    ("squarefree", "108*(1/2 + x)^2*(-2/3 + x)^3"),
    ("roots", "root(-2 + x^2, (1, 2)); multiplicity: 1"),
    ("root-count", "distinct: 3; with multiplicity: 4"),
    ("function-value", "log(x)"),
    ("factorization", "(-1 + x)*(1 + x)"),
    ("partial-fractions", "polynomial: 0; terms: (1)/(x)^1"),
    ("rational-function", "(-1)/(x^2)"),
    ("query", "true; evidence: proved"),
    ("multivariate-ring", "Q[x,y]; order: grevlex"),
    ("multivariate-polynomial", "x^2 + 2*x*y + y^2"),
    (
        "multivariate-division",
        "quotients: [y; y]; remainder: 2*y + 1",
    ),
    (
        "multivariate-factorization",
        "ring: Q[x,y]; order: lex; coefficient: 6; factors: (x - y)^1",
    ),
    (
        "series",
        "series(x, center: 0, order: 4; coefficients: [1: 1, 3: -1/6]; O((x-(0))^4))",
    ),
    ("real-algebraic", "root(-1 - 2*x + x^2, 1)"),
    ("complex-algebraic", "croot(3 - 2*x + x^2, 1)"),
    ("complex-roots", "croot(-2 + x^3, 0); multiplicity: 1"),
    ("real-set", "Icc(0, 1)"),
    (
        "relation",
        "completeness=unsolved; solutions=union(); domain=reals(); residual=sin(x) > 0",
    ),
    ("number-field", "field(1 + x^2, 1)"),
    ("field-element", "field_element(field(1 + x^2, 1), -a)"),
];

/// What the line that kalyx 0.2.0 writes for `request` shows for the line
/// `typed`.
fn computed(request: &Request, typed: &str) -> Checked<DisplayItem> {
    let mut context = context(Limits::new());
    let outcome = execute(request, &mut context);
    let written = serialize(&outcome, &mut context)?;
    let snapshot = line(typed)?.snapshot();
    Ok(read_output_line(&written, Versions::default(), &snapshot))
}

/// What `written`, without its line feed, shows for a request of the
/// versions 0 whose line was `input`.
fn shown(written: &str, input: &str) -> Checked<DisplayItem> {
    let snapshot = line(input)?.snapshot();
    let written = format!("{written}\n");
    Ok(read_output_line(
        written.as_bytes(),
        Versions::default(),
        &snapshot,
    ))
}

/// The lines of `item` as the current result, separated by line feeds.
fn text(item: &DisplayItem) -> String {
    item.lines(Freshness::Current).join("\n")
}

/// The reason why `written` cannot be read.
fn unreadable(written: &str) -> Checked<Unreadable> {
    let item = shown(written, "")?;
    let Content::Unreadable(reason) = item.content else {
        return Err(format!("{written:?} reads as {:?}", item.content).into());
    };
    Ok(reason)
}

#[test]
fn a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not() -> Checked {
    for (written, expected) in KINDS {
        assert_eq!(text(&shown(written, "")?), expected);
        let fields: Vec<&str> = written.split('\t').collect();
        let kind = fields.first().ok_or("no field")?;
        let article = if kind.starts_with(['a', 'e']) {
            "an"
        } else {
            "a"
        };
        let fewer = fields.split_last().ok_or("no field")?.1.join("\t");
        for (damaged, found) in [
            (format!("{written}\t-"), fields.len() + 1),
            (fewer, fields.len() - 1),
        ] {
            assert_eq!(
                text(&shown(&damaged, "")?),
                format!(
                    "internal error (source 0, settings 0): the output line has {found} fields; \
                     {article} {kind} line has {}",
                    fields.len()
                )
            );
        }
    }
    let fields = KINDS.map(|(written, _)| written.split('\t').count());
    assert_eq!(fields, [5, 5, 11, 8, 12]);
    Ok(())
}

#[test]
fn a_line_of_another_kind_or_not_utf8_is_an_internal_error() -> Checked {
    assert_eq!(
        text(&shown("note\t0\t0\t0\t1/2", "")?),
        "internal error (source 0, settings 0): the output line is of an unknown kind"
    );
    let empty = EditBuffer::new().snapshot();
    let item = read_output_line(b"value\t0\t0\t0\t\xff\n", Versions::default(), &empty);
    assert_eq!(
        text(&item),
        "internal error (source 0, settings 0): the output line is not UTF-8"
    );
    Ok(())
}

#[test]
fn every_kind_of_value_is_read_by_its_name() -> Checked {
    let names: Vec<&str> = VALUES.iter().map(|(name, _)| *name).collect();
    let kinds: Vec<&str> = ValueKind::ALL.iter().map(|kind| kind.name()).collect();
    assert_eq!(kinds.split_first(), Some((&"term", names.as_slice())));
    for (name, value) in VALUES {
        let item = shown(&format!("answer\t0\t0\t0\t{name}\t{value}\t-\t-"), "")?;
        assert_eq!(
            item.content,
            Content::Answer(Answer {
                kind: ValueKind::from_name(name).ok_or(name)?,
                text: value.to_string(),
                condition: None,
                assumptions: None,
            })
        );
        assert_eq!(
            text(&item),
            format!("{name} (source 0, settings 0): {value}")
        );
    }
    // An expression has a value line, and a kind of a later version cannot
    // be shown for what it is.
    for name in ["term", "matrix", "Roots", ""] {
        let written = format!("answer\t0\t0\t0\t{name}\t1\t-\t-");
        assert_eq!(
            unreadable(&written)?,
            Unreadable::UnknownValueKind,
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn a_condition_and_assumptions_are_lines_of_their_own() -> Checked {
    let cases = [
        ("sin(x)", "function-value (source 0, settings 0): sin(x)"),
        (
            "log(x)",
            "function-value (source 0, settings 0): log(x)\n\
             condition (source 0, settings 0): x != 0",
        ),
        (
            "log(x)+log(y)+log(z)",
            "function-value (source 0, settings 0): log(x) + log(y) + log(z)\n\
             condition (source 0, settings 0): and(x != 0, y != 0, z != 0)",
        ),
        (
            "log(x-1)*0",
            "function-value (source 0, settings 0): 0\n\
             condition (source 0, settings 0): -1 + x != 0",
        ),
    ];
    for (input, expected) in cases {
        let item = computed(&Request::new("fexpr", "", input), input)?;
        assert_eq!(text(&item), expected);
        let stale = item.lines(Freshness::Stale);
        assert!(stale.iter().all(|line| line.contains(", stale): ")));
    }
    // Under assumptions, which are operands of the request.
    let assumed = Request::new("fexpr", "", "log(x)").with_operand("scope", "x: real");
    assert_eq!(
        text(&computed(&assumed, "log(x)")?),
        "function-value (source 0, settings 0): log(x)\n\
         condition (source 0, settings 0): x != 0\n\
         assumptions (source 0, settings 0): x: real"
    );
    Ok(())
}

#[test]
fn only_what_says_nothing_is_left_out() -> Checked {
    let details = |condition: &str, assumptions: &str| -> Checked<usize> {
        let written = format!("answer\t0\t0\t0\troots\tx\t{condition}\t{assumptions}");
        Ok(shown(&written, "")?.lines(Freshness::Current).len() - 1)
    };
    // No kind of value but five has a condition with kalyx 0.2.0. One that
    // is there is shown all the same.
    for (condition, assumptions, lines) in [
        ("-", "-", 0),
        ("true", "-", 0),
        ("1 < 2", "-", 1),
        ("false", "-", 1),
        ("-", "true", 1),
        ("x != 0", "x: real", 2),
    ] {
        assert_eq!(details(condition, assumptions)?, lines, "{condition}");
    }
    for fields in ["\tx\t-", "x\t\t-", "x\t-\t", "x\t\u{e9}\t-", "x\t-\t\u{e9}"] {
        let written = format!("answer\t0\t0\t0\troots\t{fields}");
        assert_eq!(unreadable(&written)?, Unreadable::Malformed, "{fields:?}");
    }
    Ok(())
}

#[test]
fn the_kinds_of_errors_that_kalyx_added_have_names() -> Checked {
    // Computed.
    let set = |binding| {
        Request::new("msubs", "", "x+y")
            .with_operand("variables", "x, y")
            .with_operand("monomial_order", "lex")
            .with_operand("binding", binding)
    };
    for (request, typed, kind, expected) in [
        (
            Request::new("eval", "", "log(0)"),
            "log(0)",
            ErrorKind::OutsideDomain,
            "OutsideDomain at items 0..6",
        ),
        (
            Request::new("interval", "", "Icc(2,1)"),
            "Icc(2,1)",
            ErrorKind::InvalidInterval,
            "InvalidInterval at items 0..8",
        ),
        (
            Request::new("fexpr", "", "x").with_operand("scope", "x: positive, x: negative"),
            "x",
            ErrorKind::ContradictoryAssumptions,
            "ContradictoryAssumptions at bytes 13..24 (location 1)",
        ),
        (
            set("x==1"),
            "x+y",
            ErrorKind::InvalidBinding,
            "InvalidBinding at bytes 1..3 (location 3)",
        ),
    ] {
        let item = computed(&request, typed)?;
        assert_eq!(item.content.error_kind(), Some(&kind));
        assert_eq!(
            text(&item),
            format!("error (source 0, settings 0): {expected}")
        );
    }
    // No request gives this one.
    let item = shown("error\t0\t0\t0\tVariableMismatch\t-\t-\t-\t-\t-\tm", "")?;
    assert_eq!(
        item.content.error_kind(),
        Some(&ErrorKind::VariableMismatch)
    );
    assert_eq!(
        text(&item),
        "error (source 0, settings 0): VariableMismatch on the whole line"
    );
    Ok(())
}

#[test]
fn an_error_inside_a_request_says_where_it_is() -> Checked {
    // Computed: the only operation of one operand that runs another inside
    // itself.
    let item = computed(&Request::new("rel-not", "x", "log(0) > 0"), "log(0) > 0")?;
    assert_eq!(
        text(&item),
        "error (source 0, settings 0): OutsideDomain at items 0..6 (location 0>ineq#0)"
    );

    let at = |span: &str, location: &str| {
        format!("error-at\t0\t0\t0\tSyntax\t{span}\t-\t-\t-\t-\tm\t{location}")
    };
    // In the text of another operand nothing is marked in the line, and the
    // span is kept as it is, also past the end of the line.
    for (span, location, place, expected) in [
        (
            "0..1",
            "1",
            TextPlace::Operand(Some(0..1)),
            " at bytes 0..1",
        ),
        // kalyx writes an empty span where a text ends too early.
        (
            "2..2",
            "1",
            TextPlace::Operand(Some(2..2)),
            " at bytes 2..2",
        ),
        (
            "7..9",
            "2>ineq#0",
            TextPlace::Operand(Some(7..9)),
            " at bytes 7..9",
        ),
        (
            "0..1",
            "0>ineq#1",
            TextPlace::Operand(Some(0..1)),
            " at bytes 0..1",
        ),
        ("-", "3", TextPlace::Operand(None), ""),
        (
            "-",
            "0>set-union#0>ineq#0",
            TextPlace::Input(Place::Line),
            " on the whole line",
        ),
    ] {
        let item = shown(&at(span, location), "1+2")?;
        let Content::ErrorAt { place: found, .. } = &item.content else {
            return Err(format!("{:?}", item.content).into());
        };
        assert_eq!(*found, place);
        assert_eq!(
            text(&item),
            format!("error (source 0, settings 0): Syntax{expected} (location {location})")
        );
    }
    // The input itself has an error line, and a frame has a name and a
    // number.
    for location in [
        "",
        "0",
        "x",
        "01",
        "1>",
        "1>ineq",
        "1>ineq#",
        "1>#0",
        "1>ineq#x",
        "1>Ineq#0",
        "1>ineq#0>",
        "1>-x#0",
        "18446744073709551616",
    ] {
        let reason = unreadable(&at("-", location))?;
        assert_eq!(reason, Unreadable::Malformed, "{location:?}");
    }
    // A span that runs backwards is in no text.
    assert_eq!(unreadable(&at("9..7", "2"))?, Unreadable::Malformed);
    assert_eq!(
        unreadable(&at("0..1", "0>ineq#0"))?,
        Unreadable::SpanOutside { span: 0..1, len: 0 }
    );
    Ok(())
}

/// The rows of the table of `page` with the header `header`, each split into
/// its cells, without the code marks around a cell.
fn table<'p>(page: &'p str, header: &str) -> Checked<Vec<Vec<&'p str>>> {
    let (_, rows) = page.split_once(header).ok_or("no table with the header")?;
    let rows = rows.trim_start_matches('\n').lines().skip(1);
    Ok(rows
        .map_while(|row| row.strip_prefix("| ")?.strip_suffix(" |"))
        .map(|row| {
            row.split(" | ")
                .map(|cell| cell.trim_matches('`'))
                .collect()
        })
        .collect())
}

#[test]
fn the_tables_of_the_documentation_are_what_the_reader_reads() -> Checked {
    let page = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/features/math/formula-conversion.md"),
    )?;
    let lines = table(&page, "| Line | Fields | Shown as | Checked by |")?;
    let items = table(&page, "| Item | Shown | Checked by |")?;
    let kinds = table(&page, "| Kind | Value | Read back from | Checked by |")?;

    let read = KINDS.map(|(written, _)| {
        let fields: Vec<&str> = written.split('\t').collect();
        (fields[0], fields.len().to_string())
    });
    let named: Vec<(&str, String)> = lines.iter().map(|row| (row[0], row[1].into())).collect();
    assert_eq!(named, read);

    // The lines after the first of the answer that has both.
    let both = text(&shown(KINDS[3].0, "")?);
    let heads: Vec<&str> = both
        .lines()
        .skip(1)
        .filter_map(|line| line.split(' ').next())
        .collect();
    assert_eq!(items.iter().map(|row| row[0]).collect::<Vec<_>>(), heads);

    let read = ValueKind::ALL.map(|kind| {
        let start = kind.start_symbol().unwrap_or("view and copy only");
        (kind.name(), start)
    });
    let named: Vec<(&str, &str)> = kinds.iter().map(|row| (row[0], row[2])).collect();
    assert_eq!(named, read);
    let readable = named
        .iter()
        .filter(|(_, start)| *start != "view and copy only");
    assert_eq!((named.len(), readable.count()), (23, 7));

    let tests = include_str!("output_lines.rs");
    for row in lines.iter().chain(&items).chain(&kinds) {
        let checked = row.last().ok_or("an empty row")?;
        let name = checked
            .strip_prefix("output_lines.rs`: `")
            .ok_or_else(|| format!("no test of this file: {row:?}"))?;
        assert!(tests.contains(&format!("#[test]\nfn {name}()")), "{name}");
    }
    Ok(())
}

/// The seed of the random lines.
const SEED: u64 = 0x6b6f_736d_6f00_0300;

/// The number of lines of random bytes, and of damaged lines.
const LINES: usize = 10_000;

/// The SplitMix64 generator.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A value in `0..bound`, up to the generator's bias; `bound` is not 0.
    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    /// A byte that output lines are made of more often than not.
    fn byte(&mut self) -> u8 {
        const LIKELY: &[u8] = b"\t\t\t\n-0123456789.>#(),abcdefgorstuvwxyz";
        match self.below(4) {
            0 => self.next().to_le_bytes()[0],
            _ => LIKELY[self.below(LIKELY.len())],
        }
    }
}

/// Lines with a span, in the input and in another operand, and with a limit:
/// more to damage.
const WITH_SPANS: [&str; 2] = [
    "error\t0\t0\t0\tResourceLimit\t1..3\tField(max_nodes)\tValue\t2\tRequired(3)\tm",
    "error-at\t0\t0\t0\tSyntax\t7..9\t-\t-\t-\t-\tm\t1",
];

/// Whether `text` is a number as an output line writes it.
fn is_decimal(text: &str) -> bool {
    text.parse::<u64>().is_ok_and(|n| n.to_string() == text)
}

/// Whether the seven fields of an error from its kind on, `fields`, may give
/// an error of the kind `kind`: its name, a span that runs forwards or none,
/// and the fields of a limit, which only a `ResourceLimit` has.
fn may_be_error(fields: &[&str], kind: &ErrorKind) -> bool {
    let &[name, span, limit, scope, allowed, amount, ..] = fields else {
        return false;
    };
    let in_brackets = |field: &str, names: &[&str]| {
        field.strip_suffix(')').is_some_and(|field| {
            let (name, _) = field.split_once('(').unwrap_or_default();
            names.contains(&name)
        })
    };
    let number_of = |amount: &str| {
        let digits = amount.trim_end_matches(')').split('(').nth(1);
        digits.is_some_and(is_decimal)
    };
    let a_span = span == "-"
        || span.split_once("..").is_some_and(|(start, end)| {
            let ends = start.parse::<u64>().ok().zip(end.parse::<u64>().ok());
            is_decimal(start) && is_decimal(end) && ends.is_some_and(|(start, end)| start <= end)
        });
    let its_limits = match kind {
        ErrorKind::ResourceLimit(_) => {
            in_brackets(limit, &["Field", "Parameter"])
                && !scope.is_empty()
                && is_decimal(allowed)
                && in_brackets(amount, &["Used", "Required", "Bound"])
                && number_of(amount)
        }
        // What a later version writes for a kind of its own is not known.
        ErrorKind::Other(_) => true,
        _ => [limit, scope, allowed, amount] == ["-"; 4],
    };
    name == kind.name() && a_span && its_limits
}

/// Whether the bytes `written` may show `content`, judged from the bytes
/// alone: a value, a state or an error comes from a line with the fields of
/// its kind, the versions of the request and nothing that cannot be typed.
fn may_show(written: &[u8], content: &Content) -> bool {
    let kinds: &[(&str, usize)] = match content {
        Content::Value(_) => &[("value", 5)],
        Content::State(_) => &[("state", 5)],
        Content::Error { .. } => &[("error", 11)],
        Content::Answer(_) => &[("answer", 8)],
        Content::ErrorAt { .. } => &[("error-at", 12)],
        _ => return true,
    };
    let Ok(written) = std::str::from_utf8(written) else {
        return false;
    };
    let Some(line) = written.strip_suffix('\n') else {
        return false;
    };
    let fields: Vec<&str> = line.split('\t').collect();
    let [kind, versions @ ..] = fields.as_slice() else {
        return false;
    };
    let printable = |text: &str| !text.is_empty() && text.chars().all(|c| (' '..='~').contains(&c));
    let shows_the_fields = match content {
        Content::Value(text) | Content::State(text) => {
            fields[4..] == [text.as_str()] && printable(text)
        }
        Content::Answer(answer) => {
            let detail = |field: &str, nothing: &[&str], shown: &Option<String>| match shown {
                Some(text) => field == text && !nothing.contains(&field) && printable(text),
                None => nothing.contains(&field),
            };
            fields[4] == answer.kind.name()
                && fields[5] == answer.text
                && printable(&answer.text)
                && detail(fields[6], &["-", "true"], &answer.condition)
                && detail(fields[7], &["-"], &answer.assumptions)
        }
        Content::Error { kind, .. } => may_be_error(&fields[4..], kind),
        Content::ErrorAt { kind, location, .. } => {
            may_be_error(&fields[4..], kind)
                && fields[11] == location.to_string()
                && fields[11] != "0"
        }
        _ => true,
    };
    kinds.contains(&(kind, fields.len()))
        && versions.get(..3) == Some(&["0", "0", "0"][..])
        && !line.chars().any(|c| c != '\t' && c.is_ascii_control())
        && shows_the_fields
}

#[test]
fn random_and_damaged_lines_never_pass_for_a_result() -> Checked {
    let snapshot = line("1/0+x")?.snapshot();
    let mut rng = SplitMix64(SEED);
    let read = |written: &[u8]| {
        let item = read_output_line(written, Versions::default(), &snapshot);
        assert!(
            may_show(written, &item.content),
            "{written:?}: {:?}",
            item.content
        );
        // Showing it does not panic either.
        assert!(!text(&item).is_empty());
        item.content
    };

    for _ in 0..LINES {
        let mut written: Vec<u8> = (0..rng.below(80)).map(|_| rng.byte()).collect();
        if rng.below(2) == 0 {
            written.push(b'\n');
        }
        read(&written);
    }

    let bases: Vec<&str> = KINDS
        .iter()
        .map(|&(written, _)| written)
        .chain(WITH_SPANS)
        .collect();
    let (mut readable, mut limits, mut operands) = (0, 0, 0);
    for k in 0..LINES {
        let mut written = format!("{}\n", bases[k % bases.len()]).into_bytes();
        for _ in 0..=rng.below(3) {
            let at = rng.below(written.len());
            match rng.below(5) {
                0 => written[at] = rng.byte(),
                1 => written.insert(at, rng.byte()),
                2 if written.len() > 1 => drop(written.remove(at)),
                3 => written.truncate(at.max(1)),
                _ => {
                    // Two fields change places.
                    let mut fields: Vec<&[u8]> = written.split(|&byte| byte == b'\t').collect();
                    let (one, two) = (rng.below(fields.len()), rng.below(fields.len()));
                    fields.swap(one, two);
                    written = fields.join(&b'\t');
                }
            }
        }
        match read(&written) {
            Content::Unreadable(_) => continue,
            Content::Error {
                kind: ErrorKind::ResourceLimit(_),
                ..
            } => limits += 1,
            Content::ErrorAt {
                place: TextPlace::Operand(Some(_)),
                ..
            } => operands += 1,
            _ => {}
        }
        readable += 1;
    }
    // Both ways are taken often enough to say something, and so are the
    // lines with a limit and with a span in another operand.
    assert!((500..LINES - 500).contains(&readable), "{readable}");
    assert!(limits > 20 && operands > 20, "{limits}, {operands}");
    Ok(())
}
