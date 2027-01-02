use std::sync::Arc;

use craft::behavior::{Mixed, PointerButton};
use craft::keymap::Mods;
use craft::ui::contract::Role;
use craft::ui::runtime::windows::{Released, WindowHost};
use egui::{Key, Modifiers, UiBuilder, pos2, vec2};
use serde_json::json;
use vectorcraft_doc::{CharStyle, FillLayer, NodeId, StrokeLayer, TextRun};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::search_replace::{ConditionField, ReplaceAction};

use super::*;
use crate::panels::search_replace::ReplaceField;
use crate::panels::{color_json, swatch_strip};
use crate::tests::panel_harness::Panel;

const FIND: ColorField = ColorField::SearchReplace { row: 1, replace: false };
const REPLACE: ColorField = ColorField::SearchReplace { row: 0, replace: true };

/// Where the parts of the window stand.
const PANEL: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(300.0, 500.0) };
const STRIP: Rect = Rect { min: pos2(0.0, 520.0), max: pos2(300.0, 1000.0) };
const SWATCHES: Rect = Rect { min: pos2(0.0, 1020.0), max: pos2(300.0, 2000.0) };
const CANVAS: Rect = Rect { min: pos2(0.0, 2020.0), max: pos2(300.0, 2500.0) };

/// The text of the black that both colors start with.
const BLACK: &str = "#000000";

/// A CMYK document with process swatch "Warm", spot swatch "Ink" and gradient swatch "Ramp", an object filled with "Warm"
/// and one, which is selected, filled with "Ink". The panel has a Fill Color condition and replaces the fill color.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    app.run("swatch.new", json!({"name": "Warm", "color": {"c": 0, "m": 40, "y": 80, "k": 0}})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": {"c": 90, "m": 20, "y": 0, "k": 0}, "spot": true})).unwrap();
    let ramp = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
    app.run("swatch.new", json!({"name": "Ramp", "gradient": ramp})).unwrap();
    for (at, swatch) in [(10, "Warm"), (100, "Ink")] {
        app.run("shape.rectangle", json!({"x": at, "y": at, "width": 60, "height": 60})).unwrap();
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        // Last, so the fill is the active one: a swatch dropped on art paints that.
        app.run("paint.setFill", json!({"swatch": swatch})).unwrap();
    }
    let panel = &mut app.ui.search_replace_panel;
    panel.set_row_field(0, ConditionField::FillColor);
    panel.set_replace_field(ReplaceField::FillColor);
    app
}

/// Shows one part of the window.
type Part = fn(&mut VectorcraftApp, &mut Ui);

/// The Advanced Search & Replace panel, the Swatch Strip, the Swatches panel and the canvas, one under the other.
fn window(app: VectorcraftApp) -> Panel {
    let mut panel = Panel::showing(app, |app, ui| {
        begin_frame(app, ui.ctx());
        let parts: [(Rect, Part); _] = [
            (PANEL, search_replace::show),
            (STRIP, swatch_strip::show),
            (SWATCHES, |app, ui| crate::dock::panel_body(app, ui, "swatches")),
            (CANVAS, crate::canvas::show),
        ];
        for (rect, show) in parts {
            ui.scope_builder(UiBuilder::new().max_rect(rect).id_salt(rect.top() as u32), |ui| show(app, ui));
        }
        crate::testing::picks::dialogs(app, ui);
    });
    panel.room(vec2(300.0, 2500.0));
    (0..2).for_each(|_| panel.frame());
    panel
}

/// Makes `field` active without the Color Picker, as keyboard focus does.
fn activate_in(panel: &mut Panel, field: ColorField) {
    activate(&mut panel.app(), field);
    panel.frame();
    assert_eq!(active(&panel.app()), Some(field));
}

/// The middle of the swatch named `name` in `part`. The Swatches panel names a swatch with its values or kind after it.
fn swatch_at(panel: &Panel, part: Rect, name: &str) -> Pos2 {
    let valued = format!("{name}, ");
    let mut names = panel.names();
    names.retain(|shown| shown == name || shown.starts_with(&valued));
    let at = names.iter().flat_map(|shown| panel.rects(shown)).map(|rect| rect.center()).find(|at| part.contains(*at));
    at.unwrap_or_else(|| panic!("{name} shows in {:?}", panel.names()))
}

fn click_swatch(panel: &mut Panel, part: Rect, name: &str) {
    let at = swatch_at(panel, part, name);
    panel.click_at(at);
}

/// The colors of the condition and of Replace as text.
fn texts_of(app: &VectorcraftApp) -> (String, String) {
    let state = &app.ui.search_replace_panel;
    let find = state.conditions[0].color.map_or_else(ColorPick::none, ColorPick::color);
    (find.text(), state.replace_pick.text())
}

fn texts(panel: &Panel) -> (String, String) {
    texts_of(&panel.app())
}

/// What the panel puts in the fill of the objects it finds.
fn replacement(app: &VectorcraftApp) -> ReplaceAction {
    app.ui.search_replace_panel.build_replace().unwrap()
}

fn swatch_action(name: &str) -> ReplaceAction {
    ReplaceAction::FillSwatch { swatch: name.to_owned(), tint: None }
}

/// The fill and stroke of the selected object, and the number of undo steps.
fn art(panel: &Panel) -> (Paint, Paint, usize) {
    let app = panel.app();
    let st = app.session.doc().unwrap();
    let (fill, stroke) = paints(st.doc.node(st.selection.objects[0]).unwrap());
    (fill, stroke, st.history.undo.len())
}

/// Clicks on the strip and in the Swatches panel give the active field each color, the Replace color as the swatch, and
/// leave the art alone.
#[test]
fn swatches_go_to_the_active_field_and_not_to_the_art() {
    let mut panel = window(app());
    let before = art(&panel);
    activate_in(&mut panel, FIND);
    assert_eq!(panel.toggled("Pick Find Color"), Some(Mixed::Same(true)));
    click_swatch(&mut panel, STRIP, "Warm");
    assert_eq!(texts(&panel), ("cmyk 0 40 80 0".to_owned(), BLACK.to_owned()));

    activate_in(&mut panel, REPLACE);
    let ink = swatch_at(&panel, STRIP, "Ink");
    panel.click_at_with(ink, Modifiers::ALT);
    assert_eq!(replacement(&panel.app()), swatch_action("Ink"));
    click_swatch(&mut panel, SWATCHES, "Warm");
    assert_eq!(replacement(&panel.app()), swatch_action("Warm"));
    click_swatch(&mut panel, SWATCHES, "Ramp");
    assert_eq!(replacement(&panel.app()), swatch_action("Warm"));
    assert_eq!(panel.app().ui.status, "The color field takes a solid color swatch");
    click_swatch(&mut panel, STRIP, "None");
    assert_eq!(replacement(&panel.app()), ReplaceAction::FillColor(None));
    assert_eq!(texts(&panel).0, "cmyk 0 40 80 0");
    assert_eq!(art(&panel), before);
}

