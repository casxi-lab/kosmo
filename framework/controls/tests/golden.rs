//! The layout tree and the drawing of the scene of each control match
//! their goldens byte for byte, and laying out and drawing a scene again
//! gives the same bytes. The ignored tests write the goldens; `cargo xtask
//! golden` runs them.

mod support;

use std::fs;

use support::golden::{self, matches_golden};
use support::{Checked, SCENES, failed, font_set, lay_out_and_draw};

#[test]
fn the_layout_tree_of_a_button_matches_its_golden() -> Checked {
    matches_golden("layout-button")
}

#[test]
fn the_drawing_of_a_button_matches_its_golden() -> Checked {
    matches_golden("button")
}

#[test]
fn the_layout_tree_of_a_command_palette_matches_its_golden() -> Checked {
    matches_golden("layout-command-palette")
}

#[test]
fn the_drawing_of_a_command_palette_matches_its_golden() -> Checked {
    matches_golden("command-palette")
}

#[test]
fn the_layout_tree_of_a_high_contrast_command_palette_matches_its_golden() -> Checked {
    matches_golden("layout-command-palette-high-contrast")
}

#[test]
fn the_drawing_of_a_high_contrast_command_palette_matches_its_golden() -> Checked {
    matches_golden("command-palette-high-contrast")
}

#[test]
fn the_layout_tree_of_an_application_dialog_matches_its_golden() -> Checked {
    matches_golden("layout-dialog-app")
}

#[test]
fn the_drawing_of_an_application_dialog_matches_its_golden() -> Checked {
    matches_golden("dialog-app")
}

#[test]
fn the_layout_tree_of_a_system_dialog_matches_its_golden() -> Checked {
    matches_golden("layout-dialog-system")
}

#[test]
fn the_drawing_of_a_system_dialog_matches_its_golden() -> Checked {
    matches_golden("dialog-system")
}

#[test]
fn the_layout_tree_of_a_fixed_box_matches_its_golden() -> Checked {
    matches_golden("layout-fixed-box")
}

#[test]
fn the_drawing_of_a_fixed_box_matches_its_golden() -> Checked {
    matches_golden("fixed-box")
}

#[test]
fn the_layout_tree_of_a_flex_matches_its_golden() -> Checked {
    matches_golden("layout-flex")
}

#[test]
fn the_drawing_of_a_flex_matches_its_golden() -> Checked {
    matches_golden("flex")
}

#[test]
fn the_layout_tree_of_a_grid_matches_its_golden() -> Checked {
    matches_golden("layout-grid")
}

#[test]
fn the_drawing_of_a_grid_matches_its_golden() -> Checked {
    matches_golden("grid")
}

#[test]
fn the_layout_tree_of_a_group_box_matches_its_golden() -> Checked {
    matches_golden("layout-group-box")
}

#[test]
fn the_drawing_of_a_group_box_matches_its_golden() -> Checked {
    matches_golden("group-box")
}

#[test]
fn the_layout_tree_of_a_label_matches_its_golden() -> Checked {
    matches_golden("layout-label")
}

#[test]
fn the_drawing_of_a_label_matches_its_golden() -> Checked {
    matches_golden("label")
}

#[test]
fn the_layout_tree_of_a_list_matches_its_golden() -> Checked {
    matches_golden("layout-list")
}

#[test]
fn the_drawing_of_a_list_matches_its_golden() -> Checked {
    matches_golden("list")
}

#[test]
fn the_layout_tree_of_a_list_item_matches_its_golden() -> Checked {
    matches_golden("layout-list-item")
}

#[test]
fn the_drawing_of_a_list_item_matches_its_golden() -> Checked {
    matches_golden("list-item")
}

#[test]
fn the_layout_tree_of_a_menu_matches_its_golden() -> Checked {
    matches_golden("layout-menu")
}

#[test]
fn the_drawing_of_a_menu_matches_its_golden() -> Checked {
    matches_golden("menu")
}

#[test]
fn the_layout_tree_of_a_progress_indicator_matches_its_golden() -> Checked {
    matches_golden("layout-progress-indicator")
}

#[test]
fn the_drawing_of_a_progress_indicator_matches_its_golden() -> Checked {
    matches_golden("progress-indicator")
}

