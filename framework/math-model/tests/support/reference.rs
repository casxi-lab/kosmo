//! A second reader of formula lines, to compare the parser with.
//!
//! It was written from the public page on reading a line alone, without the
//! parser at hand, and it shares no code and no design with it: this is a
//! recursive descent with one function for each production of the grammar on
//! that page. It only says what a line is (complete, incomplete with its holes,
//! or invalid with its first invalid part) and builds no tree.
//!
//! Tokens are judged strictly from the left, and each is judged by all rows of
//! the table of invalid parts before the next one is looked at. So the first
//! invalid part that is met is also the one that starts first, and reading stops
//! there. The one part that shows only later is a repeated name, which counts
//! only with its equals sign; `binding` looks ahead for that sign.

use std::ops::Range;

use kosmo_math_model::{HoleKind, InvalidKind, Start};

/// What a line is, read from a start symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    /// The line has the form that the start symbol asks for.
    Complete,
    /// The holes in reading order, each with its index.
    Incomplete(Vec<(HoleKind, usize)>),
    /// The invalid part that starts first.
    Invalid(InvalidKind, Range<usize>),
    /// The start symbol is none of those that the page describes, so there is
    /// no answer. No line that was read has this value.
    UnknownStart,
}

/// Reads a line of ASCII characters from a start symbol.
pub fn read(line: &str, start: Start) -> Reading {
    let mut reader = Reader {
        tokens: tokens(line),
        next: 0,
        holes: Vec::new(),
    };
    match reader.line(start) {
        Err(answer) => answer,
        Ok(()) if reader.holes.is_empty() => Reading::Complete,
        Ok(()) => Reading::Incomplete(reader.holes),
    }
}

// Tokens

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Number,
    /// A run of digits and points that forms no number.
    BadNumber,
    Name(String),
    /// `+`, `-`, `*`, `/` or `^`.
    Operator(char),
    Comparison,
    Equals,
    Comma,
    Left,
    Right,
    Unreadable,
    /// The end of the line, which stands after the last token.
    End,
}

#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    items: Range<usize>,
}

/// Splits a line into its tokens, with an `End` as the last one.
fn tokens(line: &str) -> Vec<Token> {
    let chars: Vec<char> = line.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == ' ' {
            at += 1;
            continue;
        }
        let (kind, length) = first_token(&chars[at..]);
        tokens.push(Token {
            kind,
            items: at..at + length,
        });
        at += length;
    }
    tokens.push(Token {
        kind: Kind::End,
        items: at..at,
    });
    tokens
}

/// The longest token at the start of `rest`, which is not empty and does not
/// start with a space, and its length.
fn first_token(rest: &[char]) -> (Kind, usize) {
    let run = |belongs: fn(char) -> bool| rest.iter().take_while(|&&c| belongs(c)).count();
    let equals_follows = rest.get(1) == Some(&'=');
    match rest[0] {
        '0'..='9' | '.' => {
            let length = run(|c| c.is_ascii_digit() || c == '.');
            let points = rest[..length].iter().filter(|&&c| c == '.').count();
            let forms_number = points <= 1 && length > points;
            let kind = if forms_number {
                Kind::Number
            } else {
                Kind::BadNumber
            };
            (kind, length)
        }
        c if c.is_ascii_alphabetic() || c == '_' => {
            let length = run(|c| c.is_ascii_alphanumeric() || c == '_');
            (Kind::Name(rest[..length].iter().collect()), length)
        }
        c @ ('+' | '-' | '*' | '/' | '^') => (Kind::Operator(c), 1),
        '=' | '!' | '<' | '>' if equals_follows => (Kind::Comparison, 2),
        '<' | '>' => (Kind::Comparison, 1),
        '=' => (Kind::Equals, 1),
        ',' => (Kind::Comma, 1),
        '(' => (Kind::Left, 1),
        ')' => (Kind::Right, 1),
        _ => (Kind::Unreadable, 1),
    }
}

// Heads

/// What an argument is read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Value,
    Condition,
    BareName,
    Binding,
    /// A call of an interval, as in a union.
    Interval,
    /// A call of `field`, as in an element of a field.
    Field,
}

/// The arguments that a head takes.
#[derive(Clone, Copy, Debug)]
struct Arguments {
    /// Those that it needs.
    needed: &'static [Form],
    /// The form of any number of further ones, if it takes more.
    further: Option<Form>,
}

impl Arguments {
    /// The form of the argument with this index, or `None` after the last one.
    fn form(&self, index: usize) -> Option<Form> {
        self.needed.get(index).copied().or(self.further)
    }
}

/// These arguments and no more.
fn exactly(needed: &'static [Form]) -> Arguments {
    Arguments {
        needed,
        further: None,
    }
}