/// Keyboard focus on a chip makes its field active and opens nothing.
#[test]
fn a_chip_with_keyboard_focus_takes_swatches() {
    let mut panel = window(app());
    panel.focus("Pick Find Color");
    panel.frame();
    assert_eq!(active(&panel.app()), Some(FIND));
    assert_eq!(crate::dialogs::color_picker::open_picker(&panel.app()), None);
    click_swatch(&mut panel, STRIP, "Warm");
    assert_eq!(texts(&panel).0, "cmyk 0 40 80 0");
}

/// A click on a chip opens the Color Picker, whose OK sets the field. The field is active then and takes swatches.
#[test]
fn a_chip_opens_a_color_picker_that_sets_the_field() {
    use crate::dialogs::color_picker;

    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    let mut panel = window(app);
    let before = art(&panel);
    panel.click("Pick Find Color");
    let id = color_picker::open_picker(&panel.app()).expect("the click opens the Color Picker");
    let dialogs = panel.app().dialogs().unwrap();
    let hex = "#2050a0";
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "color", json!(hex))).unwrap();
    panel.frame();
    assert_eq!(art(&panel), before);
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    (0..2).for_each(|_| panel.frame());
    assert_eq!(texts(&panel).0, hex);
    assert_eq!(active(&panel.app()), Some(FIND));
    click_swatch(&mut panel, STRIP, "None");
    assert_eq!(texts(&panel).0, "none");
    assert_eq!(art(&panel), before);
}

/// OK in the Color Picker of a field without a color gives it the black that the picker opens on, and OK on the color of
/// a field leaves that as it is.
#[test]
fn ok_gives_a_field_of_none_the_color_that_the_picker_opened_on() {
    use crate::dialogs::color_picker;

    for (color, after) in [(None, BLACK), (Color::from_hex("#336699"), "#336699")] {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
        app.ui.search_replace_panel.conditions[0].color = color;
        let mut panel = window(app);
        panel.click("Pick Find Color");
        let id = color_picker::open_picker(&panel.app()).expect("the click opens the Color Picker");
        let dialogs = panel.app().dialogs().unwrap();
        assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
        panel.frame();
        assert_eq!(texts(&panel).0, after, "{color:?}");
    }
}

/// A swatch of the document that is picked in the Color Picker stays linked in the Replace color, also when its color is
/// the one that the picker opened on.
#[test]
fn a_swatch_from_the_picker_stays_linked() {
    use crate::dialogs::color_picker;

    let mut panel = window(app());
    panel.app().ui.search_replace_panel.replace_pick = ColorPick::color(Color::cmyk(0.9, 0.2, 0.0, 0.0));
    panel.frame();
    panel.click("Pick Replace Color");
    let id = color_picker::open_picker(&panel.app()).expect("the click opens the Color Picker");
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatches", json!(true))).unwrap();
    (0..2).for_each(|_| panel.frame());
    // The dialog covers the other parts, so the only swatch by that name is its own.
    panel.click("Ink");
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    assert_eq!(replacement(&panel.app()), swatch_action("Ink"));
}

/// A swatch of a library that is picked in the Color Picker gives the field its own ink values, without a link.
#[test]
fn a_library_swatch_from_the_picker_keeps_its_values() {
    use crate::dialogs::color_picker;

    let mut app = app();
    app.run("swatch.new", json!({"name": "Moss Ink", "color": {"c": 50, "m": 0, "y": 100, "k": 0}, "spot": true})).unwrap();
    let saved = app.run("swatch.library.save", json!({"names": ["Moss Ink"], "name": "Mosses"})).unwrap();
    let loaded = app.run("swatch.library.load", json!({"data": saved["data"], "name": "mosses.vcswatches"})).unwrap();
    app.run("swatch.delete", json!({"names": ["Moss Ink"]})).unwrap();
    let mut panel = window(app);
    panel.click("Pick Replace Color");
    let id = color_picker::open_picker(&panel.app()).expect("the click opens the Color Picker");
    let place = panel.app().color_dialogs.pickers[0].view.iter().position(|(key, ..)| loaded["library"] == **key);
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatch", json!([place.expect("the library is listed"), 0]))).unwrap();
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    assert_eq!(replacement(&panel.app()), ReplaceAction::FillColor(Some(Color::cmyk(0.5, 0.0, 1.0, 0.0))));
}

/// Opens the Color Picker of the Replace color, runs `edit`, and picks "Ink" where the picker listed it when it opened.
/// Returns the replacement that OK sets, and the color that "Ink" had.
fn pick_listed_ink(edit: impl FnOnce(&mut VectorcraftApp)) -> (ReplaceAction, Color) {
    use crate::dialogs::color_picker;

    let mut panel = window(app());
    panel.click("Pick Replace Color");
    let id = color_picker::open_picker(&panel.app()).expect("the click opens the Color Picker");
    let (at, color) = {
        let app = panel.app();
        let swatches = &app.color_dialogs.pickers[0].view[0].2;
        let at = swatches.iter().position(|swatch| swatch.name == "Ink").expect("the view lists Ink");
        (at, swatches[at].paint.color().unwrap())
    };
    edit(&mut panel.app());
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatch", json!([0, at]))).unwrap();
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    let picked = replacement(&panel.app());
    (picked, color)
}

