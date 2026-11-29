//! The drawing of the scene of each golden matches its golden byte for
//! byte, and drawing a scene again gives the same bytes: the holes and the
//! cursor of the formula editing control, and the value, the error and the
//! stale result of the result view. The line of each scene with holes is
//! the line that the event script of its incomplete input builds. The
//! ignored tests write the goldens; `cargo xtask golden` runs them.

mod support;

use std::fs;

use support::golden::{self, SCENES, matches_golden};
use support::script::run_twice;
use support::{Checked, failed, font_set};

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
