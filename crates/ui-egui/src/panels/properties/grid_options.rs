//! The Grid Options button beside Show Grid in the Properties panel's Rulers & Grids section, and its popover: the
//! grid's settings of Preferences, changed where the grid is turned on.

use craft::behavior::IconId;
use craft::ui::buttons::IconButton;
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, Entry, Gap, LeastWidth, Props as _, Show as _, ShowContainer as _, TooltipSpec, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Stack;
use craft::ui::popover::Popover;
use craft::ui::style::TypeRole;
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::menus::grid_options::{self as options, GridOption};

/// The Grid Options button and its popover, which stays open while its settings are changed.
pub(super) fn button(app: &mut VectorcraftApp, ui: &mut Ui) {
    // A copy, so the popover's binding does not borrow `app` while its body runs commands.
    let mut open = app.ui.properties_panel.grid_options_open;
    let button = IconButton::new(IconId::new("chevron-down")).label(tl!("Grid Options")).expanded(open).show(ui);
    if clicked(&button.response) {
        open = !open;
    }
    Popover::new(tl!("Grid Options"), Bind::bound(&mut open))
        .opened_by(&button.response)
        .max_width(LeastWidth::Popover)
        .show(ui, |ui, _| settings(app, ui));
    app.ui.properties_panel.grid_options_open = open;
}

