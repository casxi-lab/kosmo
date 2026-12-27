//! Numbers in another notation, compared with a long division that is written
//! here digit by digit, as on paper. It shares no code with the library and
//! uses no big integers.

use kosmo_math_model::display::{Content, DisplayItem};
use kosmo_math_model::number_format::{DecimalNumber, Digits, NumberFormat, NumberNotation};
use kosmo_math_model::version::Versions;

/// What a number is written as, and whether it is rounded.
type Written = (String, bool);

/// The digits that a long division writes: the first one, which is not zero,
/// stands for units of the power of ten of the exponent.
struct Divided {
    digits: Vec<u8>,
    exponent: i32,
    /// Whether something is left after the last digit.
    is_inexact: bool,
}

/// Divides the integer of the digits `above`, times 10 to the `power`, by
/// `below`, and goes on until `count` digits are written, or as many as there are
/// before the point when `whole` is set, and the digits of `above` are used up.
fn divide(above: &str, power: i32, below: u64, count: usize, whole: bool) -> Divided {
    let mut above = above.bytes().map(|digit| u64::from(digit - b'0'));
    let mut place = above.len() as i32 + power;
    let mut left = 0_u64;
    let mut digits: Vec<u8> = Vec::new();
    let mut exponent = 0;
    // One digit more than are kept says where to round to.
    let is_done = |digits: &[u8], place: i32| {
        digits.len() > count && (!whole || place < 0) && !digits.is_empty()
    };
    loop {
        let next = above.next();
        if next.is_none() && (is_done(&digits, place) || (left == 0 && !digits.is_empty())) {
            break;
        }
        left = left * 10 + next.unwrap_or(0);
        place -= 1;
        let digit = (left / below) as u8;
        left %= below;
        if digits.is_empty() {
            if digit == 0 {
                continue;
            }
            exponent = place;
        }
        digits.push(digit);
    }
    Divided {
        digits,
        exponent,
        is_inexact: left > 0,
    }
}

impl Divided {
    /// Keeps `count` digits, all of them if there are fewer. A five with nothing
    /// after it goes to the even digit.
    fn round(&mut self, count: usize) {
        if self.digits.len() <= count {
            assert!(!self.is_inexact, "too few digits to round");
            while self.digits.last() == Some(&0) {
                self.digits.pop();
            }
            return;
        }
        let dropped = self.digits.split_off(count);
        let is_more = self.is_inexact || dropped[1..].iter().any(|digit| *digit > 0);
        let is_odd = self.digits[count - 1] % 2 == 1;
        self.is_inexact = is_more || dropped[0] > 0;
        if !self.is_inexact {
            while self.digits.last() == Some(&0) {
                self.digits.pop();
            }
            return;
        }
        if dropped[0] > 5 || (dropped[0] == 5 && (is_more || is_odd)) {
            for digit in self.digits.iter_mut().rev() {
                *digit = (*digit + 1) % 10;
                if *digit > 0 {
                    return;
                }
            }
            // Only nines were kept.
            self.digits[0] = 1;
            self.exponent += 1;
        }
    }

    /// The digits with the point after those down to the power of ten `unit`.
    fn with_point(&self, unit: i32) -> String {
        let last = self.exponent - self.digits.len() as i32 + 1;
        let digit_at = |place: i32| {
            let index = usize::try_from(self.exponent - place).ok();
            let digit = index.and_then(|index| self.digits.get(index));
            char::from(b'0' + digit.copied().unwrap_or(0))
        };
        let mut text: String = (unit..=self.exponent.max(unit))
            .rev()
            .map(digit_at)
            .collect();
        if last < unit {
            text.push('.');
            text.extend((last..unit).rev().map(digit_at));
        }
        text
    }
}

/// The largest multiple of three that is not more than `exponent`.
fn third_below(exponent: i32) -> i32 {
    let mut unit = 0;
    while unit > exponent {
        unit -= 3;
    }
    while unit + 3 <= exponent {
        unit += 3;
    }
    unit
}

