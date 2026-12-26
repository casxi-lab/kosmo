//! The boxes of each formula match their golden byte for byte. The ignored
//! tests write the goldens; `cargo xtask golden` runs them. The last test
//! compares the table of rules in `docs/architecture.md` with the unit tests,
//! which are named after the rules and may not read files themselves.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::thread;

use kosmo_math_layout::{MAX_DEPTH, MathSizes, TooLarge, layout};
use kosmo_math_model::Origin;
use kosmo_math_model::presentation::{
    MAX_LEVELS, Node, NodeKind, Operator, PresentationTree, Symbol,
};
use kosmo_types::Fx;
use support::Checked;
use support::font::Font;
use support::formulas::{self, FORMULAS};
use support::golden::{self, matches_golden};

/// The rules that no unit test is named after: two about signs and accents
/// that no formula has.
const UNTESTED: [&str; 2] = ["large_operator_axis", "accent_placement"];

#[test]
fn a_sum_and_a_difference_matches_its_golden() -> Checked {
    matches_golden("sum")
}

#[test]
fn a_product_with_multiplication_signs_matches_its_golden() -> Checked {
    matches_golden("product")
}

#[test]
fn a_number_in_scientific_notation_matches_its_golden() -> Checked {
    matches_golden("scientific")
}

#[test]
fn a_negative_name_matches_its_golden() -> Checked {
    matches_golden("negated-name")
}

#[test]
fn a_minus_sign_after_a_relation_matches_its_golden() -> Checked {
    matches_golden("equals-negative")
}

#[test]
fn names_of_one_letter_and_longer_ones_match_their_golden() -> Checked {
    matches_golden("names")
}

#[test]
fn a_name_beside_multiplication_signs_that_are_not_drawn_matches_its_golden() -> Checked {
    matches_golden("upright-factor")
}

#[test]
fn a_line_drawn_as_it_is_typed_matches_its_golden() -> Checked {
    matches_golden("typed-line")
}

#[test]
fn relations_and_a_comma_match_their_golden() -> Checked {
    matches_golden("relations")
}

#[test]
fn a_fraction_matches_its_golden() -> Checked {
    matches_golden("half")
}

#[test]
fn a_fraction_of_two_sums_matches_its_golden() -> Checked {
    matches_golden("wide-fraction")
}

#[test]
fn three_fractions_inside_each_other_match_their_golden() -> Checked {
    matches_golden("three-deep-fraction")
}

#[test]
fn a_superscript_matches_its_golden() -> Checked {
    matches_golden("square")
}

#[test]
fn a_fraction_as_a_superscript_matches_its_golden() -> Checked {
    matches_golden("fraction-in-exponent")
}

#[test]
fn a_superscript_with_a_superscript_matches_its_golden() -> Checked {
    matches_golden("twice-raised")
}

#[test]
fn superscripts_deeper_than_the_script_levels_match_their_golden() -> Checked {
    matches_golden("four-levels")
}

#[test]
fn a_minus_sign_before_a_superscript_matches_its_golden() -> Checked {
    matches_golden("negated-square")
}

#[test]
fn superscripts_in_a_fraction_match_their_golden() -> Checked {
    matches_golden("squares-in-fraction")
}

#[test]
fn holes_in_a_row_and_in_a_fraction_match_their_golden() -> Checked {
    matches_golden("holes")
}

#[test]
fn the_hole_of_an_empty_line_matches_its_golden() -> Checked {
    matches_golden("empty-line")
}

#[test]
fn brackets_around_a_sum_match_their_golden() -> Checked {
    matches_golden("brackets")
}

#[test]
fn a_negative_name_as_the_base_of_a_superscript_matches_its_golden() -> Checked {
    matches_golden("negative-base")
}

#[test]
fn a_fraction_as_the_base_of_a_superscript_matches_its_golden() -> Checked {
    matches_golden("fraction-base")
}

#[test]
fn brackets_inside_brackets_match_their_golden() -> Checked {
    matches_golden("nested-brackets")
}

#[test]
fn a_function_with_two_arguments_matches_its_golden() -> Checked {
    matches_golden("call")
}

#[test]
fn bars_around_a_difference_match_their_golden() -> Checked {
    matches_golden("absolute")
}

#[test]
fn bars_around_a_fraction_match_their_golden() -> Checked {
    matches_golden("absolute-fraction")
}

