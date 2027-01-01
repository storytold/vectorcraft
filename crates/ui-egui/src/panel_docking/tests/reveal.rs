//! A command that opens a panel to work in brings the panel into view: in front of an open flyout and of other floating
//! panels, out of a minimized group, and while Tab or Shift+Tab hides the panels.

use egui::accesskit::Role;

use super::*;

const INSPECTOR: &str = crate::addons::pathtools::ID;
const LEARN: &str = crate::panels::learn::ID;
const RETYPE: &str = crate::panels::retype::ID;

/// A point that the windows of [`float_over_point`] lie over.
const POINT: Pos2 = pos2(700.0, 400.0);

/// Floats `panel` over [`POINT`] and returns the layer that its window is drawn in.
fn float_over_point(h: &mut Harness, panel: &str) -> egui::LayerId {
    h.app.run("window.panel.float", json!({"panel": panel, "x": 500, "y": 200, "width": 300, "height": 500})).unwrap();
    h.frames(3);
    h.ctx.layer_id_at(POINT).expect("a window lies over the point")
}

/// Opens the flyout of `panel`, which is in a column collapsed to icons.
fn open_flyout(h: &mut Harness, panel: &str) {
    h.app.run("window.panel.activate", json!({"panel": panel})).unwrap();
    h.frames(3);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some(panel), "the flyout is open");
}

/// Docks `panel` in front of Layers in the expanded column.
fn dock_in_front(h: &mut Harness, panel: &str) {
    h.app.run("window.panel.dock", json!({"panel": panel, "anchor": "layers"})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": panel})).unwrap();
    h.frames(3);
}

/// Hides the panels as Tab does and shows the ones docked on the right as the pointer at that edge does.
fn hide_and_peek(h: &mut Harness) {
    h.hide_panels(ChromeToggle::Panels);
    h.app.run("window.panels.peek", json!({"side": "right"})).unwrap();
    h.frames(3);
}

/// Runs `commands` as a bar or a panel runs them while the shell of the main window draws.
fn in_pass<T>(h: &mut Harness, commands: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
    begin_shell_pass(&mut h.app, &h.ctx);
    let answer = commands(&mut h.app);
    end_shell_pass(&mut h.app);
    answer
}

/// Runs `command` as a panel runs it while the dock draws, and then applies the changes to the layout that it asked for, as
/// the dock does at the end of its pass.
fn in_dock_pass(h: &mut Harness, command: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String>) -> Result<Vec<String>, String> {
    craft::ui::docking::open_requests::<String>(&h.ctx);
    let answer = command(&mut h.app);
    let requested = craft::ui::docking::close_requests::<String>(&h.ctx);
    assert!(answer.is_ok() && !requested.is_empty(), "the change waits for the pass to end: {answer:?}");
    let reveal = h.app.dock_rt.reveal.take();
    apply_requested(&mut h.app, requested, reveal)
}

/// A harness with a selected rectangle.
fn with_selection() -> Harness {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40})).unwrap();
    h.frames(3);
    h
}

/// Docks `panel` in a column collapsed to icons and closes it.
fn close_from_icons(h: &mut Harness, panel: &str) {
    h.app.run("window.panel.dock", json!({"panel": panel, "icon": true})).unwrap();
    h.app.run("window.panel.close", json!({"panel": panel})).unwrap();
    h.frames(3);
}

/// `window.focusSelectionProperties`, which gives the Rotate field of Properties the keyboard.
fn focus_properties(app: &mut VectorcraftApp) -> Result<Value, String> {
    app.run("window.focusSelectionProperties", json!({}))
}

fn rotate_focused(h: &Harness) -> bool {
    h.focused_node().and_then(|node| node.label()) == Some("Rotate")
}