/// These arguments and any number of further ones.
fn at_least(needed: &'static [Form], further: Form) -> Arguments {
    Arguments {
        needed,
        further: Some(further),
    }
}

/// The heads of the table that give a value.
fn value_head(name: &str) -> Option<Arguments> {
    use Form::{BareName, Binding, Condition, Value};
    Some(match name {
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "exp" | "log" | "sqrt" | "abs" => {
            exactly(&[Value])
        }
        "rootn" | "root" | "croot" => exactly(&[Value, Value]),
        "piecewise" => exactly(&[Condition, Value, Value]),
        "derivative" => exactly(&[Value, BareName, Value]),
        "substitute" => at_least(&[Value, Binding], Binding),
        _ => return None,
    })
}

/// The condition heads of the table.
fn condition_head(name: &str) -> Option<Arguments> {
    use Form::{Condition, Value};
    Some(match name {
        "not" => exactly(&[Condition]),
        "and" | "or" => at_least(&[Condition, Condition], Condition),
        "defined" | "is_complex" | "is_real" | "is_integer" | "is_positive" | "is_negative"
        | "is_nonnegative" | "is_nonpositive" | "is_zero" | "is_nonzero" => exactly(&[Value]),
        _ => return None,
    })
}

/// The heads of `Start::RealSet`.
fn set_head(name: &str) -> Option<Arguments> {
    match name {
        "reals" => Some(exactly(&[])),
        "union" => Some(at_least(&[], Form::Interval)),
        _ => interval_head(name),
    }
}

fn interval_head(name: &str) -> Option<Arguments> {
    match name {
        "Icc" | "Ico" | "Ioc" | "Ioo" => Some(exactly(&[Form::Value, Form::Value])),
        "Ici" | "Iic" | "Ioi" | "Iio" => Some(exactly(&[Form::Value])),
        _ => None,
    }
}

/// The head of `Start::NumberField`.
fn field_head(name: &str) -> Option<Arguments> {
    (name == "field").then(|| exactly(&[Form::Value, Form::Value]))
}

/// The head of `Start::FieldElement`.
fn element_head(name: &str) -> Option<Arguments> {
    (name == "field_element").then(|| exactly(&[Form::Field, Form::Value]))
}

// Reading

/// An invalid part and its items.
struct Invalid(InvalidKind, Range<usize>);

impl From<Invalid> for Reading {
    fn from(Invalid(kind, items): Invalid) -> Self {
        Reading::Invalid(kind, items)
    }
}

/// Where a token stands that cannot go on from what was read before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// After a value, or after an argument that is empty.
    AfterValue,
    /// After `true`, `false` or the call of a condition head.
    AfterFinishedCondition,
    /// Where a bare name must stand, or after that name.
    AtName,
    /// In a set, a field or an element of one, outside their values.
    InSet,
}

/// What a value turned out to be, which decides whether it can be a whole
/// condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// Nothing but one call of a name that is not in the table.
    UnlistedCall,
    Other,
}

struct Reader {
    tokens: Vec<Token>,
    /// The index of the token to read next.
    next: usize,
    holes: Vec<(HoleKind, usize)>,
}

impl Reader {
    fn peek(&self) -> &Kind {
        &self.tokens[self.next].kind
    }

    fn at_operator(&self, signs: &[char]) -> bool {
        matches!(self.peek(), Kind::Operator(sign) if signs.contains(sign))
    }

    /// The name that comes next, if it is the head of a call.
    fn peek_head(&self) -> Option<&str> {
        match self.peek() {
            Kind::Name(name) if self.tokens[self.next + 1].kind == Kind::Left => Some(name),
            _ => None,
        }
    }

    /// Whether an argument or the line ends here.
    fn at_boundary(&self) -> bool {
        matches!(self.peek(), Kind::Comma | Kind::Right | Kind::End)
    }

    /// Notes a hole at the start of the next token, or at the end of the line.
    fn hole(&mut self, kind: HoleKind) {
        self.holes.push((kind, self.tokens[self.next].items.start));
    }

    /// The next token as an invalid part. The arms are the rows of the table of
    /// invalid parts in their order, since the first row that fits counts.
    ///
    /// The callers take every bracket and comma that has a place, so one that
    /// comes here is surplus. They also read on after a value until a token
    /// comes that no value goes on with, so the last arm is only for sets.
    /// Should another token come to it, the answer is one that the page never
    /// gives for a value, and the comparison shows it.
    fn misfit(&self, place: Place) -> Invalid {
        let token = &self.tokens[self.next];
        let kind = match (&token.kind, place) {
            // No other row fits an unreadable character.
            (Kind::Unreadable, _) => InvalidKind::UnreadableCharacter,
            (Kind::BadNumber, _) => InvalidKind::MalformedNumber,
            (Kind::Right, _) => InvalidKind::SurplusRightBracket,
            (Kind::Comma, _) => InvalidKind::SurplusComma,
            (Kind::Comparison, _) | (_, Place::AfterFinishedCondition) => {
                InvalidKind::MisplacedCondition
            }
            (Kind::Equals, _) => InvalidKind::MisplacedEquals,
            (_, Place::AtName) => InvalidKind::NotAName,
            (_, Place::InSet | Place::AfterValue) => InvalidKind::UnexpectedToken,
        };
        Invalid(kind, token.items.clone())
    }

