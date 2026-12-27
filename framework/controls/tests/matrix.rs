//! Responsive font-tier x container layout matrix: verifies all 16
//! (4 font tiers x 4 containers) combinations lay out without root overflow
//! at the minimum logical viewport (640x360), as well as 1024x600 and 960x480,
//! and verifies that vertical ScrollView containers inside Flex and FixedBox
//! achieve bounded positive scroll offsets across every font tier.

mod support;

use kosmo_controls::{
    Button, FixedBox, Flex, Grid, GroupBox, Label, List, ListItem, ProgressIndicator, ScrollView,
    Separator, Stack,
};
use kosmo_types::Fx;
use kosmo_ui::{
    Appearance, Axis, Catalog, ColorToken, ContrastMode, Font, FontSize, FontTier, Locale,
    MessageId, Overflow, Space, Tokens, View,
};
use support::{Checked, Piece, Ran, font_set, node, px};

const HISTORY_ROWS: [(&str, &str); 8] = [
    ("1 + 2", "3"),
    ("2 * 3 + 4", "10"),
    ("1/3 + 1/6", "1/2"),
    ("sqrt(144)", "12"),
    ("2^10", "1024"),
    ("355 / 113", "3.14159"),
    ("sin(0) + cos(0)", "1"),
    ("(7 + 5) * 3", "36"),
];

const VIEWPORTS: [(u32, u32); 3] = [(640, 360), (1024, 600), (960, 480)];

fn history_grid() -> View<Piece> {
    let mut grid = node(
        0,
        Piece::Grid(
            Grid::weighted(&[1, 1])
                .with_name("History")
                .col_gap(Space::S)
                .row_gap(Space::Xs)
                .padding(Space::S),
        ),
    );
    let mut key = 0;
    for cycle in 0..4 {
        for (expr, result) in HISTORY_ROWS {
            let label = if cycle == 0 {
                expr.to_string()
            } else {
                format!("{expr} + {cycle}")
            };
            grid.push(node(
                key,
                Piece::Label(Label::new(label).font(Font::Mono).size(FontSize::Body)),
            ));
            key += 1;
            grid.push(node(
                key,
                Piece::Label(
                    Label::new(result)
                        .font(Font::Sans)
                        .size(FontSize::Body)
                        .color(ColorToken::TextSecondary),
                ),
            ));
            key += 1;
        }
    }
    grid
}

fn history_list() -> View<Piece> {
    let mut list = node(0, Piece::List(List::new("History").spacing(Space::Xs)));
    for (key, (expr, result)) in HISTORY_ROWS.iter().enumerate() {
        list.push(node(
            key as u64,
            Piece::Item(ListItem::new(format!("{expr} = {result}"))),
        ));
    }
    list
}

/// Container 1: two-column weighted Grid inside a vertical ScrollView.
fn grid_scene() -> View<Piece> {
    node(0, Piece::Scroll(ScrollView::new(Axis::Y, "History"))).child(history_grid())
}

/// Container 2: vertical Flex with fixed input & result headers and a
/// weighted ScrollView over the history grid.
fn flex_scene() -> View<Piece> {
    node(
        0,
        Piece::Flex(
            Flex::column()
                .weights([0, 0, 1])
                .spacing(Space::S)
                .padding(Space::M),
        ),
    )
    .child(node(
        0,
        Piece::Label(Label::new("x = 1/3 + 1/6").font(Font::Mono)),
    ))
    .child(node(
        1,
        Piece::Label(
            Label::new("= 1/2")
                .font(Font::Sans)
                .size(FontSize::Large)
                .color(ColorToken::Accent),
        ),
    ))
    .child(
        node(
            2,
            Piece::Scroll(ScrollView::new(Axis::Y, "History").request(px(24))),
        )
        .child(history_grid()),
    )
}

/// Container 3: vertical Stack containing a 4-line FixedBox wrapping a
/// vertical ScrollView over an 8-item List.
fn fixed_height_scene() -> View<Piece> {
    node(
        0,
        Piece::Stack(Stack::column().spacing(Space::S).padding(Space::M)),
    )
    .child(node(
        0,
        Piece::Label(Label::new("History").size(FontSize::Body)),
    ))
    .child(
        node(1, Piece::FixedBox(FixedBox::lines(FontSize::Body, 4))).child(
            node(
                0,
                Piece::Scroll(ScrollView::new(Axis::Y, "History").request(px(20))),
            )
            .child(history_list()),
        ),
    )
    .child(node(
        2,
        Piece::Label(
            Label::new("8 entries")
                .size(FontSize::Small)
                .color(ColorToken::TextSecondary),
        ),
    ))
}

