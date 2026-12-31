use std::sync::Arc;

use craft::behavior::{Mixed, PointerButton};
use craft::keymap::Mods;
use craft::theme::variant::Tone;
use craft::ui::contract::Role;
use craft::ui::runtime::windows::{Released, WindowHost};
use egui::{Key, Modifiers, UiBuilder, pos2, vec2};
use vectorcraft_doc::{CharStyle, FillLayer, NodeId, StrokeLayer, TextRun};
use vectorcraft_engine::Session;

use super::*;
use crate::panels::find_replace_art::ConditionKind;
use crate::panels::swatch_strip;
use crate::tests::panel_harness::Panel;

const FIND: ColorField = ColorField::FindReplaceArt { row: 1, replace: false };
const REPLACE: ColorField = ColorField::FindReplaceArt { row: 1, replace: true };

/// Where the parts of the window stand.
const PANEL: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(300.0, 500.0) };
const STRIP: Rect = Rect { min: pos2(0.0, 520.0), max: pos2(300.0, 1000.0) };
const SWATCHES: Rect = Rect { min: pos2(0.0, 1020.0), max: pos2(300.0, 2000.0) };
const CANVAS: Rect = Rect { min: pos2(0.0, 2020.0), max: pos2(300.0, 2500.0) };

/// A CMYK document with process swatch "Warm", spot swatch "Ink" and gradient swatch "Ramp", an object filled with "Warm"
/// and one, which is selected, filled with "Ink".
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
    app
}

/// Shows one part of the window.
type Part = fn(&mut VectorcraftApp, &mut Ui);