/// A swatch that the open Color Picker lists follows its edits and renames. Once it is deleted, its pick is the color that
/// the picker shows, also when a new swatch has its name, until undo brings it back.
#[test]
fn a_swatch_listed_in_the_picker_is_linked_while_it_exists() {
    let edit = |params: Value| ("swatch.edit", params);
    let delete = || ("swatch.delete", json!({"name": "Ink"}));
    let reuse = || ("swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true}));
    let rename = || edit(json!({"name": "Ink", "newName": "Deep"}));
    let undo = || ("edit.undo", json!({}));
    for (edits, link) in [
        (vec![edit(json!({"name": "Ink", "color": "#00ff00"}))], Some("Ink")),
        (vec![rename()], Some("Deep")),
        (vec![rename(), reuse()], Some("Deep")),
        (vec![delete()], None),
        (vec![delete(), reuse()], None),
        (vec![delete(), reuse(), rename()], None),
        (vec![delete(), reuse(), undo(), undo()], Some("Ink")),
    ] {
        let names: Vec<&str> = edits.iter().map(|(command, _)| *command).collect();
        let (picked, color) = pick_listed_ink(|app| {
            for (command, params) in &edits {
                app.run(command, params.clone()).unwrap();
            }
        });
        assert_eq!(picked, link.map_or(ReplaceAction::FillColor(Some(color)), swatch_action), "{names:?}");
    }
}

/// Adds enough swatches to `app` and deletes them with "Ink" that the session drops the notice of "Ink", then adds a new
/// swatch of that name.
fn lose_the_notice_of_ink(app: &mut VectorcraftApp) {
    use vectorcraft_color::Swatch;

    let others = |index| Swatch { name: format!("Other {index}"), paint: Paint::solid(Color::BLACK), global: false, spot: false };
    let add = app.session.edit("Add Swatches", |doc, _| {
        doc.swatches.extend((0..4096).map(others));
        Ok(())
    });
    add.unwrap();
    // The notice of the first swatch deleted, "Ink", is the one that is dropped.
    let delete = app.session.edit("Delete Swatches", |doc, _| {
        doc.swatches.retain(|swatch| swatch.name != "Ink" && !swatch.name.starts_with("Other "));
        Ok(())
    });
    delete.unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true})).unwrap();
}

/// After more swatch edits than the session keeps notices of, a swatch that the open Color Picker lists gives its color
/// alone, and a new swatch of its name is not taken for it.
#[test]
fn a_swatch_listed_in_the_picker_loses_its_link_when_notices_are_lost() {
    let (picked, color) = pick_listed_ink(lose_the_notice_of_ink);
    assert_eq!(picked, ReplaceAction::FillColor(Some(color)));
}

/// Ink values typed in the Color Picker stay ink values in the field.
#[test]
fn a_cmyk_color_from_the_picker_keeps_its_model() {
    use crate::dialogs::color_picker;

    let mut panel = window(app());
    panel.click("Pick Replace Color");
    let id = color_picker::open_picker(&panel.app()).expect("the click opens the Color Picker");
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatches", json!(false))).unwrap();
    (0..2).for_each(|_| panel.frame());
    for (ink, value) in [("Cyan", "50"), ("Magenta", "20"), ("Yellow", "10"), ("Black", "0")] {
        panel.set_text(ink, value);
        panel.key(Key::Tab, Modifiers::NONE);
    }
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    assert_eq!(replacement(&panel.app()), ReplaceAction::FillColor(Some(Color::cmyk(0.5, 0.2, 0.1, 0.0))));
}

#[test]
fn a_recent_color_goes_to_the_active_field_from_docked_swatches() {
    let mut app = app();
    let color = Color::cmyk(0.2, 0.4, 0.6, 0.0);
    app.session.recent_colors = [color].into_iter().collect();
    app.ui.swatches_show_recent_colors = true;
    let mut panel = window(app);
    let before = art(&panel);
    activate_in(&mut panel, FIND);
    click_swatch(&mut panel, SWATCHES, &crate::panels::libraries::own_value(&color));
    assert_eq!(panel.app().ui.search_replace_panel.conditions[0].color, Some(color));
    assert_eq!(art(&panel), before);
}

#[test]
fn a_recent_color_in_the_fill_popover_paints_with_a_field_active() {
    let mut app = app();
    let color = Color::cmyk(0.2, 0.4, 0.6, 0.0);
    app.session.recent_colors = [color].into_iter().collect();
    crate::panels::popup_view::with(&mut app, |app| app.ui.swatches_show_recent_colors = true);
    let mut panel = Panel::new(app, crate::panels::properties::show);
    let (before, colors) = (art(&panel), texts(&panel));
    panel.click("Fill");
    panel.frame();
    assert!(panel.shows_role("Fill", Role::DIALOG));

    activate(&mut panel.app(), FIND);
    panel.click_role(&crate::panels::libraries::own_value(&color), Role::LIST_BOX_OPTION);
    assert_eq!(active(&panel.app()), Some(FIND));
    assert_eq!(texts(&panel), colors);
    assert_eq!(art(&panel), (Paint::solid(color), before.1, before.2 + 1));
}

/// A swatch dropped on a chip sets its color, also when the other color is active. The art and the active field stay as
/// they are, and a gradient swatch sets nothing.
#[test]
fn a_dropped_swatch_sets_the_color_it_lands_on() {
    let mut panel = window(app());
    let before = art(&panel);
    let find = panel.rect("Pick Find Color").center();
    let warm = swatch_at(&panel, STRIP, "Warm");
    panel.drag_between(warm, find, Modifiers::NONE);
    assert_eq!(texts(&panel), ("cmyk 0 40 80 0".to_owned(), BLACK.to_owned()));
    assert_eq!(active(&panel.app()), None);

    activate_in(&mut panel, FIND);
    let replace = panel.rect("Pick Replace Color").center();
    let ink = swatch_at(&panel, SWATCHES, "Ink");
    panel.drag_between(ink, replace, Modifiers::NONE);
    assert_eq!(texts(&panel), ("cmyk 0 40 80 0".to_owned(), "Ink".to_owned()));
    assert_eq!(replacement(&panel.app()), swatch_action("Ink"));
    assert_eq!(active(&panel.app()), Some(FIND));

    let ramp = swatch_at(&panel, SWATCHES, "Ramp");
    panel.drag_between(ramp, replace, Modifiers::NONE);
    assert_eq!(texts(&panel).1, "Ink");
    let none = swatch_at(&panel, STRIP, "None");
    panel.drag_between(none, replace, Modifiers::NONE);
    assert_eq!(replacement(&panel.app()), ReplaceAction::FillColor(None));
    assert_eq!(art(&panel), before);
}