/// A panel that floats already comes in front of the panel that covers it, and the open flyout, which can lie over it,
/// closes.
#[test]
fn a_command_shows_its_floating_panel_over_an_open_flyout() {
    for (command, params, panel) in [
        ("ui.retype", json!({}), RETYPE),
        (crate::addons::pathtools::corner::COMMAND, json!({}), INSPECTOR),
        ("window.learn", json!({"show": true}), LEARN),
    ] {
        let mut h = Harness::new();
        let window = float_over_point(&mut h, panel);
        assert_ne!(float_over_point(&mut h, "swatches"), window, "Swatches covers {panel}");
        open_flyout(&mut h, "color");
        assert!(visible(&h.app, panel), "{panel} is open");
        h.app.run(command, params).unwrap();
        assert_eq!(h.app.ui.open_panel, None, "{command} closes the flyout");
        h.frames(3);
        assert_eq!(h.ctx.layer_id_at(POINT), Some(window), "{command} brings {panel} to the front");
    }
}

/// A flyout opens towards the canvas, over the columns on that side of its icons. It closes for a panel in such a column. It
/// stays open for one between the icons and the window edge and for one docked on the other side of the canvas, however far
/// in.
#[test]
fn the_flyout_closes_for_a_docked_panel_under_it() {
    let mut h = Harness::new();
    h.app.run("window.panel.dock", json!({"panel": "layers", "column": true})).unwrap();
    for panel in ["swatches", "brushes"] {
        h.app.run("window.panel.dock", json!({"panel": panel, "side": "Start"})).unwrap();
    }
    h.frames(3);
    let layout = h.layout();
    let columns: Vec<bool> = end_columns(&layout).iter().map(|column| column.iconic).collect();
    assert_eq!(columns, [false, true, false], "Layers is in a column between the icons and the canvas");
    assert_eq!(column_of(&layout, "brushes").and_then(|(slot, _)| slot), Some((DockEdge::Start, 2)), "Tools and Swatches are further out");
    for (panel, flyout) in [("properties", Some("color")), ("brushes", Some("color")), ("layers", None)] {
        open_flyout(&mut h, "color");
        reveal_panel(&mut h.app, panel).unwrap();
        assert_eq!(h.app.ui.open_panel.as_deref(), flyout, "{panel}");
    }
}

/// A panel that is in front of a group minimized to its title bar shows its content.
#[test]
fn a_command_opens_the_minimized_group_of_its_panel() {
    let mut h = Harness::new();
    dock_in_front(&mut h, RETYPE);
    h.app.run("window.panel.minimize", json!({"panel": RETYPE, "minimized": true})).unwrap();
    h.frames(3);
    assert!(!visible(&h.app, RETYPE));
    h.app.run("ui.retype", json!({})).unwrap();
    h.frames(3);
    assert!(panel_body_shown(&h.app, RETYPE), "the panel shows its content");
}

/// Flattener Preview, which was never opened, floats, and Pattern Options, which was closed, comes back to its column of
/// icons with its flyout open. Make, Edit Pattern, and Swatch Options all open Pattern Options.
#[test]
fn flattener_preview_and_pattern_options_open_when_they_are_closed() {
    let flattener = crate::panels::flattener_preview::ID;
    let options = "patternOptions";
    let close_options = |h: &mut Harness| {
        h.app.run("window.panel.close", json!({"panel": options})).unwrap();
        h.frames(3);
        assert!(h.hidden(options) && !visible(&h.app, options), "Pattern Options is closed");
    };
    let mut h = with_selection();
    assert!(!h.layout().contains(&flattener.to_owned()), "Flattener Preview was never opened");
    h.app.run("ui.flattenerPreview", json!({})).unwrap();
    assert!(visible(&h.app, flattener), "Flattener Preview shows");

    close_options(&mut h);
    crate::menus::invoke(&mut h.app, "object.pattern.make", json!({"name": "Dots"}));
    assert!(visible(&h.app, options), "the menu command shows Pattern Options");
    h.app.run("object.pattern.done", json!({})).unwrap();
    close_options(&mut h);
    crate::menus::invoke(&mut h.app, "object.pattern.edit", json!({"name": "Dots"}));
    assert!(visible(&h.app, options), "Edit Pattern shows Pattern Options");
    h.app.run("object.pattern.done", json!({})).unwrap();
    close_options(&mut h);
    crate::dialogs::swatch_options::open(&mut h.app, "Dots").unwrap();
    assert!(visible(&h.app, options), "Swatch Options shows Pattern Options");
}

