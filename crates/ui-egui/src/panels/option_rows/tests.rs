use craft::behavior::Mixed;
use craft::ui::buttons::Button;
use craft::ui::contract::{Show as _, ShowContainer as _, Trigger};
use craft::ui::menu::{Menu, PanelMenu};
use egui::Ui;
use vectorcraft_engine::Session;

use super::*;
use crate::panels::{align, character, gradient, paragraph};
use crate::tests::panel_harness::Panel;

const OPENER: &str = "Open panel menu";

/// One row of one panel's menu.
struct Case {
    id: &'static str,
    /// The row's label with "Show" or "Hide" left out.
    name: &'static str,
    /// The window title of the panel's Keyboard Shortcuts group.
    group: &'static str,
    app: fn() -> VectorcraftApp,
    rows: fn(&VectorcraftApp) -> Vec<PanelRow>,
    draw: fn(&mut VectorcraftApp, &mut Ui),
    /// A control the row shows and hides.
    control: &'static str,
    /// The command of the panel's Hide Options row, for a panel where it hides `control`.
    hide_options: Option<(&'static str, Value)>,
}

fn new_app() -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app
}

fn gradient_app() -> VectorcraftApp {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"kind": "linear"}})).unwrap();
    app
}

fn type_app() -> VectorcraftApp {
    let mut app = new_app();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Type", "size": 12})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app
}

fn cases() -> [Case; 7] {
    let align = |id, name, control, hide_options| Case {
        id,
        name,
        group: "Window › Align",
        app: gradient_app,
        rows: align::menu_rows,
        draw: align::show,
        control,
        hide_options,
    };
    let character = |id, name, control| Case {
        id,
        name,
        group: "Type",
        app: type_app,
        rows: character::menu_rows,
        draw: character::show,
        control,
        hide_options: Some(("ui.character.show", json!({"option": "options"}))),
    };
    let paragraph = |id, name, control| Case {
        id,
        name,
        group: "Type",
        app: type_app,
        rows: paragraph::menu_rows,
        draw: paragraph::show,
        control,
        hide_options: Some(("ui.paragraph.show", json!({"option": "options"}))),
    };
    [
        Case {
            id: CONTOUR_GRADIENT,
            name: "Contour Gradient Type",
            group: "Window › Gradient",
            app: gradient_app,
            rows: gradient::menu_rows,
            draw: gradient::show,
            control: "Contour Gradient",
            hide_options: Some(("ui.gradient.toggleOptions", json!({}))),
        },
        align(OUTSIDE_EDGES, "Outside Edge Align Buttons", "Horizontal Align Outside Left", None),
        align(PUSH_TOGETHER, "Push Together Buttons", "Vertical Push Together", Some(("ui.align.hideOptions", json!({})))),
        character(EAST_ASIAN, "East Asian Options", "Ruby"),
        character(INDIC, "Indic Options", "Horizontal Diacritic Position"),
        paragraph(EAST_ASIAN, "East Asian Options", "Mojikumi Set"),
        paragraph(INDIC, "Indic Options", "Insert Kashidas"),
    ]
}

/// The panel of `case` with its menu's opener above it.
fn with_menu(app: VectorcraftApp, case: &Case) -> Panel {
    let (rows, draw) = (case.rows, case.draw);
    Panel::showing(app, move |app, ui| {
        let opener = Button::new(OPENER).show(ui);
        Menu::new("Panel menu").opened_by(&opener, Trigger::Click).show(ui, |ui, _| {
            PanelMenu::new(rows(app), Vec::new()).show(ui);
        });
        draw(app, ui);
    })
}

/// Opens the menu, clicks `row` and draws the frame that shows its effect.
fn choose(panel: &mut Panel, row: &str) {
    panel.click(OPENER);
    panel.click_menu_item(row);
    panel.frame();
}

fn saved(app: &VectorcraftApp, id: &str) -> Value {
    let key = ROWS.iter().find(|row| row.id == id).unwrap().key;
    app.ui.engine_prefs[key].clone()
}

/// Each row shows its controls in the panel and names what the next click does, the preference is saved with the UI
/// state, and the document gets no undo step.
#[test]
fn each_row_shows_and_hides_its_controls() {
    for case in cases() {
        let mut panel = with_menu((case.app)(), &case);
        let steps = panel.app().session.doc().unwrap().history.undo.len();
        assert!(!panel.shows(case.control), "{}: off by default", case.id);
        choose(&mut panel, &format!("Show {}", case.name));
        assert!(panel.shows(case.control), "{}: shows {}", case.id, case.control);
        assert_eq!(saved(&panel.app(), case.id), json!(true), "{}", case.id);
        choose(&mut panel, &format!("Hide {}", case.name));
        assert!(!panel.shows(case.control), "{}: hides {}", case.id, case.control);
        assert_eq!(saved(&panel.app(), case.id), json!(false), "{}", case.id);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), steps, "{}", case.id);
    }
}

/// A change of the preference elsewhere (Preferences, a script) changes the row's label.
#[test]
fn each_row_follows_a_change_made_in_preferences() {
    for case in cases() {
        let mut panel = with_menu((case.app)(), &case);
        let key = ROWS.iter().find(|row| row.id == case.id).unwrap().key;
        panel.app().run("prefs.set", json!({"key": key, "value": true})).unwrap();
        panel.frame();
        panel.click(OPENER);
        assert!(panel.shows(&format!("Hide {}", case.name)), "{}", case.id);
        assert!(!panel.shows(&format!("Show {}", case.name)), "{}", case.id);
    }
}