/// A chip of the strip carries what the row of its swatch in the Swatches panel carries, and dropped on art it paints
/// that art.
#[test]
fn a_strip_chip_drags_as_its_swatch_row() {
    use craft::ui::runtime::drag;

    let mut panel = window(app());
    let before = art(&panel);
    let gap = pos2(PANEL.center().x, (PANEL.bottom() + STRIP.top()) / 2.0);
    let [from_strip, from_list] = [STRIP, SWATCHES].map(|part| {
        let at = swatch_at(&panel, part, "Ink");
        panel.drag_hold_between(at, gap);
        let carried = drag::active::<PanelDrag>(panel.ctx()).expect("the swatch is dragged");
        panel.release();
        panel.frame();
        (*carried).clone()
    });
    assert_eq!(from_strip, from_list);
    assert_eq!(art(&panel), before, "a drag that lands nowhere paints nothing");

    let warm = swatch_at(&panel, STRIP, "Warm");
    let at = panel.app().canvas_view().unwrap().to_screen(Point::new(130.0, 130.0));
    panel.drag_between(warm, at, Modifiers::NONE);
    let (fill, stroke, steps) = art(&panel);
    assert_eq!((fill.color(), stroke, steps), (Some(Color::cmyk(0.0, 0.4, 0.8, 0.0)), before.1, before.2 + 1));
}

/// A dragged paint names a swatch only in the document contents it was dragged from. Elsewhere the color comes alone,
/// also when a swatch there has the same name, except for Registration, which every document has. A Lab spot color comes
/// as the CMYK color that its document shows.
#[test]
fn a_dragged_swatch_is_named_only_in_its_own_document() {
    use crate::panels::swatches::{DragStart, index_of};

    let mut app = app();
    app.run("swatch.spotOptions", json!({"useLab": false})).unwrap();
    app.run("swatch.new", json!({"name": "Lab Ink", "color": {"l": 50, "a": 20, "b": -30}, "spot": true})).unwrap();
    let ink = Color::cmyk(0.9, 0.2, 0.0, 0.0);
    let alone = Some(ColorPick::color(ink));
    let (row, lab_row, registration, home, lab_shown) = {
        let st = app.session.active().unwrap();
        let start = DragStart::of(st, index_of(&app));
        let rows = ["Ink", "Lab Ink", "[Registration]"].map(|name| start.swatch(name));
        let [ink, lab, registration] = rows;
        (ink, lab, registration, (st.uid, st.reverts), st.doc.global_color("Lab Ink").unwrap())
    };
    assert!(matches!(lab_shown, Color::Cmyk { .. }), "{lab_shown:?}");
    let tint = |source| PanelDrag::paint_from(Paint::Solid { color: ink, swatch: Some("Ink".to_owned()), tint: 0.5 }, Some(source));
    let reverted = (home.0, home.1 + 1);
    let named = |app: &mut VectorcraftApp, drag: &PanelDrag| {
        let pick = ColorPick::of_drag(app, drag)?;
        pick.swatch_choice().map(|(name, tint)| (name.to_owned(), tint))
    };
    assert_eq!(named(&mut app, &row), Some(("Ink".to_owned(), None)));
    assert_eq!(named(&mut app, &tint(home)), Some(("Ink".to_owned(), Some(50.0))));
    assert_eq!(ColorPick::of_drag(&mut app, &tint(reverted)), alone);
    assert!(!takes_drag(&row, Some(reverted)), "a swatch row from before the revert");

    app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let yellow = json!({"name": "Ink", "color": {"c": 0, "m": 0, "y": 100, "k": 0}, "spot": true});
    app.run("swatch.new", yellow.clone()).unwrap();
    assert_eq!(ColorPick::of_drag(&mut app, &row), alone);
    assert_eq!(ColorPick::of_drag(&mut app, &tint(home)), alone);
    assert_eq!(ColorPick::of_drag(&mut app, &lab_row), Some(ColorPick::color(lab_shown)));
    assert_eq!(named(&mut app, &registration), Some(("[Registration]".to_owned(), None)));

    app.run("window.previousDocument", json!({})).unwrap();
    assert_eq!(app.session.active().map(|st| st.uid), Some(home.0));
    app.run("swatch.delete", json!({"names": ["Ink"]})).unwrap();
    app.run("swatch.new", yellow).unwrap();
    assert_eq!(ColorPick::of_drag(&mut app, &row), alone, "another swatch has the dragged one's name now");

    let group = PanelDrag::Paint { paint: Paint::None, params: Value::Null, rows: None, library: None, source: None };
    assert!(!takes_drag(&group, Some(home)), "a color group has no paint");
    let pattern = PanelDrag::paint(vectorcraft_doc::pattern::pattern_paint("Dots"));
    assert!(!takes_drag(&pattern, Some(home)));
    let art = PanelDrag::Art { document: home.0, reverts: home.1, ids: Vec::new() };
    assert!(!takes_drag(&art, Some(home)));

    let before = texts_of(&app);
    app.session.doc_mut().unwrap().reverts += 1;
    take_drop(&mut app, FIND, &row);
    take_drop(&mut app, REPLACE, &row);
    assert_eq!(texts_of(&app), before);
}

/// A dragged tint uses its captured color after its base swatch changes. A Registration tint keeps its link and
/// tint in another document with a swatch of the same name.
#[test]
fn a_dragged_tint_keeps_the_color_it_started_with() {
    use crate::panels::swatches::{DragStart, index_of};

    let mut app = app();
    let [tint, mark] = ["Ink", "[Registration]"].map(|base| {
        let made = app.run("swatch.new", json!({"swatch": base, "tint": 40})).unwrap();
        made["name"].as_str().unwrap().to_owned()
    });
    let (tint_row, mark_row, tint_color) = {
        let st = app.session.active().unwrap();
        let start = DragStart::of(st, index_of(&app));
        let color = st.doc.tint_paint("Ink", 0.4).and_then(|paint| paint.color()).unwrap();
        (start.swatch(&tint), start.swatch(&mark), color)
    };
    app.run("swatch.edit", json!({"name": "Ink", "color": {"c": 0, "m": 0, "y": 100, "k": 0}})).unwrap();
    assert_eq!(ColorPick::of_drag(&mut app, &tint_row), Some(ColorPick::color(tint_color)));

    app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    app.run("swatch.new", json!({"name": mark, "color": {"c": 0, "m": 100, "y": 0, "k": 0}})).unwrap();
    let st = app.session.active().unwrap();
    let expected = ColorPick::swatch(st.uid, &st.doc, "[Registration]", Some(0.4)).unwrap();
    assert_eq!(ColorPick::of_drag(&mut app, &mark_row), Some(expected));
}