/// The Control bar draws before the dock and stays while Shift+Tab hides the panels. A click on its label of a placed image
/// shows the panels again with Links in view: its flyout open, or its floating window in front of the one that covered it.
/// So does a click whose release comes in the pass in which the key hides them.
#[test]
fn a_control_bar_link_shows_its_panel_while_shift_tab_hides_the_panels() {
    let links = crate::panels::links::ID;
    let with_image = || {
        let mut h = Harness::new();
        h.app.ui.control_bar = true;
        let data = vectorcraft_format::base64_encode(&crate::tests_sysclip::blue_png());
        h.app.run("file.place", json!({"name": "blue.png", "dataBase64": data, "link": false})).unwrap();
        h.app.select_tool("selection");
        h.frames(3);
        h
    };
    let label = |h: &Harness| h.named("Embedded", Role::Link).expect("the Control bar labels the image").center();

    for hides_during_the_click in [false, true] {
        let mut h = with_image();
        h.app.run("window.panel.dock", json!({"panel": links, "icon": true})).unwrap();
        h.app.ui.open_panel = None;
        h.frames(3);
        if hides_during_the_click {
            let at = label(&h);
            h.frame(vec![Event::PointerMoved(at), button(at, true)]);
            request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
            h.frame(vec![button(at, false)]);
        } else {
            h.hide_panels(ChromeToggle::PanelsKeepTools);
            let at = label(&h);
            h.click(at);
        }
        h.frames(3);
        assert!(panels_shown(&h.app), "the panels show again");
        assert_eq!(h.app.ui.open_panel.as_deref(), Some(links), "the flyout is open");
    }

    let mut h = with_image();
    let window = float_over_point(&mut h, links);
    assert_ne!(float_over_point(&mut h, "swatches"), window, "Swatches covers Links");
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    let at = label(&h);
    h.click(at);
    h.frames(3);
    assert!(panels_shown(&h.app), "the panels show again");
    assert_eq!(h.ctx.layer_id_at(POINT), Some(window), "Links is in front");
}

/// A request to show Properties keeps it visible when Tab or Shift+Tab is about to hide it.
#[test]
fn revealing_a_panel_cancels_a_queued_hide() {
    for command in ["window.dock", "window.panels"] {
        let mut h = Harness::new();
        assert!(visible(&h.app, "properties"));
        assert_eq!(h.app.run(command, json!({})).unwrap(), json!(false));
        reveal_panel(&mut h.app, "properties").unwrap();
        h.frames(3);
        assert!(panel_body_shown(&h.app, "properties"), "Properties stays visible after {command}");
    }
}

/// Show or Hide Panels, with and without the tools, picked from a menu hides the panels in the next frame. A command that
/// shows a panel before that frame keeps them in view.
#[test]
fn a_show_command_cancels_a_hide_picked_from_a_menu() {
    use craft::ui::runtime::commands::{ChromeCommand, CommandSet as _, FireSource, fire};

    for hide in ChromeCommand::ALL {
        for show in [false, true] {
            let mut h = Harness::new();
            h.time += 0.05;
            let input = egui::RawInput { time: Some(h.time), screen_rect: Some(h.screen), ..Default::default() };
            crate::testing::part_frame(&mut h.app, &h.ctx, input, |app, ui| {
                fire(ui.ctx(), CommandRef::new(hide.id()), FireSource::Menu);
                app.tick(ui.ctx());
                app.ui(ui);
            });
            assert!(panels_shown(&h.app), "{hide:?}: the panels hide in the next frame");
            if show {
                let command = show_command("properties");
                h.app.run(&command.id, command.params).unwrap();
            }
            h.frames(3);
            assert_eq!(panels_shown(&h.app), show, "{hide:?}");
        }
    }
}

