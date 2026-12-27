//! The drawing of the scene of each golden matches its golden byte for
//! byte, and drawing a scene again gives the same bytes: the holes, the
//! cursor and the selection of the formula editing control, the value, the
//! error and the stale result of the result view, and formulas in two
//! dimensions in the read-only formula control, each of which has room on its
//! surface. The line of each of five scenes with holes is the line that the
//! event script of its incomplete input builds. The ignored tests write the
//! goldens; `cargo xtask golden` runs them.

mod support;

use std::fs;

use kosmo_ui::Tokens;
use support::golden::{self, SCENES, matches_golden};
use support::script::run_twice;
use support::{Checked, Ran, failed, font_set};

#[test]
fn a_missing_operand_with_the_cursor_in_front_of_it_matches_its_golden() -> Checked {
    matches_golden("formula-operand-hole")
}

#[test]
fn two_missing_operands_match_their_golden() -> Checked {
    matches_golden("formula-two-holes")
}

#[test]
fn a_missing_operand_and_a_missing_right_bracket_at_one_place_match_their_golden() -> Checked {
    matches_golden("formula-bracket-hole")
}

#[test]
fn a_missing_operator_matches_its_golden() -> Checked {
    matches_golden("formula-operator-hole")
}

#[test]
fn the_empty_line_matches_its_golden() -> Checked {
    matches_golden("formula-empty-line")
}

#[test]
fn the_cursor_between_two_items_matches_its_golden() -> Checked {
    matches_golden("formula-cursor")
}

#[test]
fn an_empty_fraction_with_the_cursor_in_its_numerator_matches_its_golden() -> Checked {
    matches_golden("formula-edit-empty-fraction")
}

#[test]
fn the_cursor_in_a_numerator_matches_its_golden() -> Checked {
    matches_golden("formula-edit-numerator")
}

#[test]
fn the_cursor_in_a_denominator_that_misses_an_operator_matches_its_golden() -> Checked {
    matches_golden("formula-edit-denominator")
}

#[test]
fn the_cursor_in_an_exponent_matches_its_golden() -> Checked {
    matches_golden("formula-edit-exponent")
}

#[test]
fn a_selection_that_left_a_fraction_matches_its_golden() -> Checked {
    matches_golden("formula-edit-selection")
}

#[test]
fn a_selected_formula_in_high_contrast_matches_its_golden() -> Checked {
    matches_golden("formula-edit-selection-contrast")
}

#[test]
fn the_cursor_in_the_third_fraction_in_a_fraction_matches_its_golden() -> Checked {
    matches_golden("formula-edit-nested")
}

#[test]
fn a_formula_that_is_larger_than_its_surface_matches_its_golden() -> Checked {
    matches_golden("formula-edit-scrolled")
}

#[test]
fn an_error_in_a_denominator_matches_its_golden() -> Checked {
    matches_golden("formula-error-denominator")
}

#[test]
fn an_error_under_a_root_in_high_contrast_matches_its_golden() -> Checked {
    matches_golden("formula-error-root")
}

#[test]
fn an_error_in_a_small_numerator_matches_its_golden() -> Checked {
    matches_golden("formula-error-small-numerator")
}

#[test]
fn a_comma_that_is_one_too_many_matches_its_golden() -> Checked {
    matches_golden("formula-error-comma")
}

#[test]
fn a_current_value_matches_its_golden() -> Checked {
    matches_golden("result-value")
}

#[test]
fn a_current_error_matches_its_golden() -> Checked {
    matches_golden("result-error")
}

#[test]
fn a_stale_result_matches_its_golden() -> Checked {
    matches_golden("result-stale")
}

#[test]
fn a_fraction_matches_its_golden() -> Checked {
    matches_golden("math-half")
}

#[test]
fn a_fraction_of_sums_in_high_contrast_matches_its_golden() -> Checked {
    matches_golden("math-wide-fraction")
}

#[test]
fn powers_of_powers_in_three_sizes_match_their_golden() -> Checked {
    matches_golden("math-four-levels")
}

#[test]
fn a_square_root_matches_its_golden() -> Checked {
    matches_golden("math-square-root")
}

#[test]
fn a_root_with_a_degree_in_high_contrast_matches_its_golden() -> Checked {
    matches_golden("math-degree")
}

#[test]
fn roots_in_roots_match_their_golden() -> Checked {
    matches_golden("math-nested-roots")
}

#[test]
fn an_absolute_value_of_a_fraction_matches_its_golden() -> Checked {
    matches_golden("math-absolute")
}

#[test]
fn a_piecewise_value_matches_its_golden() -> Checked {
    matches_golden("math-piecewise")
}