/// The Find & Replace Art panel, the Swatch Strip, the Swatches panel and the canvas, one under the other.
fn window(app: VectorcraftApp) -> Panel {
    let mut panel = Panel::showing(app, |app, ui| {
        begin_frame(app, ui.ctx());
        let parts: [(Rect, Part); _] = [
            (PANEL, find_replace_art::show),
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

fn texts(panel: &Panel) -> (String, String) {
    let app = panel.app();
    let row = &app.ui.find_replace_art_panel.conditions[0];
    (row.find_color.clone(), row.replace_color.clone())
}

/// The `art.replace` params of the panel.
fn params(panel: &Panel) -> Value {
    panel.app().ui.find_replace_art_panel.replace_params(0)
}

/// The fill and stroke of the selected object, and the number of undo steps.
fn art(panel: &Panel) -> (Paint, Paint, usize) {
    let app = panel.app();
    let st = app.session.doc().unwrap();
    let (fill, stroke) = paints(st.doc.node(st.selection.objects[0]).unwrap());
    (fill, stroke, st.history.undo.len())
}

/// Clicks on the strip and in the Swatches panel give the active field each color as the swatch, and leave the art alone.
#[test]
fn swatches_go_to_the_active_field_and_not_to_the_art() {
    let mut panel = window(app());
    let before = art(&panel);
    panel.click("Pick Find Color");
    assert_eq!(active(&panel.app()), Some(FIND));
    assert_eq!(panel.toggled("Pick Find Color"), Some(Mixed::Same(true)));
    click_swatch(&mut panel, STRIP, "Warm");
    assert_eq!(texts(&panel).0, "cmyk 0 40 80 0");
    assert_eq!(params(&panel)["anyColor"], json!({"swatch": "Warm"}));

    panel.click("Pick Replace Color");
    let ink = swatch_at(&panel, STRIP, "Ink");
    panel.click_at_with(ink, Modifiers::ALT);
    assert_eq!(texts(&panel).1, "Ink");
    click_swatch(&mut panel, SWATCHES, "Warm");
    assert_eq!(texts(&panel).1, "cmyk 0 40 80 0");
    click_swatch(&mut panel, SWATCHES, "Ramp");
    assert_eq!(texts(&panel).1, "cmyk 0 40 80 0");
    assert_eq!(panel.app().ui.status, "The color field takes a solid color swatch");
    click_swatch(&mut panel, STRIP, "None");
    assert_eq!(params(&panel)["replaceColor"], json!("none"));
    assert_eq!(art(&panel), before);
}

#[test]
fn the_active_chip_opens_a_color_picker_that_sets_the_field() {
    use crate::dialogs::color_picker;

    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    let mut panel = window(app);
    let before = art(&panel);
    panel.click("Pick Find Color");
    assert_eq!(active(&panel.app()), Some(FIND));
    assert_eq!(color_picker::open_picker(&panel.app()), None);

    panel.click("Pick Find Color");
    let id = color_picker::open_picker(&panel.app()).expect("the second click opens the Color Picker");
    let dialogs = panel.app().dialogs().unwrap();
    let hex = "#2050a0";
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "color", json!(hex))).unwrap();
    panel.frame();
    assert_eq!(art(&panel), before);
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    assert_eq!(texts(&panel).0, hex);
    assert_eq!(art(&panel), before);
}

/// OK in the Color Picker of a field without a color gives it the black that the picker opens on, and OK on the color of
/// a field leaves that as it is.
#[test]
fn ok_gives_an_empty_field_the_color_that_the_picker_opened_on() {
    use crate::dialogs::color_picker;

    for (typed, after) in [("", "#000000"), ("none", "#000000"), ("#336699", "#336699")] {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
        app.ui.find_replace_art_panel.conditions[0].find_color = typed.into();
        let mut panel = window(app);
        (0..2).for_each(|_| panel.click("Pick Find Color"));
        let id = color_picker::open_picker(&panel.app()).expect("the second click opens the Color Picker");
        let dialogs = panel.app().dialogs().unwrap();
        assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
        panel.frame();
        assert_eq!(texts(&panel).0, after, "{typed:?}");
    }
}

/// A swatch of the document that is picked in the Color Picker stays linked in the field, also when its color is the one
/// that the picker opened on.
#[test]
fn a_swatch_from_the_picker_stays_linked() {
    use crate::dialogs::color_picker;

    let mut panel = window(app());
    for _ in 0..2 {
        panel.app().ui.find_replace_art_panel.conditions[0].replace_color = "cmyk 90 20 0 0".into();
        panel.frame();
        while color_picker::open_picker(&panel.app()).is_none() {
            panel.click("Pick Replace Color");
        }
        let id = color_picker::open_picker(&panel.app()).expect("the Color Picker is open");
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatches", json!(true))).unwrap();
        (0..2).for_each(|_| panel.frame());
        // The dialog covers the other parts, so the only swatch by that name is its own.
        panel.click("Ink");
        assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
        panel.frame();
        assert_eq!(texts(&panel).1, "Ink");
        assert_eq!(params(&panel)["replaceColor"], json!({"swatch": "Ink"}));
    }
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
    (0..2).for_each(|_| panel.click("Pick Replace Color"));
    let id = color_picker::open_picker(&panel.app()).expect("the second click opens the Color Picker");
    let place = panel.app().color_dialogs.pickers[0].view.iter().position(|(key, ..)| loaded["library"] == **key);
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatch", json!([place.expect("the library is listed"), 0]))).unwrap();
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    assert_eq!(params(&panel)["replaceColor"], color_json(&Color::cmyk(0.5, 0.0, 1.0, 0.0)));
}

/// Opens the Color Picker of the Replace color, runs `edit`, and picks "Ink" where the picker listed it when it opened.
/// Returns the Replace color that OK sets, and the color that "Ink" had.
fn pick_listed_ink(edit: impl FnOnce(&mut VectorcraftApp)) -> (Value, Value) {
    use crate::dialogs::color_picker;

    let mut panel = window(app());
    (0..2).for_each(|_| panel.click("Pick Replace Color"));
    let id = color_picker::open_picker(&panel.app()).expect("the second click opens the Color Picker");
    let (at, color) = {
        let app = panel.app();
        let swatches = &app.color_dialogs.pickers[0].view[0].2;
        let at = swatches.iter().position(|swatch| swatch.name == "Ink").expect("the view lists Ink");
        (at, color_json(&swatches[at].paint.color().unwrap()))
    };
    edit(&mut panel.app());
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatch", json!([0, at]))).unwrap();
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    (params(&panel)["replaceColor"].clone(), color)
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
        assert_eq!(picked, link.map_or(color, |name| json!({"swatch": name})), "{names:?}");
    }
}

/// After more swatch edits than the session keeps notices of, a swatch that the open Color Picker lists gives its color
/// alone, and a new swatch of its name is not taken for it.
#[test]
fn a_swatch_listed_in_the_picker_loses_its_link_when_notices_are_lost() {
    use vectorcraft_color::Swatch;

    let (picked, color) = pick_listed_ink(|app| {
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
    });
    assert_eq!(picked, color);
}

/// A tolerance above 100 that was set in an RGB document applies as 100 in a CMYK document and is kept.
#[test]
fn a_tolerance_of_an_rgb_document_applies_as_100_in_cmyk() {
    let mut app = app();
    app.ui.find_replace_art_panel.tolerance = 200.0;
    app.ui.find_replace_art_panel.conditions[0].find_color = "cmyk 0 40 80 0".into();
    let mut panel = window(app);
    assert_eq!(params(&panel)["tolerance"], json!(100.0));
    assert!(panel.names().iter().all(|name| name != "No matching objects"), "{:?}", panel.names());
    panel.app().run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    panel.frame();
    assert_eq!(params(&panel)["tolerance"], json!(200.0));
}

/// From Selection sets the type Clipping Mask for a compound path that clips.
#[test]
fn from_selection_reads_a_compound_path_that_clips() {
    let mut app = app();
    app.run("select.all", json!({})).unwrap();
    app.run("object.compoundPath.make", json!({})).unwrap();
    app.session
        .edit("Clip", |doc, sel| {
            doc.node_mut(sel.objects[0]).unwrap().set_clipping_path(true);
            Ok(())
        })
        .unwrap();
    let mut panel = window(app);
    panel.click("From Selection");
    assert_eq!(panel.app().ui.find_replace_art_panel.object_type, "clippingMask");
}

/// Ink values typed in the Color Picker stay ink values in the field.
#[test]
fn a_cmyk_color_from_the_picker_keeps_its_model() {
    use crate::dialogs::color_picker;

    let mut panel = window(app());
    (0..2).for_each(|_| panel.click("Pick Replace Color"));
    let id = color_picker::open_picker(&panel.app()).expect("the second click opens the Color Picker");
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), id, "swatches", json!(false))).unwrap();
    (0..2).for_each(|_| panel.frame());
    for (ink, value) in [("Cyan", "50"), ("Magenta", "20"), ("Yellow", "10"), ("Black", "0")] {
        panel.set_text(ink, value);
        panel.key(Key::Tab, Modifiers::NONE);
    }
    assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), id)));
    panel.frame();
    assert_eq!(params(&panel)["replaceColor"], color_json(&Color::cmyk(0.5, 0.2, 0.1, 0.0)));
}

