//! Writing an exact rational number as a decimal, in scientific notation or in
//! engineering notation.
//!
//! kalyx writes an exact number as an integer or a fraction. A [`NumberFormat`]
//! says how a reader wants to see it instead, and [`NumberFormat::write`] gives
//! the [`DecimalNumber`], which is calculated from the integers of the exact text
//! and never from a floating point number. A number that does not fit the digits
//! is rounded, to nearest with ties to even, and
//! [says so](DecimalNumber::is_rounded): whoever shows it writes ≈ before it, as
//! [`DisplayItem::parts_in`](crate::display::DisplayItem::parts_in) does.
//!
//! This is only about what is shown. The exact text stays what is copied, put
//! into the line and calculated with.

use num_bigint::BigUint;

/// How the number that a result is, is shown.
///
/// ```
/// use kosmo_math_model::number_format::{Digits, NumberFormat, NumberNotation};
///
/// let six = Digits::new(6).unwrap_or_default();
/// let decimal = NumberFormat { notation: NumberNotation::Decimal, digits: six };
/// // Three eighths are 0.375, and a third is not quite 0.333333.
/// let written = decimal.write("3/8");
/// assert!(written.is_some_and(|it| it.significand() == "0.375" && !it.is_rounded()));
/// let written = decimal.write("1/3");
/// assert!(written.is_some_and(|it| it.significand() == "0.333333" && it.is_rounded()));
/// // By default a fraction stays a fraction.
/// assert_eq!(NumberFormat::default().write("1/3"), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NumberFormat {
    /// The notation.
    pub notation: NumberNotation,
    /// The most significant digits of a number that is written with a point or a
    /// power of ten.
    pub digits: Digits,
}

impl NumberFormat {
    /// The default: an exact number as its text has it, and 10 digits when another
    /// notation is chosen.
    pub const DEFAULT: NumberFormat = NumberFormat {
        notation: NumberNotation::Fraction,
        digits: Digits::DEFAULT,
    };
}

impl Default for NumberFormat {
    fn default() -> NumberFormat {
        NumberFormat::DEFAULT
    }
}

/// The notation of a number.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NumberNotation {
    /// As the exact text has it: `-12` or `1/3`.
    #[default]
    Fraction,
    /// With a decimal point: `0.375`, or `0.333333` with six digits. The digits
    /// before the point are all written, however many there are: an integer stays
    /// as it is, and any other number is rounded to an integer when they are more
    /// than there may be. A number other than zero whose magnitude rounds to less
    /// than 0.0001 is written in scientific notation instead, because its zeros
    /// would hide its size.
    Decimal,
    /// With one digit before the point and a power of ten: `3.75×10^-1`.
    Scientific,
    /// With one to three digits before the point and a power of ten whose
    /// exponent is a multiple of three: `375×10^-3`.
    Engineering,
}

/// How many significant digits a number has at most, from [`Digits::MIN`] to
/// [`Digits::MAX`], and 10 by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digits(u8);

impl Digits {
    /// The fewest, 3: the digits before the point in engineering notation are
    /// then all digits of the number.
    pub const MIN: Digits = Digits(3);

    /// The most, 30.
    pub const MAX: Digits = Digits(30);

    /// The default, 10.
    pub const DEFAULT: Digits = Digits(10);

    /// `count` digits, or `None` when that is out of the range.
    pub const fn new(count: u8) -> Option<Digits> {
        if count < Digits::MIN.0 || count > Digits::MAX.0 {
            return None;
        }
        Some(Digits(count))
    }

    /// The number of digits.
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for Digits {
    fn default() -> Digits {
        Digits::DEFAULT
    }
}

/// A number written with a decimal point or a power of ten.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DecimalNumber {
    is_rounded: bool,
    is_negative: bool,
    significand: String,
    exponent: i64,
}

impl DecimalNumber {
    /// Whether the number that is written is another one than the exact number.
    pub const fn is_rounded(&self) -> bool {
        self.is_rounded
    }

    /// Whether a minus sign stands before it.
    pub const fn is_negative(&self) -> bool {
        self.is_negative
    }

    /// The digits before the power of ten, with their point if there is one. A
    /// rounded number has all its digits, also zeros at the end, and any other
    /// one has none that say nothing.
    pub fn significand(&self) -> &str {
        &self.significand
    }

    /// The exponent of the power of ten, or `None` when none is written: 10^0
    /// is left out.
    pub const fn exponent(&self) -> Option<i64> {
        match self.exponent {
            0 => None,
            exponent => Some(exponent),
        }
    }

    /// The number in one line of characters, such as `-3.33333*10^(-1)`, as
    /// [`PresentationTree::linear_text`](crate::presentation::PresentationTree::linear_text)
    /// writes it. That it [is rounded](DecimalNumber::is_rounded) is not in it, so
    /// whoever shows it has to say so beside it. It is not for calculating.
    pub fn linear_text(&self) -> String {
        let sign = if self.is_negative { "-" } else { "" };
        let power = match self.exponent {
            0 => String::new(),
            exponent @ 1.. => format!("*10^{exponent}"),
            exponent => format!("*10^({exponent})"),
        };
        format!("{sign}{}{power}", self.significand)
    }
}

