//! Integration tests for Menu, Submenu, MenuRow (painted highlight pixels
//! and `from_command_state`), Modal Dialog (application vs system visual,
//! AccessKit, surface-binding, and revocation), modal/menu command isolation,
//! token-tier matrix rendering, and viewport-derived non-accumulating
//! ScrollView navigation.

mod support;

use kosmo_controls::{
    Button, Dialog, DialogKind, Menu, MenuRow, ScrollView, Separator, Stack, State,
};
use kosmo_platform::accesskit::{self, HasPopup, Role, Toggled};
use kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};
use kosmo_ui::{
    App, Appearance, Axis, CANCEL_JOB, ColorToken, Command as UiCommand, CommandId, CommandState,
    Context, ContrastMode, Control, DEFAULT_SCROLL_LINE_STEP, DIALOG_ACTIVATE, DISMISS_OVERLAY,
    DrawContext, EVALUATE_SELECTION, Event, FocusManager, FocusNode, FocusTree, FontTier, Handling,
    Input, Key, KeyMapProfile, Kind, LayoutInput, MenuItem, MenuModel, Message, Node, Out, PageId,
    PaintError, Phase, REDO, RegionId, Runtime, ScopeId, SizeToken, Stamp, SurfaceError, SurfaceId,
    TOKENS, Tokens, UNDO, View,
};
use support::{
    Checked, HEADER, NoJobs, Piece, Ran, SIX, SURFACE, dialog_app_scene, dialog_system_scene,
    draw_with_tokens, font_set, history, lay_out_and_draw, menu_row_view, menu_scene, node, px,
    scene, submenu_scene, system_dialog_fixture,
};

fn a11y_nodes(view: View<Piece>, width: u32, height: u32) -> Checked<Vec<accesskit::Node>> {
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(view, width, height, Vec::new(), &mut fonts)?;
    assert!(output.paint_errors.is_empty());
    let (_, update) = output
        .accessibility
        .into_iter()
        .next()
        .ok_or_else(|| "missing accessibility update".to_string())?;
    Ok(update.nodes.into_iter().map(|(_, n)| n).collect())
}

fn render_pixels_with_tokens(
    view: View<Piece>,
    width: u32,
    height: u32,
    tokens: Tokens,
) -> Checked<(Vec<u8>, kosmo_ui::LayoutTree)> {
    let mut fonts = font_set()?;
    let size = kosmo_platform::PixelSize::new(width, height)
        .ok_or_else(|| "non-zero render size".to_string())?;
    let mut app = support::Scene { view };
    let mut rt = Runtime::new();
    let out = rt.round(&mut app, Input::new(MonoTime::ZERO)).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, tokens).surface(SURFACE, size),
    );
    assert!(out.paint_errors.is_empty());
    let encoded = draw_with_tokens(&out, width, height, tokens, &mut fonts)?;
    let layout_tree = rt
        .layout(SURFACE)
        .ok_or_else(|| "missing layout tree".to_string())?
        .clone();
    Ok((encoded[HEADER..].to_vec(), layout_tree))
}

fn rgba_color(c: kosmo_render::Color) -> [u8; 4] {
    [c.red(), c.green(), c.blue(), c.alpha()]
}

fn count_pixels_in_box(
    pixels: &[u8],
    width: u32,
    height: u32,
    rect: (u32, u32, u32, u32),
    target: [u8; 4],
) -> usize {
    let (x0, y0, x1, y1) = rect;
    let mut count = 0_usize;
    for y in y0.min(height)..y1.min(height) {
        for x in x0.min(width)..x1.min(width) {
            let idx = ((y * width + x) * 4) as usize;
            if pixels[idx..idx + 4] == target {
                count += 1;
            }
        }
    }
    count
}

fn box_abs_rect(tree: &kosmo_ui::LayoutTree, index: usize) -> (u32, u32, u32, u32) {
    let boxes = tree.boxes();
    let mut cur = Some(index);
    let (mut x, mut y) = (0_i64, 0_i64);
    while let Some(i) = cur {
        let b = &boxes[i];
        x += i64::from(b.position.x.units());
        y += i64::from(b.position.y.units());
        cur = b.parent;
    }
    let b = &boxes[index];
    let x0 = (x / 64).max(0) as u32;
    let y0 = (y / 64).max(0) as u32;
    let x1 = ((x + i64::from(b.size.width().units())) / 64).max(0) as u32;
    let y1 = ((y + i64::from(b.size.height().units())) / 64).max(0) as u32;
    (x0, y0, x1, y1)
}