#[test]
fn a_recent_color_goes_to_the_active_field_from_docked_swatches() {
    let mut app = app();
    let color = Color::cmyk(0.2, 0.4, 0.6, 0.0);
    app.session.recent_colors = [color].into_iter().collect();
    app.ui.swatches_show_recent_colors = true;
    let mut panel = window(app);
    let before = art(&panel);
    panel.click("Pick Find Color");
    click_swatch(&mut panel, SWATCHES, &crate::panels::libraries::own_value(&color));
    assert_eq!(params(&panel)["anyColor"], color_json(&color));
    assert_eq!(art(&panel), before);
}

#[test]
fn a_recent_color_in_the_fill_popover_paints_with_a_field_active() {
    let mut app = app();
    let color = Color::cmyk(0.2, 0.4, 0.6, 0.0);
    app.session.recent_colors = [color].into_iter().collect();
    crate::panels::popup_view::with(&mut app, |app| app.ui.swatches_show_recent_colors = true);
    let mut panel = Panel::new(app, crate::panels::properties::show);
    let before = art(&panel);
    panel.click("Fill");
    panel.frame();
    assert!(panel.shows_role("Fill", Role::DIALOG));

    activate(&mut panel.app(), FIND);
    panel.click_role(&crate::panels::libraries::own_value(&color), Role::LIST_BOX_OPTION);
    assert_eq!(active(&panel.app()), Some(FIND));
    assert_eq!(texts(&panel), Default::default());
    assert_eq!(art(&panel), (Paint::solid(color), before.1, before.2 + 1));
}

