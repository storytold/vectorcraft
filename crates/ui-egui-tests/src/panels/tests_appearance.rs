//! Headless frames of the Appearance panel and the panels that follow its active item.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel;
use craft::ui::contract::Role;

include!("../../../ui-egui/src/tests/support/panels/tests_appearance.rs");

/// The name of the colour chip of the "Fill:" or "Stroke:" row.
fn chip_of(label: &str) -> String {
    // PLAN: assumed accessible name of the swatch chip
    format!("{} swatch", label.trim_end_matches(':'))
}

/// "Delete keys": after a click on a group's Contents row or a type object's Characters link, Delete
/// stays with the panel: the row can't be removed, so nothing is.
#[test]
fn after_a_contents_click_delete_removes_nothing() {
    let group = || {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
        let b = run(&mut app, "shape.rectangle", json!({"x": 30, "y": 0, "width": 20, "height": 20}))["id"].clone();
        run(&mut app, "select.set", json!({"ids": [a, b]}));
        run(&mut app, "object.group", json!({}));
        run(&mut app, "appearance.addFill", json!({}));
        app
    };
    let type_object = || {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let t = run(&mut app, "text.create", json!({"x": 10, "y": 50, "text": "Hi"}))["id"].clone();
        run(&mut app, "select.set", json!({"ids": [t]}));
        app
    };
    for (app, label) in [(group(), "Contents"), (type_object(), "Characters")] {
        let before = first_selected(&app).unwrap().clone();
        let mut panel = Panel::new(app, appearance::show);
        panel.click(label);
        panel.key(egui::Key::Delete, egui::Modifiers::NONE);
        let after = first_selected(&panel.app()).unwrap_or_else(|| panic!("{label}: the object stays"));
        assert_eq!(after.appearance, before.appearance, "{label}: nothing is removed");
    }
}

/// A tool that claims Delete and Backspace (the Artboard tool's active artboard) leaves them to a
/// focused Layers row.
#[test]
fn after_a_row_click_delete_reaches_the_layers_panel_not_the_artboard_tool() {
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        let mut app = app_with_rect();
        run(&mut app, "layer.new", json!({}));
        run(&mut app, "artboard.new", json!({"width": 200, "height": 100}));
        app.select_tool("artboard");
        let mut panel = Panel::new(app, layers::show);
        panel.click("Layer 2");
        panel.key(key, egui::Modifiers::NONE);
        let app = panel.app();
        let d = &app.session.active().unwrap().doc;
        assert_eq!((d.layers.len(), d.artboards.len()), (1, 2), "{key:?}: Layer 2 is deleted, both artboards stay");
    }
}