    /// The whole line. The error is the answer when reading stops early.
    fn line(&mut self, start: Start) -> Result<(), Reading> {
        let place = match start {
            Start::Input
            | Start::Condition
            | Start::Binding
            | Start::RealSet
            | Start::NumberField
            | Start::FieldElement
                if *self.peek() == Kind::End =>
            {
                self.hole(HoleKind::EmptyLine);
                return Ok(());
            }
            Start::Input => {
                self.value()?;
                Place::AfterValue
            }
            Start::Condition => self.condition()?,
            Start::Binding => self.binding(&mut Vec::new())?,
            Start::RealSet => self.call_in_set(set_head)?,
            Start::NumberField => self.call_in_set(field_head)?,
            Start::FieldElement => self.call_in_set(element_head)?,
            _ => return Err(Reading::UnknownStart),
        };
        match self.peek() {
            Kind::End => Ok(()),
            _ => Err(self.misfit(place).into()),
        }
    }

    /// `value = term , { ( "+" | "-" ) , term } ;`
    fn value(&mut self) -> Result<Shape, Invalid> {
        let mut shape = self.term()?;
        while self.at_operator(&['+', '-']) {
            self.next += 1;
            self.term()?;
            shape = Shape::Other;
        }
        Ok(shape)
    }

    /// `term = unary , { ( "*" | "/" ) , unary } ;`, where the sign can be
    /// missing between two operands.
    fn term(&mut self) -> Result<Shape, Invalid> {
        let mut shape = self.unary()?;
        loop {
            if self.at_operator(&['*', '/']) {
                self.next += 1;
            } else if self.at_primary() {
                self.hole(HoleKind::MissingOperator);
            } else {
                return Ok(shape);
            }
            self.unary()?;
            shape = Shape::Other;
        }
    }

    /// `unary = "-" , unary | power ;`
    fn unary(&mut self) -> Result<Shape, Invalid> {
        if self.at_operator(&['-']) {
            self.next += 1;
            self.unary()?;
            Ok(Shape::Other)
        } else {
            self.power()
        }
    }

    /// `power = primary , [ "^" , unary ] ;`
    fn power(&mut self) -> Result<Shape, Invalid> {
        let shape = self.primary()?;
        if self.at_operator(&['^']) {
            self.next += 1;
            self.unary()?;
            Ok(Shape::Other)
        } else {
            Ok(shape)
        }
    }

    /// Whether the next token starts a primary, readable or not as a number.
    fn at_primary(&self) -> bool {
        matches!(
            self.peek(),
            Kind::Number | Kind::BadNumber | Kind::Name(_) | Kind::Left
        )
    }

    /// `primary = number | bare name | "(" , value , ")"
    /// | call of a head that is no condition head ;`, or a hole when none of them
    /// comes next.
    fn primary(&mut self) -> Result<Shape, Invalid> {
        if let Some(head) = self.peek_head() {
            if condition_head(head).is_some() {
                let name = self.tokens[self.next].items.clone();
                return Err(Invalid(InvalidKind::MisplacedCondition, name));
            }
            return match value_head(head) {
                Some(arguments) => {
                    self.call(arguments)?;
                    Ok(Shape::Other)
                }
                None => {
                    self.call(at_least(&[Form::Value], Form::Value))?;
                    Ok(Shape::UnlistedCall)
                }
            };
        }
        match self.peek() {
            Kind::Number | Kind::Name(_) => self.next += 1,
            Kind::Left => {
                self.next += 1;
                self.value()?;
                self.right_bracket(Place::AfterValue)?;
            }
            Kind::BadNumber | Kind::Unreadable => return Err(self.misfit(Place::AfterValue)),
            _ => self.hole(HoleKind::MissingOperand),
        }
        Ok(Shape::Other)
    }

    /// The right bracket of a bracket that is open, or a hole at the end of the
    /// line.
    fn right_bracket(&mut self, place: Place) -> Result<(), Invalid> {
        match self.peek() {
            Kind::Right => self.next += 1,
            Kind::End => self.hole(HoleKind::MissingRightBracket),
            _ => return Err(self.misfit(place)),
        }
        Ok(())
    }

