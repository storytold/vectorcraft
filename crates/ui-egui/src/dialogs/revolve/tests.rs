//! The 3D dialog through the app frame: what its controls do to the document.

use craft::ui::patterns::form_dialogs::FieldValue;
use egui::{Key, Modifiers, vec2};
use serde_json::{Value, json};
use vectorcraft_effects::{CLASSIC_EXTRUDE, CLASSIC_REVOLVE, EXTRUDE, REVOLVE, merged_params};
use vectorcraft_engine::Session;

use super::super::effect;
use super::super::three_d::tests_support::ThreeD;
use crate::VectorcraftApp;

include!("../../tests/support/dialogs/revolve/tests.rs");

fn maps(h: &ThreeD) -> Vec<vectorcraft_effects::SurfaceMap> {
    vectorcraft_effects::surface_maps(&json!({"mapArt": h.json("mapArt")}))
}

/// In a dialog too narrow for all the pages, the More tabs menu opens the page that does not fit.
#[test]
fn the_more_tabs_menu_opens_the_lighting_page() {
    let fields = std::rc::Rc::new(std::cell::RefCell::new(craft::ui::patterns::form_dialogs::DialogFields::new()));
    let drawn = std::rc::Rc::clone(&fields);
    let pages = super::pages(REVOLVE, super::Place::Dialog);
    let app = VectorcraftApp::new(Session::new(), Default::default());
    let mut panel = crate::tests::panel_harness::Panel::showing(app, move |_, ui| super::page_tabs(ui, &mut drawn.borrow_mut(), &pages));
    panel.pick_hidden_tab("Lighting");
    assert_eq!(fields.borrow().text("__page"), Some("lighting"));
}

#[test]
fn map_art_maps_a_symbol_onto_a_surface_of_extrude_and_bevel_classic() {
    let mut h = opened(with_symbol("M50 50L150 50L150 150L50 150Z"), json!({"effect":CLASSIC_EXTRUDE,"item":null}));
    h.set("__page", json!("mapArt"));
    let count = h.surfaces().map_or(0, |s| s.len());
    assert!(count >= 6, "a square's solid has at least six surfaces: {count}");
    // The Symbol menu maps the symbol onto the surface shown, the first.
    h.choose("Symbol", "None", "Mark");
    assert_eq!(maps(&h).iter().map(|m| (m.surface, m.symbol.as_str(), m.scale_x)).collect::<Vec<_>>(), [(1, "Mark", 100.0)]);
    h.set("__mapSurface", json!(2));
    assert_eq!(maps(&h).len(), 1, "the next surface has no map until it is given one");
    h.set("__mapSurface", json!(1));
    h.press("Scale to Fit");
    assert!(maps(&h)[0].scale_x > 100.0, "the 10-point art is scaled up to the 100-point cap: {:?}", maps(&h));
    h.press("Done");
    assert_ne!(h.fields().text("__page"), Some("mapArt"), "Done goes back to the effect's options");
    h.ok();
    let app = h.app();
    let state = app.session.doc().unwrap();
    let params = &state.doc.node(state.selection.objects[0]).unwrap().appearance.effects[0].params;
    assert_eq!(vectorcraft_effects::surface_maps(params).len(), 1, "{params}");
    assert!(params.get("__mapArt").is_none() && params.get("__mapSurface").is_none(), "the dialog's own state stays out of the effect");
}

/// The surfaces Map Art lists for the dialog's effect, by kind.
fn listed(h: &ThreeD) -> Vec<vectorcraft_effects::SurfaceKind> {
    h.surfaces().expect("Map Art lists the surfaces").iter().map(|s| s.kind).collect()
}

#[test]
fn map_art_places_art_on_each_part_of_a_revolved_profile() {
    use vectorcraft_effects::SurfaceKind;

    // The square touches the axis, so the side of it there is no surface.
    let mut h = opened(with_symbol("M50 50L150 50L150 150L50 150Z"), json!({"effect": CLASSIC_REVOLVE, "item": null}));
    h.set("__page", json!("mapArt"));
    let parts = listed(&h);
    assert_eq!(parts, [SurfaceKind::Wall; 3]);
    assert!(h.fixture.by_label("Split into Surfaces").is_none(), "there is no map to split");
    h.set("__mapSurface", json!(2));
    h.choose("Symbol", "None", "Mark");
    assert_eq!(maps(&h).iter().map(|m| m.surface).collect::<Vec<_>>(), [2]);
    assert_eq!(h.json("mapRuns"), json!(true), "the map is on a part");
    assert_eq!(listed(&h), parts, "a map leaves the list as it was");
    h.press("Clear All");
    h.settle();
    assert_eq!(listed(&h), parts, "and so does clearing it");
    h.cancel();
}