/// A swatch dropped on a color sets it, on the chip or on the text field, also when the other color is active. The art
/// and the active field stay as they are, and a gradient swatch sets nothing.
#[test]
fn a_dropped_swatch_sets_the_color_it_lands_on() {
    let mut panel = window(app());
    let before = art(&panel);
    let find = panel.rect("Pick Find Color").center();
    let warm = swatch_at(&panel, STRIP, "Warm");
    panel.drag_between(warm, find, Modifiers::NONE);
    assert_eq!(texts(&panel), ("cmyk 0 40 80 0".to_owned(), String::new()));
    assert_eq!(params(&panel)["anyColor"], json!({"swatch": "Warm"}));
    assert_eq!(active(&panel.app()), None);

    panel.click("Pick Find Color");
    let replace = panel.rect("Pick Replace Color").center();
    let ink = swatch_at(&panel, SWATCHES, "Ink");
    panel.drag_between(ink, replace, Modifiers::NONE);
    assert_eq!(texts(&panel), ("cmyk 0 40 80 0".to_owned(), "Ink".to_owned()));
    assert_eq!(active(&panel.app()), Some(FIND));

    let ramp = swatch_at(&panel, SWATCHES, "Ramp");
    panel.drag_between(ramp, replace, Modifiers::NONE);
    assert_eq!(texts(&panel).1, "Ink");
    let none = swatch_at(&panel, STRIP, "None");
    panel.drag_between(none, replace, Modifiers::NONE);
    assert_eq!(params(&panel)["replaceColor"], json!("none"));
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
    let param = |app: &mut VectorcraftApp, drag: &PanelDrag| ColorPick::of_drag(app, drag).map(|pick| pick.param());
    assert_eq!(param(&mut app, &row), Some(json!({"swatch": "Ink"})));
    assert_eq!(param(&mut app, &tint(home)), Some(json!({"swatch": "Ink", "tint": 50.0})));
    assert_eq!(ColorPick::of_drag(&mut app, &tint(reverted)), alone);
    assert!(!takes_drag(&row, Some(reverted)), "a swatch row from before the revert");

    app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let yellow = json!({"name": "Ink", "color": {"c": 0, "m": 0, "y": 100, "k": 0}, "spot": true});
    app.run("swatch.new", yellow.clone()).unwrap();
    assert_eq!(ColorPick::of_drag(&mut app, &row), alone);
    assert_eq!(ColorPick::of_drag(&mut app, &tint(home)), alone);
    assert_eq!(ColorPick::of_drag(&mut app, &lab_row), Some(ColorPick::color(lab_shown)));
    assert_eq!(param(&mut app, &registration), Some(json!({"swatch": "[Registration]"})));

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

    let colors = |app: &VectorcraftApp| {
        let row = &app.ui.find_replace_art_panel.conditions[0];
        (row.find_color.clone(), row.replace_color.clone())
    };
    let before = colors(&app);
    app.session.doc_mut().unwrap().reverts += 1;
    take_drop(&mut app, FIND, &row);
    take_drop(&mut app, REPLACE, &row);
    assert_eq!(colors(&app), before);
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
    let steps = art(&panel).2;
    click_swatch(&mut panel, STRIP, "Warm");
    let ink = swatch_at(&panel, STRIP, "Ink");
    panel.click_at_with(ink, Modifiers::ALT);
    let (fill, stroke, after) = art(&panel);
    assert_eq!((fill.color(), after), (Some(Color::cmyk(0.0, 0.4, 0.8, 0.0)), steps + 2));
    assert!(matches!(stroke, Paint::Solid { swatch: Some(name), .. } if name == "Ink"));
    assert_eq!(texts(&panel), Default::default());
}