/// The settings: the grid's size and look, the pixel grid, then how Snap to Grid snaps. A choice that has no effect
/// now is dimmed. Each change is kept and run after the stack returns.
fn settings(app: &mut VectorcraftApp, ui: &mut Ui) {
    let mut changes: Vec<(&'static str, Value)> = Vec::new();
    let shown = &*app;
    let prefs = &shown.session.prefs;
    // The grid on the canvas: a VectorCraft document keeps the one it was saved with until a size is set.
    let grid = shown.session.active().map_or_else(|| prefs.grid(), |st| st.doc.grid.clone());
    let caption = |ui: &mut Ui, text: &'static str| {
        Text::new(text).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
    };
    let says = |key: &str| crate::prefs_dialog::description(key).map_or("", |text| tl!(text));
    let check = |ui: &mut Ui, option: &GridOption| {
        let row = Checkbox::new(Bind::given(option.is_on(prefs))).label(tl!(option.label));
        let tip = TooltipSpec::new(option.tip());
        let row = match option.idle_reason(shown).map(|reason| tl!(reason)) {
            // `disabled_text` keeps the dimmed row a Tab stop, so its reason can be reached without a pointer.
            Some(reason) => row.enabled(false).description(reason).tooltip(tip.disabled_text(format!("{}\n{reason}", option.tip()))),
            None => row.tooltip(tip),
        };
        row.show(ui).events.committed().map(|_| (option.id, json!({})))
    };
    Stack::new().gap(Gap::Section).show(ui, |ui, _| {
        FieldGroup::new(tl!("Grid")).show(ui, |ui, _| {
            caption(ui, tl!("Grid"));
            // The ranges of both numbers are the preferences' own (`prefscmds.rs`), where `prefs.set` refuses a value
            // outside them.
            let every = Field::new(tl!("Gridline Every")).show(ui, |ui, _| {
                let lengths = crate::canvas::rulers::general_lengths(shown);
                let field = NumberField::length(tl!("Gridline Every"), Bind::given(Some(grid.spacing)), lengths);
                field.range(1.0..=16383.0).tooltip(says("gridlineEvery")).show(ui)
            });
            let every = every.inner.and_then(|out| out.edit.events.committed().copied().flatten());
            let parts = Field::new(tl!("Subdivisions")).show(ui, |ui, _| {
                let field = NumberField::new(tl!("Subdivisions"), Bind::given(Some(f64::from(grid.subdivisions))));
                field.range(1.0..=1000.0).step(1.0).whole_steps().commit_decimals(0).tooltip(says("gridSubdivisions")).show(ui)
            });
            let parts = parts.inner.and_then(|out| out.edit.events.committed().copied().flatten());
            if every.is_some() || parts.is_some() {
                // Both numbers, so the one that was not changed stays as shown when the preferences hold another. A file
                // can hold a grid outside the ranges, which `prefs.set` would refuse.
                let values = json!({
                    "gridlineEvery": every.unwrap_or(grid.spacing).clamp(1.0, 16383.0),
                    "gridSubdivisions": parts.unwrap_or(f64::from(grid.subdivisions)).clamp(1.0, 1000.0),
                });
                changes.push(("prefs.set", json!({ "values": values })));
            }
            caption(ui, tl!("A new size applies to every open document and to new ones."));
            let looks = [Entry::new(false, tl!("Lines")), Entry::new(true, tl!("Dots"))];
            let look = Field::new(tl!("Grid Style"))
                .show(ui, |ui, _| Segmented::new(tl!("Grid Style"), Bind::given(options::DOTS.is_on(prefs)), &looks).show(ui));
            if look.inner.is_some_and(|out| out.events.committed().is_some()) {
                changes.push((options::DOTS.id, json!({})));
            }
            changes.extend([options::IN_BACK, options::PIXEL_GRID].iter().filter_map(|option| check(ui, option)));
        });
        FieldGroup::new(tl!("Snapping")).show(ui, |ui, _| {
            caption(ui, tl!("Snapping"));
            changes.extend(options::SNAPPING.iter().filter_map(|option| check(ui, option)));
        });
    });
    for (command, params) in changes {
        if let Err(e) = app.run(command, params) {
            app.status(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::behavior::Mixed;

    /// The Properties panel with nothing selected, a square on the artboard, Snap to Grid and Pixel Preview on, and the
    /// Grid Options popover open.
    fn opened() -> Panel {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        app.run("select.none", json!({})).unwrap();
        app.ui.view.snap_to_grid = true;
        app.ui.view.pixel_preview = true;
        let mut panel = Panel::new(app, super::super::show);
        panel.room(egui::vec2(300.0, 1000.0));
        panel.click("Grid Options");
        panel
    }

    /// Both numbers change the preference and the grid of the open document, and a number below the least is never used.
    #[test]
    fn the_numbers_set_the_grid_of_the_open_document() {
        let mut panel = opened();
        panel.type_into("Gridline Every", "50 pt");
        panel.type_into("Subdivisions", "5");
        let grid = |panel: &Panel| {
            let app = panel.app();
            let grid = &app.session.active().unwrap().doc.grid;
            let prefs = &app.session.prefs;
            assert_eq!((grid.spacing, grid.subdivisions), (prefs.gridline_every, prefs.grid_subdivisions), "the document has the preferences' grid");
            (grid.spacing, grid.subdivisions)
        };
        assert_eq!(grid(&panel), (50.0, 5));
        assert!(panel.shows("Gridline Every"), "the popover stays open while its settings change");
        panel.type_into("Subdivisions", "0");
        assert!(grid(&panel).1 >= 1, "a grid has at least one part");
    }

    /// A document that opened with a grid of its own shows that grid. Changing one number keeps the other as shown, and
    /// a size the preferences already have replaces the document's.
    #[test]
    fn a_document_with_its_own_grid_shows_and_changes_it() {
        let mut panel = opened();
        let set = |panel: &Panel, every: f64, parts: u32| {
            panel.app().run("prefs.set", json!({"values": {"gridlineEvery": every, "gridSubdivisions": parts}})).unwrap();
        };
        let grid = |panel: &Panel| {
            let app = panel.app();
            let grid = &app.session.active().unwrap().doc.grid;
            (grid.spacing, grid.subdivisions)
        };
        let numbers = |panel: &Panel| (panel.value("Gridline Every"), panel.value("Subdivisions"));
        let preferred = numbers(&panel);
        set(&panel, 18.0, 3);
        panel.frame();
        let own = numbers(&panel);
        assert!(own.0 != preferred.0 && own.1 != preferred.1, "{own:?} and {preferred:?}");
        let native = vectorcraft_format::save(&panel.app().session.active().unwrap().doc, false);
        set(&panel, 72.0, 8);
        let file = json!({"name": "own.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&native)});
        panel.app().run("document.open", file).unwrap();
        panel.app().run("select.none", json!({})).unwrap();
        panel.frame();
        if !panel.shows("Gridline Every") {
            panel.click("Grid Options");
        }
        assert_eq!(grid(&panel), (18.0, 3));
        assert_eq!(numbers(&panel), own, "the numbers are the document's");
        panel.type_into("Gridline Every", "72 pt");
        assert_eq!(grid(&panel), (72.0, 3), "the preferences' size replaces the document's, and its subdivisions stay");
        let preferred = panel.app().session.prefs.grid();
        assert_eq!((preferred.spacing, preferred.subdivisions), (72.0, 3), "new documents get the same grid");
    }

    /// A file can hold a grid outside the ranges: a change of its other number still applies.
    #[test]
    fn a_number_changes_in_a_document_whose_other_number_is_out_of_range() {
        let mut panel = opened();
        let mut doc = (*panel.app().session.active().unwrap().doc).clone();
        doc.grid.subdivisions = 0;
        let native = vectorcraft_format::save(&doc, false);
        let file = json!({"name": "zero.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&native)});
        panel.app().run("document.open", file).unwrap();
        panel.app().run("select.none", json!({})).unwrap();
        panel.frame();
        if !panel.shows("Gridline Every") {
            panel.click("Grid Options");
        }
        panel.type_into("Gridline Every", "36 pt");
        let grid = panel.app().session.active().unwrap().doc.grid.clone();
        assert_eq!((grid.spacing, grid.subdivisions), (36.0, 1));
    }

    /// Dots and Lines each set the look they name, and picking the look in use changes nothing.
    #[test]
    fn lines_and_dots_set_the_grid_style() {
        let mut panel = opened();
        let style = |panel: &Panel| panel.app().session.prefs.grid_style.clone();
        assert_eq!(style(&panel), "lines");
        panel.click("Dots");
        assert_eq!(style(&panel), "dots");
        panel.click("Dots");
        assert_eq!(style(&panel), "dots", "a second click keeps the dots");
        panel.click("Lines");
        assert_eq!(style(&panel), "lines");
    }

    /// Each check flips its own preference and no other.
    #[test]
    fn each_check_flips_its_own_preference() {
        let mut panel = opened();
        let states = |panel: &Panel| {
            let app = panel.app();
            let p = &app.session.prefs;
            [p.grids_in_back, p.show_pixel_grid, p.force_snap_to_grid, p.prefer_snap_targets_over_grid, p.snap_keyboard_nudges_to_grid]
        };
        let mut expected = states(&panel);
        let labels = [
            "Grids in Back",
            "Show Pixel Grid Above 600% Zoom",
            "Force Snap to Grid",
            "Prioritize Snap Targets Over Grid",
            "Snap Keyboard Nudges to Grid",
        ];
        for (i, label) in labels.into_iter().enumerate() {
            assert_eq!(panel.toggled(label), Some(Mixed::Same(expected[i])), "{label} shows its preference");
            panel.click(label);
            expected[i] = !expected[i];
            assert_eq!(states(&panel), expected, "after a click on {label}");
        }
    }

    /// The snapping checks take input only while Snap to Grid is on, and the pixel grid's only while Pixel Preview is
    /// on; a dimmed one says why.
    #[test]
    fn checks_without_an_effect_are_dimmed() {
        let mut panel = opened();
        let enabled = |panel: &Panel| {
            let of = |label| panel.enabled(label);
            (
                of("Grids in Back"),
                of("Show Pixel Grid Above 600% Zoom"),
                [of("Force Snap to Grid"), of("Prioritize Snap Targets Over Grid"), of("Snap Keyboard Nudges to Grid")],
            )
        };
        assert_eq!(enabled(&panel), (true, true, [true; 3]));
        panel.app().run("view.snapToGrid", json!({})).unwrap();
        panel.frame();
        assert_eq!(enabled(&panel), (true, true, [false; 3]));
        panel.app().run("view.pixelPreview", json!({})).unwrap();
        panel.frame();
        assert_eq!(enabled(&panel), (true, false, [false; 3]));
        assert_eq!(panel.description("Show Pixel Grid Above 600% Zoom").as_deref(), Some("Has no effect while Pixel Preview is off."));
        assert_eq!(panel.description("Force Snap to Grid").as_deref(), Some("Has no effect while Snap to Grid is off."));
        // Allow Snapping turns off all snapping, and Constrain Angle the grid steps of the arrow keys.
        panel.app().run("view.snapToGrid", json!({})).unwrap();
        panel.app().run("prefs.set", json!({"key": "constrainAngle", "value": 30})).unwrap();
        panel.frame();
        assert_eq!(enabled(&panel).2, [true, true, false]);
        assert_eq!(panel.description("Snap Keyboard Nudges to Grid").as_deref(), Some("Has no effect while Constrain Angle is not 0."));
        panel.app().run("prefs.set", json!({"key": "allowSnapping", "value": false})).unwrap();
        panel.frame();
        assert_eq!(enabled(&panel).2, [false; 3]);
        assert_eq!(panel.description("Force Snap to Grid").as_deref(), Some("Has no effect while Allow Snapping is off."));
    }

    /// A preference changed elsewhere, as in the Preferences window or by a script, shows in the open popover.
    #[test]
    fn the_open_popover_follows_the_preferences() {
        let mut panel = opened();
        let before = panel.value("Subdivisions");
        panel.app().run("prefs.set", json!({"values": {"gridSubdivisions": 3, "gridsInBack": false}})).unwrap();
        panel.frame();
        assert_eq!(panel.toggled("Grids in Back"), Some(Mixed::Same(false)));
        assert_ne!(panel.value("Subdivisions"), before);
    }

    /// The button shows with nothing selected. A selection made while the popover is open closes it, and it stays
    /// closed once the button shows again.
    #[test]
    fn a_selection_hides_the_button_and_closes_the_popover() {
        let mut panel = opened();
        assert!(panel.shows("Force Snap to Grid"));
        panel.app().run("select.all", json!({})).unwrap();
        panel.frame();
        assert!(!panel.shows("Grid Options"), "a selection shows its own sections");
        panel.app().run("select.none", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.shows("Grid Options"));
        assert!(!panel.shows("Force Snap to Grid"), "the popover stays closed");
    }
}