#[test]
fn brackets_around_three_fractions_match_their_golden() -> Checked {
    matches_golden("tall-brackets")
}

#[test]
fn a_left_bracket_without_its_partner_matches_its_golden() -> Checked {
    matches_golden("unclosed-bracket")
}

#[test]
fn the_hole_of_a_missing_operator_matches_its_golden() -> Checked {
    matches_golden("missing-operator")
}

#[test]
fn a_square_root_matches_its_golden() -> Checked {
    matches_golden("square-root")
}

#[test]
fn a_root_of_a_fraction_with_a_degree_matches_its_golden() -> Checked {
    matches_golden("degree-over-fraction")
}

#[test]
fn three_roots_inside_each_other_match_their_golden() -> Checked {
    matches_golden("nested-roots")
}

#[test]
fn a_cube_root_of_a_sum_matches_its_golden() -> Checked {
    matches_golden("cube-root")
}

#[test]
fn a_piecewise_value_matches_its_golden() -> Checked {
    matches_golden("piecewise")
}

#[test]
fn a_piecewise_value_with_empty_slots_matches_its_golden() -> Checked {
    matches_golden("piecewise-holes")
}

#[test]
fn a_piecewise_value_with_a_tall_cell_matches_its_golden() -> Checked {
    matches_golden("piecewise-tall")
}

#[test]
fn a_list_of_one_condition_matches_its_golden() -> Checked {
    matches_golden("one-condition")
}

#[test]
fn a_list_of_three_conditions_matches_its_golden() -> Checked {
    matches_golden("three-conditions")
}

#[test]
fn connectives_and_added_brackets_match_their_golden() -> Checked {
    matches_golden("connectives")
}

#[test]
fn a_sum_with_terms_left_out_matches_its_golden() -> Checked {
    matches_golden("elided-sum")
}

#[test]
fn a_number_with_digits_left_out_matches_its_golden() -> Checked {
    matches_golden("elided-digits")
}

#[test]
fn a_badge_after_a_fraction_matches_its_golden() -> Checked {
    matches_golden("stale-badge")
}

#[test]
fn an_error_mark_in_a_fraction_matches_its_golden() -> Checked {
    matches_golden("marked-denominator")
}

#[test]
fn a_solution_of_a_quadratic_equation_matches_its_golden() -> Checked {
    matches_golden("quadratic-formula")
}

#[test]
fn a_piecewise_value_to_a_power_matches_its_golden() -> Checked {
    matches_golden("piecewise-power")
}

#[test]
fn an_error_mark_around_a_part_of_a_sum_matches_its_golden() -> Checked {
    matches_golden("marked-operator")
}

#[test]
fn a_text_with_a_character_that_cannot_be_seen_matches_its_golden() -> Checked {
    matches_golden("continued-text")
}

#[test]
fn a_long_sum_in_a_wide_window_matches_its_golden() -> Checked {
    matches_golden("long-sum-2400")
}

#[test]
fn a_long_sum_in_a_middle_window_matches_its_golden() -> Checked {
    matches_golden("long-sum-1080")
}

#[test]
fn a_long_sum_in_a_small_window_matches_its_golden() -> Checked {
    matches_golden("long-sum-480")
}

#[test]
fn a_long_sum_that_just_fits_matches_its_golden() -> Checked {
    matches_golden("long-sum-exact")
}

#[test]
fn a_long_sum_in_one_pixel_less_matches_its_golden() -> Checked {
    matches_golden("long-sum-one-less")
}

#[test]
fn a_long_sum_in_less_than_a_number_matches_its_golden() -> Checked {
    matches_golden("long-sum-narrow")
}

#[test]
fn a_wide_fraction_that_is_set_smaller_matches_its_golden() -> Checked {
    matches_golden("long-fraction-smaller")
}

#[test]
fn a_wide_root_that_is_too_wide_when_smaller_matches_its_golden() -> Checked {
    matches_golden("long-root-smaller")
}

