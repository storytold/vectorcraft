//! Panel menus: every command row shows a name of its own, never its command id, and sends the app's own commands only
//! parameters that their descriptions have.

use craft::ui::menu::PanelMenu;
use craft::ui::runtime::commands;

use super::tests_appearance::app_with_rect;
use super::*;
use crate::tests::panel_harness::Panel;

/// The command rows of `rows`, each with the level it is on (0 for the menu, then one number per submenu), submenus'
/// rows included. A row with a Shift alternate brings the alternate's command too.
fn command_rows(rows: &[PanelRow], level: usize, next: &mut usize, out: &mut Vec<(usize, CommandRef)>) {
    for row in rows {
        match row {
            PanelRow::Command(command) => out.push((level, command.clone())),
            PanelRow::Alternated(command, alternate) => {
                out.push((level, command.clone()));
                *next += 1;
                out.push((*next, alternate.command.clone()));
            }
            PanelRow::Submenu(_, rows) => {
                *next += 1;
                command_rows(rows, *next, next, out);
            }
            _ => {}
        }
    }
}

/// What the ids of commands start with that only the app has, so each of them needs a description of its params there.
const OWN: [&str; 5] = ["ui.", "window.", "actionsPanel.", "colorGuide.", "colorPanel."];

/// What is wrong with the params of the row that runs `command`: the description in the app's tables does not take them, or a
/// command of the app's own ([`OWN`]) has no description.
fn params_error(app: &VectorcraftApp, command: &CommandRef) -> Option<String> {
    if crate::menus::ui_params(&command.id).is_some() {
        return crate::menus::check_params(&app.session, &command.id, &command.params).err().map(|error| format!("{}: {error}", command.id));
    }
    OWN.iter().any(|head| command.id.starts_with(head)).then(|| format!("{} has no params text", command.id))
}

/// What is wrong with the rows of every panel menu in a frame of the whole app: a row whose label is empty or is its
/// command id, two rows of one menu that show the same label, and a row with wrong params ([`params_error`]).
fn wrong_rows(app: &mut VectorcraftApp) -> Vec<String> {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0)));
    for k in 0..2 {
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(f64::from(k)), screen_rect, ..Default::default() });
    }
    let mut wrong = Vec::new();
    for menu in PANEL_MENUS {
        let mut rows = Vec::new();
        command_rows(&(menu.rows)(app), 0, &mut 0, &mut rows);
        let mut seen: Vec<(usize, String, String)> = Vec::new();
        for (level, command) in rows {
            if let Some(error) = params_error(app, &command) {
                wrong.push(format!("{}: {error}", menu.id));
            }
            let label = commands::resolve(&ctx, command.clone()).label.to_string();
            if label.trim().is_empty() || label == command.id {
                wrong.push(format!("{}: {} shows its id", menu.id, command.key()));
            } else if let Some((_, other, _)) = seen.iter().find(|(at, key, shown)| *at == level && *shown == label && *key != command.key()) {
                wrong.push(format!("{}: {} and {other} both show {label:?}", menu.id, command.key()));
            }
            seen.push((level, command.key(), label));
        }
    }
    wrong
}

#[test]
fn panel_menu_checks_descriptions_for_window_and_other_app_commands() {
    let app = app_with_rect();
    let missing = CommandRef::new("window.example");
    assert_eq!(params_error(&app, &missing).as_deref(), Some("window.example has no params text"));

    let window = CommandRef::with_params("window.swatchLibrary.other", json!([]));
    assert_eq!(params_error(&app, &window).as_deref(), Some("window.swatchLibrary.other: the params must be an object, not an array"));

    let view = CommandRef::with_params("view.preciseCursors", json!([]));
    assert_eq!(params_error(&app, &view).as_deref(), Some("view.preciseCursors: the params must be an object, not an array"));
}

#[test]
fn panel_menu_rows_show_names_not_command_ids() {
    let mut app = app_with_rect();
    let wrong = wrong_rows(&mut app);
    assert!(wrong.is_empty(), "{} rows:\n{}", wrong.len(), wrong.join("\n"));
}

/// The rows the East Asian and Indic options add to the Paragraph, OpenType and Glyphs menus are named too.
#[test]
fn panel_menu_rows_with_the_east_asian_options_show_names() {
    let mut app = app_with_rect();
    app.session.prefs.show_east_asian_options = true;
    app.session.prefs.show_indic_options = true;
    let wrong = wrong_rows(&mut app);
    assert!(wrong.is_empty(), "{} rows:\n{}", wrong.len(), wrong.join("\n"));
}

/// The rows of the Color Themes menu on My Themes are named too.
#[test]
fn panel_menu_rows_on_my_themes_show_names() {
    let mut app = app_with_rect();
    app.ui.color_themes_panel.tab = color_themes::MY_THEMES;
    let wrong = wrong_rows(&mut app);
    assert!(wrong.is_empty(), "{} rows:\n{}", wrong.len(), wrong.join("\n"));
}

/// The Transform panel's menu rows.
fn transform_menu(app: &mut VectorcraftApp, ui: &mut Ui) {
    PanelMenu::new(transform::menu_rows(app), Vec::new()).show(ui);
}

/// The Paragraph panel's menu rows.
fn paragraph_menu(app: &mut VectorcraftApp, ui: &mut Ui) {
    PanelMenu::new(paragraph::menu_rows(app), Vec::new()).show(ui);
}

/// A panel menu row whose name holds an `&` draws it and is named with it.
#[test]
fn panel_menu_rows_draw_their_ampersands() {
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    let menus: [(Draw, &[&str]); 2] = [
        (transform_menu, &["Scale Strokes & Effects"]),
        (paragraph_menu, &["Middle Eastern & South Asian Single-line Composer", "Middle Eastern & South Asian Every-line Composer"]),
    ];
    for (draw, labels) in menus {
        let panel = Panel::new(app_with_rect(), draw);
        for label in labels {
            assert_eq!(panel.painted(label).len(), 1, "the row draws {label:?}: {:?}", panel.texts());
            assert!(panel.shows(label), "the row is named {label:?}");
        }
    }
}
