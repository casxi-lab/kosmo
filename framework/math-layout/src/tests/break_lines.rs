//! Formulas in a width: where they are broken, how far apart their lines are
//! and when they are set smaller. At the size 1000 a digit is 560 wide and a
//! sign of an addition 600, with 222 on both sides.

#[path = "../../tests/support/formulas.rs"]
#[allow(dead_code, reason = "the lines of the formulas are for the goldens")]
mod formulas;

use formulas::FORMULAS;

use super::*;
use crate::{Fitted, fit};

/// `trees` in the width `width`, at the size 1000.
fn fitted(trees: &[&PresentationTree], width: i32) -> Fitted {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1000), &font);
    fit(trees, sizes, Fx::from_units(width), &mut font, &[]).unwrap()
}

/// `root` alone in the width `width`.
fn alone(root: Node, width: i32) -> Fitted {
    fitted(&[&PresentationTree::new(root)], width)
}

/// The lines that the text of `boxes` lists: the first node, how far it is
/// moved to the right and down, and where the line ends.
fn lines(boxes: &MathBoxes) -> Vec<(usize, [i32; 3])> {
    let text = boxes.text();
    let line = |line: &str| {
        let line = line.strip_prefix("line ")?;
        let numbers: Vec<i32> = line
            .split(' ')
            .filter_map(|word| word.parse().ok())
            .collect();
        let [first, _, right, down, end] = numbers[..] else {
            panic!("{line}");
        };
        Some((usize::try_from(first).unwrap(), [right, down, end]))
    };
    text.lines().filter_map(line).collect()
}

/// How far a line is below another when the ink of it reaches `up` above its
/// baseline and that of the other `down` below its own: whole pixels, with the
/// height of an x of the font between the two.
fn apart(up: i32, down: i32) -> i32 {
    (up + down + Font::default().x_height() + 63) / 64 * 64
}

/// How far the ink of a digit reaches up.
const DIGIT: i32 = 700;

fn sum_of(numbers: &[&str]) -> Node {
    let mut nodes = Vec::new();
    for digits in numbers {
        if !nodes.is_empty() {
            nodes.push(infix(Symbol::Plus));
        }
        nodes.push(number(digits));
    }
    row(nodes)
}

#[test]
fn a_line_takes_the_last_sign_up_to_which_it_fits() {
    // Four digits with three signs, each 1044 with its spaces.
    let sum = || sum_of(&["1", "2", "3", "4"]);
    let whole = 4 * 560 + 3 * 1044;
    let one = alone(sum(), whole);
    assert_eq!(one.formulas, [set(sum())]);
    assert_eq!((one.formulas[0].breaks(), one.is_smaller), (0, false));

    // The second line starts with the last sign an em to the right.
    let two = alone(sum(), whole - 1);
    let sign = 3 * 560 + 2 * 1044 + 222;
    let first = 3 * 560 + 2 * 1044;
    let down = apart(DIGIT, 0);
    assert_eq!(
        lines(&two.formulas[0]),
        [
            (0, [0, 0, first]),
            (6, [1000 - sign, down, 1000 + 600 + 222 + 560])
        ]
    );
    assert_eq!(two.formulas[0].size().width(), Fx::from_units(first));
    assert_eq!((two.is_smaller, two.is_wider), (false, false));
    let boxes = &two.formulas[0];
    assert_eq!(
        place(boxes, 5),
        Place {
            x: 2 * 1604,
            rise: 0,
            width: 560,
            ink: [DIGIT, 0]
        }
    );
    assert_eq!(place(boxes, 6).x, 1000);
    assert_eq!(place(boxes, 7).rise, -down);
    assert_eq!(place(boxes, 7).x, 1000 + 600 + 222);
}

#[test]
fn a_formula_without_a_sign_to_break_at_is_set_smaller_and_then_scrolls() {
    let half = || fraction(sum_of(&["1", "2", "3"]), number("4"));
    let whole = set(half()).size().width().units();
    let of = |width| {
        let set = alone(half(), width);
        assert_eq!(set.formulas[0].breaks(), 0);
        (set.is_smaller, set.is_wider)
    };
    assert_eq!(of(whole), (false, false));
    assert_eq!(of(whole - 1), (true, false));
    let smaller = alone(half(), whole - 1).formulas[0].size().width().units();
    assert!(smaller < whole);
    assert_eq!(of(smaller), (true, false));
    assert_eq!(of(smaller - 1), (true, true));
    // The sizes are those of the scripts.
    let font = &mut Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1000), font).smaller();
    let boxes = lay_out(half(), sizes, font).unwrap();
    assert_eq!(alone(half(), 1).formulas, [boxes]);
}