/// With Use Checkmarks for Menu Toggles on, the row keeps its Show label and is checked while the controls show.
#[test]
fn each_row_is_checked_with_checkmarks_for_menu_toggles() {
    for case in cases() {
        let label = format!("Show {}", case.name);
        let mut app = (case.app)();
        app.run("prefs.set", json!({"key": "menuToggleCheckmarks", "value": true})).unwrap();
        let mut panel = with_menu(app, &case);
        panel.click(OPENER);
        assert_eq!(panel.toggled(&label), Some(Mixed::Same(false)), "{}", case.id);
        panel.click_menu_item(&label);
        panel.click(OPENER);
        assert_eq!(panel.toggled(&label), Some(Mixed::Same(true)), "{}", case.id);
    }
}

/// A control outside the panel that sets a row's preference ends Hide Options too. It also sets preferences of no row.
#[test]
fn a_setting_changed_from_outside_the_panel_ends_hide_options() {
    for case in cases() {
        let Some((hide, params)) = &case.hide_options else { continue };
        let key = ROWS.iter().find(|row| row.id == case.id).unwrap().key;
        let mut app = (case.app)();
        app.run(hide, params.clone()).unwrap();
        let mut panel = with_menu(app, &case);
        set_setting(&mut panel.app(), key, true).unwrap();
        panel.frame();
        assert!(panel.shows(case.control), "{}: shows {}", case.id, case.control);
        set_setting(&mut panel.app(), key, false).unwrap();
        assert_eq!(panel.app().session.prefs.to_json()[key], json!(false), "{}", case.id);
    }
    let mut app = new_app();
    set_setting(&mut app, "rotationLevelGuides", true).unwrap();
    assert_eq!(app.session.prefs.to_json()["rotationLevelGuides"], json!(true));
}

/// Showing controls that Hide Options keeps out of sight ends Hide Options; hiding them leaves it on.
#[test]
fn showing_the_controls_ends_hide_options() {
    for case in cases() {
        let Some((hide, params)) = &case.hide_options else { continue };
        let mut app = (case.app)();
        app.run(hide, params.clone()).unwrap();
        let mut panel = with_menu(app, &case);
        choose(&mut panel, &format!("Show {}", case.name));
        assert!(panel.shows(case.control), "{}: shows {}", case.id, case.control);
        // With the preference on already, `on: true` still brings the controls back.
        panel.app().run(hide, params.clone()).unwrap();
        panel.frame();
        assert!(!panel.shows(case.control), "{}: Hide Options hides {}", case.id, case.control);
        panel.app().run(case.id, json!({"on": true})).unwrap();
        panel.frame();
        assert!(panel.shows(case.control), "{}: shows {} again", case.id, case.control);
        panel.app().run(hide, params.clone()).unwrap();
        panel.app().run(case.id, json!({"on": false})).unwrap();
        panel.app().run("prefs.set", json!({"key": ROWS.iter().find(|row| row.id == case.id).unwrap().key, "value": true})).unwrap();
        panel.frame();
        assert!(!panel.shows(case.control), "{}: turning the row off leaves Hide Options on", case.id);
    }
}

/// The status bar says that the controls came or went, also when they come back by ending Hide Options. A call that
/// changes nothing leaves the status as it was.
#[test]
fn a_change_is_said_in_the_status_bar() {
    const KEPT: &str = "Saved";
    for case in cases() {
        let mut app = (case.app)();
        let said = |app: &mut VectorcraftApp, on: bool| {
            app.status(KEPT);
            app.run(case.id, json!({"on": on})).unwrap();
            app.ui.status.clone()
        };
        assert_eq!(said(&mut app, false), KEPT, "{}: hidden already", case.id);
        let shown = said(&mut app, true);
        assert_eq!(said(&mut app, true), KEPT, "{}: shown already", case.id);
        let hidden = said(&mut app, false);
        assert!(shown != KEPT && hidden != KEPT && shown != hidden, "{}: {shown} / {hidden}", case.id);
        if let Some((hide, params)) = &case.hide_options {
            said(&mut app, true);
            app.run(hide, params.clone()).unwrap();
            assert_eq!(said(&mut app, true), shown, "{}: ending Hide Options shows them again", case.id);
        }
    }
}

/// `on` sets the state, a value that is not a boolean and a parameter the command does not take are errors that change
/// nothing, and each command is listed in Keyboard Shortcuts with no key.
#[test]
fn each_command_takes_on_and_is_listed_in_keyboard_shortcuts() {
    use crate::shortcut_editor as ed;
    for case in cases() {
        let mut app = (case.app)();
        for (params, on) in [(json!({"on": true}), true), (json!({"on": true}), true), (json!({"on": false}), false), (json!({}), true)] {
            assert_eq!(app.run(case.id, params.clone()), Ok(json!(on)), "{} {params}", case.id);
            assert_eq!(crate::menus::flip_state(&app, case.id), Some(on), "{} {params}", case.id);
        }
        for (params, error) in [
            (json!({"on": "no"}), "`on` must be true or false"),
            (json!({"onn": false}), "unknown parameter `onn`; did you mean `on`?"),
            (json!({"on": false, "panel": "align"}), "unknown parameter `panel`; the command takes: on"),
            (json!([false]), "the params must be an object, not an array"),
        ] {
            assert_eq!(app.run_as_request(case.id, params.clone()), Err(error.into()), "{} {params}", case.id);
            assert_eq!(crate::menus::flip_state(&app, case.id), Some(true), "{} {params}", case.id);
        }
        let entry = ed::entry(case.id).unwrap_or_else(|| panic!("{} is listed", case.id));
        assert_eq!((entry.label, entry.group), (format!("Show {}", case.name), case.group.to_owned()));
        assert_eq!(ed::default_of(case.id), None, "{}", case.id);
    }
}