/// Without an active field the strip paints: a click the fill and an Alt-click the stroke.
#[test]
fn without_an_active_field_the_strip_paints() {
    let mut panel = window(app());
    let (steps, colors) = (art(&panel).2, texts(&panel));
    click_swatch(&mut panel, STRIP, "Warm");
    let ink = swatch_at(&panel, STRIP, "Ink");
    panel.click_at_with(ink, Modifiers::ALT);
    let (fill, stroke, after) = art(&panel);
    assert_eq!((fill.color(), after), (Some(Color::cmyk(0.0, 0.4, 0.8, 0.0)), steps + 2));
    assert!(matches!(stroke, Paint::Solid { swatch: Some(name), .. } if name == "Ink"));
    assert_eq!(texts(&panel), colors);
}

/// The active field survives keyboard focus moving to the strip, whose focused chip gives it the color.
#[test]
fn a_focused_chip_fills_the_active_field() {
    let mut panel = window(app());
    let before = art(&panel);
    activate_in(&mut panel, REPLACE);
    // The strip comes before the Swatches panel, so this is its chip.
    panel.focus("Ink");
    panel.key(Key::Space, Modifiers::NONE);
    assert_eq!(texts(&panel), (BLACK.to_owned(), "Ink".to_owned()));
    assert_eq!(art(&panel), before);
}

/// The field ends with a press elsewhere, Escape, another document and a condition of another kind.
#[test]
fn the_field_stops_being_active() {
    type End = fn(&mut Panel);
    let ends: [(&str, End); 5] = [
        ("canvas", |panel| panel.click_at(CANVAS.center())),
        ("another control", |panel| panel.click("Select All")),
        ("Escape", |panel| panel.key(Key::Escape, Modifiers::NONE)),
        ("document", |panel| drop(panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap())),
        ("condition", |panel| panel.app().ui.search_replace_panel.set_row_field(0, ConditionField::Name)),
    ];
    for (name, end) in ends {
        let mut panel = window(app());
        activate_in(&mut panel, FIND);
        end(&mut panel);
        (0..3).for_each(|_| panel.frame());
        assert_eq!(active(&panel.app()), None, "{name}");
    }
}

/// The Replace color follows its swatch when that is renamed, and keeps its color when that is deleted.
#[test]
fn a_pick_follows_its_swatch() {
    let mut panel = window(app());
    activate_in(&mut panel, REPLACE);
    click_swatch(&mut panel, STRIP, "Ink");
    panel.app().run("swatch.edit", json!({"name": "Ink", "newName": "Deep"})).unwrap();
    panel.frame();
    assert_eq!(replacement(&panel.app()), swatch_action("Deep"));
    panel.app().run("swatch.delete", json!({"name": "Deep"})).unwrap();
    panel.frame();
    assert_eq!(replacement(&panel.app()), ReplaceAction::FillColor(Some(Color::cmyk(0.9, 0.2, 0.0, 0.0))));
}

/// After more swatch edits than the session keeps notices of, the Replace color is the color alone, and a new swatch of
/// the name is not taken for the picked one.
#[test]
fn the_replace_color_leaves_its_swatch_when_swatch_notices_are_lost() {
    let mut app = app();
    let st = app.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    let color = ink.paint().color();
    search_replace::set_color(&mut app, 0, true, ink);
    lose_the_notice_of_ink(&mut app);
    assert_eq!(replacement(&window(app).app()), ReplaceAction::FillColor(color));
}

/// The Escape that ends the field does not reach the window's own uses of the key. The next one does.
#[test]
fn the_escape_that_ends_the_field_does_nothing_else() {
    let passed_on = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = passed_on.clone();
    let mut panel = Panel::showing(app(), move |app, ui| {
        begin_frame(app, ui.ctx());
        search_replace::show(app, ui);
        if keys::with_window_intents(ui.ctx(), false, |window| window.take(keys::Intent::Cancel)) {
            count.set(count.get() + 1);
        }
    });
    activate_in(&mut panel, FIND);
    let escape = |pressed| vec![Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }];
    panel.frame_with(escape(true));
    assert_eq!((active(&panel.app()), passed_on.get()), (None, 0));
    panel.frame_with(escape(false));
    panel.frame_with(escape(true));
    assert_ne!(passed_on.get(), 0);
}

/// A right-click on the strip gives the active field the swatch and leaves the stroke alone.
#[test]
fn a_right_click_on_the_strip_fills_the_active_field() {
    let mut panel = window(app());
    let before = art(&panel);
    activate_in(&mut panel, REPLACE);
    // The strip comes before the Swatches panel, so this is its chip.
    panel.secondary_click("Ink");
    assert_eq!(texts(&panel).1, "Ink");
    assert_eq!(art(&panel), before);
}

/// From Selection puts new conditions in the place of the one whose color is active.
#[test]
fn replacing_conditions_ends_the_active_field() {
    let mut panel = window(app());
    activate_in(&mut panel, FIND);
    panel.focus("From Selection");
    assert_eq!(active(&panel.app()), Some(FIND));
    panel.key(Key::Enter, Modifiers::NONE);
    (0..3).for_each(|_| panel.frame());
    assert!(panel.app().ui.search_replace_panel.conditions.iter().all(|row| row.id != 1));
    assert_eq!(active(&panel.app()), None);
}

#[test]
fn chip_exposes_none_and_linked_swatch_values() {
    let mut app = app();
    let st = app.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    search_replace::set_color(&mut app, 1, false, ColorPick::none());
    search_replace::set_color(&mut app, 0, true, ink);
    let panel = window(app);
    assert_eq!(panel.value("Pick Find Color").as_deref(), Some("None"));
    assert_eq!(panel.description("Pick Find Color").as_deref(), Some("none"));
    assert_eq!(panel.description("Pick Replace Color").as_deref(), Some("Ink"));
}