/// Container 4: nested Flex + Grid dialog composition using GroupBox,
/// Separator, ProgressIndicator, and Button controls inside a vertical ScrollView.
fn nested_flex_grid_scene() -> View<Piece> {
    let status = node(
        1,
        Piece::Flex(Flex::row().weights([1, 0]).spacing(Space::S)),
    )
    .child(node(0, Piece::Label(Label::new("Precision: exact"))))
    .child(node(
        1,
        Piece::Label(
            Label::new("Ready")
                .size(FontSize::Small)
                .color(ColorToken::Accent),
        ),
    ));

    let details = node(
        0,
        Piece::Grid(
            Grid::weighted(&[1, 2])
                .with_name("Details")
                .col_gap(Space::M)
                .row_gap(Space::Xs),
        ),
    )
    .child(node(0, Piece::Label(Label::new("Mode"))))
    .child(node(1, Piece::Label(Label::new("Symbolic and numeric"))))
    .child(node(2, Piece::Label(Label::new("Scale"))))
    .child(node(3, Piece::Label(Label::new("Responsive tiers"))));

    let grouped = node(
        2,
        Piece::GroupBox(GroupBox::new("Display").spacing(Space::S)),
    )
    .child(details)
    .child(node(
        1,
        Piece::Progress(ProgressIndicator::steps("Verification", 3, 4)),
    ));

    let divider = node(3, Piece::Separator(Separator::horizontal()));

    let actions = node(4, Piece::Grid(Grid::weighted(&[1, 1]).col_gap(Space::S)))
        .child(node(0, Piece::Button(Button::new("Cancel").cancel())))
        .child(node(
            1,
            Piece::Button(Button::new("Apply").default_action()),
        ));

    let content = node(
        0,
        Piece::Stack(Stack::column().spacing(Space::M).padding(Space::M)),
    )
    .child(node(
        0,
        Piece::Label(Label::new("Settings").size(FontSize::Large)),
    ))
    .child(status)
    .child(grouped)
    .child(divider)
    .child(actions);

    node(0, Piece::Scroll(ScrollView::new(Axis::Y, "Dialog"))).child(content)
}

type MatrixCase = (&'static str, fn() -> View<Piece>, Option<&'static [usize]>);