/// The active field survives keyboard focus moving to the strip, whose focused chip gives it the color.
#[test]
fn a_focused_chip_fills_the_active_field() {
    let mut panel = window(app());
    let before = art(&panel);
    panel.click("Pick Replace Color");
    assert_eq!(active(&panel.app()), Some(REPLACE));
    // The strip comes before the Swatches panel, so this is its chip.
    panel.focus("Ink");
    panel.key(Key::Space, Modifiers::NONE);
    assert_eq!(texts(&panel), (String::new(), "Ink".to_owned()));
    assert_eq!(art(&panel), before);
}

/// The field ends with a press elsewhere, Escape, another document, a removed condition and a closed panel.
#[test]
fn the_field_stops_being_active() {
    type End = fn(&mut Panel);
    let ends: [(&str, End); 5] = [
        ("canvas", |panel| panel.click_at(CANVAS.center())),
        ("another control", |panel| panel.click("Hidden Layers")),
        ("Escape", |panel| panel.key(Key::Escape, Modifiers::NONE)),
        ("document", |panel| drop(panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap())),
        ("condition", |panel| panel.app().ui.find_replace_art_panel.conditions.clear()),
    ];
    for (name, end) in ends {
        let mut panel = window(app());
        panel.click("Pick Find Color");
        assert_eq!(active(&panel.app()), Some(FIND), "{name}");
        end(&mut panel);
        (0..3).for_each(|_| panel.frame());
        assert_eq!(active(&panel.app()), None, "{name}");
    }
}

/// Swap exchanges the two colors with their swatches, also when one is empty, and is off when both are.
#[test]
fn swap_exchanges_the_colors() {
    let mut panel = window(app());
    assert!(!panel.enabled("Swap Find and Replace Colors"));
    panel.click("Pick Find Color");
    click_swatch(&mut panel, STRIP, "Ink");
    panel.click("Swap Find and Replace Colors");
    assert_eq!(texts(&panel), (String::new(), "Ink".to_owned()));
    assert_eq!(params(&panel)["replaceColor"], json!({"swatch": "Ink"}));
    assert_eq!(params(&panel)["anyColor"], Value::Null);
}

/// The notice of a color that was set names the color of that side as it is now, and goes when the side is empty or its
/// condition is gone or of another kind.
#[test]
fn the_notice_of_a_color_follows_the_color() {
    let mut panel = window(app());
    panel.click("Pick Replace Color");
    click_swatch(&mut panel, STRIP, "Warm");
    panel.click("Pick Find Color");
    click_swatch(&mut panel, STRIP, "Ink");
    panel.frame();
    assert!(panel.is_live("Find: Ink"));

    panel.click("Swap Find and Replace Colors");
    panel.frame();
    assert!(!panel.is_live("Find: Ink"));
    assert!(panel.is_live("Find: cmyk 0 40 80 0"));
    panel.click("Clear Find Color");
    panel.frame();
    assert!(!panel.is_live("Find: cmyk 0 40 80 0"));

    panel.click("Pick Replace Color");
    click_swatch(&mut panel, STRIP, "Ink");
    panel.app().run("swatch.edit", json!({"name": "Ink", "newName": "Deep"})).unwrap();
    panel.frame();
    assert!(panel.is_live("Replace: Deep"));
    for (kind, shown) in [(ConditionKind::Name, false), (ConditionKind::Color, true)] {
        panel.app().ui.find_replace_art_panel.conditions[0].kind = kind;
        panel.frame();
        assert_eq!(panel.is_live("Replace: Deep"), shown, "{kind:?}");
    }
    panel.click("Remove Condition");
    panel.frame();
    assert!(!panel.is_live("Replace: Deep"));
}