#[test]
fn a_pick_stays_detached_when_a_swatch_name_is_reused_offscreen() {
    let mut app = app();
    let st = app.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    let original = ReplaceAction::FillColor(ink.paint().color());
    search_replace::set_color(&mut app, 0, true, ink);

    for (command, args, name) in
        [("swatch.edit", json!({"name": "Ink", "newName": "Deep"}), "Deep"), ("edit.undo", json!({}), "Ink"), ("edit.redo", json!({}), "Deep")]
    {
        app.run(command, args).unwrap();
        assert_eq!(replacement(&app), swatch_action(name));
    }

    for (command, args) in [
        ("swatch.delete", json!({"name": "Deep"})),
        ("edit.undo", json!({})),
        ("edit.redo", json!({})),
        ("swatch.new", json!({"name": "Deep", "color": "#00ff00", "spot": true})),
    ] {
        app.run(command, args).unwrap();
        assert_eq!(replacement(&app), original, "{command}");
    }
    assert_eq!(replacement(&window(app).app()), original);
}

#[test]
fn the_sample_uses_the_matching_appearance_paint_that_find_compares() {
    let mut app = app();
    let st = app.session.doc().unwrap();
    let id = st.selection.objects[0];
    let ink = st.doc.node(id).unwrap().appearance.fill_paint();
    let color = ink.color().unwrap();
    let plain = Paint::solid(color);
    let shown = srgba(&color);
    let hidden = AppearanceItem::Fill(FillLayer { visible: false, ..FillLayer::new(plain.clone()) });
    let visible = AppearanceItem::Fill(FillLayer::new(ink.clone()));
    let different = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let ambiguous = AppearanceItem::Fill(FillLayer::new(plain.clone()));
    let faded = AppearanceItem::Fill(FillLayer { opacity: 0.5, ..FillLayer::new(ink.clone()) });
    let blended = AppearanceItem::Fill(FillLayer { blend: BlendMode::Multiply, ..FillLayer::new(ink.clone()) });
    let at = Point::new(130.0, 130.0);
    for (items, expected) in [
        (vec![hidden.clone(), visible.clone()], Some("Ink")),
        (vec![visible.clone(), hidden], None),
        (vec![visible.clone(), different], None),
        (vec![visible.clone(), visible.clone()], Some("Ink")),
        (vec![visible, ambiguous], None),
        (vec![faded], None),
        (vec![blended], None),
    ] {
        Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.items = items;
        assert_eq!(art_color(&app, at, shown).map(|pick| pick.text()).as_deref(), expected);
    }

    let visible = AppearanceItem::Stroke(StrokeLayer::new(ink, 12.0));
    let hidden = AppearanceItem::Stroke(StrokeLayer { visible: false, ..StrokeLayer::new(plain.clone(), 12.0) });
    let at = Point::new(102.0, 130.0);
    for (items, expected) in [
        (vec![hidden.clone(), visible.clone()], Some("Ink")),
        (vec![visible.clone(), hidden], None),
        (vec![visible, AppearanceItem::Stroke(StrokeLayer::new(plain, 12.0))], None),
    ] {
        Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.items = items;
        assert_eq!(art_color(&app, at, shown).map(|pick| pick.text()).as_deref(), expected);
    }
}

#[test]
fn uniform_text_can_give_either_paint_when_the_sample_distinguishes_them() {
    let mut app = app();
    let result = app.run("text.create", json!({"x": 10, "y": 190, "text": "HHHH", "size": 30})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let ink = swatch_paint(&app.session.doc().unwrap().doc, "Ink", None).unwrap();
    let ink_color = ink.color().unwrap();
    let black = Paint::solid(Color::BLACK);
    let plain_ink = Paint::solid(ink_color);
    let at = Point::new(20.0, 180.0);
    let sample = |app: &VectorcraftApp, color| art_color(app, at, srgba(&color)).map(|pick| pick.paint().clone());

    let set_runs = |app: &mut VectorcraftApp, fill: &Paint, stroke: &Paint, second_fill: &Paint, width| {
        let node = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(text) = &mut node.kind else { panic!("expected text") };
        let mut style = text.runs[0].style.clone();
        style.fill = fill.clone();
        style.stroke = stroke.clone();
        style.stroke_width = width;
        text.runs = vec![TextRun::new("HH", style.clone()), TextRun::new("HH", CharStyle { fill: second_fill.clone(), ..style })];
    };
    set_runs(&mut app, &black, &ink, &black, 2.0);
    assert_eq!(sample(&app, ink_color), Some(ink.clone()));
    assert_eq!(sample(&app, Color::BLACK), Some(black.clone()));

    set_runs(&mut app, &plain_ink, &ink, &plain_ink, 2.0);
    assert_eq!(sample(&app, ink_color), None);
    set_runs(&mut app, &plain_ink, &ink, &plain_ink, 0.0);
    assert_eq!(sample(&app, ink_color), Some(plain_ink.clone()));
    set_runs(&mut app, &black, &ink, &black, 0.0);
    assert_eq!(sample(&app, ink_color), None);
    set_runs(&mut app, &ink, &ink, &ink, 2.0);
    assert_eq!(sample(&app, ink_color), Some(ink.clone()));
    set_runs(&mut app, &black, &ink, &plain_ink, 2.0);
    assert_eq!(sample(&app, ink_color), None);
}

/// Art that is not opaque gives no swatch, as art behind it may have made the color. Type gives the swatch of its fill.
#[test]
fn the_sampled_art_says_its_swatch_only_when_the_color_is_its_own() {
    let mut app = app();
    let ink = app.session.doc().unwrap().doc.swatch("Ink").and_then(|swatch| swatch.paint.color()).unwrap();
    let shown = srgba(&ink);
    let named = |app: &VectorcraftApp, at| art_color(app, at, shown).map(|pick| pick.text());
    let at = Point::new(130.0, 130.0);
    assert_eq!(named(&app, at).as_deref(), Some("Ink"));
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(named(&app, at), None, "Outline view draws no fill");
    app.run("view.outline", json!({})).unwrap();
    app.run("paint.setStroke", json!({"color": color_json(&ink), "keepModel": true})).unwrap();
    assert_eq!(named(&app, at), None, "the stroke has the same color without the swatch");
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    assert_eq!(named(&app, at), None);

    let text = app.run("text.create", json!({"x": 10, "y": 190, "text": "HHHH", "size": 30})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [text], "swatch": "Ink"})).unwrap();
    assert_eq!(named(&app, Point::new(20.0, 180.0)).as_deref(), Some("Ink"));
}