#[test]
fn all_formulas_of_a_result_are_set_smaller_together() {
    let short = PresentationTree::new(number("1"));
    let long = PresentationTree::new(number("1234567"));
    let set = fitted(&[&short, &long], 7 * 560 - 1);
    assert!(set.is_smaller && !set.is_wider);
    let widths: Vec<i32> = set
        .formulas
        .iter()
        .map(|boxes| boxes.size().width().units())
        .collect();
    assert_eq!(widths, [392, 7 * 392]);
    let nothing = fitted(&[], 0);
    assert_eq!(nothing.formulas, []);
    assert!(!nothing.is_smaller);
}

#[test]
fn one_formula_that_is_too_wide_is_enough_for_all_to_be_smaller() {
    // The number cannot be broken, the sum can, and the digit is short.
    let number_alone = PresentationTree::new(number("1234567"));
    let sum = PresentationTree::new(sum_of(&["123", "123", "123"]));
    let digit = PresentationTree::new(number("1"));
    for trees in [
        [&number_alone, &sum, &digit],
        [&sum, &number_alone, &digit],
        [&sum, &digit, &number_alone],
    ] {
        // By itself the sum fits in its size, in three lines.
        let of = |width| {
            let set = fitted(&trees, width);
            (set.is_smaller, set.is_wider)
        };
        assert_eq!(of(7 * 560), (false, false));
        assert_eq!(of(7 * 560 - 1), (true, false));
        assert_eq!(of(7 * 392), (true, false));
        assert_eq!(of(7 * 392 - 1), (true, true));
    }
    let by_itself = fitted(&[&sum], 7 * 392 + 1000);
    assert!(by_itself.formulas[0].breaks() > 0 && !by_itself.is_smaller);
}

#[test]
fn a_later_line_can_be_as_wide_as_the_room() {
    // Three terms fit into the first line, and two into the second one exactly.
    let sum = || sum_of(&["1", "2", "3", "4", "5"]);
    let width = 1000 + 600 + 222 + 560 + 1604;
    let of = |width| {
        let set = alone(sum(), width);
        assert!(!set.is_smaller);
        let lines = lines(&set.formulas[0]);
        lines.iter().map(|line| line.0).collect::<Vec<_>>()
    };
    assert_eq!(of(width), [0, 6]);
    assert_eq!(of(width - 1), [0, 6, 8]);
}

#[test]
fn a_line_has_room_for_the_cursor_behind_a_root() {
    // It is 1/18 em behind the root. These nodes have no source, so there is no
    // cursor, but a line is broken in the same way as with one.
    let start = || vec![number("12"), infix(Symbol::Plus), root(number("3"))];
    let width = set(row(start())).size().width().units() + 56;
    let of = |width| {
        let mut nodes = start();
        nodes.extend([infix(Symbol::Plus), number("4")]);
        let set = alone(row(nodes), width);
        assert!(!set.is_smaller);
        set.formulas[0].breaks()
    };
    assert_eq!(of(width), 1);
    assert_eq!(of(width - 1), 2);
}

#[test]
fn what_would_be_cut_is_too_large() {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1 << 20), &font);
    let mut of = |parts: Vec<Node>, width: i32| {
        let mut nodes = Vec::new();
        for part in parts {
            if !nodes.is_empty() {
                nodes.push(infix(Symbol::Plus));
            }
            nodes.push(part);
        }
        let tree = PresentationTree::new(row(nodes));
        let set = fit(&[&tree], sizes, Fx::from_units(width), &mut font, &[]);
        set.map(|set| set.formulas[0].breaks())
    };
    let numbers = |count: usize| vec![number("1"); count];
    let fractions = |count: usize| vec![fraction(number("1"), number("2")); count];
    // In one line 11 terms are 16.6 em wide and 8 only 11.8 em, and an em here is
    // a sixteenth of the largest coordinate.
    assert_eq!(of(numbers(8), 3 << 20), Ok(6));
    assert_eq!(of(numbers(11), 3 << 20), Err(TooLarge::Size));
    // Also where nothing has to be broken, since there is as much room as there
    // can be.
    assert_eq!(of(numbers(8), 1 << 24), Ok(0));
    assert_eq!(of(numbers(11), 1 << 24), Err(TooLarge::Size));
    // Eight fractions one below the other are higher than that.
    assert_eq!(of(fractions(8), 3 << 22), Ok(1));
    assert_eq!(of(fractions(8), 3 << 20), Err(TooLarge::Size));
}