#[test]
fn menu_and_submenu_expose_expected_accesskit_roles_and_states() -> Checked {
    let nodes = a11y_nodes(menu_scene(), 200, 220)?;
    assert!(
        nodes
            .iter()
            .any(|n| n.role() == Role::Menu && n.label() == Some("Edit"))
    );
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Evaluate")
            && !n.is_disabled()
            && n.keyboard_shortcut() == Some("Enter")
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Cancel")
            && n.is_disabled()
            && n.keyboard_shortcut() == Some("Esc")
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItemCheckBox
            && n.label() == Some("Eval")
            && n.toggled() == Some(Toggled::True)
    }));
    assert!(nodes.iter().any(|n| n.role() == Role::Splitter));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Operation")
            && n.has_popup() == Some(HasPopup::Menu)
    }));

    let sub = a11y_nodes(submenu_scene(), 260, 150)?;
    assert_eq!(sub.iter().filter(|n| n.role() == Role::Menu).count(), 2);
    assert!(sub.iter().any(|n| {
        n.role() == Role::MenuItemCheckBox
            && n.label() == Some("Diff x")
            && n.toggled() == Some(Toggled::False)
    }));
    Ok(())
}

#[test]
fn menu_from_command_state_propagates_disabled_toggled_and_shortcut_to_accesskit() -> Checked {
    let op_eval = CommandId::new("calc", "OpEval", false);
    let op_diff = CommandId::new("calc", "OpDiff", false);
    let model = MenuModel::new(
        "Calculator",
        vec![
            MenuItem::action(
                CommandState::new(EVALUATE_SELECTION, "Evaluate")
                    .enabled(true)
                    .with_profile_shortcut(KeyMapProfile::Host, &[]),
            ),
            MenuItem::action(
                CommandState::new(CANCEL_JOB, "Cancel")
                    .enabled(false)
                    .with_profile_shortcut(KeyMapProfile::Host, &[]),
            ),
            MenuItem::action(
                CommandState::new(UNDO, "Undo")
                    .enabled(true)
                    .with_profile_shortcut(KeyMapProfile::Host, &[]),
            ),
            MenuItem::action(
                CommandState::new(REDO, "Redo")
                    .enabled(false)
                    .with_profile_shortcut(KeyMapProfile::Host, &[]),
            ),
            MenuItem::Separator,
            MenuItem::action(CommandState::new(op_eval, "Eval").checked(true)),
            MenuItem::action(CommandState::new(op_diff, "Diff x").checked(false)),
            MenuItem::submenu(
                "Operation",
                true,
                vec![MenuItem::action(
                    CommandState::new(op_eval, "Eval").checked(true),
                )],
            ),
        ],
    )
    .unwrap();

    let mut menu_view = node(0, Piece::Menu(Menu::new(model.title())));
    for (idx, item) in model.items().iter().enumerate() {
        let key = idx as u64;
        match item {
            MenuItem::Action(st) => {
                let row = MenuRow::from_command_state(st).highlighted(idx == 0);
                menu_view.push(menu_row_view(key, row));
            }
            MenuItem::Submenu { label, enabled, .. } => {
                menu_view.push(menu_row_view(
                    key,
                    MenuRow::submenu_trigger(label, *enabled),
                ));
            }
            MenuItem::Separator => {
                menu_view.push(node(key, Piece::Separator(Separator::horizontal())));
            }
        }
    }

    let nodes = a11y_nodes(menu_view, 240, 320)?;
    assert!(
        nodes
            .iter()
            .any(|n| n.role() == Role::Menu && n.label() == Some("Calculator"))
    );
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Evaluate")
            && !n.is_disabled()
            && n.keyboard_shortcut() == Some("Enter")
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Cancel")
            && n.is_disabled()
            && n.keyboard_shortcut() == Some("Esc")
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Undo")
            && !n.is_disabled()
            && n.keyboard_shortcut() == Some("Ctrl+Z")
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Redo")
            && n.is_disabled()
            && n.keyboard_shortcut() == Some("Ctrl+Y")
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItemCheckBox
            && n.label() == Some("Eval")
            && n.toggled() == Some(Toggled::True)
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItemCheckBox
            && n.label() == Some("Diff x")
            && n.toggled() == Some(Toggled::False)
    }));
    assert!(nodes.iter().any(|n| {
        n.role() == Role::MenuItem
            && n.label() == Some("Operation")
            && n.has_popup() == Some(HasPopup::Menu)
    }));
    Ok(())
}