/// The command of a row that says Show leaves its panel in view: a floating panel comes in front of the one that covers it,
/// an open flyout stays open, and a closed panel opens.
#[test]
fn a_show_command_never_hides_its_panel() {
    let show = |h: &mut Harness, panel: &str| {
        let command = show_command(panel);
        h.app.run(&command.id, command.params).unwrap();
        h.frames(3);
        assert!(panel_body_shown(&h.app, panel), "{panel} is in view");
    };
    let mut h = Harness::new();
    let window = float_over_point(&mut h, INSPECTOR);
    assert_ne!(float_over_point(&mut h, "swatches"), window, "Swatches covers the Anchor Inspector");
    for _ in 0..2 {
        show(&mut h, INSPECTOR);
        assert_eq!(h.ctx.layer_id_at(POINT), Some(window), "the Anchor Inspector is in front");
    }
    open_flyout(&mut h, "color");
    show(&mut h, "color");
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("color"), "the flyout stays open");
    h.app.run("window.panel.close", json!({"panel": INSPECTOR})).unwrap();
    h.frames(3);
    assert!(!visible(&h.app, INSPECTOR));
    show(&mut h, INSPECTOR);
}

/// A row of Object › Plug-ins that is named after its panel hides the panel while its check mark shows, also a docked one,
/// and shows it again.
#[test]
fn an_add_on_row_shows_and_hides_its_panel() {
    const UNITS: &str = crate::addons::units::ID;
    let mut h = Harness::new();
    dock_in_front(&mut h, UNITS);
    for shown in [true, false] {
        let rows = crate::menus::menu_entries(&h.app);
        let row = rows.iter().find(|row| row.label == "Unit Converter Panel").expect("the row is in the menu");
        let command = row.command.as_deref().expect("the row runs a command");
        assert_eq!(crate::menus::checked(&h.app, command, &row.params), Some(shown), "the check mark");
        h.app.run(command, row.params.clone()).unwrap();
        h.frames(3);
        assert_eq!(visible(&h.app, UNITS), !shown);
    }
}

/// A strip torn off the toolbar, which Shift+Tab leaves on the screen, comes in front of the Tools panel that covers it when
/// Learn marks a tool on it. The panels stay hidden.
#[test]
fn a_covered_strip_comes_to_the_front_while_shift_tab_hides_the_panels() {
    let mut h = Harness::new();
    h.app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
    h.frames(3);
    let strip = crate::toolbar::strip_id(&crate::toolbar::Owner::Tools, "pen");
    let corner = floating_window(&h.layout(), &strip).expect("the strip floats").rect.min;
    let on_the_strip = corner + vec2(12.0, 40.0);
    let window = h.ctx.layer_id_at(on_the_strip);
    h.app.run("window.panel.float", json!({"panel": crate::toolbar::TOOLS, "x": corner.x, "y": corner.y})).unwrap();
    h.frames(3);
    assert_ne!(h.ctx.layer_id_at(on_the_strip), window, "the Tools panel covers the strip");
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    h.app.run("learn.locateTool", json!({"tool": "addAnchor"})).unwrap();
    h.frames(3);
    assert_eq!(h.ctx.layer_id_at(on_the_strip), window, "the strip is in front");
    assert!(!panels_shown(&h.app), "the panels stay hidden");
}

/// Over the full-screen canvas Shift+Tab hides a floating strip with the panels and leaves the docked Tools panel. Marking a
/// tool on the Tools panel leaves them hidden, and marking one on the strip shows them again with the strip.
#[test]
fn a_strip_that_shift_tab_hides_in_full_screen_shows_with_the_panels() {
    let strip = crate::toolbar::strip_id(&crate::toolbar::Owner::Tools, "pen");
    for (tool, shown) in [("gradient", false), ("addAnchor", true)] {
        for applied in [false, true] {
            let mut h = Harness::new();
            h.app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
            for (command, params) in [("view.screenMode", json!({"mode": 2})), ("window.dock", json!({}))] {
                h.app.run(command, params).unwrap();
                h.frames(3);
            }
            h.app.run("window.panels", json!({})).unwrap();
            if applied {
                h.frames(3);
            }
            h.app.run("learn.locateTool", json!({"tool": tool})).unwrap();
            h.frames(3);
            assert_eq!(visible(&h.app, &strip), shown, "{tool} (Shift+Tab applied before locate: {applied}): the strip");
            assert_eq!(inspect(&h.app, &h.ctx)["panelsShown"], json!(shown), "{tool} (Shift+Tab applied before locate: {applied}): the panels");
        }
    }
}