#[test]
fn the_layout_tree_of_a_scroll_view_matches_its_golden() -> Checked {
    matches_golden("layout-scroll")
}

#[test]
fn the_drawing_of_a_scroll_view_matches_its_golden() -> Checked {
    matches_golden("scroll")
}

#[test]
fn the_layout_tree_of_a_separator_matches_its_golden() -> Checked {
    matches_golden("layout-separator")
}

#[test]
fn the_drawing_of_a_separator_matches_its_golden() -> Checked {
    matches_golden("separator")
}

#[test]
fn the_layout_tree_of_a_stack_matches_its_golden() -> Checked {
    matches_golden("layout-stack")
}

#[test]
fn the_drawing_of_a_stack_matches_its_golden() -> Checked {
    matches_golden("stack")
}

#[test]
fn the_layout_tree_of_a_submenu_matches_its_golden() -> Checked {
    matches_golden("layout-submenu")
}

#[test]
fn the_drawing_of_a_submenu_matches_its_golden() -> Checked {
    matches_golden("submenu")
}

#[test]
fn the_layout_tree_of_a_text_input_caret_matches_its_golden() -> Checked {
    matches_golden("layout-text-input-caret")
}

#[test]
fn the_drawing_of_a_text_input_caret_matches_its_golden() -> Checked {
    matches_golden("text-input-caret")
}

#[test]
fn the_layout_tree_of_a_text_input_selection_matches_its_golden() -> Checked {
    matches_golden("layout-text-input-selection")
}

#[test]
fn the_drawing_of_a_text_input_selection_matches_its_golden() -> Checked {
    matches_golden("text-input-selection")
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
fn every_scene_laid_out_and_drawn_twice_through_one_font_set_gives_its_goldens() -> Checked {
    // Each scene twice through one font set shared by all of them, after
    // the scenes before it filled its glyph cache.
    let mut fonts = font_set()?;
    for case in &SCENES {
        let tree_name = golden::tree_name(case);
        let tree = fs::read(golden::file_in(golden::GOLDENS, &tree_name)).map_err(failed)?;
        let pixels = fs::read(golden::file_in(golden::GOLDENS, case.kind)).map_err(failed)?;
        for _ in 0..2 {
            let (laid, drawn) = lay_out_and_draw(case, &mut fonts)?;
            golden::compare(&tree_name, &tree, &laid.text())?;
            golden::compare_pixels(case.kind, case.width, &pixels, &drawn)?;
        }
    }
    Ok(())
}

#[test]
fn every_scene_has_its_two_goldens_and_the_directory_no_other_file() -> Checked {
    let mut files: Vec<String> = fs::read_dir(golden::GOLDENS)
        .map_err(failed)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|file| file != "MANIFEST" && !file.starts_with('.'))
        .collect();
    files.sort();
    let mut expected: Vec<String> = golden::names()
        .iter()
        .map(|name| {
            let path = golden::file_in(golden::GOLDENS, name);
            path.rsplit('/').next().unwrap_or_default().to_string()
        })
        .collect();
    expected.sort();
    assert_eq!(files, expected);
    assert_eq!(expected.len(), 2 * SCENES.len());
    Ok(())
}

#[test]
fn a_golden_that_differs_from_its_scene_fails_with_the_first_difference() -> Checked {
    let name = "layout-label";
    let text = fs::read_to_string(golden::file_in(golden::GOLDENS, name)).map_err(failed)?;
    let short: String = text.split_inclusive('\n').take(1).collect();
    assert_eq!(
        golden::compare(name, short.as_bytes(), &text),
        Err(format!(
            "{name}: line 2 is {:?} laid out and the end in the golden",
            text.split_inclusive('\n').nth(1).unwrap_or_default()
        ))
    );
    let mut pixels = fs::read(golden::file_in(golden::GOLDENS, "label")).map_err(failed)?;
    let drawn = pixels.clone();
    // The red component of pixel (1, 0), in the background of the scene.
    pixels[support::HEADER + 4] ^= 1;
    assert_eq!(
        golden::compare_pixels("label", support::WIDTH, &pixels, &drawn),
        Err(
            "label: pixel (1, 0) is [ff, ff, ff, ff] drawn and [fe, ff, ff, ff] in the golden"
                .to_string()
        )
    );
    Ok(())
}