#[test]
fn map_art_refuses_duplicate_surfaces_and_non_boolean_map_runs() {
    let mut h = opened(with_symbol(SQUARE), json!({"effect": CLASSIC_REVOLVE, "item": null}));
    h.set("__page", json!("mapArt"));
    let map = json!({"surface": 1, "symbol": "Mark"});
    h.set("mapArt", json!([map]));
    h.set("mapRuns", json!(true));
    let before = (h.json("mapArt"), h.json("mapRuns"));
    assert_eq!(before, (json!([map]), json!(true)));

    for (key, value, reason) in [("mapArt", json!([map, map]), "more than once"), ("mapRuns", json!("false"), "`mapRuns`")] {
        let reply = crate::testing::control_reply(&mut h.app(), "ui.dialog.set", json!({"field": key, "value": value}));
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["error"].to_string().contains(reason), "{reply}");
        assert_eq!((h.json("mapArt"), h.json("mapRuns")), before);
    }
}

/// Map Art lists the surfaces of the applied effect with its stored settings, also those that an edit does not send.
#[test]
fn map_art_lists_the_surfaces_of_an_applied_effects_own_settings() {
    use vectorcraft_effects::SurfaceKind;

    let mut app = with_symbol("M50 50L150 50L150 150L50 150Z");
    app.run("effect.apply", json!({"effect": CLASSIC_REVOLVE, "item": null, "params": {"angle": 180}})).unwrap();
    let mut h = opened(app, json!({"effect": CLASSIC_REVOLVE, "index": 0, "item": null}));
    h.set("__page", json!("mapArt"));
    assert!(listed(&h).iter().any(|kind| *kind != SurfaceKind::Wall), "half a turn has flat ends: {:?}", listed(&h));
    h.cancel();
}

/// A map of a drawing saved before the parts were numbered lies around the whole side, the one surface listed, until
/// Split gives each part its own.
#[test]
fn split_gives_a_saved_map_its_part_of_the_profile() {
    use vectorcraft_effects::SurfaceKind;

    let mut app = with_symbol("M50 50L150 50L150 150L50 150Z");
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let saved = json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]});
    app.run("effect.apply", json!({"effect": CLASSIC_REVOLVE, "item": null, "params": saved})).unwrap();
    let mut h = opened(app, json!({"effect": CLASSIC_REVOLVE, "index": 0, "item": null}));
    h.set("__page", json!("mapArt"));
    assert_eq!(listed(&h), [SurfaceKind::Side]);
    h.press("Split into Surfaces");
    h.settle();
    assert_eq!(listed(&h), [SurfaceKind::Wall; 3]);
    assert_eq!(maps(&h).iter().map(|m| m.surface).collect::<Vec<_>>(), [2], "the outer wall holds the middle of the side");
    assert_eq!(h.json("__mapSurface").as_f64(), Some(2.0), "the page shows the art's surface");
    assert!(h.fixture.by_label("Split into Surfaces").is_none(), "the side is split");
    let moved = maps(&h)[0].clone();
    assert!(moved.x != 0.0, "the middle of the side is not the middle of the part: {moved:?}");
    assert_eq!(h.fields().number("mapX"), Some(moved.x), "the page shows where the art is now");
    h.ok();
    assert_eq!(stored(&h, CLASSIC_REVOLVE)["mapRuns"], json!(true));
    undo(&h);
    assert_eq!(stored(&h, CLASSIC_REVOLVE)["mapRuns"], json!(false), "the split and its preview are one step");
}

#[test]
fn split_requires_one_target() {
    use super::super::three_d_classic::MAP_SPLIT;

    let mut app = with_symbol(SQUARE);
    let first = app.session.doc().unwrap().selection.objects[0].0;
    let second = app.run("path.create", json!({"d": "M20 20 L80 40 L60 140 Z"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [first, second]})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let saved = json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]});
    app.run("effect.apply", json!({"effect": CLASSIC_REVOLVE, "item": null, "params": saved})).unwrap();
    let mut h = opened(app, json!({"effect": CLASSIC_REVOLVE, "index": 0, "item": null}));
    h.set("__page", json!("mapArt"));
    let before = maps(&h);
    h.press("Split into Surfaces");
    h.settle();
    let fields = h.fields();
    let reason = fields.text(MAP_SPLIT).expect("a split refusal");
    assert!(reason.contains("Select one object"));
    assert!(h.fixture.texts().iter().any(|t| t.text.contains(reason)));
    assert_eq!(maps(&h), before);
    assert_eq!(h.json("mapRuns"), json!(false));
    h.cancel();
}

/// A profile with more parts than Map Art lists keeps its side as one surface, and the page says why.
#[test]
fn map_art_says_why_a_long_profile_has_one_surface() {
    let zigzag = (1..=300).fold("M100 0".to_string(), |d, i| format!("{d}L{} {i}", 100 + i % 2 * 10));
    let mut app = with_symbol(&zigzag);
    app.run("paint.setFill", json!({"none": true})).unwrap();
    let mut h = opened(app, json!({"effect": CLASSIC_REVOLVE, "item": null}));
    h.set("__page", json!("mapArt"));
    assert_eq!(listed(&h), [vectorcraft_effects::SurfaceKind::Side]);
    let note = vectorcraft_effects::SIDE_STAYS_WHOLE;
    assert!(h.fixture.texts().iter().any(|t| t.text.contains(note)), "the note is on the page");
    assert!(h.fixture.by_label("Split into Surfaces").is_none());
    // Its first map is marked as around the whole side, where it stays when the profile gets fewer parts.
    h.choose("Symbol", "None", "Mark");
    assert_eq!((maps(&h).len(), h.json("mapRuns")), (1, json!(false)));
    h.cancel();
}

