//! What is read at each place of a line: the heads of calls that kosmo
//! knows, with the number of their arguments and what each argument is read
//! as.
//!
//! The table follows the grammar of kalyx 0.2.0 and changes with it: a
//! function that kalyx adds needs its row here before kosmo can point out a
//! missing or a surplus argument. `tests/typed_lines.rs` of
//! `kosmo-math-kalyx` holds the version for which the table was checked and
//! fails when another one is locked. A name that is not in the table may
//! still head a call in a value or a condition; only kalyx judges such a
//! name.

/// What a place of a line is read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Value,
    Condition,
    /// A bare name, `=` and a value.
    Binding,
    /// A bare name.
    Name,
    /// A set of real numbers: all of them, a union or an interval.
    Set,
    /// An interval of a union.
    Interval,
    /// A number field.
    Field,
    /// An element of a number field.
    Element,
    /// The place between the brackets of a head without arguments.
    Nothing,
}

/// The arguments of a head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Head {
    /// What the arguments are read as, in their order.
    places: &'static [Place],
    /// The fewest arguments.
    pub(super) least: usize,
    /// Whether the last place repeats without end.
    repeats: bool,
}

impl Head {
    const fn fixed(places: &'static [Place]) -> Head {
        Head {
            places,
            least: places.len(),
            repeats: false,
        }
    }

    const fn repeating(places: &'static [Place], least: usize) -> Head {
        Head {
            places,
            least,
            repeats: true,
        }
    }

    /// What the argument with `index`, counted from 0, is read as. A surplus
    /// argument is read as a value.
    pub(super) fn place(&self, index: usize) -> Place {
        let last = if self.repeats {
            self.places.last()
        } else {
            None
        };
        *self.places.get(index).or(last).unwrap_or(&Place::Value)
    }

    /// Whether the head takes an argument with `index`, counted from 0.
    pub(super) const fn takes(&self, index: usize) -> bool {
        self.repeats || index < self.places.len()
    }
}

/// A head that is not in the table: it takes one value or more.
pub(super) const UNKNOWN: Head = Head::repeating(&[Place::Value], 1);

const ONE: Head = Head::fixed(&[Place::Value]);
const TWO: Head = Head::fixed(&[Place::Value, Place::Value]);
const CONNECTIVE: Head = Head::repeating(&[Place::Condition], 2);

const VALUES: [(&str, Head); 16] = [
    ("sin", ONE),
    ("cos", ONE),
    ("tan", ONE),
    ("asin", ONE),
    ("acos", ONE),
    ("atan", ONE),
    ("exp", ONE),
    ("log", ONE),
    ("sqrt", ONE),
    ("abs", ONE),
    ("rootn", TWO),
    ("root", TWO),
    ("croot", TWO),
    (
        "piecewise",
        Head::fixed(&[Place::Condition, Place::Value, Place::Value]),
    ),
    (
        "derivative",
        Head::fixed(&[Place::Value, Place::Name, Place::Value]),
    ),
    (
        "substitute",
        Head::repeating(&[Place::Value, Place::Binding], 2),
    ),
];

const CONDITIONS: [(&str, Head); 13] = [
    ("not", Head::fixed(&[Place::Condition])),
    ("and", CONNECTIVE),
    ("or", CONNECTIVE),
    ("defined", ONE),
    ("is_complex", ONE),
    ("is_real", ONE),
    ("is_integer", ONE),
    ("is_positive", ONE),
    ("is_negative", ONE),
    ("is_nonnegative", ONE),
    ("is_nonpositive", ONE),
    ("is_zero", ONE),
    ("is_nonzero", ONE),
];

const INTERVALS: [(&str, Head); 8] = [
    ("Icc", TWO),
    ("Ico", TWO),
    ("Ioc", TWO),
    ("Ioo", TWO),
    ("Ici", ONE),
    ("Iic", ONE),
    ("Ioi", ONE),
    ("Iio", ONE),
];

/// The heads of a set beside those of an interval. `reals` takes nothing:
/// its one place holds nothing and need not be there.
const SETS: [(&str, Head); 2] = [
    (
        "reals",
        Head {
            places: &[Place::Nothing],
            least: 0,
            repeats: false,
        },
    ),
    ("union", Head::repeating(&[Place::Interval], 0)),
];

const FIELDS: [(&str, Head); 1] = [("field", TWO)];

const ELEMENTS: [(&str, Head); 1] = [("field_element", Head::fixed(&[Place::Field, Place::Value]))];

/// The function of a value that `name` spells, if the table has it.
pub(crate) fn function(name: &[char]) -> Option<&'static str> {
    let mut names = VALUES.iter().map(|&(known, _)| known);
    names.find(|known| known.chars().eq(name.iter().copied()))
}

/// The head that `name` spells at a place read as `place`, if the table has
/// it.
pub(super) fn head(place: Place, name: &[char]) -> Option<Head> {
    let find = |table: &[(&str, Head)]| {
        table
            .iter()
            .find(|(known, _)| known.chars().eq(name.iter().copied()))
            .map(|&(_, head)| head)
    };
    match place {
        Place::Value => find(&VALUES),
        Place::Condition => find(&CONDITIONS),
        Place::Set => find(&SETS).or_else(|| find(&INTERVALS)),
        Place::Interval => find(&INTERVALS),
        Place::Field => find(&FIELDS),
        Place::Element => find(&ELEMENTS),
        Place::Binding | Place::Name | Place::Nothing => None,
    }
}