fn first_descendant_of_kind(
    tree: &kosmo_ui::LayoutTree,
    ancestor: usize,
    kind: Kind,
) -> Option<usize> {
    let boxes = tree.boxes();
    for (idx, b) in boxes.iter().enumerate() {
        if b.kind != kind {
            continue;
        }
        let mut cur = b.parent;
        while let Some(p) = cur {
            if p == ancestor {
                return Some(idx);
            }
            cur = boxes[p].parent;
        }
    }
    None
}

#[test]
fn highlighted_menu_row_paints_accent_fill_and_visible_accent_text_in_both_contrast_modes()
-> Checked {
    for contrast in [ContrastMode::Standard, ContrastMode::HighContrast] {
        let tokens = Tokens::for_appearance(Appearance::new(contrast, FontTier::Standard));
        let accent = rgba_color(tokens.color(ColorToken::Accent));
        let accent_text = rgba_color(tokens.color(ColorToken::AccentText));
        assert_ne!(accent, accent_text);
        let inset_px = ((tokens.size(SizeToken::FocusRingWidth).units()
            + tokens.size(SizeToken::BorderWidth).units()
            + 63)
            / 64)
            .max(1) as u32;

        for (view, width, height, check_uniform_width) in [
            (menu_scene(), 200, 220, true),
            (submenu_scene(), 260, 150, false),
        ] {
            let (pixels, layout_tree) = render_pixels_with_tokens(view, width, height, tokens)?;
            let row_indices: Vec<usize> = layout_tree
                .boxes()
                .iter()
                .enumerate()
                .filter_map(|(i, b)| (b.kind == Kind::new("menu-row")).then_some(i))
                .collect();
            assert!(!row_indices.is_empty());
            for &idx in &row_indices {
                assert!(
                    layout_tree.boxes()[idx].draws,
                    "menu-row box {idx} must draw so highlight chrome paints"
                );
            }
            if check_uniform_width {
                let first_w = layout_tree.boxes()[row_indices[0]].size.width();
                for &idx in &row_indices {
                    assert_eq!(
                        layout_tree.boxes()[idx].size.width(),
                        first_w,
                        "every menu-row must stretch uniformly to the menu inner width"
                    );
                }
            }
            // First menu-row in both `menu_scene` and `submenu_scene` is highlighted.
            let (x0, y0, x1, y1) = box_abs_rect(&layout_tree, row_indices[0]);
            let interior = (
                x0.saturating_add(inset_px),
                y0.saturating_add(inset_px),
                x1.saturating_sub(inset_px),
                y1.saturating_sub(inset_px),
            );
            assert!(
                interior.2 > interior.0 && interior.3 > interior.1,
                "highlighted menu-row interior must be non-empty after insetting borders"
            );
            let accent_px = count_pixels_in_box(&pixels, width, height, interior, accent);
            let title_idx =
                first_descendant_of_kind(&layout_tree, row_indices[0], Kind::new("label"))
                    .expect("highlighted menu-row must contain a title label box");
            let title_rect = box_abs_rect(&layout_tree, title_idx);
            let label_px = count_pixels_in_box(&pixels, width, height, title_rect, accent_text);
            assert!(
                accent_px > 50,
                "expected Accent highlight fill inside inset menu-row ({contrast:?}), got {accent_px}"
            );
            assert!(
                label_px > 10,
                "expected visible AccentText glyph pixels inside title label box ({contrast:?}), got {label_px}"
            );
        }
    }
    Ok(())
}