/// The goldens in a width are what their names say.
#[test]
fn each_width_shows_what_it_is_for() -> Checked {
    // The width of the one that just fits is that of the formula in one line.
    let wide = golden::fitted(&golden::FITTED[0])?;
    let size = format!("size {} ", golden::FITTED[3].width);
    assert!(wide.contains(&size), "{:?}", wide.lines().nth(1));
    let mut found = Vec::new();
    for line in &golden::FITTED {
        let text = golden::fitted(line)?;
        let lines = text.lines().filter(|line| line.starts_with("line "));
        let is = |what: &str| text.ends_with(&format!("{what}\n"));
        let fits = [
            ("in its size", "smaller false wider false"),
            ("smaller", "smaller true wider false"),
            ("too wide", "smaller true wider true"),
        ];
        let how = fits.iter().find(|(_, end)| is(end)).map(|(how, _)| *how);
        found.push((line.name, lines.count().max(1), how.unwrap_or("?")));
    }
    let expected = [
        ("long-sum-2400", 1, "in its size"),
        ("long-sum-1080", 2, "in its size"),
        ("long-sum-480", 3, "in its size"),
        ("long-sum-exact", 1, "in its size"),
        ("long-sum-one-less", 2, "in its size"),
        ("long-sum-narrow", 22, "too wide"),
        ("long-fraction-smaller", 1, "smaller"),
        ("long-root-smaller", 1, "too wide"),
    ];
    assert_eq!(found, expected);
    Ok(())
}

#[test]
#[ignore = "writes the goldens; cargo xtask golden runs it and then writes MANIFEST"]
fn write_goldens() -> Checked {
    golden::write(golden::GOLDENS)
}

#[test]
#[ignore = "lays the goldens out again into the build directory; cargo xtask golden --verify runs it"]
fn redraw_goldens() -> Checked {
    golden::write(golden::REDRAWN)
}

#[test]
fn each_formula_has_its_own_name_and_the_tree_of_its_line() {
    let names: BTreeSet<&str> = FORMULAS.iter().map(|formula| formula.name).collect();
    assert_eq!(names.len(), FORMULAS.len());
    for formula in &FORMULAS {
        let tree = PresentationTree::new((formula.tree)());
        assert_eq!(tree.linear_text(), formula.line, "{}", formula.name);
    }
}

#[test]
fn each_kind_of_node_is_in_two_formulas() {
    // Nothing makes these two yet; the unit tests have them.
    let left_out = ["Subscript", "SubSuperscript"];
    let mut formulas_with = BTreeMap::new();
    for formula in &FORMULAS {
        let root = (formula.tree)();
        let mut kinds = BTreeSet::new();
        let mut waiting = vec![&root];
        while let Some(node) = waiting.pop() {
            kinds.insert(node.kind().name());
            waiting.extend(node.children());
        }
        for kind in kinds {
            *formulas_with.entry(kind).or_insert(0) += 1;
        }
    }
    for kind in NodeKind::NAMES {
        let count = formulas_with.get(kind).copied().unwrap_or(0);
        let expected = if left_out.contains(kind) {
            0..=0
        } else {
            2..=48
        };
        assert!(expected.contains(&count), "{kind}: {count}");
    }
}

#[test]
fn no_two_nodes_of_a_formula_show_the_same_but_a_row_and_its_only_node() {
    let is_hole = |node: &Node| matches!(node.kind(), NodeKind::Hole(_));
    for formula in &FORMULAS {
        let root = (formula.tree)();
        // Every node comes after the one that it is in.
        let mut nodes = vec![&root];
        let mut next = 0;
        while let Some(node) = nodes.get(next).copied() {
            nodes.extend(node.children());
            next += 1;
        }
        for (index, one) in nodes.iter().enumerate() {
            for other in &nodes[index + 1..] {
                if one.origin() == Origin::Frame || one.origin() != other.origin() {
                    continue;
                }
                let shown: Vec<&Node> = one.children().filter(|node| !is_hole(node)).collect();
                let only = matches!(one.kind(), NodeKind::Row(_)) && shown == [*other];
                let holes = is_hole(one) && is_hole(other);
                assert!(only || holes, "{}: {:?}", formula.name, one.origin());
            }
        }
    }
}

/// The square of a piecewise value with `inside` as its first value, which
/// takes the most levels of a tree for one of an editing structure.
fn squared_piecewise(inside: Node) -> Node {
    let hidden = Origin::Frame;
    let bracket = |sign| formulas::node(NodeKind::Operator(sign), hidden);
    let digit = |digit| formulas::number(digit, hidden);
    let value = formulas::cases(inside, digit("1"), digit("2"), hidden);
    let base = vec![
        bracket(Operator::opening(Symbol::LeftBracket)),
        value,
        bracket(Operator::closing(Symbol::RightBracket)),
    ];
    formulas::power(formulas::row(base, hidden), digit("3"), hidden)
}