/// The number `above` times 10 to the `power` by `below` in `notation`.
fn by_hand(above: &str, power: i32, below: u64, notation: NumberNotation, count: usize) -> Written {
    let whole = notation == NumberNotation::Decimal;
    let mut number = divide(above, power, below, count, whole);
    let before = usize::try_from(number.exponent + 1).unwrap_or(0);
    number.round(if whole { count.max(before) } else { count });
    let exponent = match notation {
        NumberNotation::Decimal if number.exponent >= -4 => 0,
        NumberNotation::Engineering => third_below(number.exponent),
        _ => number.exponent,
    };
    let digits = number.with_point(exponent);
    let text = match exponent {
        0 => digits,
        1.. => format!("{digits}*10^{exponent}"),
        _ => format!("{digits}*10^({exponent})"),
    };
    let sign = if number.is_inexact { "~ " } else { "" };
    (format!("{sign}{text}"), number.is_inexact)
}

/// What the library writes for the value `text`, as a line of characters.
fn written(text: &str, notation: NumberNotation, count: u8) -> Written {
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Value(text.to_string()),
    };
    let digits = Digits::new(count).unwrap_or_default();
    let parts = item.parts_in(NumberFormat { notation, digits });
    let parts = parts.unwrap_or_default();
    assert_eq!(parts[0].block().text(), text);
    let shown = parts[0].tree().linear_text();
    if let Some(number) = parts[0].number() {
        let without_sign = shown.strip_prefix("~ ").unwrap_or(&shown);
        assert_eq!(number.linear_text(), without_sign);
    }
    let is_rounded = parts[0].number().is_some_and(DecimalNumber::is_rounded);
    (shown, is_rounded)
}

/// The notations that can round.
const DECIMAL: [NumberNotation; 3] = [
    NumberNotation::Decimal,
    NumberNotation::Scientific,
    NumberNotation::Engineering,
];

const fn common_divisor(one: u64, other: u64) -> u64 {
    if other == 0 {
        one
    } else {
        common_divisor(other, one % other)
    }
}

/// The fractions in lowest terms that are more than 0 and at most 1, with
/// denominators up to `most`.
fn fractions(most: u64) -> impl Iterator<Item = (u64, u64)> {
    let all = (1..=most).flat_map(|below| (1..=below).map(move |above| (above, below)));
    all.filter(|&(above, below)| common_divisor(above, below) == 1)
}

fn exact(above: impl std::fmt::Display, below: u64) -> String {
    if below == 1 {
        above.to_string()
    } else {
        format!("{above}/{below}")
    }
}

/// Every fraction up to 1 with a denominator up to 200, with `count` digits, of
/// which `ending` fit in them.
fn agree_with_the_long_division(count: u8, ending: usize) {
    let (mut numbers, mut rounded) = (0, 0);
    for (above, below) in fractions(200) {
        let text = exact(above, below);
        assert_eq!(
            written(&text, NumberNotation::Fraction, count),
            (text.clone(), false)
        );
        for notation in DECIMAL {
            let expected = by_hand(&above.to_string(), 0, below, notation, count.into());
            assert_eq!(
                written(&text, notation, count),
                expected,
                "{text} {notation:?}"
            );
            rounded += usize::from(expected.1);
        }
        numbers += 1;
    }
    assert_eq!(numbers, 12_232);
    assert_eq!(rounded, 3 * (numbers - ending));
}

#[test]
fn fractions_with_three_digits_are_those_of_a_long_division() {
    agree_with_the_long_division(3, 305);
}

#[test]
fn fractions_with_six_digits_are_those_of_a_long_division() {
    agree_with_the_long_division(6, 458);
}

#[test]
fn fractions_with_ten_digits_are_those_of_a_long_division() {
    agree_with_the_long_division(10, 516);
}