/// On the Lighting page the selected light's rows line up with the page's own rows: Intensity's slider starts where
/// Ambient Light's does, in the 3D effects and in the classic ones.
#[test]
fn the_light_settings_start_at_the_lighting_pages_controls() {
    use craft::ui::contract::Role;
    use craft::ui::dialog::StackDialog as _;

    use super::super::three_d;
    use crate::tests::panel_harness::Panel;

    fn whole_frame(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.tick(ui.ctx());
        app.ui(ui);
    }
    fn settle(panel: &mut Panel) {
        for _ in 0..6 {
            panel.frame();
        }
    }

    for effect_name in [EXTRUDE, CLASSIC_EXTRUDE] {
        let mut panel = Panel::new(with_symbol("M50 50L150 50L150 150L50 150Z"), whole_frame);
        panel.room(vec2(1440.0, 900.0));
        settle(&mut panel);
        if let Err(e) = effect::open(&mut panel.app(), &json!({"effect": effect_name, "item": null})) {
            panic!("{effect_name}: the dialog did not open: {e}");
        }
        settle(&mut panel);
        let ctx = panel.ctx().clone();
        let page = three_d::with_fields(&mut panel.app(), |d| d.set_json_field(&ctx, "__page", json!("lighting")));
        assert!(matches!(page, Some(Ok(()))), "{effect_name}: {page:?}");
        if effect_name == CLASSIC_EXTRUDE {
            let surface = three_d::with_fields(&mut panel.app(), |d| d.set_json_field(&ctx, "surface", json!("plastic")));
            assert!(matches!(surface, Some(Ok(()))), "{effect_name}: {surface:?}");
        }
        settle(&mut panel);
        let intensity = panel.rect_role("Intensity", Role::SLIDER);
        let ambient = panel.rect_role("Ambient Light", Role::SLIDER);
        assert!((intensity.left() - ambient.left()).abs() <= 0.5, "{effect_name}: Intensity at {intensity:?}, Ambient Light at {ambient:?}");
    }
}