/// Puts something around a formula.
type Wrap = fn(Node) -> Node;

/// A digit with `wrap` around it that many `times`.
fn nested(times: usize, wrap: Wrap) -> Node {
    let digit = formulas::number("1", Origin::Frame);
    (0..times).fold(digit, |node, _| wrap(node))
}

/// How many boxes the formula has that `make` makes, laid out in a thread with
/// 256 KB of stack, an eighth of what a thread has by default. `None` when the
/// thread fails.
fn boxes_in_a_small_thread(
    make: impl FnOnce() -> Node + Send + 'static,
) -> Option<Result<usize, TooLarge>> {
    let work = move || {
        let tree = PresentationTree::new(make());
        let mut font = Font::default();
        let sizes = MathSizes::scaled(Fx::from_units(1024), &font);
        let boxes = layout(&tree, sizes, &mut font, None)?;
        Ok(boxes.text().matches(" parent ").count())
    };
    let small = thread::Builder::new().stack_size(256 * 1024);
    small.spawn(work).ok()?.join().ok()
}

/// A fraction with `inside` as its numerator.
fn over_two(inside: Node) -> Node {
    let two = formulas::number("2", Origin::Frame);
    formulas::fraction(inside, two, Origin::Frame)
}

/// The root of `inside` in brackets, two levels.
fn root_of_brackets(inside: Node) -> Node {
    formulas::root(formulas::bracketed(vec![inside], 0..3), Origin::Frame)
}

#[test]
fn the_deepest_formula_needs_little_stack() {
    // How many levels each one takes, and how many nodes: a fraction with its
    // denominator, a root with a pair of brackets, and a piecewise value with
    // its square. The digit in the innermost is one more.
    let wraps: [(Wrap, usize, usize); 3] = [
        (over_two, 1, 2),
        (root_of_brackets, 2, 4),
        (squared_piecewise, 1, 11),
    ];
    for (wrap, levels, nodes) in wraps {
        let times = MAX_DEPTH / levels;
        let deepest = boxes_in_a_small_thread(move || nested(times, wrap));
        assert_eq!(deepest, Some(Ok(nodes * times + 1)));
        // One level more is too deep.
        let around = move || formulas::root(nested(times, wrap), Origin::Frame);
        let deeper = boxes_in_a_small_thread(around);
        assert_eq!(deeper, Some(Err(TooLarge::Depth)));
    }
    // A tree can have more levels when they count for nothing here.
    let marked = |inside| formulas::node(NodeKind::ErrorMark(inside), Origin::Frame);
    let levels = boxes_in_a_small_thread(move || nested(MAX_LEVELS - 1, marked));
    assert_eq!(levels, Some(Ok(MAX_LEVELS)));
}

#[test]
fn a_golden_one_unit_off_its_layout_fails() -> Checked {
    let empty = FORMULAS
        .iter()
        .find(|formula| formula.name == "empty-line")
        .ok_or("the empty line has a formula")?;
    let laid = golden::laid_out(empty)?;
    assert_eq!(golden::compare("same", &laid, &laid), Ok(()));
    let moved = laid.replace("size 626 ", "size 627 ");
    assert_eq!(
        golden::compare("moved", &moved, &laid),
        Err(
            "moved: line 2 is \"size 626 1024 baseline 768\\n\" laid out and \"size 627 1024 baseline 768\\n\" in the golden"
                .to_string()
        )
    );
    let longer = format!("{laid}rule\n");
    assert_eq!(
        golden::compare("longer", &longer, &laid),
        Err("longer: line 5 is the end laid out and \"rule\\n\" in the golden".to_string())
    );
    Ok(())
}

#[test]
fn each_rule_of_the_page_has_a_unit_test_with_its_name() {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/architecture.md");
    let page = fs::read_to_string(page).unwrap();
    let table = page
        .split_once("| Rule | What kosmo does |\n| --- | --- |\n")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(table, _)| table)
        .unwrap();
    let rules: Vec<&str> = table
        .lines()
        .filter_map(|line| line.split('`').nth(1))
        .collect();
    assert_eq!(rules.len(), 14);
    let tests = include_str!("../src/tests/rules.rs");
    let untested: Vec<&str> = rules
        .into_iter()
        .filter(|rule| !tests.contains(&format!("#[test]\nfn {rule}() {{")))
        .collect();
    assert_eq!(untested, UNTESTED);
}