/// Small and large numbers of both signs, on both sides of each place where the
/// notation, the point or the power of ten changes.
#[test]
fn numbers_of_every_size_are_those_of_a_long_division() {
    let mut numbers = 0;
    for (above, below) in fractions(12) {
        for power in -9_i32..=12 {
            let zeros = "0".repeat(power.unsigned_abs() as usize);
            let (digits, whole) = if power < 0 {
                (
                    above.to_string(),
                    format!("{below}{zeros}").parse().unwrap(),
                )
            } else {
                (format!("{above}{zeros}"), below)
            };
            // In lowest terms, as kalyx writes it.
            let value: u64 = digits.parse().unwrap();
            let common = common_divisor(value, whole);
            let text = exact(value / common, whole / common);
            for count in [3, 6] {
                for notation in DECIMAL {
                    let expected =
                        by_hand(&above.to_string(), power, below, notation, count.into());
                    assert_eq!(
                        written(&text, notation, count),
                        expected,
                        "{text} {notation:?}"
                    );
                    let (positive, is_rounded) = expected;
                    let negative = match positive.strip_prefix("~ ") {
                        Some(number) => format!("~ -{number}"),
                        None => format!("-{positive}"),
                    };
                    let minus = format!("-{text}");
                    assert_eq!(
                        written(&minus, notation, count),
                        (negative, is_rounded),
                        "{minus}"
                    );
                }
            }
            numbers += 1;
        }
    }
    assert_eq!(numbers, 46 * 22);
}

#[test]
fn a_carry_adds_a_digit_as_in_a_long_division() {
    for (above, below, count, text) in [
        ("1999", 200, 3, "~ 10.0"),
        ("19999", 20, 4, "~ 1000"),
        ("99996", 1_000_000_000, 4, "~ 0.0001000"),
        ("1999999", 2, 3, "~ 1000000"),
        ("2499", 2_500, 3, "~ 1.00"),
    ] {
        let fraction = format!("{above}/{below}");
        let decimal = written(&fraction, NumberNotation::Decimal, count);
        assert_eq!(decimal, (text.to_owned(), true));
        for notation in DECIMAL {
            let expected = by_hand(above, 0, below, notation, count.into());
            let number = written(&fraction, notation, count);
            assert_eq!(number, expected, "{fraction} {notation:?}");
        }
    }
}

/// The digits of 2 to the `power` less one, by doubling them.
fn all_bits(power: usize) -> String {
    let mut digits = vec![1_u8];
    for _ in 0..power {
        let mut carry = 0;
        for digit in digits.iter_mut().rev() {
            let double = *digit * 2 + carry;
            *digit = double % 10;
            carry = double / 10;
        }
        if carry > 0 {
            digits.insert(0, carry);
        }
    }
    // No power of two ends in zero.
    if let Some(last) = digits.last_mut() {
        *last -= 1;
    }
    digits
        .iter()
        .map(|digit| char::from(b'0' + digit))
        .collect()
}

/// Compares the integer `text`, whose first digits make up `rounded` in scientific
/// notation and `in_thousands` in engineering notation, and its quotients.
fn compare_long(text: &str, rounded: &str, in_thousands: &str) {
    // It has no digits after the point, so all are written.
    let decimal = written(text, NumberNotation::Decimal, 6);
    assert_eq!(decimal, (text.to_owned(), false));
    let scientific = written(text, NumberNotation::Scientific, 6);
    assert_eq!(scientific, (rounded.to_owned(), true));
    let engineering = written(text, NumberNotation::Engineering, 6);
    assert_eq!(engineering, (in_thousands.to_owned(), true));
    for (below, count) in [(7, 3), (11, 30), (1_000_003, 6)] {
        for notation in DECIMAL {
            let expected = by_hand(text, 0, below, notation, count.into());
            let fraction = format!("{text}/{below}");
            assert_eq!(
                written(&fraction, notation, count),
                expected,
                "{below} {notation:?}"
            );
        }
    }
}

#[test]
fn an_integer_of_4096_bits() {
    let text = all_bits(4_096);
    assert_eq!(text.len(), 1_234);
    assert!(text.starts_with("10443888814131525"));
    compare_long(&text, "~ 1.04439*10^1233", "~ 1.04439*10^1233");
}

#[test]
fn an_integer_of_4096_decimal_digits() {
    // All nines, so that rounding makes it one digit longer.
    let text = "9".repeat(4_096);
    compare_long(&text, "~ 1.00000*10^4096", "~ 10.0000*10^4095");
    let text = format!("{}123456", "1234567890".repeat(409));
    assert_eq!(text.len(), 4_096);
    compare_long(&text, "~ 1.23457*10^4095", "~ 1.23457*10^4095");
}