#[test]
fn application_and_system_dialogs_differ_visually_and_in_accessibility_and_enforce_surface_binding()
-> Checked {
    assert_eq!(
        Dialog::application("Confirm Reset").dialog_kind(),
        DialogKind::Application
    );
    let (mut sm, cap) = system_dialog_fixture();
    let sys_dialog = Dialog::system(&cap, "System Notice");
    assert_eq!(sys_dialog.dialog_kind(), DialogKind::System);
    assert_eq!(sys_dialog.authorized_surface(), Some(SURFACE));
    assert_eq!(sys_dialog.validate_mount(SURFACE, &sm, Some(&cap)), Ok(()));
    assert_eq!(
        sys_dialog.validate_mount(SurfaceId::new(2), &sm, Some(&cap)),
        Err(SurfaceError::WrongRole)
    );
    assert_eq!(
        sys_dialog.validate_mount(SURFACE, &sm, None),
        Err(SurfaceError::PrivilegeRequired)
    );

    // Mounting a system dialog onto an unauthorized Main surface fails in Runtime::draw.
    let mut fonts = font_set()?;
    let main_surface = SurfaceId::new(2);
    let sz = kosmo_platform::PixelSize::new(240, 150).unwrap();
    let mut wrong_app = support::Scene {
        view: node(0, Piece::Dialog(sys_dialog.clone())),
    };
    let mut rt = Runtime::new();
    let wrong_out = rt
        .round(&mut wrong_app, Input::new(MonoTime::ZERO))
        .finish_with(
            &wrong_app,
            LayoutInput::new(&mut fonts, 0, TOKENS).surface(main_surface, sz),
        );
    assert!(wrong_out.frames.is_empty());
    assert!(
        wrong_out.accessibility.is_empty(),
        "unauthorized surface must not publish AlertDialog accessibility nodes"
    );
    assert_eq!(wrong_out.paint_errors.len(), 1);
    assert!(matches!(
        wrong_out.paint_errors[0],
        (s, PaintError::UnauthorizedSurface(_)) if s == main_surface
    ));

    // Revoking the overlay invalidates the cap across close/lost/clear.
    sm.on_surface_closed(SURFACE);
    assert_eq!(
        sm.validate_system_dialog_cap(&cap),
        Err(SurfaceError::PrivilegeRequired)
    );
    assert_eq!(
        sys_dialog.validate_mount(SURFACE, &sm, Some(&cap)),
        Err(SurfaceError::PrivilegeRequired)
    );

    let app_nodes = a11y_nodes(dialog_app_scene(), 240, 150)?;
    let sys_nodes = a11y_nodes(dialog_system_scene(), 240, 150)?;
    let app_root = app_nodes
        .iter()
        .find(|n| n.label() == Some("Confirm Reset"))
        .unwrap();
    let sys_root = sys_nodes
        .iter()
        .find(|n| n.label() == Some("System Notice"))
        .unwrap();

    assert_eq!(app_root.role(), Role::Dialog);
    assert!(app_root.is_modal());
    assert_eq!(app_root.role_description(), Some("application dialog"));

    assert_eq!(sys_root.role(), Role::AlertDialog);
    assert!(sys_root.is_modal());
    assert_eq!(sys_root.role_description(), Some("system dialog"));
    assert_ne!(app_root.role(), sys_root.role());
    assert_ne!(app_root.role_description(), sys_root.role_description());

    for nodes in [&app_nodes, &sys_nodes] {
        assert!(nodes.iter().any(|n| n.role() == Role::Group));
        assert!(nodes.iter().any(|n| n.role() == Role::Splitter));
        assert_eq!(nodes.iter().filter(|n| n.role() == Role::Button).count(), 2);
    }

    let (_, app_px) = lay_out_and_draw(scene("dialog-app")?, &mut fonts)?;
    let (_, sys_px) = lay_out_and_draw(scene("dialog-system")?, &mut fonts)?;
    assert_ne!(app_px, sys_px);
    Ok(())
}

#[derive(Clone, Debug)]
enum ModalPiece {
    Stack(Stack),
    Dialog(Dialog),
    Button(Button),
    Menu(Menu),
}