/// "row link to popup": on a type object "Characters" is a link to the Character panel.
#[test]
fn characters_opens_the_character_panel() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    let t = run(&mut app, "text.create", json!({"x": 0, "y": 60, "text": "Hi"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [t]}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click_role("Characters", Role::LINK);
    assert_eq!(panel.app().ui.transient_panel.as_deref(), Some("character"));
}

/// "toggle cells": with nothing selected, the fill and stroke swatches work as an object's do: a
/// click opens the swatches, whose pick paints the next object drawn; Shift-click opens the Color
/// panel on that fill or stroke. "Fill:" and "Stroke:" make theirs the Color panel's paint too.
#[test]
fn with_nothing_selected_the_swatches_set_up_new_art() {
    let swatch = |app: &VectorcraftApp| app.session.active().unwrap().doc.swatches.iter().find(|s| !s.paint.is_none()).unwrap().clone();
    for (label, fill) in [("Fill:", true), ("Stroke:", false)] {
        let mut app = app_with_rect();
        run(&mut app, "select.set", json!({"ids": []}));
        let pick = swatch(&app);
        let mut panel = Panel::new(app, appearance::show);
        let chip = chip_of(label);
        panel.click(&chip);
        panel.click(&pick.name);
        {
            let app = panel.app();
            let ap = app.session.new_art();
            let item = ap.items.iter().rev().find(|it| it.is_fill() == fill).unwrap();
            assert_eq!(item.paint(), &pick.paint, "{label}: the pick paints new art");
        }
        panel.click_with(&chip, egui::Modifiers::SHIFT);
        {
            let app = panel.app();
            assert_eq!((app.ui.transient_panel.as_deref(), app.session.fill_active), (Some("color"), fill), "{label}: Shift-click");
        }
        panel.app().ui.transient_panel = None;
        run(&mut panel.app(), "paint.toggleActive", json!({"fill": !fill}));
        panel.click(label);
        let app = panel.app();
        assert_eq!(
            (app.ui.transient_panel.as_deref(), app.session.fill_active),
            (Some(if fill { "color" } else { "stroke" }), fill),
            "{label}: its link"
        );
    }
}

/// A row's swatches show the swatch its paint comes from chosen: the fill row's its fill's, the stroke row's its
/// stroke's, and after a pick the picked one.
#[test]
fn a_rows_swatches_show_its_current_swatch_chosen() {
    let mut app = app_with_rect();
    run(&mut app, "paint.setFill", json!({"swatch": "Red"}));
    run(&mut app, "paint.setStroke", json!({"swatch": "Blue"}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click(&chip_of("Fill:"));
    panel.frame();
    assert!(panel.selected("Red") && !panel.selected("Blue"), "the fill row's swatches choose its fill's swatch");
    panel.click("Green");
    panel.click(&chip_of("Fill:"));
    panel.frame();
    assert!(panel.selected("Green") && !panel.selected("Red"), "after a pick the picked swatch is chosen");
    panel.click(&chip_of("Fill:"));
    panel.click(&chip_of("Stroke:"));
    panel.frame();
    assert!(panel.selected("Blue") && !panel.selected("Green"), "the stroke row's swatches choose its stroke's swatch");
}

/// A fill painted with a pattern shows the pattern's swatch chosen.
#[test]
fn a_rows_swatches_choose_its_patterns_swatch() {
    let mut app = app_with_rect();
    let art = app.session.active().unwrap().selection.objects[0].0;
    let tile = run(&mut app, "shape.rectangle", json!({"x": 150, "y": 150, "width": 10, "height": 10}))["id"].clone();
    run(&mut app, "object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20}));
    run(&mut app, "object.pattern.done", json!({}));
    run(&mut app, "select.set", json!({"ids": [art]}));
    run(&mut app, "paint.setFill", json!({"swatch": "Dots"}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click(&chip_of("Fill:"));
    panel.frame();
    assert!(panel.selected("Dots") && !panel.selected("Black"), "the pattern's swatch is chosen");
}

/// A color no swatch holds leaves the swatches unchosen.
#[test]
fn a_rows_swatches_choose_nothing_for_a_paint_no_swatch_holds() {
    let mut app = app_with_rect();
    run(&mut app, "paint.setFill", json!({"color": "#123456"}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click(&chip_of("Fill:"));
    panel.frame();
    assert!(panel.shows("Black"), "the swatches are open");
    assert!(!panel.selected("Black") && !panel.selected("White") && !panel.selected("[None]"), "no swatch is chosen");
    panel.click("Black");
    panel.click(&chip_of("Fill:"));
    assert!(panel.selected("Black"), "a picker with no matching swatch still applies a pick");
}

/// The Characters fill swatch of a type object shows the characters' swatch chosen.
#[test]
fn the_characters_swatches_show_the_characters_swatch_chosen() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    let t = run(&mut app, "text.create", json!({"x": 0, "y": 60, "text": "Hi"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [t]}));
    run(&mut app, "paint.setFill", json!({"swatch": "Orange", "target": "contents", "id": t}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click("Characters fill swatch");
    panel.frame();
    assert!(panel.selected("Orange") && !panel.selected("Black"), "the characters' swatch is chosen");
}

/// A long picker reveals the current swatch on each opening and lets the user scroll away between openings.
#[test]
fn a_rows_swatches_open_scrolled_to_its_current_swatch() {
    let mut app = app_with_rect();
    for i in 0..200 {
        run(&mut app, "swatch.new", json!({"name": format!("Ink {i}"), "color": format!("#{:02x}{:02x}40", i % 256, (i * 7) % 256)}));
    }
    run(&mut app, "paint.setFill", json!({"swatch": "Ink 199"}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click(&chip_of("Fill:"));
    panel.frame();
    panel.frame();
    assert!(panel.selected("Ink 199"), "the current swatch is chosen");
    assert!(panel.rect("Swatches").contains_rect(panel.rect("Ink 199")), "the current chip is inside the picker viewport");
    let revealed = panel.rect("Ink 199");
    panel.scroll_at(revealed.center(), 2000.0);
    panel.frame();
    assert!(panel.rect("Swatches").contains_rect(panel.rect("Ink 0")), "scrolling to the start is preserved");
    panel.click(&chip_of("Fill:"));
    panel.click(&chip_of("Fill:"));
    panel.frame();
    panel.frame();
    assert!(panel.rect("Swatches").contains_rect(panel.rect("Ink 199")), "reopening reveals the current swatch again");
    panel.click("Ink 199");
    assert!(!panel.shows("Ink 199"), "the revealed chip takes a click and closes the picker");
}

/// Repeated activation of an open Characters picker preserves scrolling; closing and reopening reveals again.
#[test]
fn the_characters_swatches_reveal_only_on_open() {
    let mut app = app_with_rect();
    let t = run(&mut app, "text.create", json!({"x": 0, "y": 60, "text": "Hi"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [t]}));
    for i in 0..200 {
        run(&mut app, "swatch.new", json!({"name": format!("Ink {i}"), "color": format!("#{:02x}{:02x}40", i % 256, (i * 7) % 256)}));
    }
    run(&mut app, "paint.setFill", json!({"swatch": "Ink 199", "target": "contents", "id": t}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click("Characters fill swatch");
    panel.frame();
    panel.frame();
    let revealed = panel.rect("Ink 199");
    assert!(panel.rect("Swatches").contains_rect(revealed), "the Characters picker reveals its current chip");
    panel.scroll_at(revealed.center(), 2000.0);
    panel.click("Characters fill swatch");
    assert!(panel.rect("Swatches").contains_rect(panel.rect("Ink 0")), "another activation preserves the scroll to the start");
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!panel.shows("Ink 199"), "Escape closes the picker");
    panel.click("Characters fill swatch");
    panel.frame();
    panel.frame();
    panel.click("Ink 199");
    assert!(!panel.shows("Ink 199"), "reopening reveals a chip that can be picked");
}

/// "weight target": the stroke row's weight is the same field with or without a selection: typed in,
/// it sets the selected stroke's weight, or with nothing selected the next object drawn's.
#[test]
fn the_stroke_weight_field_edits_with_or_without_a_selection() {
    for selected in [true, false] {
        let mut app = app_with_rect();
        if !selected {
            run(&mut app, "select.set", json!({"ids": []}));
        }
        let mut panel = Panel::new(app, appearance::show);
        // PLAN: assumed the weight field's accessible name
        panel.type_into("Weight", "6");
        let app = panel.app();
        let width =
            if selected { first_selected(&app).unwrap().appearance.stroke().unwrap().width } else { app.session.new_art().stroke().unwrap().width };
        assert_eq!(width, 6.0, "selected: {selected}");
    }
}

/// Properties, Appearance and Transparency show the selected object's current opacity after an
/// edit and after Undo, never an earlier one: each panel is kept across the edits, as the app keeps it.
#[test]
fn panels_show_the_selected_object_after_an_edit_and_after_undo() {
    let mut panels = [
        ("Properties", Panel::new(app_with_rect(), properties::show)),
        ("Appearance", Panel::new(app_with_rect(), appearance::show)),
        ("Transparency", Panel::new(app_with_rect(), transparency::show)),
    ];
    // Runs `id` in every panel's app, then checks each panel shows `want` and not `not`.
    let mut edit_shows = |id: &str, p: Value, want: &str, not: &str| {
        for (name, panel) in &mut panels {
            run(&mut panel.app(), id, p.clone());
            panel.frame();
            // Appearance's Opacity row shows its percent as trailing text, which describes the row.
            let shown = panel.value("Opacity").filter(|v| !v.is_empty()).or_else(|| panel.description("Opacity")).unwrap_or_default();
            assert!(shown.contains(want), "{name} shows {want}: {shown}");
            assert!(!shown.contains(not), "{name} no longer shows {not}: {shown}");
        }
    };
    // A percent field's value is its number, with the % painted after it; the Appearance row reads "Opacity: 60%".
    edit_shows("transparency.set", json!({"opacity": 60}), "60", "35");
    edit_shows("transparency.set", json!({"opacity": 35}), "35", "60");
    edit_shows("edit.undo", json!({}), "60", "35");
}
