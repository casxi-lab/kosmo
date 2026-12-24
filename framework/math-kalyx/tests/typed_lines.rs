//! Lines with every form that kosmo reads, against kalyx 0.2.0, from a fixed
//! seed. A line that kosmo submits is no syntax error for kalyx: its calls
//! have the arguments that kalyx wants, each of the form that kalyx reads
//! there. The one exception is a call of a name that kosmo does not know,
//! which it leaves to kalyx, and which kalyx reports at that name. The other
//! way round, a line that kosmo holds back is a syntax error for kalyx, so
//! kosmo holds back nothing that kalyx would compute. The lines of that test
//! have no reserved names: kalyx reports one in the place of a variable
//! first, as unsupported. For each head that kosmo knows, a call with an
//! argument more or fewer is held back and a syntax error too.
//!
//! The generator reports its seed and how many values it had drawn when a
//! check fails, which identifies the failing line.

mod support;

use std::collections::BTreeMap;
use std::ops::Range;

use kalyx::syntax::{parse_binding, parse_condition, parse_real_set};
use kalyx::{ErrorKind, FaultKind, Limits, Request, execute, parse};
use kosmo_math_kalyx::{convert, convert_from};
use kosmo_math_model::{Completeness, HoleKind, InvalidKind, Start};
use support::random::SplitMix64;
use support::{Checked, context, line};

/// The seed of the first line; each line has the next one.
const SEED: u64 = 0x6b6f_736d_6f00_0301;

/// The number of lines that kosmo submits.
const SUBMITTED: u64 = 10_000;

/// The number of lines of each other kind.
const OTHERS: u64 = 1_000;

/// The most operands of one line.
const MAX_OPERANDS: usize = 16;

/// The deepest nesting of brackets, calls and unary minus signs, well within
/// the parse depth limit of a line.
const MAX_NESTING: usize = 6;

/// What an argument has to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Value,
    Condition,
    /// A bare name.
    Name,
    Binding,
    /// A set of real numbers, only as a whole line.
    Set,
}
use Form::{Binding, Condition, Name, Set, Value};

/// The version of kalyx against whose grammar the heads of
/// `kosmo-math-model` and the three tables below were checked last.
const CHECKED_VERSION: &str = "0.2.0";

/// The functions and operators of kalyx 0.2.0 that stand in a value, with
/// their arguments.
const VALUE_HEADS: [(&str, &[Form]); 17] = [
    ("sin", &[Value]),
    ("cos", &[Value]),
    ("tan", &[Value]),
    ("asin", &[Value]),
    ("acos", &[Value]),
    ("atan", &[Value]),
    ("exp", &[Value]),
    ("log", &[Value]),
    ("sqrt", &[Value]),
    ("abs", &[Value]),
    ("rootn", &[Value, Value]),
    ("root", &[Value, Value]),
    ("croot", &[Value, Value]),
    ("piecewise", &[Condition, Value, Value]),
    ("derivative", &[Value, Name, Value]),
    ("substitute", &[Value, Binding]),
    ("substitute", &[Value, Binding, Binding]),
];

/// Those that stand in a condition.
const CONDITION_HEADS: [(&str, &[Form]); 15] = [
    ("not", &[Condition]),
    ("and", &[Condition, Condition]),
    ("and", &[Condition, Condition, Condition]),
    ("or", &[Condition, Condition]),
    ("or", &[Condition, Condition, Condition]),
    ("defined", &[Value]),
    ("is_complex", &[Value]),
    ("is_real", &[Value]),
    ("is_integer", &[Value]),
    ("is_positive", &[Value]),
    ("is_negative", &[Value]),
    ("is_nonnegative", &[Value]),
    ("is_nonpositive", &[Value]),
    ("is_zero", &[Value]),
    ("is_nonzero", &[Value]),
];

/// The intervals, which stand in a set.
const INTERVAL_HEADS: [(&str, &[Form]); 8] = [
    ("Icc", &[Value, Value]),
    ("Ico", &[Value, Value]),
    ("Ioc", &[Value, Value]),
    ("Ioo", &[Value, Value]),
    ("Ici", &[Value]),
    ("Iic", &[Value]),
    ("Ioi", &[Value]),
    ("Iio", &[Value]),
];

const COMPARISONS: [&str; 6] = ["==", "!=", "<", "<=", ">", ">="];