impl Control<ModalApp> for ModalPiece {
    type State = State;
    fn kind(&self) -> Kind {
        match self {
            ModalPiece::Stack(c) => Control::<ModalApp>::kind(c),
            ModalPiece::Dialog(c) => Control::<ModalApp>::kind(c),
            ModalPiece::Button(c) => Control::<ModalApp>::kind(c),
            ModalPiece::Menu(c) => Control::<ModalApp>::kind(c),
        }
    }
    fn bindings(&self) -> &'static [kosmo_ui::Binding] {
        match self {
            ModalPiece::Stack(c) => Control::<ModalApp>::bindings(c),
            ModalPiece::Dialog(c) => Control::<ModalApp>::bindings(c),
            ModalPiece::Button(c) => Control::<ModalApp>::bindings(c),
            ModalPiece::Menu(c) => Control::<ModalApp>::bindings(c),
        }
    }
    fn handle(
        &self,
        phase: Phase,
        command: &UiCommand,
        cx: &mut Context<'_, ModalApp, State>,
    ) -> Handling {
        match self {
            ModalPiece::Stack(c) => Control::<ModalApp>::handle(c, phase, command, cx),
            ModalPiece::Dialog(c) => Control::<ModalApp>::handle(c, phase, command, cx),
            ModalPiece::Button(c) => Control::<ModalApp>::handle(c, phase, command, cx),
            ModalPiece::Menu(c) => Control::<ModalApp>::handle(c, phase, command, cx),
        }
    }
    fn isolates_background_commands(&self) -> bool {
        match self {
            ModalPiece::Stack(c) => Control::<ModalApp>::isolates_background_commands(c),
            ModalPiece::Dialog(c) => Control::<ModalApp>::isolates_background_commands(c),
            ModalPiece::Button(c) => Control::<ModalApp>::isolates_background_commands(c),
            ModalPiece::Menu(c) => Control::<ModalApp>::isolates_background_commands(c),
        }
    }
    fn layout(&self, state: &State) -> Node<'_> {
        match self {
            ModalPiece::Stack(c) => Control::<ModalApp>::layout(c, state),
            ModalPiece::Dialog(c) => Control::<ModalApp>::layout(c, state),
            ModalPiece::Button(c) => Control::<ModalApp>::layout(c, state),
            ModalPiece::Menu(c) => Control::<ModalApp>::layout(c, state),
        }
    }
    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        match self {
            ModalPiece::Stack(c) => Control::<ModalApp>::draw(c, cx),
            ModalPiece::Dialog(c) => Control::<ModalApp>::draw(c, cx),
            ModalPiece::Button(c) => Control::<ModalApp>::draw(c, cx),
            ModalPiece::Menu(c) => Control::<ModalApp>::draw(c, cx),
        }
    }
}

#[derive(Default)]
struct ModalApp {
    commands: Vec<CommandId>,
    dialog_open: bool,
}

impl App for ModalApp {
    type Message = CommandId;
    type Control = ModalPiece;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        if let Message::Own(id) = message {
            self.commands.push(id);
            if id == DISMISS_OVERLAY {
                self.dialog_open = false;
            }
        }
    }

    fn view(&self) -> View<ModalPiece> {
        View::new(Key::new(0), ModalPiece::Stack(Stack::column()))
            .child(View::new(
                Key::new(1),
                ModalPiece::Button(Button::new("Opener")),
            ))
            .child(
                View::new(
                    Key::new(2),
                    ModalPiece::Dialog(Dialog::application("Confirm")),
                )
                .child(View::new(
                    Key::new(3),
                    ModalPiece::Button(Button::new("OK").default_action()),
                ))
                .child(View::new(
                    Key::new(4),
                    ModalPiece::Button(Button::new("Cancel").cancel()),
                )),
            )
            .child(View::new(Key::new(5), ModalPiece::Menu(Menu::new("Edit"))))
            .region()
            .focused()
    }

    fn command(&self, command: &UiCommand) -> Option<CommandId> {
        Some(command.id)
    }
}