#[test]
fn a_line_that_is_too_wide_ends_at_the_first_sign() {
    // No part fits, so every sign starts a line.
    let set = alone(sum_of(&["1234", "5", "6789"]), 100);
    assert!(set.is_smaller && set.is_wider);
    let firsts: Vec<usize> = lines(&set.formulas[0]).iter().map(|line| line.0).collect();
    assert_eq!(firsts, [0, 2, 4]);
}

#[test]
fn each_condition_is_broken_by_itself_and_moves_those_below_it() {
    let list = || {
        node(NodeKind::ConditionList(vec![
            sum_of(&["1", "2"]),
            sum_of(&["1", "2", "3"]),
            number("4"),
        ]))
    };
    let whole = set(list());
    // Room for two digits, also in a line that starts with a sign.
    let broken = alone(list(), 2400).formulas.remove(0);
    let down = apart(DIGIT, 0);
    let found: Vec<(usize, [i32; 2])> = lines(&broken)
        .into_iter()
        .map(|(first, [right, down, _])| (first, [right, down]))
        .collect();
    // The list, the first condition with three nodes, and so on.
    assert_eq!(
        found,
        [
            (1, [0, 0]),
            (5, [0, 0]),
            (9, [1000 - 2 * 560 - 1044 - 222, down]),
            (11, [0, down])
        ]
    );
    assert_eq!(broken.breaks(), 1);
    assert_eq!(place(&broken, 11).rise, place(&whole, 11).rise - down);
    let height = |boxes: &MathBoxes| boxes.size().height().units();
    assert_eq!(height(&broken), height(&whole) + down);
}

#[test]
fn a_tall_part_moves_only_the_lines_beside_it() {
    // The fraction is on the second line, whose ink is higher and deeper.
    let half = fraction(number("1"), number("2"));
    let tall = place(&set(half.clone()), 0).ink;
    let plus = || infix(Symbol::Plus);
    let sum = row(vec![number("123"), plus(), half, plus(), number("4")]);
    let set = alone(sum, 2800);
    assert!(!set.is_smaller);
    let downs: Vec<i32> = lines(&set.formulas[0])
        .iter()
        .map(|line| line.1[1])
        .collect();
    let second = apart(tall[0], 0);
    let third = second + apart(DIGIT, tall[1]);
    assert_eq!(downs, [0, second, third]);
    // The first line has the room of a cursor above it, no more.
    assert_eq!(set.formulas[0].baseline(), Fx::from_units(750));
}

#[test]
fn more_width_never_needs_more_lines() {
    let mut font = Font::default();
    // At 16 pixels, as the goldens are, one pixel after the other.
    let sizes = MathSizes::scaled(Fx::from_units(1024), &font);
    let mut broken = 0;
    for formula in &FORMULAS {
        let tree = PresentationTree::new((formula.tree)());
        let one = layout(&tree, sizes, &mut font, None).unwrap();
        let whole = one.size().width();
        let most = tree.line_breaks().len();
        // How many lines there are in each of the two sizes.
        let mut last = [usize::MAX; 2];
        for pixels in 1..=whole.units().div_euclid(64) + 1 {
            let width = Fx::from_units(64 * pixels);
            let set = fit(&[&tree], sizes, width, &mut font, &[]).unwrap();
            let boxes = &set.formulas[0];
            let name = formula.name;
            assert!(
                set.is_wider || boxes.size().width() <= width,
                "{name} {pixels}"
            );
            assert!(!set.is_wider || set.is_smaller, "{name} {pixels}");
            let last = &mut last[usize::from(set.is_smaller)];
            assert!(boxes.breaks() <= most.min(*last), "{name} {pixels}");
            *last = boxes.breaks();
            broken += usize::from(boxes.breaks() > 0);
        }
        // In the end it is in one line and not smaller.
        assert_eq!(last[0], 0, "{}", formula.name);
        let set = fit(&[&tree], sizes, whole, &mut font, &[]).unwrap();
        assert_eq!(set.formulas, [one], "{}", formula.name);
    }
    assert!(broken > 500, "{broken}");
}