/// The eyedropper takes the color of the art under the click with its swatch, and turns off. Escape turns it off before it
/// ends the field.
#[test]
fn the_eyedropper_takes_the_color_of_the_art() {
    let mut panel = window(app());
    let before = art(&panel);
    panel.click("Take the Replace color from the art");
    assert!(sampling(&panel.app()));
    panel.key(Key::Escape, Modifiers::NONE);
    {
        let app = panel.app();
        assert_eq!((sampling(&app), active(&app)), (false, Some(REPLACE)));
    }
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(active(&panel.app()), None);

    panel.click("Take the Replace color from the art");
    panel.frame();
    let at = panel.app().canvas_view().unwrap().to_screen(Point::new(130.0, 130.0));
    panel.click_at(at);
    assert_eq!(texts(&panel).1, "Ink");
    {
        let app = panel.app();
        assert_eq!((sampling(&app), active(&app)), (false, Some(REPLACE)));
    }
    assert_eq!(art(&panel), before);
}

/// A color that a field takes from a panel or the Color Picker turns its eyedropper off, and the field stays active. A
/// gradient, a color dropped on the other field and Cancel in the Color Picker leave it on.
#[test]
fn a_color_picked_outside_the_document_ends_the_eyedropper() {
    use crate::dialogs::color_picker;

    const DROPPER: &str = "Take the Replace color from the art";
    let (on, off) = ((true, Some(REPLACE)), (false, Some(REPLACE)));
    let state = |panel: &Panel| {
        let app = panel.app();
        (sampling(&app), active(&app))
    };
    let recent = Color::cmyk(0.2, 0.4, 0.6, 0.0);
    let mut app = app();
    app.session.recent_colors = [recent].into_iter().collect();
    app.ui.swatches_show_recent_colors = true;
    let mut panel = window(app);
    let recent = crate::panels::libraries::own_value(&recent);
    let clicks = [(STRIP, "Warm", off), (SWATCHES, "Ink", off), (SWATCHES, recent.as_str(), off), (STRIP, "None", off), (SWATCHES, "Ramp", on)];
    for (part, swatch, after) in clicks {
        panel.click(DROPPER);
        assert_eq!(state(&panel), on, "{swatch}");
        click_swatch(&mut panel, part, swatch);
        assert_eq!(state(&panel), after, "{swatch}");
    }

    let warm = swatch_at(&panel, STRIP, "Warm");
    for (chip, after) in [("Pick Find Color", on), ("Pick Replace Color", off)] {
        let chip_at = panel.rect(chip).center();
        panel.drag_between(warm, chip_at, Modifiers::NONE);
        assert_eq!(state(&panel), after, "{chip}");
        assert_eq!(texts(&panel).0, "cmyk 0 40 80 0", "{chip}");
    }

    panel.click(DROPPER);
    for (confirm, after) in [(false, on), (true, off)] {
        panel.click("Pick Replace Color");
        let id = color_picker::open_picker(&panel.app()).expect("the click opens the Color Picker");
        let dialogs = panel.app().dialogs().unwrap();
        assert!(dialogs.with(|host| if confirm { host.confirm_by_id(panel.ctx(), id) } else { host.cancel_by_id(panel.ctx(), id) }));
        panel.frame();
        assert_eq!(state(&panel), after, "OK: {confirm}");
    }
}

/// Presses the primary button at `press`, gives the active field a color as a panel does, and lets the button go at
/// `release`. Gives whether the eyedropper was on before the release.
fn pick_during_a_press(panel: &mut Panel, press: Pos2, release: Pos2) -> bool {
    let host = WindowHost::of(panel.ctx());
    let run = |panel: &mut Panel| {
        for _ in 0..12 {
            if host.injected_idle() {
                break;
            }
            panel.frame();
        }
        assert!(host.injected_idle());
    };
    let button = PointerButton::Primary;
    host.inject_click(ViewportId::ROOT, press, button, 1, Mods::NONE, true);
    run(panel);
    assert!(sampling(&panel.app()), "the press leaves the eyedropper on");
    assert!(take_color(&mut panel.app(), Color::cmyk(0.0, 0.4, 0.8, 0.0)));
    panel.frame();
    let on = sampling(&panel.app());
    host.inject_release(ViewportId::ROOT, Some(release), Released::Button(button));
    run(panel);
    on
}

/// While the canvas has the eyedropper's press, a color from a panel ends its sampling. The eyedropper turns off at the
/// release, in the window or outside it, and no tool draws or selects with the rest of the drag.
#[test]
fn a_panel_color_during_the_eyedroppers_press_stays() {
    let mut panel = window(app());
    let before = art(&panel);
    let at = panel.app().canvas_view().unwrap().to_screen(Point::new(130.0, 130.0));
    let outside = pos2(-20.0, at.y);
    assert!(crate::screen_color::outside_window(panel.ctx(), outside));
    for release in [at, outside] {
        panel.click("Take the Replace color from the art");
        assert!(pick_during_a_press(&mut panel, at, release), "the canvas keeps the press: {release:?}");
        assert_eq!(texts(&panel).1, "cmyk 0 40 80 0", "{release:?}");
        let app = panel.app();
        assert!(!sampling(&app), "{release:?}");
        assert!(!app.screen_pick.busy() && app.ui.color_fields.screen.is_none(), "{release:?}");
        assert_ne!(app.ui.status, "only the person at the computer can sample the screen", "{release:?}");
    }
    assert_eq!(art(&panel), before);
}

/// Only a press that the canvas has keeps the eyedropper on after a color from a panel.
#[test]
fn a_press_on_a_panel_does_not_hold_the_eyedropper() {
    let mut panel = window(app());
    let before = art(&panel);
    panel.click("Take the Replace color from the art");
    // A gradient gives the field no color, so the press on its chip changes nothing by itself.
    let chip = swatch_at(&panel, SWATCHES, "Ramp");
    assert!(!pick_during_a_press(&mut panel, chip, chip), "the canvas has no press");
    assert_eq!((texts(&panel).1.as_str(), sampling(&panel.app())), ("cmyk 0 40 80 0", false));
    assert_eq!(art(&panel), before);
}