/// In Full Screen Mode Tab shows the bars and the panels, and Shift+Tab then hides the panels beside the bars. No window edge
/// shows them there. A command shows them again with its own in view, and Window › Learn takes a floating panel hidden this
/// way for hidden.
#[test]
fn a_command_shows_the_panels_that_shift_tab_hides_in_full_screen() {
    let mut h = Harness::new();
    float_over_point(&mut h, LEARN);
    h.app.run("view.screenMode", json!({"mode": 2})).unwrap();
    h.frames(3);
    request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::Panels);
    h.frames(3);
    for (command, params, panel) in [
        ("window.focusSelectionProperties", json!({}), "properties"),
        ("window.panel.activate", json!({"panel": "color"}), "color"),
        ("window.learn", json!({}), LEARN),
    ] {
        h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40})).unwrap();
        request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
        h.frames(3);
        assert!(!visible(&h.app, panel) && visible(&h.app, crate::toolbar::TOOLS), "Shift+Tab hides {panel} and keeps the tools");
        assert_eq!(inspect(&h.app, &h.ctx)["panelsShown"], json!(false));
        assert_eq!(h.app.run("window.panels.peek", json!({"side": "right"})), Err(peek::BARS_SHOW.to_owned()));
        h.app.run(command, params).unwrap();
        h.frames(3);
        assert!(visible(&h.app, panel) && panel_body_shown(&h.app, panel), "{command} shows {panel}");
        assert_eq!(inspect(&h.app, &h.ctx)["panelsShown"], json!(true));
    }
}

/// What a command takes to be in view while the window draws and Shift+Tab hides the panels: the tool rails, which stay, and
/// the panels of a revealed edge. Showing one of those leaves the other panels hidden.
#[test]
fn tool_rails_and_panels_at_a_revealed_edge_are_in_view_during_the_pass() {
    let mut h = Harness::new();
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    let show_properties = |h: &mut Harness| {
        let seen = in_pass(h, |app| {
            let seen = (visible(app, crate::toolbar::TOOLS), visible(app, "properties"));
            reveal_panel(app, "properties").unwrap();
            seen
        });
        h.frames(3);
        (seen, panels_shown(&h.app))
    };
    h.app.run("window.panels.peek", json!({"side": "right"})).unwrap();
    h.frames(3);
    assert_eq!(show_properties(&mut h), ((true, true), false), "the edge shows Properties");
    h.app.run("window.panels.peek", json!({"side": null})).unwrap();
    h.frames(3);
    assert_eq!(show_properties(&mut h), ((true, false), true), "Properties is hidden with the other panels");
}

/// While Tab hides the panels and the window edge shows a dock, a command run from it leaves the other panels hidden when
/// its panel is behind another tab of that dock or in its column of icons. One that shows a floating panel ends the hide.
#[test]
fn showing_a_panel_of_the_revealed_edge_leaves_the_others_hidden() {
    let mut h = Harness::new();
    dock_in_front(&mut h, INSPECTOR);
    h.app.run("window.panel.activate", json!({"panel": "layers"})).unwrap();
    float_over_point(&mut h, "swatches");
    hide_and_peek(&mut h);
    for (panel, all_shown) in [(INSPECTOR, false), ("color", false), ("swatches", true)] {
        in_pass(&mut h, |app| reveal_panel(app, panel)).unwrap();
        h.frames(3);
        assert!(showing(&h.app.ui, panel), "{panel} is in front of its group or in the open flyout");
        assert_eq!(panels_shown(&h.app), all_shown, "{panel}");
    }
}