    /// `condition = value , comparison , value | "true" | "false"
    /// | call of a condition head | call of a name that is not in the table ;`
    fn condition(&mut self) -> Result<Place, Invalid> {
        if let Some(head) = self.peek_head() {
            if let Some(arguments) = condition_head(head) {
                self.call(arguments)?;
                return Ok(Place::AfterFinishedCondition);
            }
        } else if matches!(self.peek(), Kind::Name(name) if name == "true" || name == "false") {
            self.next += 1;
            return Ok(Place::AfterFinishedCondition);
        }

        let shape = self.value()?;
        if *self.peek() == Kind::Comparison {
            self.next += 1;
            self.value()?;
        } else if shape != Shape::UnlistedCall {
            self.hole(HoleKind::MissingRelation);
        }
        Ok(Place::AfterValue)
    }

    /// `binding = bare name , "=" , value ;`
    ///
    /// `names` has the names of the earlier bindings of the same call that have
    /// their equals sign, and gets that of this one if it has its own.
    fn binding(&mut self, names: &mut Vec<String>) -> Result<Place, Invalid> {
        match self.peek().clone() {
            Kind::Equals => self.hole(HoleKind::MissingOperand),
            Kind::Name(name) => {
                if self.equals_follows_name() {
                    if names.contains(&name) {
                        let items = self.tokens[self.next].items.clone();
                        return Err(Invalid(InvalidKind::RepeatedName, items));
                    }
                    names.push(name);
                }
                self.next += 1;
            }
            _ => return Err(self.misfit(Place::AtName)),
        }

        if *self.peek() == Kind::Equals {
            self.next += 1;
            self.value()?;
            Ok(Place::AfterValue)
        } else if self.at_boundary() {
            self.hole(HoleKind::MissingRelation);
            Ok(Place::AtName)
        } else {
            Err(self.misfit(Place::AtName))
        }
    }

    /// Whether the name that comes next has its equals sign. Unreadable
    /// characters between the two are read like spaces.
    fn equals_follows_name(&self) -> bool {
        self.tokens[self.next + 1..]
            .iter()
            .find(|token| token.kind != Kind::Unreadable)
            .is_some_and(|token| token.kind == Kind::Equals)
    }

    /// A bare name as an argument.
    fn bare_name(&mut self) -> Result<Place, Invalid> {
        if !matches!(self.peek(), Kind::Name(_)) {
            return Err(self.misfit(Place::AtName));
        }
        self.next += 1;
        Ok(Place::AtName)
    }

    /// The call that a set, a field or an element of one is: `head` gives the
    /// arguments of the heads that can stand here.
    fn call_in_set(&mut self, head: fn(&str) -> Option<Arguments>) -> Result<Place, Invalid> {
        match self.peek_head().and_then(head) {
            Some(arguments) => {
                self.call(arguments)?;
                Ok(Place::InSet)
            }
            None => Err(self.misfit(Place::InSet)),
        }
    }

    /// `call = head , "(" , [ argument , { "," , argument } ] , ")" ;`
    fn call(&mut self, arguments: Arguments) -> Result<(), Invalid> {
        self.next += 2; // the head and its left bracket

        // Only `reals()` and `union()` need no argument.
        if arguments.needed.is_empty() && matches!(self.peek(), Kind::Right | Kind::End) {
            return self.right_bracket(Place::InSet);
        }

        let mut names = Vec::new();
        let mut count = 0;
        let place = loop {
            let Some(form) = arguments.form(count) else {
                // Only `reals` comes here, which takes no argument at all.
                return Err(self.misfit(Place::InSet));
            };
            let place = self.argument(form, &mut names)?;
            count += 1;
            if *self.peek() == Kind::Comma && arguments.form(count).is_some() {
                self.next += 1;
            } else {
                break place;
            }
        };

        if matches!(self.peek(), Kind::Right | Kind::End) {
            for _ in count..arguments.needed.len() {
                self.hole(HoleKind::MissingArgument);
            }
        }
        self.right_bracket(place)
    }

    /// One argument, which is a missing operand when nothing is there.
    fn argument(&mut self, form: Form, names: &mut Vec<String>) -> Result<Place, Invalid> {
        if self.at_boundary() {
            self.hole(HoleKind::MissingOperand);
            return Ok(Place::AfterValue);
        }
        match form {
            Form::Value => {
                self.value()?;
                Ok(Place::AfterValue)
            }
            Form::Condition => self.condition(),
            Form::BareName => self.bare_name(),
            Form::Binding => self.binding(names),
            Form::Interval => self.call_in_set(interval_head),
            Form::Field => self.call_in_set(field_head),
        }
    }
}