#[test]
fn modal_dialog_activates_button_blocks_background_commands_and_dismisses_on_cancel_round() {
    let (mut rt, mut app) = (
        Runtime::new(),
        ModalApp {
            commands: Vec::new(),
            dialog_open: true,
        },
    );
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn {
        surface: SURFACE,
        stamp,
    });
    rt.round(&mut app, init).finish(&app);

    let root = rt.tree().root().unwrap();
    let ch = rt.tree().children(root).to_vec();
    let (opener, dialog_root, menu_root) = (ch[0], ch[1], ch[2]);
    let dch = rt.tree().children(dialog_root).to_vec();
    let (btn_ok, btn_cancel) = (dch[0], dch[1]);

    let (mp, ms, dp, ds) = (
        PageId::new(1),
        ScopeId::new(1),
        PageId::new(2),
        ScopeId::new(2),
    );
    let (rm, rd) = (RegionId::new(1), RegionId::new(2));
    let mut ftree = FocusTree::new();
    for n in [
        FocusNode::new(root, Key::new(0), None, mp, rm, ms).with_focusable(false),
        FocusNode::new(opener, Key::new(1), Some(root), mp, rm, ms),
        FocusNode::new(dialog_root, Key::new(2), Some(root), dp, rd, ds).with_focusable(false),
        FocusNode::new(btn_ok, Key::new(3), Some(dialog_root), dp, rd, ds),
        FocusNode::new(btn_cancel, Key::new(4), Some(dialog_root), dp, rd, ds),
        FocusNode::new(menu_root, Key::new(5), Some(root), mp, rm, ms),
    ] {
        ftree.push(n).unwrap();
    }
    let mut mgr = FocusManager::new(mp, ms, stamp);
    mgr.request_focus(&ftree, root, opener).unwrap();
    rt.attach_focus_nav(SURFACE, ftree, mgr);

    rt.enter_modal_dialog(SURFACE, dp, ds, dialog_root)
        .unwrap()
        .unwrap();
    assert_eq!(rt.focus_manager(SURFACE).unwrap().focused(), Some(btn_ok));

    let send_key = |rt: &mut Runtime<ModalApp>,
                    app: &mut ModalApp,
                    usage: u16,
                    meaning: KeyMeaning,
                    mods: ModSet,
                    t: u64| {
        let mut inp = Input::new(MonoTime::from_nanos(t));
        inp.events.push(Event::Key {
            surface: SURFACE,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, usage),
                meaning,
                mods,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(t),
                synthetic: false,
            },
        });
        rt.round(app, inp).finish(app)
    };

    // Background Ctrl+Z and Up must NOT leak to App::command during modal dialog.
    send_key(
        &mut rt,
        &mut app,
        0x1d,
        KeyMeaning::Char('z'),
        ModSet::from_bits(0x01),
        10,
    );
    send_key(
        &mut rt,
        &mut app,
        0x52,
        KeyMeaning::Named(NamedKey::UP),
        ModSet::EMPTY,
        11,
    );
    assert!(
        app.commands.is_empty(),
        "background keys leaked during modal dialog: {:?}",
        app.commands
    );

    // Execute (Enter) activates the focused dialog button via DIALOG_ACTIVATE,
    // NOT background EVALUATE_SELECTION.
    send_key(
        &mut rt,
        &mut app,
        0x28,
        KeyMeaning::Named(NamedKey::EXECUTE),
        ModSet::EMPTY,
        12,
    );
    assert_eq!(app.commands, [DIALOG_ACTIVATE]);
    assert_eq!(rt.tree().state(btn_ok).unwrap().activations(), 1);

    // Cancel (Esc) via rt.round closes the modal dialog trap and restores focus
    // to the opener control.
    let gen_before_cancel = rt.region_gen(SURFACE);
    send_key(
        &mut rt,
        &mut app,
        0x29,
        KeyMeaning::Named(NamedKey::CANCEL),
        ModSet::EMPTY,
        13,
    );
    assert!(!app.dialog_open);
    assert_eq!(app.commands, [DIALOG_ACTIVATE, DISMISS_OVERLAY]);
    assert_eq!(rt.tree().state(dialog_root).unwrap().dismissals(), 1);
    assert_eq!(rt.focus_manager(SURFACE).unwrap().focused(), Some(opener));
    assert_eq!(rt.focus_manager(SURFACE).unwrap().permitted_root(), None);
    assert!(rt.region_gen(SURFACE) > gen_before_cancel);

    // Open menu also isolates unrelated keys (Ctrl+Z, 'x') from background app.
    app.commands.clear();
    rt.request_focus(SURFACE, root, menu_root).unwrap();
    send_key(
        &mut rt,
        &mut app,
        0x1d,
        KeyMeaning::Char('z'),
        ModSet::from_bits(0x01),
        20,
    );
    send_key(
        &mut rt,
        &mut app,
        0x1b,
        KeyMeaning::Char('x'),
        ModSet::EMPTY,
        21,
    );
    assert!(
        app.commands.is_empty(),
        "unrelated keys leaked through open Menu: {:?}",
        app.commands
    );

    // Re-enter modal dialog, move focus to the Cancel button, and press Enter:
    // ButtonKind::Cancel must exit the modal trap and translate the application
    // command to DISMISS_OVERLAY rather than DIALOG_ACTIVATE.
    app.dialog_open = true;
    app.commands.clear();
    rt.request_focus(SURFACE, root, opener).unwrap();
    rt.enter_modal_dialog(SURFACE, dp, ds, dialog_root)
        .unwrap()
        .unwrap();
    rt.request_focus(SURFACE, dialog_root, btn_cancel).unwrap();
    assert_eq!(
        rt.focus_manager(SURFACE).unwrap().focused(),
        Some(btn_cancel)
    );
    let gen_before_btn_cancel = rt.region_gen(SURFACE);
    send_key(
        &mut rt,
        &mut app,
        0x28,
        KeyMeaning::Named(NamedKey::EXECUTE),
        ModSet::EMPTY,
        30,
    );
    assert!(!app.dialog_open);
    assert_eq!(app.commands, [DISMISS_OVERLAY]);
    assert_eq!(rt.tree().state(btn_cancel).unwrap().activations(), 1);
    assert_eq!(rt.focus_manager(SURFACE).unwrap().focused(), Some(opener));
    assert_eq!(rt.focus_manager(SURFACE).unwrap().permitted_root(), None);
    assert!(rt.region_gen(SURFACE) > gen_before_btn_cancel);
}

