use super::*;

/// The number `text` in `notation` with `count` digits, ≈ before a rounded one.
fn written(text: &str, notation: NumberNotation, count: u8) -> String {
    let digits = Digits::new(count).unwrap();
    let Some(number) = (NumberFormat { notation, digits }).write(text) else {
        return format!("as it is: {text}");
    };
    let about = if number.is_rounded() { "≈" } else { "" };
    let sign = if number.is_negative() { "-" } else { "" };
    let power = number.exponent().map(|exponent| format!("×10^{exponent}"));
    format!(
        "{about}{sign}{}{}",
        number.significand(),
        power.unwrap_or_default()
    )
}

/// The number in the three notations that are not that of the exact text.
fn all(text: &str, count: u8) -> [String; 3] {
    [
        NumberNotation::Decimal,
        NumberNotation::Scientific,
        NumberNotation::Engineering,
    ]
    .map(|notation| written(text, notation, count))
}

#[test]
fn a_number_that_fits_the_digits_is_exact() {
    assert_eq!(all("3/8", 6), ["0.375", "3.75×10^-1", "375×10^-3"]);
    assert_eq!(all("3/8", 3), ["0.375", "3.75×10^-1", "375×10^-3"]);
    assert_eq!(
        all("1234567/1000", 7),
        ["1234.567", "1.234567×10^3", "1.234567×10^3"]
    );
    // Zeros at its end say nothing.
    assert_eq!(all("1/2", 10), ["0.5", "5×10^-1", "500×10^-3"]);
}

#[test]
fn any_other_number_is_rounded_and_keeps_its_zeros() {
    assert_eq!(
        all("1/3", 6),
        ["≈0.333333", "≈3.33333×10^-1", "≈333.333×10^-3"]
    );
    assert_eq!(
        all("2/3", 6),
        ["≈0.666667", "≈6.66667×10^-1", "≈666.667×10^-3"]
    );
    assert_eq!(
        all("1000001/3000000", 3),
        ["≈0.333", "≈3.33×10^-1", "≈333×10^-3"]
    );
    assert_eq!(
        all("20000001/10000000", 6),
        ["≈2.00000", "≈2.00000", "≈2.00000"]
    );
}

#[test]
fn a_tie_goes_to_the_even_digit() {
    // 0.03125 and 0.03135 are ties with three digits.
    assert_eq!(all("1/32", 3), ["≈0.0312", "≈3.12×10^-2", "≈31.2×10^-3"]);
    assert_eq!(
        all("627/20000", 3),
        ["≈0.0314", "≈3.14×10^-2", "≈31.4×10^-3"]
    );
    // A little more or less is none.
    assert_eq!(
        written("3125001/100000000", NumberNotation::Decimal, 3),
        "≈0.0313"
    );
    assert_eq!(
        written("3134999/100000000", NumberNotation::Decimal, 3),
        "≈0.0313"
    );
}

#[test]
fn a_carry_can_add_a_digit() {
    // 9.995 is a tie, and its neighbour with an even last digit is 10.0.
    assert_eq!(all("1999/200", 3), ["≈10.0", "≈1.00×10^1", "≈10.0"]);
    // 999.95 becomes the next power of a thousand.
    assert_eq!(all("19999/20", 4), ["≈1000", "≈1.000×10^3", "≈1.000×10^3"]);
    // Also where the notation changes: 0.000099996.
    assert_eq!(
        written("99996/1000000000", NumberNotation::Decimal, 4),
        "≈0.0001000"
    );
}

#[test]
fn a_negative_number_is_rounded_like_a_positive_one() {
    assert_eq!(
        all("-1/3", 6),
        ["≈-0.333333", "≈-3.33333×10^-1", "≈-333.333×10^-3"]
    );
    assert_eq!(
        all("-1/32", 3),
        ["≈-0.0312", "≈-3.12×10^-2", "≈-31.2×10^-3"]
    );
    assert_eq!(all("-3/8", 6), ["-0.375", "-3.75×10^-1", "-375×10^-3"]);
}

#[test]
fn zero_is_zero_in_every_notation() {
    assert_eq!(all("0", 6), ["as it is: 0"; 3]);
}

#[test]
fn an_integer_is_whole_in_a_decimal() {
    assert_eq!(all("7", 6), ["as it is: 7"; 3]);
    assert_eq!(
        all("-12", 6),
        ["as it is: -12", "-1.2×10^1", "as it is: -12"]
    );
    assert_eq!(all("1500", 6), ["as it is: 1500", "1.5×10^3", "1.5×10^3"]);
    assert_eq!(all("20000", 6), ["as it is: 20000", "2×10^4", "20×10^3"]);
    assert_eq!(
        all("1234567", 6),
        ["as it is: 1234567", "≈1.23457×10^6", "≈1.23457×10^6"]
    );
}

#[test]
fn all_digits_before_the_point_are_written_in_a_decimal() {
    let decimal = |text| written(text, NumberNotation::Decimal, 6);
    assert_eq!(decimal("1234567/3"), "≈411522");
    assert_eq!(decimal("12345678/7"), "≈1763668");
    // Ties go to the even integer, and a carry can add a digit here too.
    assert_eq!(decimal("2469135/2"), "≈1234568");
    assert_eq!(decimal("2469137/2"), "≈1234568");
    assert_eq!(decimal("1999999/2"), "≈1000000");
}

#[test]
fn a_small_number_has_a_power_of_ten_in_a_decimal() {
    let decimal = |text| written(text, NumberNotation::Decimal, 6);
    assert_eq!(decimal("1/10000"), "0.0001");
    assert_eq!(decimal("1/3000"), "≈0.000333333");
    assert_eq!(decimal("1/20000"), "5×10^-5");
    assert_eq!(decimal("1/30000"), "≈3.33333×10^-5");
}

#[test]
fn a_text_that_is_no_number_stays() {
    for text in [
        "", "-", "/", "1/", "/2", "1/0", "0/5", "-0", "012", "1/02", "+12", "--12", "1/-2", "1.5",
        "1/2/3", " 1/3", "1/3 ", "1/ 2", "1_0", "x", "x/3", "1/3*x", "1e5", "٣", "1/٣",
    ] {
        assert_eq!(all(text, 6), [(); 3].map(|()| format!("as it is: {text}")));
    }
}

#[test]
fn the_digits_have_a_range() {
    assert_eq!(Digits::new(2), None);
    assert_eq!(Digits::new(3), Some(Digits::MIN));
    assert_eq!(Digits::new(30), Some(Digits::MAX));
    assert_eq!(Digits::new(31), None);
    assert_eq!(Digits::default().get(), 10);
    let most = written("1/7", NumberNotation::Decimal, 30);
    assert_eq!(most, "≈0.142857142857142857142857142857");
}

/// The longest text that a result can have is no more than a few steps of big
/// integers.
#[test]
fn the_longest_numbers() {
    let above = "7".repeat(32_000);
    let below = "3".repeat(32_000);
    assert_eq!(
        written(&format!("{above}/{below}"), NumberNotation::Decimal, 6),
        "≈2.33333"
    );
    let small = written(&format!("1/{below}"), NumberNotation::Decimal, 6);
    assert_eq!(small, "≈3.00000×10^-32000");
    let large = written(&format!("{above}/3"), NumberNotation::Engineering, 6);
    assert_eq!(large, "≈25.9259×10^31998");
    // More digits before the point than a display text has bytes.
    let text = format!("1{}/3", "0".repeat(70_000));
    let whole = written(&text, NumberNotation::Decimal, 6);
    assert_eq!(whole, format!("≈{}", "3".repeat(70_000)));
}