/// Names of which kalyx knows no function, some of them only without a
/// bracket after them or in another place.
const UNKNOWN: [&str; 9] = [
    "f",
    "ln",
    "Sin",
    "is_even",
    "pi",
    "undefined",
    "true",
    "reals",
    "field",
];

/// A line as it is typed, and the text that conversion writes for it.
#[derive(Default)]
struct Written {
    line: String,
    text: String,
    /// The bytes of the text with the first name of a call that kosmo does
    /// not know.
    unknown: Option<Range<usize>>,
    /// How often each head and each comparison came up.
    used: BTreeMap<&'static str, u64>,
}

/// Writes random complete lines.
struct Generator<'r> {
    rng: &'r mut SplitMix64,
    written: Written,
    /// The operands still to write; when none are left, every form takes its
    /// shortest writing.
    operands: usize,
    /// Whether numbers may start or end with a point.
    points: bool,
    /// Whether the reserved names come up.
    reserved: bool,
    /// Whether calls of unknown names come up.
    calls_unknown: bool,
    /// Whether the names that one call binds differ, by a number at the end.
    numbered: bool,
}

impl Generator<'_> {
    fn new(rng: &mut SplitMix64) -> Generator<'_> {
        let operands = 1 + rng.below(MAX_OPERANDS);
        Generator {
            rng,
            written: Written::default(),
            operands,
            points: true,
            reserved: true,
            calls_unknown: false,
            numbered: true,
        }
    }

    /// A whole line of `form`.
    fn line(mut self, form: Form) -> Written {
        self.space();
        self.form(form, MAX_NESTING, 0);
        self.space();
        self.written
    }

    fn both(&mut self, s: &str) {
        self.written.line.push_str(s);
        self.written.text.push_str(s);
    }

    /// Writes one of `texts`.
    fn one_of(&mut self, texts: &[&'static str]) -> &'static str {
        let text = texts[self.rng.below(texts.len())];
        self.both(text);
        text
    }

    /// Mostly nothing, sometimes one or two spaces.
    fn space(&mut self) {
        if self.rng.one_in(6) {
            let spaces = if self.rng.one_in(4) { "  " } else { " " };
            self.both(spaces);
        }
    }

    /// Something of `form`; `index` is its place among the arguments.
    fn form(&mut self, form: Form, nesting: usize, index: usize) {
        match form {
            // No line of these tests has a set inside.
            Value | Set => self.value(nesting),
            Condition => self.condition(nesting),
            Name => self.name(),
            Binding => {
                let mut name = self.rng.pick("abxyz_").to_string();
                if self.numbered {
                    name.push_str(&index.to_string());
                }
                self.both(&name);
                self.space();
                self.both("=");
                self.space();
                self.value(nesting);
            }
        }
    }

    /// A call of `head`, whose name is written already.
    fn arguments(&mut self, forms: &[Form], nesting: usize) {
        self.space();
        self.both("(");
        for (index, &form) in forms.iter().enumerate() {
            if index > 0 {
                self.both(",");
            }
            self.space();
            self.form(form, nesting, index);
            self.space();
        }
        self.both(")");
    }

    fn call(&mut self, heads: &[(&'static str, &[Form])], nesting: usize) {
        let (head, forms) = heads[self.rng.below(heads.len())];
        *self.written.used.entry(head).or_default() += 1;
        self.both(head);
        self.arguments(forms, nesting);
    }

    /// A call of a name that kosmo does not know, with some values.
    fn unknown_call(&mut self, nesting: usize) {
        let start = self.written.text.len();
        self.one_of(&UNKNOWN);
        let name = start..self.written.text.len();
        self.written.unknown.get_or_insert(name);
        let forms = [Value; 3];
        let count = 1 + self.rng.below(forms.len());
        self.arguments(&forms[..count], nesting);
    }

    fn condition(&mut self, nesting: usize) {
        if self.calls_unknown && nesting > 0 && self.rng.one_in(6) {
            self.unknown_call(nesting - 1);
        } else if nesting > 0 && self.operands > 0 && !self.rng.one_in(3) {
            self.call(&CONDITION_HEADS, nesting - 1);
        } else if self.rng.one_in(8) {
            self.one_of(&["true", "false"]);
        } else {
            self.value(nesting);
            self.space();
            let comparison = self.one_of(&COMPARISONS);
            *self.written.used.entry(comparison).or_default() += 1;
            self.space();
            self.value(nesting);
        }
    }

    /// Operands joined by the binary operators, some of them after a unary
    /// minus.
    fn value(&mut self, nesting: usize) {
        self.operand(nesting);
        while self.operands > 0 && self.rng.one_in(2) {
            self.space();
            let operator = self.rng.pick("+-*/^");
            self.both(&operator.to_string());
            self.space();
            // kalyx computes few powers with any other exponent.
            if operator == '^' && !self.rng.one_in(4) {
                let exponent = self.rng.pick("0123");
                self.both(&exponent.to_string());
            } else {
                self.operand(nesting);
            }
        }
    }

    fn operand(&mut self, nesting: usize) {
        self.operands = self.operands.saturating_sub(1);
        let nested = nesting > 0 && self.operands > 0;
        if nested && self.rng.one_in(6) {
            self.both("-");
            self.space();
            self.operand(nesting - 1);
        } else if nested && self.rng.one_in(6) {
            self.both("(");
            self.space();
            self.value(nesting - 1);
            self.space();
            self.both(")");
        } else if nested && self.rng.one_in(3) {
            self.call(&VALUE_HEADS, nesting - 1);
        } else if nested && self.calls_unknown && self.rng.one_in(6) {
            self.unknown_call(nesting - 1);
        } else if self.reserved && self.rng.one_in(12) {
            self.one_of(&["pi", "i", "undefined"]);
        } else if self.rng.one_in(2) {
            self.number();
        } else {
            self.name();
        }
    }

    fn digits(&mut self) -> String {
        let count = 1 + self.rng.below(2);
        (0..count).map(|_| self.rng.pick("0123456789")).collect()
    }

    fn number(&mut self) {
        let digits = self.digits();
        match self.rng.below(if self.points { 5 } else { 3 }) {
            0 | 1 => self.both(&digits),
            2 => {
                let fraction = self.digits();
                self.both(&format!("{digits}.{fraction}"));
            }
            3 => {
                self.written.line.push_str(&format!(".{digits}"));
                self.written.text.push_str(&format!("0.{digits}"));
            }
            _ => {
                self.written.line.push_str(&format!("{digits}."));
                self.written.text.push_str(&digits);
            }
        }
    }

    /// A bare name that is not reserved, sometimes that of a function.
    fn name(&mut self) {
        self.one_of(&["x", "y", "x_1", "_a", "Pi", "e", "sin", "and", "root"]);
    }
}

/// How kalyx's reading of `text` as `form` ends.
fn reading(text: &str, form: Form) -> Result<(), (ErrorKind, Option<Range<usize>>)> {
    let mut context = context(Limits::new());
    let read = match form {
        // kalyx reads a bare name as a value.
        Value | Name => parse(text, &mut context).map(drop),
        Condition => parse_condition(text, &mut context).map(drop),
        Binding => parse_binding(text, &mut context).map(drop),
        Set => parse_real_set(text, &mut context).map(drop),
    };
    read.map_err(|error| {
        let span = error.span().map(|span| span.start()..span.end());
        (error.kind(), span)
    })
}

const SYNTAX: ErrorKind = ErrorKind::Fault(FaultKind::Syntax);

/// The start symbol of a line that is a `form`.
fn start(form: Form) -> Start {
    match form {
        Condition => Start::Condition,
        Binding => Start::Binding,
        Set => Start::RealSet,
        Value | Name => Start::Input,
    }
}

/// The state of `line` as `form`.
fn state(typed: &str, form: Form) -> Checked<Completeness> {
    let snapshot = line(typed)?.snapshot();
    Ok(kosmo_math_model::parse(&snapshot.content(), start(form)).completeness())
}

#[test]
fn the_heads_were_checked_against_the_locked_kalyx() -> Checked {
    // kalyx does not list its functions, so a new one would go unnoticed.
    let locked = include_str!("../../Cargo.lock")
        .split("[[package]]")
        .find(|package| package.contains("\nname = \"kalyx\"\n"))
        .ok_or("no kalyx is locked")?;
    let version = format!("\nversion = \"{CHECKED_VERSION}\"\n");
    assert!(
        locked.contains(&version),
        "check the heads in kosmo-math-model against the grammar of{locked}"
    );
    Ok(())
}

/// A call of `head` with an argument of each of `forms`, which has a comma
/// only between two of them.
fn call(head: &str, forms: &[Form]) -> String {
    let argument = |(index, form): (usize, &Form)| match form {
        Condition => "1 > 0".to_string(),
        Name => "x".to_string(),
        Binding => format!("x_{index} = 1"),
        Value | Set => "1".to_string(),
    };
    let arguments: Vec<String> = forms.iter().enumerate().map(argument).collect();
    format!("{head}({})", arguments.join(", "))
}

/// Checks that `typed` has the state `expected` and is a syntax error for
/// kalyx exactly when kosmo holds it back.
fn judged_alike(typed: &str, form: Form, expected: &str) -> Checked {
    let state = state(typed, form)?;
    let read = match &state {
        Completeness::Complete => "complete".to_string(),
        Completeness::Incomplete(holes) => {
            let holes: Vec<String> = holes
                .iter()
                .map(|hole| format!("{:?}@{}", hole.kind, hole.position.index))
                .collect();
            holes.join(" ")
        }
        Completeness::Invalid(part) => format!("{:?}@{}", part.kind, part.fragment.start()),
    };
    assert_eq!(read, expected, "{typed:?} as {form:?}");
    let kind = reading(typed, form).err().map(|(kind, _)| kind);
    let held_back = state != Completeness::Complete;
    assert_eq!(kind == Some(SYNTAX), held_back, "{typed:?} as {form:?}");
    Ok(())
}

/// A name that kosmo does not know is complete with any number of values, so
/// only a wrong number of arguments shows that it knows a head.
#[test]
fn each_head_takes_the_arguments_that_kalyx_takes() -> Checked {
    for (heads, form) in [
        (&VALUE_HEADS[..], Value),
        (&CONDITION_HEADS[..], Condition),
        (&INTERVAL_HEADS[..], Set),
    ] {
        for &(head, forms) in heads {
            let counts: Vec<usize> = heads
                .iter()
                .filter(|(other, _)| *other == head)
                .map(|(_, forms)| forms.len())
                .collect();
            judged_alike(&call(head, forms), form, "complete")?;

            // The last argument of a head with two rows repeats.
            let mut more = forms.to_vec();
            more.extend(forms.last());
            let typed = call(head, &more);
            let last = typed.rfind(',').ok_or("a comma")?;
            let expected = if counts.len() > 1 {
                "complete".to_string()
            } else {
                format!("{:?}@{last}", InvalidKind::SurplusComma)
            };
            judged_alike(&typed, form, &expected)?;

            if counts.iter().min() == Some(&forms.len()) {
                let typed = call(head, &forms[..forms.len() - 1]);
                let missing = if forms.len() == 1 {
                    HoleKind::MissingOperand
                } else {
                    HoleKind::MissingArgument
                };
                judged_alike(&typed, form, &format!("{missing:?}@{}", typed.len() - 1))?;
            }
        }
    }
    Ok(())
}

#[test]
fn a_head_stands_only_where_kalyx_takes_it() -> Checked {
    for (head, forms) in CONDITION_HEADS {
        let expected = format!("{:?}@0", InvalidKind::MisplacedCondition);
        judged_alike(&call(head, forms), Value, &expected)?;
    }
    for (head, forms) in VALUE_HEADS {
        let typed = call(head, forms);
        let expected = format!("{:?}@{}", HoleKind::MissingRelation, typed.len());
        judged_alike(&typed, Condition, &expected)?;
    }
    Ok(())
}

#[test]
fn no_submitted_line_is_a_syntax_error() -> Checked {
    let mut used: BTreeMap<&str, u64> = BTreeMap::new();
    let mut outcomes: BTreeMap<String, u64> = BTreeMap::new();
    for n in 0..SUBMITTED {
        let mut rng = SplitMix64::new(SEED + n);
        let written = Generator::new(&mut rng).line(Value);
        let typed = &written.line;
        let snapshot = line(typed)?.snapshot();
        assert_eq!(snapshot.completeness(), Completeness::Complete, "{typed:?}");
        let text = convert(&snapshot)?;
        assert_eq!(text, written.text, "{typed:?}");
        let kind = reading(&text, Value).err().map(|(kind, _)| kind);
        assert_ne!(kind, Some(SYNTAX), "{text:?}");
        let outcome = kind.map_or("term".to_string(), |kind| format!("{kind:?}"));
        *outcomes.entry(outcome).or_default() += 1;
        for (name, count) in written.used {
            *used.entry(name).or_default() += count;
        }
    }
    // Every head and every comparison came up, and many lines have a value.
    let heads = VALUE_HEADS.iter().chain(&CONDITION_HEADS);
    for name in heads.map(|(name, _)| name).chain(&COMPARISONS) {
        assert!(used.get(name).is_some_and(|&n| n >= 10), "{name}: {used:?}");
    }
    assert!(
        outcomes.get("term").is_some_and(|&n| n > SUBMITTED / 4),
        "{outcomes:?}"
    );
    Ok(())
}

#[test]
fn conditions_and_bindings_are_no_syntax_errors_from_their_start_symbols() -> Checked {
    for form in [Condition, Binding] {
        for n in 0..OTHERS {
            let mut rng = SplitMix64::new(SEED + n);
            let written = Generator::new(&mut rng).line(form);
            let (typed, text) = (&written.line, &written.text);
            assert_eq!(state(typed, form)?, Completeness::Complete, "{typed:?}");
            let converted = convert_from(&line(typed)?.snapshot(), start(form))?;
            assert_eq!(converted, *text, "{typed:?}");
            let kind = reading(text, form).err().map(|(kind, _)| kind);
            assert_ne!(kind, Some(SYNTAX), "{text:?}");
        }
    }
    Ok(())
}

#[test]
fn a_submitted_binding_is_one_for_a_substitution_too() -> Checked {
    // kalyx does not read this operand as it reads the bindings of a call.
    for n in 0..OTHERS {
        let mut rng = SplitMix64::new(SEED + n);
        let text = Generator::new(&mut rng).line(Binding).text;
        let request = Request::new("subs", "", "1").with_operand("binding", &text);
        let outcome = execute(&request, &mut context(Limits::new()));
        let kind = outcome.into_result().err().map(|error| error.kind());
        assert_ne!(kind, Some(SYNTAX), "{text:?}");
        let invalid = ErrorKind::Fault(FaultKind::InvalidBinding);
        assert_ne!(kind, Some(invalid), "{text:?}");
    }
    Ok(())
}

#[test]
fn a_call_of_an_unknown_name_is_a_syntax_error_at_the_name() -> Checked {
    let mut found = 0;
    for n in 0..OTHERS * 5 {
        let mut rng = SplitMix64::new(SEED + n);
        let mut generator = Generator::new(&mut rng);
        generator.calls_unknown = true;
        let written = generator.line(Value);
        let Some(name) = written.unknown else {
            continue;
        };
        found += 1;
        let snapshot = line(&written.line)?.snapshot();
        let text = convert(&snapshot)?;
        assert_eq!(reading(&text, Value), Err((SYNTAX, Some(name))), "{text:?}");
    }
    assert!(found >= OTHERS, "{found}");
    Ok(())
}

/// Whether `line` has a number that starts or ends with a point, which
/// kosmo reads and kalyx does not.
fn has_a_bare_point(line: &str) -> bool {
    let digit = |c: Option<&u8>| c.is_some_and(u8::is_ascii_digit);
    let bytes = line.as_bytes();
    let bare = |(at, &c): (usize, &u8)| {
        let before = at.checked_sub(1).and_then(|before| bytes.get(before));
        c == b'.' && !(digit(before) && digit(bytes.get(at + 1)))
    };
    bytes.iter().enumerate().any(bare)
}

/// A complete line of `form` with one or two characters changed. In one of
/// four lines the names that a call binds can also be the same.
fn spoiled(rng: &mut SplitMix64, form: Form) -> String {
    let mut generator = Generator::new(rng);
    (generator.points, generator.reserved) = (false, false);
    generator.numbered = !generator.rng.one_in(4);
    let mut chars: Vec<char> = generator.line(form).line.chars().collect();
    for _ in 0..1 + rng.below(2) {
        let at = rng.below(chars.len() + 1);
        match rng.below(4) {
            0 if at < chars.len() => {
                chars.remove(at);
            }
            1 => chars.truncate(at),
            2 => chars.insert(at, rng.pick("x2")),
            _ => chars.insert(at, rng.pick("+-*/^(),=<>! ")),
        }
    }
    chars.into_iter().collect()
}

/// The other way round holds too: a changed line that is still complete is no
/// syntax error, except at a name that kosmo does not know.
#[test]
fn a_line_that_is_held_back_is_a_syntax_error() -> Checked {
    let mut complete = 0;
    let mut incomplete = 0;
    let mut invalid: BTreeMap<String, u64> = BTreeMap::new();
    for form in [Value, Condition, Binding] {
        for n in 0..OTHERS * 3 {
            let mut rng = SplitMix64::new(SEED + n);
            let typed = spoiled(&mut rng, form);
            if has_a_bare_point(&typed) {
                continue;
            }
            match state(&typed, form)? {
                Completeness::Complete => {
                    complete += 1;
                    if let Err((SYNTAX, span)) = reading(&typed, form) {
                        let name = typed.get(span.ok_or("a syntax error has a range")?);
                        let heads = VALUE_HEADS.iter().chain(&CONDITION_HEADS);
                        let known = heads.map(|(head, _)| *head).any(|head| name == Some(head));
                        let is_name = |name: &str| {
                            name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        };
                        assert!(name.is_some_and(is_name) && !known, "{typed:?} as {form:?}");
                    }
                    continue;
                }
                Completeness::Incomplete(_) => incomplete += 1,
                Completeness::Invalid(part) => {
                    *invalid.entry(format!("{:?}", part.kind)).or_default() += 1;
                }
            }
            let kind = reading(&typed, form).err().map(|(kind, _)| kind);
            assert_eq!(kind, Some(SYNTAX), "{typed:?} as {form:?}");
        }
    }
    assert!(incomplete > OTHERS, "{incomplete}");
    assert!(complete > OTHERS, "{complete}");
    for kind in [
        InvalidKind::SurplusRightBracket,
        InvalidKind::SurplusComma,
        InvalidKind::MisplacedCondition,
        InvalidKind::MisplacedEquals,
        InvalidKind::NotAName,
        InvalidKind::RepeatedName,
        InvalidKind::UnreadableCharacter,
    ] {
        let name = format!("{kind:?}");
        assert!(invalid.contains_key(&name), "{name}: {invalid:?}");
    }
    Ok(())
}

/// Lines whose first fault is the invalid part. For three of them kalyx
/// reports another range.
#[test]
fn an_invalid_part_is_where_kalyx_reports_the_error() -> Checked {
    let same = [
        ("x > 0", Value, 2..3),
        ("(x > 0)", Value, 3..4),
        ("sin(x > 0)", Value, 6..7),
        ("1 + not(x > 0)", Value, 4..7),
        ("piecewise(x > 0, x > 1, 2)", Value, 19..20),
        ("piecewise(0 < x < 1, 2, 3)", Value, 16..17),
        ("true + 1 > 0", Condition, 5..6),
        ("is_real(x) == 1", Condition, 11..13),
        ("1, 2", Value, 1..2),
        ("(x, y)", Value, 2..3),
        ("x = 1", Value, 2..3),
        ("sin(x = 1)", Value, 6..7),
        ("!x", Value, 0..1),
        ("1)", Value, 1..2),
        ("derivative(x, 2, 1)", Value, 14..15),
        ("derivative(x, x+1, 1)", Value, 15..16),
        ("derivative(x, sin(x), 1)", Value, 17..18),
        ("substitute(x, x+1 = 2)", Value, 15..16),
        ("substitute(x, x = 1, x = 2)", Value, 21..22),
    ];
    let same = same.map(|(typed, form, part)| (typed, form, part.clone(), part));
    // The whole call, the first character that does not fit, and the letters
    // after the number too.
    let other = [
        ("sin(x, y)", Value, 5..6, 0..9),
        ("1.2.3", Value, 0..5, 3..4),
        ("derivative(x, 2b, 1)", Value, 14..15, 14..16),
    ];
    for (typed, form, part, reported) in same.into_iter().chain(other) {
        let Completeness::Invalid(invalid) = state(typed, form)? else {
            return Err(format!("{typed:?} is not invalid").into());
        };
        assert_eq!(invalid.fragment.range(), part, "{typed:?}");
        let error = Err((SYNTAX, Some(reported)));
        assert_eq!(reading(typed, form), error, "{typed:?}");
    }
    Ok(())
}