impl NumberFormat {
    /// The number that kalyx writes as `text`, an integer or a fraction with an
    /// optional minus sign, in this format.
    ///
    /// `None` when it stays as the text has it: in [`NumberNotation::Fraction`],
    /// an integer in [`NumberNotation::Decimal`], zero, and an integer that this
    /// format writes with the same digits. `None` as well for a text that is no
    /// such number.
    pub fn write(self, text: &str) -> Option<DecimalNumber> {
        if self.notation == NumberNotation::Fraction {
            return None;
        }
        let number = Exact::read(text)?;
        let is_integer = number.denominator.is_none();
        if is_integer && self.notation == NumberNotation::Decimal {
            // All its digits would be written, so nothing has to be calculated.
            return None;
        }
        let rounded = number.rounded(self);
        let (significand, exponent) = rounded.placed(self.notation);
        // Without a power of ten it has three digits at most, so it is exact.
        let is_as_before = is_integer && exponent == 0;
        (!is_as_before).then_some(DecimalNumber {
            is_rounded: rounded.is_inexact,
            is_negative: number.is_negative,
            significand,
            exponent,
        })
    }
}

/// An exact number that is not zero, by the digits of its text.
struct Exact<'t> {
    is_negative: bool,
    numerator: &'t str,
    denominator: Option<&'t str>,
}

/// The digits of a number that is not zero: d.ddd times the power of ten of the
/// exponent.
struct Rounded {
    /// The first digit is not zero, and neither is the last one of a number that
    /// is exact.
    digits: String,
    exponent: i64,
    is_inexact: bool,
}

impl<'t> Exact<'t> {
    /// Reads `-?digits(/digits)?`. A text with needless zeros in front is not
    /// one of kalyx.
    fn read(text: &'t str) -> Option<Exact<'t>> {
        let digits_of = |text: &'t str| {
            let is_number = text.bytes().all(|byte| byte.is_ascii_digit());
            (is_number && !text.is_empty() && !text.starts_with('0')).then_some(text)
        };
        let unsigned = text.strip_prefix('-');
        let (numerator, denominator) = match unsigned.unwrap_or(text).split_once('/') {
            Some((numerator, denominator)) => (numerator, Some(digits_of(denominator)?)),
            None => (unsigned.unwrap_or(text), None),
        };
        Some(Exact {
            is_negative: unsigned.is_some(),
            numerator: digits_of(numerator)?,
            denominator,
        })
    }

    /// The number with the digits that it has at most in `format`, to nearest with
    /// ties to even.
    fn rounded(&self, format: NumberFormat) -> Rounded {
        let denominator = self.denominator.unwrap_or("1");
        let (above, below) = (integer(self.numerator), integer(denominator));
        // With n and d digits, the quotient is less than 10^(n-d+1) and more
        // than 10^(n-d-1).
        let mut exponent = length(self.numerator) - length(denominator);
        let (above_one, below_one) = scaled(&above, &below, -exponent);
        if above_one < below_one {
            exponent -= 1;
        }
        let mut count = i64::from(format.digits.get());
        if format.notation == NumberNotation::Decimal {
            count = count.max(exponent + 1);
        }
        // The digits that are written come before the point of the quotient.
        let (above, below) = scaled(&above, &below, count - 1 - exponent);
        let mut quotient = &above / &below;
        let rest = &above - &quotient * &below;
        let twice = &rest * 2_u32;
        if twice > below || (twice == below && quotient.bit(0)) {
            quotient += 1_u32;
        }
        let mut written = quotient.to_string();
        if length(&written) > count {
            // Every digit was a nine, so now one and only zeros are there.
            written.pop();
            exponent += 1;
        }
        let is_inexact = rest != BigUint::ZERO;
        if !is_inexact {
            written.truncate(written.trim_end_matches('0').len());
        }
        Rounded {
            digits: written,
            exponent,
            is_inexact,
        }
    }
}

impl Rounded {
    /// The digits with their point as `notation` places it, and the exponent of
    /// the power of ten after them.
    fn placed(&self, notation: NumberNotation) -> (String, i64) {
        /// The least exponent of a decimal without a power of ten.
        const LEAST: i64 = -4;
        let exponent = match notation {
            NumberNotation::Decimal if self.exponent >= LEAST => 0,
            NumberNotation::Engineering => self.exponent - self.exponent.rem_euclid(3),
            _ => self.exponent,
        };
        // How many digits stand before the point.
        let before = usize::try_from(self.exponent - exponent + 1);
        // The width of a format string would end at 65,535 characters.
        let text = match before {
            Ok(before) if before > 0 => {
                let (whole, part) = self.digits.split_at(before.min(self.digits.len()));
                let zeros = "0".repeat(before - whole.len());
                let point = if part.is_empty() { "" } else { "." };
                format!("{whole}{zeros}{point}{part}")
            }
            _ => {
                let zeros = usize::try_from(exponent - self.exponent - 1).unwrap_or(0);
                format!("0.{}{}", "0".repeat(zeros), self.digits)
            }
        };
        (text, exponent)
    }
}

/// The integer with the decimal digits `digits`.
fn integer(digits: &str) -> BigUint {
    BigUint::parse_bytes(digits.as_bytes(), 10).unwrap_or_default()
}

/// The fraction of `above` and `below` times 10 to the `power`.
fn scaled(above: &BigUint, below: &BigUint, power: i64) -> (BigUint, BigUint) {
    let ten = |power: u64| {
        let power = u32::try_from(power).unwrap_or(u32::MAX);
        BigUint::from(10_u32).pow(power)
    };
    let factor = ten(power.unsigned_abs());
    if power < 0 {
        (above.clone(), below * factor)
    } else {
        (above * factor, below.clone())
    }
}

/// The number of bytes of `text`, which is at most that of a display text.
fn length(text: &str) -> i64 {
    i64::try_from(text.len()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests;