#[test]
fn sixteen_cell_font_tier_and_container_matrix_is_overflow_free() -> Checked {
    let mut fonts = font_set()?;
    let containers: [MatrixCase; 4] = [
        ("grid", grid_scene, None),
        ("flex", flex_scene, Some(&[2])),
        ("fixed-height", fixed_height_scene, Some(&[1, 0])),
        ("nested-flex-grid", nested_flex_grid_scene, None),
    ];

    for (width, height) in VIEWPORTS {
        for contrast in [ContrastMode::Standard, ContrastMode::HighContrast] {
            for tier in FontTier::ALL {
                let tokens = Tokens::for_appearance(Appearance::new(contrast, tier));
                for (name, build_view, scroll_path) in containers {
                    let (ran, output) = Ran::first_with_tokens(
                        build_view(),
                        width,
                        height,
                        tokens,
                        Vec::new(),
                        &mut fonts,
                    )?;
                    assert!(
                        output.paint_errors.is_empty(),
                        "{name} ({contrast:?}, {tier:?}, {width}x{height}) paint errors: {:?}",
                        output.paint_errors
                    );
                    let laid = ran.laid()?;
                    let root = laid.boxes().first().ok_or("empty layout")?;
                    assert_eq!(
                        root.overflow,
                        Overflow::default(),
                        "{name} ({contrast:?}, {tier:?}, {width}x{height}) root overflowed: {:?}",
                        root.overflow
                    );
                    for laid_box in laid.boxes() {
                        assert!(
                            !laid_box.overflow.x,
                            "{name} ({contrast:?}, {tier:?}, {width}x{height}) box {:?} overflowed horizontally",
                            laid_box.widget
                        );
                    }
                    if let Some(path) = scroll_path {
                        let scroll_id = ran.control(path)?;
                        let scroll_box = laid
                            .boxes()
                            .iter()
                            .find(|b| b.widget == scroll_id)
                            .ok_or("scroll box missing")?;
                        let content_box = laid
                            .boxes()
                            .iter()
                            .find(|b| {
                                b.parent
                                    == Some(
                                        laid.boxes()
                                            .iter()
                                            .position(|x| x.widget == scroll_id)
                                            .unwrap(),
                                    )
                            })
                            .ok_or("scroll content box missing")?;
                        let range =
                            content_box.size.height().units() - scroll_box.size.height().units();
                        assert!(
                            range > 0,
                            "{name} ({contrast:?}, {tier:?}, {width}x{height}) expected scrollable range > 0, got {range}"
                        );
                        let offset = scroll_box.scroll.y;
                        assert!(
                            offset > Fx::ZERO && offset.units() <= range,
                            "{name} ({contrast:?}, {tier:?}, {width}x{height}) expected 0 < offset <= {range}, got {}",
                            offset.units()
                        );
                        let state = ran
                            .runtime
                            .tree()
                            .state(scroll_id)
                            .ok_or("missing scroll state")?;
                        assert_eq!(state.offset(), offset);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Renders all externalized shell UI messages under pseudo-localization
/// (`qps-ploc`, >= 35% expanded with Latin-1 accented characters) inside a
/// 640x360 viewport across every font tier and contrast mode, verifying zero
/// root overflow and zero horizontal overflow on any control.
#[test]
fn pseudo_localized_strings_lay_out_without_overflow_at_minimum_viewport() -> Checked {
    let mut fonts = font_set()?;
    let catalog = Catalog::builtin(Locale::QpsPloc).map_err(|e| e.to_string())?;

    let mut content = node(
        0,
        Piece::Stack(Stack::column().spacing(Space::S).padding(Space::M)),
    );
    for (idx, id) in MessageId::ALL.into_iter().enumerate() {
        let key = idx as u64;
        let text = match id {
            MessageId::CalcHistoryCount
            | MessageId::DisplayDigits
            | MessageId::MathFullDigits
            | MessageId::MathFullFactors
            | MessageId::MathFullLevels
            | MessageId::MathFullTerms
            | MessageId::MathOmittedDigits
            | MessageId::MathOmittedFactors
            | MessageId::MathOmittedLevels
            | MessageId::MathOmittedTerms => catalog
                .format_count(id, ("count", 42), &[])
                .map_err(|e| e.to_string())?,
            MessageId::HintArgument => catalog
                .format(
                    id,
                    &[
                        ("function", "rootn"),
                        ("number", "2"),
                        ("name", "n"),
                        ("explanation", "The principal nth root"),
                    ],
                )
                .map_err(|e| e.to_string())?,
            MessageId::HintCall => catalog
                .format(
                    id,
                    &[
                        ("signature", "sin(z)"),
                        ("explanation", "The sine of an angle in radians"),
                    ],
                )
                .map_err(|e| e.to_string())?,
            MessageId::PanelInTerminal => catalog
                .format(id, &[("command", ":diff <variable> <expression>")])
                .map_err(|e| e.to_string())?,
            MessageId::ProgressPercent => catalog
                .format(id, &[("percent", "75")])
                .map_err(|e| e.to_string())?,
            MessageId::NoteNotCopiedLong => catalog
                .format(id, &[("bytes", "4097"), ("limit", "4096")])
                .map_err(|e| e.to_string())?,
            MessageId::NoteLeftOut => catalog
                .format(id, &[("conditions", "if x != 1")])
                .map_err(|e| e.to_string())?,
            MessageId::NoteOperation => catalog
                .format(id, &[("operation", "Show Condition")])
                .map_err(|e| e.to_string())?,
            MessageId::ProgressStep => catalog
                .format(id, &[("current", "2"), ("total", "5")])
                .map_err(|e| e.to_string())?,
            _ => catalog.format(id, &[]).map_err(|e| e.to_string())?,
        };
        let child = match id {
            MessageId::DialogOk => node(key, Piece::Button(Button::new(text).default_action())),
            MessageId::CmdCancel | MessageId::DialogClose => {
                node(key, Piece::Button(Button::new(text).cancel()))
            }
            MessageId::CalcWindowTitle | MessageId::CalcHistoryTitle => {
                node(key, Piece::GroupBox(GroupBox::new(text)))
            }
            _ => node(key, Piece::Label(Label::new(text))),
        };
        content.push(child);
    }

    let scene = node(0, Piece::Scroll(ScrollView::new(Axis::Y, "Messages"))).child(content);

    for contrast in [ContrastMode::Standard, ContrastMode::HighContrast] {
        for tier in FontTier::ALL {
            let tokens = Tokens::for_appearance(Appearance::new(contrast, tier));
            let (ran, output) =
                Ran::first_with_tokens(scene.clone(), 640, 360, tokens, Vec::new(), &mut fonts)?;
            assert!(
                output.paint_errors.is_empty(),
                "pseudo-localized layout ({contrast:?}, {tier:?}) paint errors: {:?}",
                output.paint_errors
            );
            let laid = ran.laid()?;
            let root = laid.boxes().first().ok_or("empty layout")?;
            assert_eq!(
                root.overflow,
                Overflow::default(),
                "pseudo-localized root ({contrast:?}, {tier:?}) overflowed: {:?}",
                root.overflow
            );
            for laid_box in laid.boxes() {
                assert!(
                    !laid_box.overflow.x,
                    "pseudo-localized child {:?} ({contrast:?}, {tier:?}) overflowed horizontally",
                    laid_box.widget
                );
            }
        }
    }
    Ok(())
}
