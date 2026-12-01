//! Building a view tree: its outputs and limits, and the arguments it
//! refuses.

mod support;

use kosmo_scene::{ConfigError, Layer, Limits, OutputKey, Size, ViewTree};
use support::{LIMITS, OUTPUT, SECOND, SECOND_SIZE, SIZE, keys_in_order, two_outputs};

#[test]
fn a_new_tree_has_its_outputs_with_empty_layers_and_no_view() -> support::Checked {
    let tree = two_outputs()?;
    assert_eq!(tree.output_size(OUTPUT), Some(SIZE));
    assert_eq!(tree.output_size(SECOND), Some(SECOND_SIZE));
    assert_eq!(tree.output_size(OutputKey::new(2)), None);
    assert_eq!(tree.limits(), LIMITS);
    assert_eq!(tree.view_count(), 0);
    for output in [OUTPUT, SECOND] {
        assert_eq!(tree.scene(output).count(), 0);
        for layer in Layer::ALL {
            assert_eq!(keys_in_order(&tree, output, layer), Vec::<u64>::new());
        }
    }
    Ok(())
}

#[test]
fn a_tree_without_outputs_is_refused() {
    assert_eq!(ViewTree::new(&[], LIMITS), Err(ConfigError::NoOutput));
}

#[test]
fn an_output_of_zero_width_or_height_is_refused_with_its_key() {
    for (outputs, empty) in [
        (&[Size::new(0, 480)][..], 0),
        (&[Size::new(800, 0)][..], 0),
        (&[SIZE, Size::new(0, 0)][..], 1),
        (&[SIZE, SIZE, Size::new(1, 0), Size::new(0, 1)][..], 2),
    ] {
        assert_eq!(
            ViewTree::new(outputs, LIMITS),
            Err(ConfigError::EmptyOutput(OutputKey::new(empty))),
            "{outputs:?}"
        );
    }
}

#[test]
fn a_limit_of_zero_is_refused() {
    for limits in [
        Limits {
            views: 0,
            views_per_session: 4,
        },
        Limits {
            views: 16,
            views_per_session: 0,
        },
        Limits {
            views: 0,
            views_per_session: 0,
        },
    ] {
        assert_eq!(
            ViewTree::new(&[SIZE], limits),
            Err(ConfigError::ZeroLimit),
            "{limits:?}"
        );
    }
}

#[test]
fn the_first_problem_of_the_arguments_is_reported() {
    let zero = Limits {
        views: 0,
        views_per_session: 0,
    };
    assert_eq!(ViewTree::new(&[], zero), Err(ConfigError::NoOutput));
    assert_eq!(
        ViewTree::new(&[Size::new(0, 0)], zero),
        Err(ConfigError::EmptyOutput(OutputKey::new(0)))
    );
}

#[test]
fn the_largest_outputs_and_limits_are_accepted_without_reserving_room() {
    let limits = Limits {
        views: usize::MAX,
        views_per_session: usize::MAX,
    };
    let largest = Size::new(u32::MAX, u32::MAX);
    let tree = ViewTree::new(&[largest, Size::new(1, 1)], limits).unwrap();
    assert_eq!(tree.output_size(OutputKey::new(0)), Some(largest));
    assert_eq!(tree.limits(), limits);
    assert_eq!(tree.view_count(), 0);
}