#[test]
fn three_conditions_in_high_contrast_match_their_golden() -> Checked {
    matches_golden("math-conditions")
}

#[test]
fn signs_that_are_assembled_from_parts_match_their_golden() -> Checked {
    matches_golden("math-tall-signs")
}

#[test]
fn the_holes_of_a_formula_match_their_golden() -> Checked {
    matches_golden("math-holes")
}

#[test]
fn an_error_in_a_formula_in_high_contrast_matches_its_golden() -> Checked {
    matches_golden("math-errors")
}

#[test]
#[ignore = "writes the goldens; cargo xtask golden runs it and then writes MANIFEST"]
fn write_goldens() -> Checked {
    golden::write(golden::GOLDENS)
}

#[test]
#[ignore = "writes the goldens again into the build directory; cargo xtask golden --verify runs it"]
fn redraw_goldens() -> Checked {
    golden::write(golden::REDRAWN)
}

#[test]
fn every_scene_drawn_twice_through_one_font_set_gives_its_golden() -> Checked {
    // Each scene twice through one font set shared by all of them, after
    // the scenes before it filled its glyph cache.
    let mut fonts = font_set()?;
    for case in &SCENES {
        let file = fs::read(golden::file_in(golden::GOLDENS, case.name)).map_err(failed)?;
        for _ in 0..2 {
            let drawn = golden::drawn(case, &mut fonts)?;
            golden::compare(case.name, case.width, &file, &drawn)?;
        }
    }
    Ok(())
}

#[test]
fn each_scene_with_holes_is_the_line_that_its_event_script_builds() -> Checked {
    // The scenes build their lines directly; each equals, field by field,
    // the line in which two runs of the script of its incomplete input end.
    for (name, script) in [
        ("formula-operand-hole", "one-over-a-hole"),
        ("formula-two-holes", "a-hole-plus-a-hole"),
        ("formula-bracket-hole", "a-left-bracket-before-a-hole"),
        ("formula-operator-hole", "a-number-before-a-name"),
        ("formula-empty-line", "an-empty-line"),
    ] {
        let scene = (golden::scene(name)?.app)()?;
        let driver = run_twice(script)?;
        assert_eq!(scene.line, driver.shell.app().line, "{name}");
    }
    Ok(())
}

#[test]
fn every_formula_of_a_scene_is_on_its_surface_as_a_whole() -> Checked {
    let mut fonts = font_set()?;
    let corner = golden::CORNER * 64;
    let mut formulas = 0;
    for case in &SCENES {
        let app = (case.app)()?;
        if app.math.is_none() {
            continue;
        }
        formulas += 1;
        let tokens = Tokens::for_appearance(case.appearance);
        let (ran, _) = Ran::first_with_tokens(app, case.width, case.height, tokens, &mut fonts)?;
        let (formula, at) = ran.math()?;
        for (start, length, surface) in [
            (at.x, formula.size.width(), case.width),
            (at.y, formula.size.height(), case.height),
        ] {
            // As much room at the end as in front of it, up to a whole pixel.
            let left = surface.cast_signed() * 64 - start.units() - length.units();
            assert_eq!(start.units(), corner, "{}", case.name);
            assert!(
                (corner..corner + 64).contains(&left),
                "{}: {left}",
                case.name
            );
        }
    }
    assert_eq!(formulas, 12);
    Ok(())
}

#[test]
fn every_scene_has_its_golden_and_the_directory_no_other_file() -> Checked {
    let mut files: Vec<String> = fs::read_dir(golden::GOLDENS)
        .map_err(failed)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|file| file != "MANIFEST" && !file.starts_with('.'))
        .collect();
    files.sort();
    let mut expected: Vec<String> = SCENES
        .iter()
        .map(|case| format!("{}.px", case.name))
        .collect();
    expected.sort();
    assert_eq!(files, expected);
    Ok(())
}

#[test]
fn a_golden_that_differs_from_its_scene_fails_with_the_first_difference() -> Checked {
    let name = "formula-cursor";
    let mut pixels = fs::read(golden::file_in(golden::GOLDENS, name)).map_err(failed)?;
    let drawn = pixels.clone();
    // The red component of pixel (1, 0), in the background of the scene.
    pixels[golden::HEADER + 4] ^= 1;
    assert_eq!(
        golden::compare(name, support::WIDTH, &pixels, &drawn),
        Err(format!(
            "{name}: pixel (1, 0) is [ff, ff, ff, ff] drawn and [fe, ff, ff, ff] in the golden"
        ))
    );
    Ok(())
}