/// The notice of a color names a swatch exactly, with the spaces around its name.
#[test]
fn the_notice_of_a_color_keeps_the_spaces_of_a_swatch_name() {
    let mut app = app();
    let document = app.session.active().unwrap().uid;
    let picked = PickedSwatch { document, name: " Ink ".to_owned(), tint: None };
    let paint = Paint::Solid { color: Color::rgb(0.0, 1.0, 0.0), swatch: Some(" Ink ".to_owned()), tint: 1.0 };
    find_replace_art::set_color(&mut app, 1, false, ColorPick { paint, swatch: Some(picked) });
    assert_eq!(app.ui.find_replace_art_panel.notice().map(|(_, text)| text).as_deref(), Some("Find:  Ink "));
}

/// The error of a Replace that fails takes the place of the notice of a color.
#[test]
fn a_failed_replace_takes_the_place_of_the_color_notice() {
    let mut panel = window(app());
    panel.click("Pick Find Color");
    click_swatch(&mut panel, STRIP, "Ink");
    panel.app().ui.find_replace_art_panel.conditions[0].replace_color = "no color".into();
    panel.click_role("Replace", Role::BUTTON);
    panel.frame();
    assert!(!panel.is_live("Find: Ink"));
    let notice = panel.app().ui.find_replace_art_panel.notice();
    assert_eq!(notice.map(|(tone, _)| tone), Some(Tone::Bad));
}

/// A renamed swatch keeps its pick, a deleted one leaves its color, and typing replaces the pick.
#[test]
fn a_pick_follows_its_swatch() {
    let mut panel = window(app());
    panel.click("Pick Find Color");
    click_swatch(&mut panel, STRIP, "Ink");
    panel.app().run("swatch.edit", json!({"name": "Ink", "newName": "Deep"})).unwrap();
    panel.frame();
    assert_eq!(params(&panel)["anyColor"], json!({"swatch": "Deep"}));
    panel.app().run("swatch.delete", json!({"name": "Deep"})).unwrap();
    panel.frame();
    assert_eq!(texts(&panel).0, "cmyk 90 20 0 0");
    panel.app().ui.find_replace_art_panel.conditions[0].find_color = "#00ff00".into();
    assert_eq!(params(&panel)["anyColor"], json!("#00ff00"));
}