#[test]
fn menus_and_dialogs_render_cleanly_across_all_font_tiers_and_contrast_modes() -> Checked {
    let mut fonts = font_set()?;
    let size = kosmo_platform::PixelSize::new(640, 360).unwrap();
    let cases = [
        menu_scene(),
        submenu_scene(),
        dialog_app_scene(),
        dialog_system_scene(),
    ];
    for tier in FontTier::ALL {
        for contrast in [ContrastMode::Standard, ContrastMode::HighContrast] {
            let tokens = Tokens::for_appearance(Appearance::new(contrast, tier));
            for view in &cases {
                let mut app = support::Scene { view: view.clone() };
                let mut rt = Runtime::new();
                let out = rt.round(&mut app, Input::new(MonoTime::ZERO)).finish_with(
                    &app,
                    LayoutInput::new(&mut fonts, 0, tokens).surface(SURFACE, size),
                );
                assert!(out.paint_errors.is_empty());
                assert_eq!(out.frames.len(), 1);
            }
        }
    }
    Ok(())
}

#[test]
fn scroll_view_uses_viewport_page_step_clamps_without_accumulation_and_clears_stale_request()
-> Checked {
    struct ScrollTestApp {
        request: Fx,
        items: Vec<&'static str>,
    }
    impl App for ScrollTestApp {
        type Message = Fx;
        type Control = Piece;
        type Port = NoJobs;
        fn update(&mut self, msg: Message<Self>, _: &mut Out<Self>) {
            if let Message::Own(req) = msg {
                self.request = req;
            }
        }
        fn view(&self) -> View<Piece> {
            node(
                0,
                Piece::Scroll(ScrollView::new(Axis::Y, "History").request(self.request)),
            )
            .child(history(&self.items))
            .region()
            .focused()
        }
        fn command(&self, cmd: &UiCommand) -> Option<Fx> {
            match cmd.text {
                Some('a') => Some(px(40)),
                Some('0') => Some(Fx::ZERO),
                _ => None,
            }
        }
    }

    let mut fonts = font_set()?;
    let items: Vec<&'static str> = SIX.iter().chain(SIX.iter()).copied().collect();
    let (mut app, mut rt) = (
        ScrollTestApp {
            request: Fx::ZERO,
            items,
        },
        Runtime::new(),
    );
    let viewport_h = 50_u32;
    let viewport_step = px(viewport_h as i32);
    let size = kosmo_platform::PixelSize::new(120, viewport_h).unwrap();
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));

    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn {
        surface: SURFACE,
        stamp,
    });
    rt.round(&mut app, init).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, size),
    );
    let scroll_id = rt.tree().root().unwrap();
    assert_eq!(
        rt.tree().state(scroll_id).unwrap().viewport(),
        viewport_step
    );

    let step = |rt: &mut Runtime<ScrollTestApp>,
                fonts: &mut kosmo_text::FontSet,
                app: &mut ScrollTestApp,
                meaning: KeyMeaning,
                action: KeyAction,
                t: u64|
     -> Fx {
        let mut inp = Input::new(MonoTime::from_nanos(t));
        inp.events.push(Event::Key {
            surface: SURFACE,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x51),
                meaning,
                mods: ModSet::EMPTY,
                action,
                time: MonoTime::from_nanos(t),
                synthetic: false,
            },
        });
        rt.round(app, inp).finish_with(
            app,
            LayoutInput::new(fonts, 0, TOKENS).surface(SURFACE, size),
        );
        rt.tree()
            .state(scroll_id)
            .copied()
            .unwrap_or_else(State::default)
            .offset()
    };

    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::DOWN),
            KeyAction::Press,
            1
        ),
        DEFAULT_SCROLL_LINE_STEP
    );
    let two_lines = DEFAULT_SCROLL_LINE_STEP
        .checked_add(DEFAULT_SCROLL_LINE_STEP)
        .unwrap();
    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::DOWN),
            KeyAction::Repeat,
            2
        ),
        two_lines
    );
    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::UP),
            KeyAction::Press,
            3
        ),
        DEFAULT_SCROLL_LINE_STEP
    );
    // Page step must equal laid-out viewport extent (50 px), NOT hardcoded 64 px!
    let line_plus_page = DEFAULT_SCROLL_LINE_STEP.checked_add(viewport_step).unwrap();
    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::PAGE_DOWN),
            KeyAction::Press,
            4
        ),
        line_plus_page
    );
    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::PAGE_UP),
            KeyAction::Press,
            5
        ),
        DEFAULT_SCROLL_LINE_STEP
    );

    let mut max_offset = Fx::ZERO;
    for i in 0..25_u64 {
        max_offset = step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::PAGE_DOWN),
            KeyAction::Press,
            10 + i,
        );
    }
    assert!(max_offset > Fx::ZERO);
    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::UP),
            KeyAction::Press,
            50
        ),
        max_offset.checked_sub(DEFAULT_SCROLL_LINE_STEP).unwrap()
    );

    // Same-round multi-key burst past the end (5 PageDown + 1 Up in one round)
    // must also clamp immediately at max_offset without accumulating debt.
    let mut burst = Input::new(MonoTime::from_nanos(55));
    for k in 0..5_u64 {
        burst.events.push(Event::Key {
            surface: SURFACE,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x4E),
                meaning: KeyMeaning::Named(NamedKey::PAGE_DOWN),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(55 + k),
                synthetic: false,
            },
        });
    }
    burst.events.push(Event::Key {
        surface: SURFACE,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x52),
            meaning: KeyMeaning::Named(NamedKey::UP),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(60),
            synthetic: false,
        },
    });
    rt.round(&mut app, burst).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, size),
    );
    assert_eq!(
        rt.tree().state(scroll_id).unwrap().offset(),
        max_offset.checked_sub(DEFAULT_SCROLL_LINE_STEP).unwrap()
    );

    // Changing incoming view request (0 -> 40 -> 0) must clear stale keyboard
    // requested offset so returning to 0 lands at 0, not the old keyboard offset.
    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Char('a'),
            KeyAction::Press,
            60
        ),
        px(40)
    );
    assert_eq!(
        step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Char('0'),
            KeyAction::Press,
            61
        ),
        Fx::ZERO
    );

    let mut top = max_offset;
    for i in 0..10_u64 {
        top = step(
            &mut rt,
            &mut fonts,
            &mut app,
            KeyMeaning::Named(NamedKey::PAGE_UP),
            KeyAction::Press,
            70 + i,
        );
    }
    assert_eq!(top, Fx::ZERO);
    Ok(())
}