/// A click in Learn at a revealed window edge leaves the other panels hidden. Running `window.learn {}` while the window
/// draws puts Learn away.
#[test]
fn learn_works_at_the_revealed_edge() {
    let mut h = Harness::new();
    dock_in_front(&mut h, LEARN);
    hide_and_peek(&mut h);
    let skills = h.tab("Skills").expect("the edge shows Learn with its Skills tab").center();
    h.click(skills);
    h.frames(2);
    assert_eq!(h.app.ui.learn.tab, crate::panels::learn::Tab::Skills, "the click chooses the tab");
    assert!(!panels_shown(&h.app), "Tab still hides the panels");
    assert_eq!(in_pass(&mut h, |app| app.run("window.learn", json!({}))), Ok(json!(false)));
    assert!(!showing(&h.app.ui, LEARN), "the panel is put away");
}

/// The command of Shift+Tab, run while the shell of the window draws a pass, knows that the panels are hidden and answers
/// that it shows them.
#[test]
fn shift_tab_run_during_the_pass_shows_the_panels_it_hid() {
    use craft::ui::{runtime::env::WindowKey, shell::AppShell};

    let mut h = Harness::new();
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    h.time += 0.05;
    let input = egui::RawInput { time: Some(h.time), screen_rect: Some(h.screen), ..Default::default() };
    let mut answer = None;
    crate::testing::part_frame(&mut h.app, &h.ctx, input, |app, ui| {
        begin_shell_pass(app, ui.ctx());
        AppShell::new(WindowKey::main())
            .body(|_, cx, app: &mut VectorcraftApp| {
                note_shell(app, cx.shell().as_ref());
                answer.get_or_insert_with(|| app.run("window.panels", json!({})));
            })
            .show(ui, app);
        end_shell_pass(app);
    });
    assert_eq!(answer, Some(Ok(json!(true))));
    h.frames(3);
    assert!(panels_shown(&h.app), "the panels show again");
}

/// Focus Selection Properties gives the Rotate field the keyboard once Properties is in view: after the pass that shows the
/// hidden panels, after the change that opens the panel again from a column collapsed to icons, and after the one that
/// brings it to the front at a revealed edge, where the other panels stay hidden.
#[test]
fn a_focus_request_waits_for_the_panel_its_command_shows() {
    use crate::panels::properties::cancel_hidden_focus;

    let mut h = with_selection();
    h.hide_panels(ChromeToggle::PanelsKeepTools);
    in_pass(&mut h, focus_properties).unwrap();
    cancel_hidden_focus(&mut h.app);
    h.frames(3);
    assert!(rotate_focused(&h), "hidden with the other panels");

    let mut h = with_selection();
    close_from_icons(&mut h, "properties");
    in_dock_pass(&mut h, focus_properties).unwrap();
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("properties"), "the flyout opens");
    h.frames(4);
    assert!(rotate_focused(&h), "closed from a column of icons");

    let mut h = with_selection();
    dock_in_front(&mut h, INSPECTOR);
    hide_and_peek(&mut h);
    begin_shell_pass(&mut h.app, &h.ctx);
    in_dock_pass(&mut h, focus_properties).unwrap();
    end_shell_pass(&mut h.app);
    cancel_hidden_focus(&mut h.app);
    h.frames(3);
    assert!(rotate_focused(&h) && !panels_shown(&h.app), "behind a tab of the revealed edge");
}

/// A change that the layout refuses shows no panel: the flyout stays closed, and the field that was to take the keyboard
/// leaves it alone when the panel opens later.
#[test]
fn a_refused_change_shows_no_panel() {
    let unknown = || vec![Action::activate("no such panel".to_owned())];
    let mut h = with_selection();
    close_from_icons(&mut h, "properties");
    let layout = h.layout();
    let refusal = apply(&mut h.app, None, unknown()).unwrap_err();
    let refused = in_dock_pass(&mut h, |app| {
        let answer = focus_properties(app);
        let ctx = app.ui_ctx.clone();
        apply(app, ctx.as_ref(), unknown())?;
        answer
    });
    assert_eq!(refused, Err(refusal), "the unknown panel refuses the whole change");
    h.frames(3);
    assert_eq!((h.layout(), h.app.ui.open_panel.clone()), (layout, None));
    open_flyout(&mut h, "properties");
    assert!(!rotate_focused(&h));
}