/// A swatch that is deleted while its field has other text does not come back with a new swatch of the name.
#[test]
fn a_pick_behind_changed_text_follows_its_swatch() {
    let mut app = app();
    let st = app.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    find_replace_art::set_color(&mut app, 1, false, ink);
    app.ui.find_replace_art_panel.conditions[0].find_color = "In".into();
    app.run("swatch.delete", json!({"name": "Ink"})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#00ff00", "spot": true})).unwrap();
    let row = &mut app.ui.find_replace_art_panel.conditions[0];
    assert_eq!(row.find_color, "In");
    row.find_color = "Ink".into();
    assert_eq!(app.ui.find_replace_art_panel.replace_params(0)["anyColor"], json!("Ink"));
}

/// After more swatch edits than the session keeps notices of, both picks have the color alone, and a new swatch of the
/// name is not taken for the picked one. Text that was changed stays as typed.
#[test]
fn picks_leave_their_swatch_when_swatch_notices_are_lost() {
    use vectorcraft_color::Swatch;

    let mut app = app();
    let others = |index| Swatch { name: format!("Other {index}"), paint: Paint::solid(Color::BLACK), global: false, spot: false };
    let add = app.session.edit("Add Swatches", |doc, _| {
        doc.swatches.extend((0..4096).map(others));
        Ok(())
    });
    add.unwrap();
    let st = app.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    let color = color_json(&ink.paint().color().unwrap());
    for replace in [false, true] {
        find_replace_art::set_color(&mut app, 1, replace, ink.clone());
    }
    app.ui.find_replace_art_panel.conditions[0].find_color = "In".into();
    // The notice of the first swatch deleted is the one that is dropped.
    let deleted = |swatch: &Swatch| swatch.name == "Ink" || swatch.name.starts_with("Other ");
    let delete = app.session.edit("Delete Swatches", |doc, _| {
        doc.swatches.retain(|swatch| !deleted(swatch));
        Ok(())
    });
    delete.unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#00ff00", "spot": true})).unwrap();

    let mut panel = window(app);
    assert_eq!(params(&panel)["replaceColor"], color);
    assert_eq!(texts(&panel).0, "In");
    panel.app().ui.find_replace_art_panel.conditions[0].find_color = "Ink".into();
    panel.frame();
    assert_eq!(params(&panel)["anyColor"], json!("Ink"));
}

/// The Escape that ends the field does not reach the window's own uses of the key. The next one does.
#[test]
fn the_escape_that_ends_the_field_does_nothing_else() {
    let passed_on = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = passed_on.clone();
    let mut panel = Panel::showing(app(), move |app, ui| {
        begin_frame(app, ui.ctx());
        find_replace_art::show(app, ui);
        if keys::with_window_intents(ui.ctx(), false, |window| window.take(keys::Intent::Cancel)) {
            count.set(count.get() + 1);
        }
    });
    panel.click("Pick Find Color");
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
    panel.click("Pick Find Color");
    // The strip comes before the Swatches panel, so this is its chip.
    panel.secondary_click("Ink");
    assert_eq!(texts(&panel).0, "Ink");
    assert_eq!(art(&panel), before);
}

#[test]
fn replacing_conditions_ends_the_active_field() {
    for action in ["Clear", "From Selection"] {
        let mut panel = window(app());
        panel.click("Pick Find Color");
        panel.focus(action);
        assert_eq!(active(&panel.app()), Some(FIND));
        panel.frame_with(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        assert_eq!(active(&panel.app()), None, "{action}");
    }
}

#[test]
fn from_selection_keeps_a_swatch_link_and_tint() {
    let mut panel = window(app());
    let (plain, linked, color) = {
        let mut app = panel.app();
        let ids = app.session.doc().unwrap().doc.selectable_art();
        let [plain, linked] = ids.as_slice() else { panic!("expected two rectangles") };
        let (plain, linked) = (plain.0, linked.0);
        app.run("paint.setFill", json!({"ids": [linked], "swatch": "Ink", "tint": 50})).unwrap();
        let color = paints(app.session.doc().unwrap().doc.node(NodeId(linked)).unwrap()).0.color().unwrap();
        let direct = color_json(&color);
        app.run("paint.setFill", json!({"ids": [plain], "color": direct, "keepModel": true})).unwrap();
        assert_eq!(paints(app.session.doc().unwrap().doc.node(NodeId(plain)).unwrap()).0, Paint::solid(color));
        (plain, linked, direct)
    };
    for (selected, filter, found) in [(linked, json!({"swatch": "Ink", "tint": 50.0}), json!([linked])), (plain, color, json!([plain, linked]))] {
        panel.app().run("select.set", json!({"ids": [selected]})).unwrap();
        panel.click("From Selection");
        let mut app = panel.app();
        let query = app.ui.find_replace_art_panel.filter_params(0);
        assert_eq!(query["fillColor"], filter);
        assert_eq!(app.run("art.find", query).unwrap()["ids"], found);
    }
}

/// Find and Replace stand beside each other at the width of a docked panel and one under the other in a narrow one. Each
/// chip stays on the line of its eyedropper, and no hex/text input fields are shown.
#[test]
fn the_colors_stand_beside_each_other_where_there_is_room() {
    for (width, beside) in [(300.0, true), (120.0, false)] {
        let mut panel = Panel::showing(app(), find_replace_art::show);
        panel.room(vec2(width, 600.0));
        (0..4).for_each(|_| panel.frame());
        assert!(!panel.shows_role("Find:", Role::TEXT_INPUT));
        assert!(!panel.shows_role("Replace:", Role::TEXT_INPUT));
        let chip = |name: &str| panel.rects(name)[0];
        let (find, replace) = (chip("Pick Find Color"), chip("Pick Replace Color"));
        assert_eq!((find.center().y - replace.center().y).abs() < 1.0, beside, "{width}: {find} {replace}");
        for (chip, dropper) in [(find, "Take the Find color from the art"), (replace, "Take the Replace color from the art")] {
            let rects = panel.rects(dropper);
            assert!(!rects.is_empty(), "{dropper}");
            let on_line = rects.into_iter().any(|r| (r.center().y - chip.center().y).abs() < 1.0);
            assert!(on_line, "{width}: {dropper}");
        }
    }
}

#[test]
fn clear_removes_only_the_cleared_sides_color_param() {
    let mut a = app();
    let st = a.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    let other = ColorPick::color(vectorcraft_color::Color::rgb(0.0, 1.0, 0.0));
    find_replace_art::set_color(&mut a, 1, false, ink);
    find_replace_art::set_color(&mut a, 1, true, other);
    let mut panel = window(a);
    assert!(params(&panel).get("anyColor").is_some());
    assert!(params(&panel).get("replaceColor").is_some());

    panel.click("Clear Find Color");
    assert_eq!(texts(&panel).0, "");
    assert_eq!(texts(&panel).1, "#00ff00");
    assert!(params(&panel).get("anyColor").is_none(), "clearing Find omits its color param");
    assert!(params(&panel).get("replaceColor").is_some(), "Replace color stays");

    panel.click("Clear Replace Color");
    assert_eq!(texts(&panel), (String::new(), String::new()));
    assert!(params(&panel).get("replaceColor").is_none(), "clearing Replace omits its color param");
    assert!(params(&panel).get("colorTarget").is_none(), "clearing Replace omits colorTarget");
}

#[test]
fn chip_exposes_empty_none_and_linked_swatch_values() {
    let empty = window(app());
    assert_eq!(empty.value("Pick Find Color").as_deref(), Some("Empty"));
    assert_eq!(empty.value("Pick Replace Color").as_deref(), Some("Empty"));

    let mut a = app();
    let st = a.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    find_replace_art::set_color(&mut a, 1, false, ColorPick::none());
    find_replace_art::set_color(&mut a, 1, true, ink);
    let panel = window(a);
    assert_eq!(panel.value("Pick Find Color").as_deref(), Some("None"));
    assert_eq!(panel.description("Pick Find Color").as_deref(), Some("none"));
    assert_eq!(panel.description("Pick Replace Color").as_deref(), Some("Ink"));
}

#[test]
fn a_pick_stays_detached_when_a_swatch_name_is_reused_offscreen() {
    let mut app = app();
    let st = app.session.doc().unwrap();
    let ink = ColorPick::swatch(st.uid, &st.doc, "Ink", None).unwrap();
    let original_color = color_json(&ink.paint().color().unwrap());
    find_replace_art::set_color(&mut app, 1, false, ink);

    for (command, args, name) in
        [("swatch.edit", json!({"name": "Ink", "newName": "Deep"}), "Deep"), ("edit.undo", json!({}), "Ink"), ("edit.redo", json!({}), "Deep")]
    {
        app.run(command, args).unwrap();
        assert_eq!(app.ui.find_replace_art_panel.replace_params(0)["anyColor"], json!({"swatch": name}));
    }

    for (command, args) in [
        ("swatch.delete", json!({"name": "Deep"})),
        ("edit.undo", json!({})),
        ("edit.redo", json!({})),
        ("swatch.new", json!({"name": "Deep", "color": "#00ff00", "spot": true})),
    ] {
        app.run(command, args).unwrap();
        assert_eq!(app.ui.find_replace_art_panel.replace_params(0)["anyColor"], original_color, "{command}");
    }
    assert_eq!(params(&window(app))["anyColor"], original_color);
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
    panel.click("Take the Find color from the art");
    assert!(sampling(&panel.app()));
    panel.key(Key::Escape, Modifiers::NONE);
    {
        let app = panel.app();
        assert_eq!((sampling(&app), active(&app)), (false, Some(FIND)));
    }
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(active(&panel.app()), None);

    panel.click("Take the Find color from the art");
    panel.frame();
    let at = panel.app().canvas_view().unwrap().to_screen(Point::new(130.0, 130.0));
    panel.click_at(at);
    assert_eq!(texts(&panel).0, "Ink");
    {
        let app = panel.app();
        assert_eq!((sampling(&app), active(&app)), (false, Some(FIND)));
    }
    assert_eq!(art(&panel), before);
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