/// Whether the field took a color from elsewhere during the press that the eyedropper has; `None` without a press.
fn spent(app: &VectorcraftApp) -> Option<bool> {
    app.ui.color_fields.active.as_ref()?.press.map(|press| press.spent)
}

/// The canvas can lose a press without its release, such as when a dialog opens. The press then ends with the button up in
/// that canvas's window. A canvas in another window, whose button is never down, ends nothing.
#[test]
fn a_press_without_a_release_on_the_canvas_ends() {
    let [canvas, other] = ["canvas", "other"].map(egui::Id::unique);
    let mut app = app();
    for (picked, on) in [(false, true), (true, false)] {
        set_sampling(&mut app, REPLACE, true);
        follow_press(&mut app, canvas, true, true);
        if picked {
            picked_elsewhere(&mut app, REPLACE);
        }
        follow_press(&mut app, canvas, false, true);
        follow_press(&mut app, other, false, false);
        assert!(sampling(&app), "the button is down, picked: {picked}");
        assert_eq!(spent(&app), Some(picked), "the canvas has the press");
        follow_press(&mut app, canvas, false, false);
        assert_eq!(sampling(&app), on, "picked: {picked}");
    }
}

/// A press ends when another view of the document takes the place of its canvas while the button is down. A color from a
/// panel then turns the eyedropper off at once, and a click on the canvas leaves that color alone.
#[test]
fn a_press_ends_when_another_view_replaces_its_canvas() {
    let warm = Color::cmyk(0.0, 0.4, 0.8, 0.0);
    let art_at = |panel: &Panel| panel.app().canvas_view().unwrap().to_screen(Point::new(130.0, 130.0));
    for picked in [false, true] {
        let mut app = app();
        app.run("window.newWindow", json!({})).unwrap();
        let mut panel = window(app);
        panel.click("Take the Replace color from the art");
        let at = art_at(&panel);
        panel.press_at_next_frame(at);
        panel.frame();
        if picked {
            assert!(take_color(&mut panel.app(), warm));
        }
        assert_eq!(spent(&panel.app()), Some(picked), "the canvas has the press");

        panel.app().run("window.nextDocument", json!({})).unwrap();
        (0..2).for_each(|_| panel.frame());
        {
            let app = panel.app();
            assert_eq!((spent(&app), sampling(&app)), (None, !picked), "picked: {picked}");
        }
        assert!(take_color(&mut panel.app(), warm));
        assert!(!sampling(&panel.app()), "picked: {picked}");
        panel.release();
        let at = art_at(&panel);
        panel.click_at(at);
        assert_eq!(texts(&panel).1, "cmyk 0 40 80 0", "picked: {picked}");
    }
}

/// An eyedropper that turns off without its button is announced once: after a pick in the document or in a panel, with
/// Escape and with the end of its field.
#[test]
fn an_eyedropper_that_turns_off_is_announced() {
    const DROPPER: &str = "Take the Replace color from the art";
    type End = fn(&mut Panel);
    let pick: End = |panel| {
        let at = panel.app().canvas_view().unwrap().to_screen(Point::new(130.0, 130.0));
        panel.click_at(at);
    };
    let ends: [(&str, End, usize); _] = [
        ("a pick in the document", pick, 1),
        ("a swatch", |panel| click_swatch(panel, STRIP, "Warm"), 1),
        ("Escape", |panel| panel.key(Key::Escape, Modifiers::NONE), 1),
        ("its button", |panel| panel.click(DROPPER), 0),
        ("another document", |panel| _ = panel.app().run("file.new", json!({"width": 200, "height": 200})).unwrap(), 1),
    ];
    let mut panel = window(app());
    for (case, end, times) in ends {
        panel.click(DROPPER);
        assert!(sampling(&panel.app()), "{case}");
        panel.take_said();
        end(&mut panel);
        (0..2).for_each(|_| panel.frame());
        assert!(!sampling(&panel.app()), "{case}");
        let said = panel.take_said();
        assert_eq!(said.iter().filter(|text| *text == "The eyedropper is off.").count(), times, "{case}: {said:?}");
    }
}

/// The window that has the focus announces it, such as a floating document window.
#[test]
fn the_focused_window_announces_that_the_eyedropper_is_off() {
    use craft::ui::runtime::frame::take_output;

    let ctx = crate::testing::ui_context();
    let mut app = app();
    set_sampling(&mut app, REPLACE, true);
    stop_sampling(&mut app);
    let mut said = |window: ViewportId, focused: bool| {
        let viewports = [(window, egui::ViewportInfo::default())].into_iter().collect();
        let input = egui::RawInput { viewport_id: window, viewports, focused, ..Default::default() };
        let follow = if window == ViewportId::ROOT { begin_frame } else { follow_window };
        ctx.run_ui(input, |ui| follow(&mut app, ui.ctx())).textures_delta.clear();
        take_output(&ctx).announcements
    };
    let floating = ViewportId::from_hash_of("floating document window");
    assert!(said(ViewportId::ROOT, false).is_empty());
    assert_eq!(said(floating, true), ["The eyedropper is off."]);
    assert!(said(ViewportId::ROOT, true).is_empty(), "the other window said it");
}

#[test]
fn an_injected_eyedropper_release_outside_the_window_starts_no_capture() {
    let mut panel = window(app());
    panel.click("Take the Find color from the art");
    assert!(sampling(&panel.app()));
    let at = panel.app().canvas_view().unwrap().to_screen(Point::new(130.0, 130.0));
    let host = WindowHost::of(panel.ctx());
    let button = PointerButton::Primary;
    let outside = pos2(-20.0, at.y);
    assert!(crate::screen_color::outside_window(panel.ctx(), outside));
    host.inject_click(ViewportId::ROOT, at, button, 1, Mods::NONE, true);
    host.inject_release(ViewportId::ROOT, Some(outside), Released::Button(button));
    for _ in 0..12 {
        if host.injected_idle() {
            break;
        }
        panel.frame();
    }
    assert!(host.injected_idle());
    let app = panel.app();
    assert!(!sampling(&app));
    assert!(!app.screen_pick.busy());
    assert_eq!(app.ui.color_fields.screen, None);
    assert_eq!(app.ui.status, "only the person at the computer can sample the screen");
}