/// Map Art's Symbol: a symbol highlighted with the arrow keys maps nothing and leaves the drawing as it was, Escape
/// closes the list with the dialog open and nothing changed, and Enter maps the symbol.
#[test]
fn a_highlighted_map_art_symbol_applies_only_once_it_is_chosen() {
    use craft::ui::contract::Role;
    use craft::ui::dialog::StackDialog as _;

    use super::super::three_d;
    use crate::tests::panel_harness::Panel;

    fn whole_frame(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.tick(ui.ctx());
        app.ui(ui);
    }
    fn settle(panel: &mut Panel) {
        for _ in 0..6 {
            panel.frame();
        }
    }

    let mut panel = Panel::new(with_symbol("M50 50L150 50L150 150L50 150Z"), whole_frame);
    panel.room(vec2(1440.0, 900.0));
    settle(&mut panel);
    if let Err(e) = effect::open(&mut panel.app(), &json!({"effect": CLASSIC_EXTRUDE, "item": null})) {
        panic!("the dialog did not open: {e}");
    }
    settle(&mut panel);
    let ctx = panel.ctx().clone();
    let page = three_d::with_fields(&mut panel.app(), |d| d.set_json_field(&ctx, "__page", json!("mapArt")));
    assert!(matches!(page, Some(Ok(()))), "{page:?}");
    settle(&mut panel);
    let state = |panel: &Panel| {
        let mut app = panel.app();
        let maps = three_d::with_fields(&mut app, |d| d.json_fields()).flatten().and_then(|v| v.get("mapArt").cloned()).unwrap_or(Value::Null);
        (maps, app.session.doc().unwrap().doc.clone())
    };
    let before = state(&panel);
    assert!(vectorcraft_effects::surface_maps(&json!({"mapArt": before.0})).is_empty(), "no surface has a map yet");
    panel.click_role("Symbol", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    settle(&mut panel);
    assert_eq!(state(&panel), before, "a highlighted symbol maps nothing");
    panel.key(Key::Escape, Modifiers::NONE);
    settle(&mut panel);
    assert!(panel.app().three_d_dialog.is_some(), "Escape closes the list, not the dialog");
    assert_eq!(state(&panel), before, "Escape leaves the maps as they were");
    panel.click_role("Symbol", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    settle(&mut panel);
    assert!(panel.app().three_d_dialog.is_some(), "Enter in the list keeps the dialog open");
    let maps = vectorcraft_effects::surface_maps(&json!({"mapArt": state(&panel).0}));
    assert_eq!(maps.iter().map(|m| (m.surface, m.symbol.as_str())).collect::<Vec<_>>(), [(1, "Mark")], "Enter maps the symbol");
}

#[test]
fn map_art_maps_no_more_surfaces_than_an_object_takes() {
    let max = vectorcraft_effects::MAX_MAPS;
    let mut h = opened(with_symbol(&many_surfaces()), json!({"effect":CLASSIC_EXTRUDE,"item":null}));
    h.set("__page", json!("mapArt"));
    assert!(h.surfaces().map_or(0, |s| s.len()) > max);
    // Every map the object takes is used, and the surface shown has none.
    let full: Vec<Value> = (1..=max).map(|surface| json!({"surface": surface, "symbol": "Mark"})).collect();
    h.set("mapArt", json!(full));
    h.set("__mapSurface", json!(max + 1));
    h.press("Symbol");
    if let Some(mark) = h.fixture.by_label("Mark") {
        h.fixture.click(&mark);
    }
    assert_eq!(maps(&h).len(), max, "no map past the limit is written");
}

#[test]
fn map_art_surfaces_stay_with_the_effect_when_selection_changes() {
    let mut app = with_symbol(SQUARE);
    let original = app.session.doc().unwrap().selection.objects[0];
    let other = app.run("path.create", json!({"d": "M20 20 L80 40 L60 140 Z"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [original.0]})).unwrap();
    app.run("effect.apply", json!({"effect": CLASSIC_EXTRUDE, "item": null})).unwrap();
    let mut h = opened(app, json!({"effect": CLASSIC_EXTRUDE, "index": 0, "item": null}));
    h.set("preview", json!(false));
    h.set("__page", json!("mapArt"));
    let surfaces = h.surfaces().unwrap();

    h.app().run("select.set", json!({"ids": [other]})).unwrap();
    h.settle();

    assert_eq!(h.app().session.doc().unwrap().selection.objects[0].0, other.as_u64().unwrap());
    assert_eq!(h.surfaces().unwrap(), surfaces);
    assert_eq!(h.app().canvas.map_surfaces.as_ref().unwrap().0.object, original);
}

#[test]
fn map_art_surfaces_follow_the_active_document() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    for d in ["M50 50L150 50L150 150L50 150Z", "M50 50L80 50L80 200L50 200Z"] {
        app.run("file.new", json!({"width":300,"height":300})).unwrap();
        app.run("path.create", json!({"d": d})).unwrap();
    }
    let key = |h: &ThreeD| {
        let app = h.app();
        let st = app.session.active().unwrap();
        (st.selection.objects.first().copied(), st.revision)
    };
    let mut h = opened(app, json!({"effect":CLASSIC_EXTRUDE,"item":null}));
    h.set("preview", json!(false));
    h.set("__page", json!("mapArt"));
    let second = h.surfaces().unwrap();
    let at_second = key(&h);
    assert!(h.app().session.set_active(0));
    // The preview the dialog opened with moved the second document's revision on: the first is given the same, so
    // only the document tells the two objects apart.
    h.app().session.active_mut().unwrap().revision = at_second.1;
    h.settle();
    assert_eq!(key(&h), at_second, "both documents' objects have the same id and revision");
    let first = h.surfaces().unwrap();
    assert_ne!(first, second, "the two objects' solids differ in size");
    assert!(h.app().session.set_active(1));
    h.settle();
    assert_eq!(h.surfaces().unwrap(), second, "back on the second document its own surfaces");
}

/// A mixed rotation (the 3D and Materials panel's selected effects differ) leaves the cube off. It is tested at the
/// row: `effect::open` never marks a value mixed, only the panel does.
#[test]
fn the_track_cube_is_off_while_a_rotation_is_mixed() {
    use std::{cell::RefCell, rc::Rc};
    let fields = Rc::new(RefCell::new(craft::ui::patterns::form_dialogs::DialogFields::from_pairs([
        ("rotationX", 0.0),
        ("rotationY", 10.0),
        ("rotationZ", 0.0),
    ])));
    fields.borrow_mut().set_mixed("rotationX");
    let shown = fields.clone();
    let params = [vectorcraft_ui_dialogs::track_cube::testing::row()];
    let mut fixture = craft::ui::testing::Fixture::new(move |ui| {
        craft::ui::patterns::form_dialogs::ParamRows::new("Rotation", &params, craft::ui::contract::Bind::bound(&mut *shown.borrow_mut())).show(ui);
    });
    fixture.settle();
    // A mixed value holds no number: the drag leaves the three as they were.
    let start = ["rotationX", "rotationY", "rotationZ"].map(|k| fields.borrow().number(k));
    let cube = fixture.by_label("Track cube").expect("the cube is shown");
    fixture.drag(&cube, vec2(30.0, 0.0));
    let f = fields.borrow();
    assert_eq!(["rotationX", "rotationY", "rotationZ"].map(|k| f.number(k)), start);
    assert!(f.is_mixed("rotationX"), "the drag leaves the mixed rotation mixed");
}

/// The bevel's Repeat and Revolve's Segments are counts: their rows show no unit after the number, while Taper, a
/// share, shows its percent sign.
#[test]
fn the_bevel_repeat_and_the_revolve_segments_show_no_unit() {
    use craft::ui::patterns::form_dialogs::DialogFields;
    use craft::ui::runtime::env::UnitKind;
    let app = VectorcraftApp::new(Session::new(), crate::Services::default());
    let unit = |effect: &str, page: &str, key: &str| {
        let data = super::super::three_d::data(&app, Some(effect), &serde_json::Map::new());
        let mut fields = DialogFields::new();
        fields.set("__page", FieldValue::Text(page.into()));
        super::params(&data, &fields, super::Place::Dialog).into_iter().find(|p| p.key == key).map(|p| p.unit)
    };
    assert_eq!(unit(EXTRUDE, "object", "bevelRepeat"), Some(None));
    assert_eq!(unit(REVOLVE, "rotation", "segments"), Some(None));
    assert_eq!(unit(EXTRUDE, "object", "taper"), Some(Some(UnitKind::Percent)));
}

/// The depth, bevel and offset rows of Extrude & Bevel and Revolve, classic ones included, hold points and show the
/// document's unit: "pt" in a points document, "px" in a pixels one, "mm" in a millimeters one, "in" in an inches one.
#[test]
fn the_3d_length_rows_show_the_document_unit() {
    use craft::ui::patterns::form_dialogs::DialogFields;
    use craft::ui::runtime::env::UnitKind;
    use vectorcraft_doc::Unit;
    let app = VectorcraftApp::new(Session::new(), crate::Services::default());
    let unit = |general: Unit, effect: &str, page: &str, key: &str| {
        let mut data = super::super::three_d::data(&app, Some(effect), &serde_json::Map::new());
        data.unit = general;
        let mut fields = DialogFields::new();
        fields.set("__page", FieldValue::Text(page.into()));
        super::params(&data, &fields, super::Place::Dialog).into_iter().find(|p| p.key == key).map(|p| p.unit)
    };
    let mut checked = 0;
    let units = [
        (Unit::Points, UnitKind::Points),
        (Unit::Pixels, UnitKind::Pixels),
        (Unit::Millimeters, UnitKind::Millimetres),
        (Unit::Inches, UnitKind::Inches),
    ];
    for (general, shown) in units {
        for key in ["depth", "bevelWidth", "bevelHeight"] {
            assert_eq!(unit(general, EXTRUDE, "object", key), Some(Some(shown)), "{key} in {general:?}");
            checked += 1;
        }
        let others = [
            (REVOLVE, "rotation", "offset"),
            (CLASSIC_EXTRUDE, "object", "depth"),
            (CLASSIC_EXTRUDE, "object", "bevelHeight"),
            (CLASSIC_REVOLVE, "object", "offset"),
        ];
        for (effect, page, key) in others {
            assert_eq!(unit(general, effect, page, key), Some(Some(shown)), "{effect} {key} in {general:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 28);
}

#[test]
fn light_list_add_select_edit_delete_and_reset_keep_each_light_independent() {
    for effect in [REVOLVE, EXTRUDE] {
        let mut h = drawn(SQUARE, effect);
        let before = source(&h);
        h.set("__page", json!("lighting"));
        let one = doc(&h);
        h.press("Delete Light");
        assert_eq!(doc(&h), one, "retain at least one light");
        h.press("Add Light");
        let lights = h.json("lights");
        let first = lights[0].clone();
        assert_eq!(lights.as_array().map(Vec::len), Some(2));
        assert_eq!(h.json("__light"), json!(1));
        assert_eq!(super::selected_light(&h.fields()).number("lightHeight"), Some(90.0), "a new light starts at Height 90");
        h.set("lightHeight", json!(55.0));
        let lights = h.json("lights");
        assert_eq!(lights[1]["height"], json!(55.0));
        assert_eq!(lights[0], first, "an edit changes only the selected light");
        let two = doc(&h);
        h.choose("Lights", "Light 2", "Light 1");
        assert_eq!(doc(&h), two, "selection changes no effect params");
        assert_eq!(h.json("__light"), json!(0));
        h.press("Delete Light");
        assert_eq!(h.json("lights").as_array().map(Vec::len), Some(1));
        h.press("Reset all");
        assert!(h.json("lights").is_null());
        h.press("Add Light");
        h.ok();
        undo(&h);
        assert_eq!(doc(&h), before, "whole dialog is one undo step");
    }
}

#[test]
fn a_classic_light_list_uses_the_rendered_intensity_default() {
    let mut h = drawn(SQUARE, CLASSIC_EXTRUDE);
    h.set("__page", json!("lighting"));
    h.set("lights", json!([{"rotation": 10}]));
    assert_eq!(super::selected_light(&h.fields()).number("lightIntensity"), Some(80.0));

    h.set("lightRotation", json!(20.0));
    h.ok();
    let params = stored(&h, CLASSIC_EXTRUDE);
    let light = &params["lights"][0];
    assert_eq!(light["rotation"].as_f64(), Some(20.0));
    assert_eq!(light["intensity"].as_f64(), Some(80.0));
    assert_eq!(light["softness"].as_f64(), Some(0.0));
    assert!(light.get("color").is_none());
}

/// Presses the color well named Color, which opens the Color Picker, and returns the picker.
fn press_light_color(h: &mut ThreeD) -> craft::ui::dialog::DialogId {
    use craft::ui::contract::Role;
    let well = {
        let tree = h.fixture.tree();
        h.fixture.by_role(Role::COLOR_WELL).into_iter().find(|t| tree.name_of(t.node) == Some("Color"))
    };
    h.fixture.click(&well.expect("the light has a color well"));
    h.settle();
    let app = h.app();
    app.color_dialogs.pickers.last().map(|open| open.id).expect("the Color Picker opens")
}

/// Answers `picker` with `hex`.
fn answer_light_color(h: &mut ThreeD, picker: craft::ui::dialog::DialogId, hex: &str) {
    let (dialogs, ctx) = (h.app().dialogs().unwrap(), h.fixture.ctx().clone());
    dialogs.with(|host| host.set_json_field(&ctx, picker, "color", json!(hex))).unwrap();
    assert!(dialogs.with(|host| host.confirm_by_id(&ctx, picker)));
    h.settle();
    assert!(h.app().color_dialogs.pickers.is_empty(), "OK closes the picker");
}

/// The picker colors the light it opened for even after the selected light and page change. It refuses OK when the
/// single light's settings or the list changes. The parent dialog stores the lights in one undo step.
#[test]
fn the_light_color_swatch_opens_the_color_picker_for_the_selected_light() {
    let mut h = drawn(SQUARE, REVOLVE);
    h.set("__page", json!("lighting"));
    let picker = press_light_color(&mut h);
    answer_light_color(&mut h, picker, "#ff8040");
    assert_eq!(h.json("lightColor"), json!("#ff8040"));
    assert_eq!(color_well(&h).as_deref(), Some("#ff8040"));

    h.set("lightColor", json!("#FF8040"));
    let picker = press_light_color(&mut h);
    answer_light_color(&mut h, picker, "#ff8040");
    assert_eq!(h.json("lightColor"), json!("#FF8040"));

    let reason = "The lights changed while the Color Picker was open. Open it again to continue.";
    let refuses = |h: &mut ThreeD, picker: craft::ui::dialog::DialogId, reason: &str| {
        let params = json!({"dialog": picker.value().to_string()});
        let dialogs = h.app().dialogs().unwrap();
        let refused = dialogs.with(|host| crate::dialogs::color_picker::check_confirm(&h.app(), host, &params));
        assert_eq!(refused, Err(reason.to_owned()));
        answer_light_color(h, picker, "#00ff00");
        assert_eq!(h.app().ui.status.as_str(), reason);
    };
    let picker = press_light_color(&mut h);
    h.set("lightColor", json!("#abcdef"));
    refuses(&mut h, picker, reason);
    assert_eq!(h.json("lightColor"), json!("#abcdef"));
    let picker = press_light_color(&mut h);
    h.set("lightIntensity", json!(35.0));
    refuses(&mut h, picker, reason);
    assert_eq!(h.json("lightColor"), json!("#abcdef"), "a change to another setting of the light refuses OK too");

    h.set("lights", json!([{"color": "#112233"}, false]));
    h.set("__light", json!(1));
    let picker = press_light_color(&mut h);
    refuses(&mut h, picker, "This light can't take a color.");

    let implicit_white = json!([{"color": "#112233"}, {"intensity": 35}]);
    h.set("lights", implicit_white.clone());
    assert_eq!(color_well(&h).as_deref(), Some("#ffffff"));
    let picker = press_light_color(&mut h);
    answer_light_color(&mut h, picker, "#ffffff");
    assert_eq!(h.json("lights"), implicit_white);

    let uppercase = json!([{"color": "#112233"}, {"color": "#FF8040"}]);
    h.set("lights", uppercase.clone());
    let picker = press_light_color(&mut h);
    answer_light_color(&mut h, picker, "#ff8040");
    assert_eq!(h.json("lights"), uppercase);

    h.set("lights", json!([{"color": "#112233"}, {"color": "#445566"}]));
    h.set("__light", json!(1));
    let picker = press_light_color(&mut h);
    h.set("__light", json!(0));
    h.set("__page", json!("rotation"));
    answer_light_color(&mut h, picker, "#4080ff");
    let colors = |lights: &Value| [lights[0]["color"].clone(), lights[1]["color"].clone()];
    assert_eq!(h.fields().text("__page"), Some("rotation"));
    let lights = Value::Array(super::explicit_lights(&h.fields()).unwrap());
    assert_eq!(colors(&lights), [json!("#112233"), json!("#4080ff")], "the light the picker opened for takes the color");

    h.set("__page", json!("lighting"));
    let picker = press_light_color(&mut h);
    let changed = json!([{"color": "#4080ff"}, {"color": "#112233"}]);
    h.set("lights", changed.clone());
    refuses(&mut h, picker, reason);
    assert_eq!(colors(&h.json("lights")), colors(&changed));
    let picker = press_light_color(&mut h);
    answer_light_color(&mut h, picker, "#ff8040");
    let before = source(&h);
    h.ok();
    assert_eq!(colors(&stored(&h, REVOLVE)["lights"]), [json!("#ff8040"), json!("#112233")]);
    undo(&h);
    assert_eq!(doc(&h), before);
}

/// The swatch of the custom shading color shows the color that the solid is shaded with, and OK shades the solid with
/// the color picked for it, to the nearest of the 256 steps a channel that the setting's `#rrggbb` has. Both hold where
/// the working space is wider than sRGB. There, the color picker's OK keeps a color outside sRGB that it did not change,
/// also when the document got another RGB profile while the picker was open. On every page `ui.dialog.set` takes
/// `#rrggbb` text of the working space, a display color and `null` for the default, and refuses other numbers.
#[test]
fn the_custom_shading_color_swatch_takes_the_picked_color() {
    use craft::ui::dialog::StackDialog as _;
    use vectorcraft_color::{Color, cms};

    use super::super::{row_color, three_d};

    if !crate::testing::in_own_process("dialogs::revolve::tests::the_custom_shading_color_swatch_takes_the_picked_color") {
        return;
    }
    let shaded = |space: &str, color: &str| {
        let mut app = app_with(SQUARE);
        app.run("edit.assignProfile", json!({"rgb": space})).unwrap();
        let params = json!({"surface": "plastic", "shadingColor": "custom", "shadingCustom": color});
        app.run("effect.apply", json!({"effect": CLASSIC_EXTRUDE, "item": null, "params": params})).unwrap();
        let mut h = opened(app, json!({"effect": CLASSIC_EXTRUDE, "index": 0, "item": null}));
        h.set("__page", json!("lighting"));
        h
    };
    for space in [cms::SRGB, cms::DISPLAY_P3] {
        let mut h = shaded(space, "#2a7b9d");
        let shading = Color::from_hex("#2a7b9d").unwrap();
        assert_eq!(shading.to_hex() == "#2a7b9d", space == cms::SRGB, "{space}");
        assert_eq!(color_well(&h), Some(shading.to_hex()), "{space}");

        let picker = press_light_color(&mut h);
        answer_light_color(&mut h, picker, "#336699");
        h.ok();
        let shading = stored(&h, CLASSIC_EXTRUDE)["shadingCustom"].clone();
        let [r, g, b, _] = Color::from_hex(shading.as_str().unwrap()).unwrap().to_rgba8(1.0);
        let apart = r.abs_diff(0x33).max(g.abs_diff(0x66)).max(b.abs_diff(0x99));
        assert!(apart <= 2, "{space}: {shading} shades the solid with {r}, {g}, {b}");
    }
    let mut h = shaded(cms::DISPLAY_P3, "#00ff00");
    let shown = color_well(&h).expect("the swatch shows a color");
    let picker = press_light_color(&mut h);
    answer_light_color(&mut h, picker, &shown);
    h.ok();
    assert_eq!(stored(&h, CLASSIC_EXTRUDE)["shadingCustom"], "#00ff00");

    let mut h = shaded(cms::DISPLAY_P3, "#2a7b9d");
    h.set("preview", json!(false));
    let picker = press_light_color(&mut h);
    h.app().run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
    let (dialogs, ctx) = (h.app().dialogs().unwrap(), h.fixture.ctx().clone());
    assert!(dialogs.with(|host| host.confirm_by_id(&ctx, picker)));
    h.settle();
    assert_eq!(h.json("shadingCustom"), "#2a7b9d");
    assert_eq!(color_well(&h).as_deref(), Some("#2a7b9d"));
    h.ok();
    assert_eq!(stored(&h, CLASSIC_EXTRUDE)["shadingCustom"], "#2a7b9d");

    let mut h = shaded(cms::DISPLAY_P3, "#2a7b9d");
    let expected = row_color::stored_text([0.2, 0.4, 0.6]);
    for page in ["lighting", "object"] {
        h.set("__page", json!(page));
        h.set("shadingCustom", Value::Null);
        let reset = h.json("shadingCustom");
        assert!(reset.is_null() || reset == "#000000", "{page}: {reset}");
        h.set("shadingCustom", json!("#3366AA"));
        assert_eq!(h.json("shadingCustom"), "#3366AA", "{page}");
        h.set("shadingCustom", json!([0.2, 0.4, 0.6]));
        assert_eq!(h.json("shadingCustom"), expected, "{page}");
        let ctx = h.fixture.ctx().clone();
        let set = three_d::with_fields(&mut h.app(), |d| d.set_json_field(&ctx, "shadingCustom", json!([0, 1, 2])));
        let error = set.unwrap().unwrap_err();
        assert!(error.contains("shadingCustom") && error.contains("from 0 to 1"), "{page}: {error}");
        assert_eq!(h.json("shadingCustom"), expected, "{page}");
    }
    h.ok();
    assert_eq!(stored(&h, CLASSIC_EXTRUDE)["shadingCustom"], expected);
}

/// Resets the light setting `name` with Delete on its focused slider. A dialog's stacked slider rows have no reset dot;
/// the 3D and Materials panel's rows do.
fn reset_slider(h: &mut ThreeD, name: &str) {
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;

    let slider = {
        let tree = h.fixture.tree();
        let sliders = h.fixture.by_role(Role::SLIDER);
        sliders.into_iter().find(|target| tree.name_of(target.node) == Some(name)).unwrap_or_else(|| panic!("the light's {name} slider"))
    };
    h.fixture.access(AccessActionKind::Focus, &slider);
    h.settle();
    assert_eq!(h.fixture.tree().focused_key(), slider.node, "the {name} slider has the focus");
    h.fixture.key(Key::Delete, Modifiers::NONE);
    h.settle();
}

/// A reset of the selected light's Intensity in the dialog gives 80 in the 3D effects and in every light list, and 100
/// for the single light of the classic effects. The other lights of a list stay as they are.
#[test]
fn intensity_reset_restores_the_selected_lights_effect_default() {
    for (effect, single_light) in [(REVOLVE, 80.0), (CLASSIC_REVOLVE, 100.0)] {
        let mut h = drawn(SQUARE, effect);
        h.set("__page", json!("lighting"));
        h.set("lightIntensity", json!(35.0));
        assert_eq!(super::selected_light(&h.fields()).number("lightIntensity"), Some(35.0), "the selected light was edited");
        reset_slider(&mut h, "Intensity");
        assert_eq!(super::selected_light(&h.fields()).number("lightIntensity"), Some(single_light), "the effect's single-light default");
        assert!(h.json("lights").is_null());
        h.set("lightIntensity", json!(35.0));
        h.press("Add Light");
        h.settle();
        assert_eq!(h.json("lights")[1]["intensity"], json!(80.0), "a new light starts at the default of a light in a list");
        h.set("lightIntensity", json!(45.0));
        let before = h.json("lights");
        assert_eq!(before.as_array().map(Vec::len), Some(2));
        assert_eq!(before[0]["intensity"], json!(35.0));
        assert_eq!(before[1]["intensity"], json!(45.0));
        reset_slider(&mut h, "Intensity");
        let after = h.json("lights");
        assert_eq!(after.as_array().map(Vec::len), Some(2));
        assert_eq!(after[0], before[0], "reset changes only the selected light");
        assert_eq!(after[1]["intensity"], json!(80.0), "explicit lights share the rendered default");
        h.cancel();
    }
}

/// A reset of the selected light's Rotation and Height in the dialog gives the effect's own defaults, to every digit, for
/// the single light and for a light of a list. Add Light starts a light at the front center, and the other lights stay.
#[test]
fn rotation_and_height_reset_restore_the_lights_defaults() {
    for effect in [REVOLVE, CLASSIC_REVOLVE] {
        let defaults = vectorcraft_effects::default_params(effect).unwrap();
        let light = |h: &ThreeD| ["lightRotation", "lightHeight"].map(|key| super::selected_light(&h.fields()).number(key));
        let default = ["lightRotation", "lightHeight"].map(|key| defaults[key].as_f64());
        let mut h = drawn(SQUARE, effect);
        h.set("__page", json!("lighting"));
        h.set("lightRotation", json!(20.0));
        h.set("lightHeight", json!(55.0));
        reset_slider(&mut h, "Rotation");
        assert_eq!(light(&h), [default[0], Some(55.0)], "{effect}: a reset of Rotation leaves Height as it is");
        reset_slider(&mut h, "Height");
        assert_eq!(light(&h), default, "{effect}: the single light");
        assert!(h.json("lights").is_null());

        h.press("Add Light");
        h.settle();
        assert_eq!(light(&h), [Some(0.0), Some(90.0)], "{effect}: a new light starts at the front center");
        let first = h.json("lights")[0].clone();
        reset_slider(&mut h, "Rotation");
        reset_slider(&mut h, "Height");
        assert_eq!(light(&h), default, "{effect}: a light of a list");
        assert_eq!(h.json("lights")[0], first, "{effect}: the other light stays as it is");
        h.cancel();
    }
}

/// The Rotation row holds the default in its own tenths and gives it back with every digit. A mixed Rotation stays
/// mixed, and the rounded default a file holds stays until an edit.
#[test]
fn the_rotation_row_keeps_the_defaults_digits() {
    let exact = vectorcraft_three_d::DEFAULT_LIGHT.0;
    let rounded = super::default_rotation_in_row();
    assert_ne!(rounded, exact);
    // The stored Rotation, the one the row leaves, and the one stored after it.
    let cases = [
        (Some(exact), Some(rounded), Some(exact)),
        (Some(20.0), Some(rounded), Some(exact)),
        (None, Some(rounded), Some(exact)),
        (Some(exact), Some(20.0), Some(20.0)),
        (Some(rounded), Some(rounded), Some(rounded)),
        (None, None, None),
    ];
    for (stored, left, kept) in cases {
        let mut light = craft::ui::patterns::form_dialogs::DialogFields::new();
        match stored {
            Some(rotation) => light.set("lightRotation", rotation),
            None => light.set_mixed("lightRotation"),
        }
        let was = super::rotation_to_row(&mut light);
        assert_eq!(was, stored);
        assert_eq!(light.number("lightRotation"), if stored == Some(exact) { Some(rounded) } else { stored });
        if let Some(rotation) = left {
            light.set("lightRotation", rotation);
        }
        super::rotation_from_row(&mut light, was);
        assert_eq!(light.number("lightRotation"), kept, "{stored:?} left at {left:?}");
        assert_eq!(light.is_mixed("lightRotation"), kept.is_none());
    }
}
