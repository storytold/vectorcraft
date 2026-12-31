//! The 3D dialog through the app frame: what its controls do to the document.

use craft::ui::patterns::form_dialogs::FieldValue;
use egui::{Event, Key, Modifiers, PointerButton, vec2};
use serde_json::{Value, json};
use vectorcraft_effects::{CLASSIC_EXTRUDE, CLASSIC_REVOLVE, CLASSIC_ROTATE, EXTRUDE, INFLATE, REVOLVE, ROTATE, ROTATION_PRESETS, merged_params};
use vectorcraft_engine::Session;

use super::super::effect;
use super::super::three_d::tests_support::ThreeD;
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/dialogs/revolve/tests.rs");

fn number(h: &ThreeD, key: &str) -> f64 {
    h.fields().number(key).unwrap_or(f64::NAN)
}

fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => (a - b).abs() < 1e-6,
        _ => a == b,
    }
}

/// `(effect, page, key, value)`: a setting each 3D effect shows, on the page that shows it.
// PLAN: the page names ("object", "rotation", "lighting") are assumed; `set` fails on a key the page does not show.
fn rows() -> Vec<(&'static str, &'static str, &'static str, Value)> {
    let [x, y, z] = ROTATION_PRESETS[14].1;
    vec![
        (REVOLVE, "object", "angle", json!(90.0)),
        (REVOLVE, "rotation", "rotationX", json!(30.0)),
        (REVOLVE, "rotation", "rotationY", json!(20.0)),
        (REVOLVE, "object", "cap", json!(false)),
        (REVOLVE, "object", "offset", json!(10.0)),
        (EXTRUDE, "lighting", "shadow", json!(true)),
        (EXTRUDE, "object", "bevel", json!("rounded")),
        (INFLATE, "object", "volume", json!(50.0)),
        (ROTATE, "rotation", "rotationX", json!(x)),
        (ROTATE, "rotation", "rotationY", json!(y)),
        (ROTATE, "rotation", "rotationZ", json!(z)),
        (CLASSIC_EXTRUDE, "object", "depth", json!(60.0)),
        (CLASSIC_REVOLVE, "object", "angle", json!(90.0)),
        (CLASSIC_ROTATE, "rotation", "rotationX", json!(30.0)),
        (CLASSIC_ROTATE, "lighting", "surface", json!("none")),
    ]
}

#[test]
fn a_3d_row_sets_its_param_previews_and_applies_in_one_step() {
    // One window serves every row: Cancel, and OK followed by Undo, leave the drawing as the dialog found it, and each
    // row opens the dialog again over it.
    let mut shown: Option<ThreeD> = None;
    for (effect, page, key, value) in rows() {
        let name = format!("{effect}.{key}");
        for confirm in [false, true] {
            let p = json!({"effect": effect, "item": null});
            let h = match shown.as_mut() {
                Some(h) => {
                    reopen(h, p);
                    h
                }
                None => shown.insert(opened(app_with(SQUARE), p)),
            };
            let before = source(h);
            h.set("__page", json!(page));
            h.set(key, value.clone());
            assert!(same(&stored(h, effect)[key], &value), "{name}: the preview follows the row");
            if confirm {
                h.ok();
                assert!(same(&stored(h, effect)[key], &value), "{name}: OK keeps it");
                undo(h);
            } else {
                h.cancel();
            }
            assert_eq!(doc(h), before, "{name}: {}", if confirm { "one undo step" } else { "Cancel restores" });
        }
    }
}

/// The classic effects' Cap is a Boolean on every page: each page previews and has no refusal, with Preview on or
/// off, and OK pressed on it applies the cap chosen on the Object page.
#[test]
fn the_classic_cap_stays_a_boolean_on_every_page() {
    use craft::ui::dialog::StackDialog as _;

    use super::super::three_d;

    let mut h = ThreeD::new(app_with(SQUARE));
    h.settle();
    for effect in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        for solid in [true, false] {
            for page in ["rotation", "lighting", "mapArt"] {
                let name = format!("{effect}, {page}, cap {solid}");
                reopen(&mut h, json!({"effect": effect, "item": null}));
                if !solid {
                    h.choose("Cap", "Solid", "Hollow");
                }
                let ctx = h.fixture.ctx().clone();
                for at in ["object", page] {
                    h.set("__page", json!(at));
                    for wrong in [json!("hollow"), json!("true"), json!(1), Value::Null] {
                        let set = three_d::with_fields(&mut h.app(), |d| d.set_json_field(&ctx, "cap", wrong.clone()));
                        assert!(matches!(set, Some(Err(_))), "{name}: cap refuses {wrong} on {at}");
                    }
                }
                // Map Art has no tabs, so it takes none of the other pages' settings.
                if page != "mapArt" {
                    // The other settings take null to clear one, and the bevel takes a custom bevel's name.
                    if effect == CLASSIC_EXTRUDE {
                        for (key, value) in [("bevel", json!({"custom": "Steps"})), ("bevelInside", json!(true))] {
                            h.set(key, value.clone());
                            assert_eq!(h.json(key), value, "{name}: {key} takes {value}");
                            h.set(key, Value::Null);
                            assert!(h.fields().get(key).is_none(), "{name}: null clears {key}");
                        }
                    }
                    for cap in [!solid, solid] {
                        h.set("cap", json!(cap));
                        assert_eq!(h.json("cap"), json!(cap), "{name}: cap takes {cap}");
                    }
                }
                for preview in [false, true] {
                    h.set("preview", json!(preview));
                    let refusal = three_d::with_fields(&mut h.app(), |d| d.held_state()).flatten();
                    assert!(refusal.is_none(), "{name}, preview {preview}: {refusal:?}");
                }
                assert_eq!(h.json("cap"), json!(solid), "{name}: the dialog's value");
                assert_eq!(stored(&h, effect)["cap"], json!(solid), "{name}: the preview");
                h.ok();
                assert!(h.app().three_d_dialog().is_none(), "{name}: OK closes the dialog");
                assert_eq!(stored(&h, effect)["cap"], json!(solid), "{name}: OK");
                undo(&h);
            }
        }
    }
}

/// The line Map Art shows under Symbol while the document has no symbols.
const NO_SYMBOLS: &str = "Add artwork to the Symbols panel to map it here.";

/// The Symbol select of Map Art.
fn symbol_select(h: &ThreeD) -> craft::ui::testing::Target {
    let tree = h.fixture.tree();
    let selects = h.fixture.by_role(craft::ui::contract::Role::COMBO_BOX);
    selects.into_iter().find(|t| tree.name_of(t.node) == Some("Symbol")).expect("Map Art shows the Symbol select")
}

#[test]
fn map_art_says_how_to_add_a_symbol_only_while_the_document_has_none() {
    for effect in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        for (app, listed) in [(app_with(SQUARE), false), (with_symbol(SQUARE), true)] {
            let mut h = opened(app, json!({"effect": effect, "item": null}));
            h.set("__page", json!("mapArt"));
            assert_eq!(doc(&h).listed_symbols().next().is_some(), listed);
            let shown = h.fixture.texts().iter().filter(|t| t.text == NO_SYMBOLS).count();
            assert_eq!(shown, usize::from(!listed), "{effect}: the line with a symbol listed: {listed}");
            let described = h.fixture.tree().description_of(symbol_select(&h).node);
            let expected = if listed { "None" } else { NO_SYMBOLS };
            assert_eq!(described, Some(expected), "{effect}: what a screen reader reads with Symbol");
        }
    }
}

#[test]
fn map_arts_line_about_symbols_fits_a_narrow_window_and_a_larger_ui_scale() {
    for effect in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        for (window, scale) in [(vec2(1440.0, 900.0), 1.0_f32), (vec2(500.0, 900.0), 1.0), (vec2(1440.0, 900.0), 1.25), (vec2(625.0, 1125.0), 1.25)] {
            let mut h = ThreeD::new(app_with(SQUARE));
            h.app().session.prefs.ui_scaling = f64::from(scale);
            h.fixture.ctx().set_zoom_factor(scale);
            h.fixture.window(window / scale);
            h.settle();
            reopen(&mut h, json!({"effect": effect, "item": null}));
            h.set("__page", json!("mapArt"));
            let case = format!("{effect} in {window:?} at {scale}");
            let dialogs = h.fixture.by_role(craft::ui::contract::Role::DIALOG);
            assert_eq!(dialogs.len(), 1, "{case}: one dialog is open");
            let line = h.fixture.texts().iter().find(|t| t.text == NO_SYMBOLS).unwrap_or_else(|| panic!("{case}: the line shows"));
            assert!(!line.elided, "{case}: the line is whole");
            assert!(line.clip.expand(0.5).contains_rect(line.rect), "{case}: the line {:?} is not clipped by {:?}", line.rect, line.clip);
            assert!(dialogs[0].rect.contains_rect(line.rect), "{case}: the line {:?} is inside the dialog {:?}", line.rect, dialogs[0].rect);
            let select = symbol_select(&h).rect;
            assert!(line.rect.top() >= select.bottom(), "{case}: the line {:?} is under Symbol {select:?}", line.rect);
            let surface = h.fixture.by_role(craft::ui::contract::Role::CANVAS);
            let tree = h.fixture.tree();
            let surface = surface.iter().find(|t| tree.name_of(t.node) == Some("Surface")).expect("the surface shows");
            assert!(line.rect.bottom() <= surface.rect.top(), "{case}: the line {:?} is above the surface {:?}", line.rect, surface.rect);
        }
    }
}

#[test]
fn map_art_offers_no_symbol_line_on_a_surface_that_takes_no_map() {
    let mut h = opened(app_with(&many_surfaces()), json!({"effect":CLASSIC_EXTRUDE,"item":null}));
    h.set("preview", json!(false));
    h.set("__page", json!("mapArt"));
    let max = vectorcraft_effects::MAX_MAPS;
    // Maps of a symbol that is no longer in the document.
    let full: Vec<Value> = (1..=max).map(|surface| json!({"surface": surface, "symbol": "Mark"})).collect();
    h.set("mapArt", json!(full));
    h.set("__mapSurface", json!(max + 1));
    let selects = h.fixture.by_role(craft::ui::contract::Role::COMBO_BOX);
    assert!(!selects.iter().any(|t| h.fixture.tree().name_of(t.node) == Some("Symbol")), "Symbol is read-only with every map in use");
    assert_eq!(h.fixture.texts().iter().filter(|t| t.text == NO_SYMBOLS).count(), 0, "a new symbol could not be mapped here");
    // A surface that has a map keeps the select, so the line shows there.
    h.set("__mapSurface", json!(max));
    assert_eq!(h.fixture.texts().iter().filter(|t| t.text == NO_SYMBOLS).count(), 1);
}

/// Maps of an Extrude & Bevel (Classic) effect over a square: surface 2's first and with only its required fields, then
/// surface 1's with fractional numbers.
fn fractional_map() -> Value {
    json!([
        {"surface": 2, "symbol": "Mark"},
        {"surface": 1, "symbol": "Mark", "x": 10.12345, "y": 5.98765, "scaleX": 120.1234, "scaleY": 80.98765, "rotation": 17.2345},
    ])
}

/// The panel of the whole app with the effect holding `maps` applied to the square, its dialog open on Map Art, and
/// the document and the undo count from before the dialog opened.
fn map_art_panel(maps: &Value) -> (crate::tests::panel_harness::Panel, std::sync::Arc<vectorcraft_doc::Document>, usize) {
    use craft::ui::dialog::StackDialog as _;

    use crate::tests::panel_harness::Panel;

    fn whole_frame(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.tick(ui.ctx());
        app.ui(ui);
    }

    let mut app = with_symbol("M50 50L150 50L150 150L50 150Z");
    let node = app.session.doc().unwrap().selection.objects[0];
    app.run("effect.apply", json!({"ids": [node], "effect": CLASSIC_EXTRUDE, "item": null, "params": {"mapArt": maps}})).unwrap();
    app.run("select.set", json!({"ids": [node]})).unwrap();
    let mut panel = Panel::new(app, whole_frame);
    panel.room(vec2(1440.0, 900.0));
    settle_panel(&mut panel);
    let (doc_before, steps_before) = {
        let app = panel.app();
        let state = app.session.doc().unwrap();
        (state.doc.clone(), state.history.undo.len())
    };
    assert_eq!(&effect_maps(&panel), maps, "the effect holds the map as given");
    if let Err(e) = effect::open(&mut panel.app(), &json!({"effect": CLASSIC_EXTRUDE, "index": 0, "item": null})) {
        panic!("the dialog did not open: {e}");
    }
    settle_panel(&mut panel);
    let ctx = panel.ctx().clone();
    let page = super::super::three_d::with_fields(&mut panel.app(), |d| d.set_json_field(&ctx, "__page", json!("mapArt")));
    assert!(matches!(page, Some(Ok(()))), "{page:?}");
    settle_panel(&mut panel);
    assert_eq!(&dialog_maps(&panel), maps, "the dialog opens with the map as stored");
    (panel, doc_before, steps_before)
}

fn settle_panel(panel: &mut crate::tests::panel_harness::Panel) {
    for _ in 0..6 {
        panel.frame();
    }
}

/// The open dialog's `mapArt`.
fn dialog_maps(panel: &crate::tests::panel_harness::Panel) -> Value {
    use craft::ui::dialog::StackDialog as _;

    super::super::three_d::with_fields(&mut panel.app(), |d| d.json_fields()).flatten().and_then(|v| v.get("mapArt").cloned()).unwrap_or(Value::Null)
}

/// The `mapArt` of the selected object's first effect, as the document (or the dialog's preview of it) holds it.
fn effect_maps(panel: &crate::tests::panel_harness::Panel) -> Value {
    let app = panel.app();
    let state = app.session.doc().unwrap();
    state.doc.node(state.selection.objects[0]).unwrap().appearance.effects[0].params.get("mapArt").cloned().unwrap_or(Value::Null)
}

/// The x offset of the dialog's map of surface 1.
fn dialog_x(panel: &crate::tests::panel_harness::Panel) -> f64 {
    vectorcraft_effects::surface_maps(&json!({"mapArt": dialog_maps(panel)})).iter().find(|m| m.surface == 1).map_or(f64::NAN, |m| m.x)
}

/// Map Art's flat view: a drag of the art's box follows the pointer for as long as it is held, and the release keeps
/// where it ended.
#[test]
fn a_map_art_box_drag_follows_the_pointer_to_its_release() {
    use craft::ui::contract::Role;

    let (mut panel, _, _) = map_art_panel(&fractional_map());
    let from = panel.rect_role("Whole box", Role::BUTTON).center();
    panel.drag_hold_between(from, from + vec2(20.0, 0.0));
    settle_panel(&mut panel);
    let first = dialog_x(&panel);
    assert!(first > 10.12345, "the held drag moves the map: {first}");
    panel.frame_with(vec![Event::PointerMoved(from + vec2(60.0, 0.0))]);
    settle_panel(&mut panel);
    let further = dialog_x(&panel);
    assert!(further > first + 1.0, "the box still follows the held pointer: {first} then {further}");
    panel.release();
    settle_panel(&mut panel);
    assert_eq!(dialog_x(&panel), further, "the release keeps the drag's end");
    assert_eq!(effect_maps(&panel), dialog_maps(&panel), "the preview shows the dragged map");
}

/// Map Art's flat view: Escape while the art's box is held mid-drag puts back the map the press found, every number as
/// it was stored, in the dialog and in the preview; the release that follows moves nothing, and Done then OK leave the
/// effect and the history as they were.
#[test]
fn escape_during_a_held_map_art_box_drag_keeps_the_map_exactly() {
    use craft::ui::contract::Role;

    let original = fractional_map();
    let (mut panel, doc_before, steps_before) = map_art_panel(&original);
    let from = panel.rect_role("Whole box", Role::BUTTON).center();
    panel.drag_hold_between(from, from + vec2(20.0, 0.0));
    panel.frame_with(vec![Event::PointerMoved(from + vec2(60.0, 0.0))]);
    settle_panel(&mut panel);
    assert!(dialog_x(&panel) > 10.12345 + 1.0, "the held drag moves the map: {}", dialog_x(&panel));
    assert_ne!(effect_maps(&panel), original, "the preview follows the drag");

    panel.key(Key::Escape, Modifiers::NONE);
    settle_panel(&mut panel);
    assert!(panel.app().three_d_dialog().is_some(), "Escape ends the drag, not the dialog");
    assert_eq!(dialog_maps(&panel), original, "Escape puts back every number of the map as stored");
    assert_eq!(effect_maps(&panel), original, "the preview shows the map as stored");

    panel.frame_with(vec![Event::PointerMoved(from + vec2(90.0, 0.0))]);
    panel.release();
    settle_panel(&mut panel);
    assert_eq!(dialog_maps(&panel), original, "the pointer and the release after Escape do not apply the drag");
    assert_eq!(effect_maps(&panel), original, "the release leaves the preview as stored");

    panel.click("Done");
    settle_panel(&mut panel);
    panel.click("OK");
    settle_panel(&mut panel);
    assert!(panel.app().three_d_dialog().is_none(), "OK closes the dialog");
    let app = panel.app();
    let state = app.session.doc().unwrap();
    assert_eq!(state.history.undo.len(), steps_before, "OK after a canceled drag adds no undo step");
    assert_eq!(state.doc, doc_before, "the document is as it was");
}

#[test]
fn releasing_a_map_art_box_drag_at_the_press_point_keeps_the_map_exactly() {
    use craft::ui::contract::Role;

    let original = fractional_map();
    let (mut panel, doc_before, steps_before) = map_art_panel(&original);
    let from = panel.rect_role("Whole box", Role::BUTTON).center();
    panel.drag_hold_between(from, from + vec2(20.0, 0.0));
    panel.frame_with(vec![Event::PointerMoved(from + vec2(60.0, 0.0))]);
    settle_panel(&mut panel);
    assert!(dialog_x(&panel) > 10.12345 + 1.0, "the held drag moves the map: {}", dialog_x(&panel));
    assert_ne!(effect_maps(&panel), original, "the preview follows the drag");

    panel.frame_with(vec![Event::PointerMoved(from)]);
    panel.release();
    settle_panel(&mut panel);
    assert_eq!(dialog_maps(&panel), original, "releasing at the press point restores the stored maps");
    assert_eq!(effect_maps(&panel), original, "the preview shows the stored maps");

    panel.click("Done");
    settle_panel(&mut panel);
    panel.click("OK");
    settle_panel(&mut panel);
    assert!(panel.app().three_d_dialog().is_none(), "OK closes the dialog");
    let app = panel.app();
    let state = app.session.doc().unwrap();
    assert_eq!(state.history.undo.len(), steps_before, "OK after returning to the press point adds no undo step");
    assert_eq!(state.doc, doc_before, "the document is as it was");
}

/// Map Art with Preview on outlines the surface it shows in red on the artboard; the dialog's other pages do not.
#[test]
fn map_art_outlines_its_surface_on_the_artboard_while_previewing() {
    use craft::ui::dialog::StackDialog as _;

    fn red_lines(panel: &mut crate::tests::panel_harness::Panel) -> usize {
        let red = |shape: &egui::Shape| match shape {
            egui::Shape::Path(path) => path.stroke.color == egui::epaint::ColorMode::Solid(egui::Color32::RED),
            egui::Shape::LineSegment { stroke, .. } => stroke.color == egui::Color32::RED,
            _ => false,
        };
        panel.clipped_shapes().iter().filter(|(_, shape)| red(shape)).count()
    }

    let (mut panel, _, _) = map_art_panel(&fractional_map());
    let ctx = panel.ctx().clone();
    let set = |panel: &mut crate::tests::panel_harness::Panel, key: &str, value: Value| {
        let done = super::super::three_d::with_fields(&mut panel.app(), |d| d.set_json_field(&ctx, key, value));
        assert!(matches!(done, Some(Ok(()))), "{key}: {done:?}");
        settle_panel(panel);
    };
    assert!(red_lines(&mut panel) > 0, "the dialog opens with Preview on");
    // Map Art takes the place of the page tabs until its Done.
    panel.click("Done");
    settle_panel(&mut panel);
    assert_eq!(red_lines(&mut panel), 0, "another page");
    set(&mut panel, "__page", json!("mapArt"));
    assert!(red_lines(&mut panel) > 0, "back on Map Art");
    set(&mut panel, "preview", json!(false));
    assert_eq!(red_lines(&mut panel), 0, "Preview off");
}

/// The theme's plot size, as a pass of the app's interface resolves it.
fn plot_size() -> egui::Vec2 {
    let mut plot = None;
    crate::testing::ui_context()
        .run_ui(Default::default(), |ui| {
            let size = craft::ui::runtime::env::Env::of(ui).tokens.size.plot;
            plot = Some(vec2(size.width, size.height));
        })
        .textures_delta
        .clear();
    plot.expect("the pass ran")
}

#[test]
fn map_art_surface_preview_takes_the_themes_plot_size() {
    let mut h = opened(with_symbol("M50 50L150 50L150 150L50 150Z"), json!({"effect":CLASSIC_EXTRUDE,"item":null}));
    h.set("__page", json!("mapArt"));
    let plot = plot_size();
    let tree = h.fixture.tree();
    let surface = h
        .fixture
        .by_role(craft::ui::contract::Role::CANVAS)
        .into_iter()
        .find(|t| tree.name_of(t.node) == Some("Surface"))
        .expect("Map Art shows the surface canvas");
    assert_eq!(surface.rect.height(), plot.y, "the preview is as tall as the theme's plot: {:?}", surface.rect);
    assert!(surface.rect.width() >= plot.x, "the preview is at least as wide as the theme's plot: {:?}", surface.rect);
}

#[test]
fn automatic_smooth_shading_previews_saves_and_respects_cancel_and_one_step_undo() {
    let gradients = |h: &ThreeD| {
        let app = h.app();
        let state = app.session.doc().unwrap();
        let art = vectorcraft_effects::revolve_art(state.doc.node(state.selection.objects[0]).unwrap()).unwrap();
        let mut count = 0;
        art.walk(&mut |face| {
            count += face
                .appearance
                .items
                .iter()
                .filter(
                    |item| matches!(item, vectorcraft_doc::AppearanceItem::Fill(f) if matches!(f.paint, vectorcraft_doc::color::Paint::Gradient(_))),
                )
                .count();
        });
        count
    };
    for confirm in [false, true] {
        let mut h = drawn("M150 40 L180 60 L180 140 L150 160", REVOLVE);
        let before = source(&h);
        h.set("__page", json!("lighting"));
        assert!(!h.fields().contains("smoothShading"));
        assert!(gradients(&h) > 0, "default rendering uses vector gradients");
        h.set("shade", json!(false));
        assert_eq!(gradients(&h), 0, "Shading still controls all lighting");
        h.set("shade", json!(true));
        assert!(gradients(&h) > 0);
        h.set("preview", json!(false));
        assert_eq!(doc(&h), before, "no preview while Preview is off");
        h.set("preview", json!(true));
        if confirm {
            h.ok();
            let app = h.app();
            let state = app.session.doc().unwrap();
            let node = state.doc.node(state.selection.objects[0]).unwrap();
            let loaded = vectorcraft_format::load(&vectorcraft_format::save(&state.doc, false)).unwrap();
            assert!(!node.appearance.effects[0].params.as_object().unwrap().contains_key("smoothShading"));
            assert_eq!(vectorcraft_effects::revolve_art(loaded.node(node.id).unwrap()), vectorcraft_effects::revolve_art(node));
            drop(app);
            undo(&h);
        } else {
            h.cancel();
        }
        assert_eq!(doc(&h), before);
    }
}

#[test]
fn advanced_visibility_option_is_saved_resettable_and_leaves_preview_geometry_complete() {
    let mut h = drawn("M150 40 L180 60 L180 140 L150 160", REVOLVE);
    let art = |h: &ThreeD| {
        let app = h.app();
        let state = app.session.doc().unwrap();
        vectorcraft_effects::revolve_art(state.doc.node(state.selection.objects[0]).unwrap()).unwrap()
    };
    let before = art(&h);
    h.set("expandVisibleOnly", json!(false));
    assert_eq!(stored(&h, REVOLVE)["expandVisibleOnly"], json!(false));
    assert_eq!(art(&h), before, "the option does not change the preview geometry");
    h.press("Reset all");
    assert_eq!(h.fields().bool("expandVisibleOnly"), Some(true));
    h.ok();
    let app = h.app();
    let state = app.session.doc().unwrap();
    let loaded = vectorcraft_format::load(&vectorcraft_format::save(&state.doc, false)).unwrap();
    assert_eq!(loaded.node(state.selection.objects[0]).unwrap().appearance.effects[0].params["expandVisibleOnly"], json!(true));
}

fn button(pos: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// The classic effects' track cube: a drag on its face turns the object live, Escape during a drag puts the angles
/// back, a key turns Z by a degree, and OK keeps it all as one undo step.
#[test]
fn the_track_cube_turns_the_classic_effects_live_in_one_undo_step() {
    let mut h = drawn(SQUARE, CLASSIC_ROTATE);
    let before = source(&h);
    h.set("__page", json!("rotation"));
    let angles = |h: &ThreeD| ["rotationX", "rotationY", "rotationZ"].map(|k| number(h, k));
    let start = angles(&h);
    // PLAN: assumed the cube's accessible name "Track cube"
    let cube = h.target("Track cube");
    h.fixture.drag(&cube, vec2(30.0, 0.0));
    let turned = angles(&h);
    assert_ne!(turned, start, "the drag turned the object");
    assert_eq!(stored(&h, CLASSIC_ROTATE)["rotationY"].as_f64(), Some(turned[1]), "the preview follows the cube");
    // Escape during a drag puts the angles back and keeps the dialog open.
    let p = cube.center();
    h.fixture.frame(vec![Event::PointerMoved(p), button(p, true)]);
    h.fixture.frame(vec![Event::PointerMoved(p + vec2(0.0, 30.0))]);
    h.fixture.frame(vec![Event::PointerMoved(p + vec2(0.0, 40.0))]);
    assert_ne!(number(&h, "rotationX"), turned[0]);
    h.fixture.key(Key::Escape, Modifiers::NONE);
    h.fixture.frame(vec![button(p + vec2(0.0, 40.0), false)]);
    h.settle();
    assert!(h.app().three_d_dialog().is_some(), "Escape ends the drag, not the dialog");
    assert_eq!(angles(&h), turned);
    h.fixture.key(Key::PageUp, Modifiers::NONE);
    h.settle();
    assert!((number(&h, "rotationZ") - (turned[2] - 1.0)).abs() < 0.011, "Page Up turns 1° counterclockwise");
    let last = number(&h, "rotationZ");
    h.ok();
    assert_eq!(stored(&h, CLASSIC_ROTATE)["rotationZ"].as_f64(), Some(last));
    undo(&h);
    assert_eq!(doc(&h), before);
}

/// A press on the cube held past the longest click turns the object by a movement smaller than the click's slop. One
/// that stays still turns nothing.
#[test]
fn a_slow_small_drag_turns_the_track_cube() {
    for (by, turns) in [(egui::Vec2::ZERO, false), (vec2(2.0, 0.0), true)] {
        let mut h = drawn(SQUARE, CLASSIC_ROTATE);
        h.set("__page", json!("rotation"));
        let angles = |h: &ThreeD| ["rotationX", "rotationY", "rotationZ"].map(|k| number(h, k));
        let start = angles(&h);
        let at = h.target("Track cube").center();
        h.fixture.drag_slowly_at(at, by);
        h.settle();
        assert_eq!(angles(&h) != start, turns, "moved by {by:?}");
    }
}

#[test]
fn an_automated_bevel_choice_enables_its_controls() {
    for effect in [EXTRUDE, CLASSIC_EXTRUDE] {
        for page in ["object", "rotation"] {
            let mut h = drawn(SQUARE, effect);
            let enabled = |h: &ThreeD| !h.fixture.tree().is_disabled_key(h.target("Bevel Inside").node);
            h.set("__page", json!("object"));
            assert!(!enabled(&h));
            h.set("__page", json!(page));
            h.set("bevel", json!("step"));
            h.set("__page", json!("object"));
            assert!(enabled(&h), "{effect} enables bevel controls after the field is set on {page}");
            h.set("bevelHeight", json!(8.0));
            assert_eq!(number(&h, "bevelHeight"), 8.0);
            h.set("bevel", json!("none"));
            assert!(!enabled(&h));
        }
    }
}

// Whole app frames check page changes, dependent controls, and preview rollback together.
#[test]
fn automated_hidden_lighting_choices_enable_their_controls() {
    use craft::ui::dialog::StackDialog as _;

    for (effect, key, off, on) in [
        (EXTRUDE, "shade", json!(false), json!(true)),
        (CLASSIC_EXTRUDE, "surface", json!("none"), json!("diffuse")),
        (CLASSIC_REVOLVE, "surface", json!("none"), json!("diffuse")),
        (CLASSIC_ROTATE, "surface", json!("none"), json!("diffuse")),
    ] {
        let mut h = drawn(SQUARE, effect);
        let before = source(&h);
        let enabled = |h: &ThreeD, label: &str| !h.fixture.tree().is_disabled_key(h.target(label).node);
        for (value, available) in [(off, false), (on.clone(), true)] {
            h.set("__page", json!("rotation"));
            h.set(key, value.clone());
            h.set("__page", json!("lighting"));
            assert_eq!(enabled(&h, "Ambient Light"), available, "{effect}: the hidden {key} controls lighting");
            assert_eq!(stored(&h, effect)[key], value, "the preview keeps the setting's JSON type");
        }
        if key == "surface" {
            for (color, spots) in [("custom", false), ("black", true)] {
                h.set("__page", json!("rotation"));
                h.set("shadingColor", json!(color));
                h.set("__page", json!("lighting"));
                assert_eq!(enabled(&h, "Preserve Spot Colors"), spots, "{effect}: the hidden shading choice controls spot preservation");
                assert_eq!(color_well(&h).is_some(), !spots, "the custom color row follows the hidden choice");
            }
            h.set("__page", json!("rotation"));
            h.set(key, json!("invalid"));
            h.ok();
            assert!(h.app().three_d_dialog().is_some(), "an invalid choice cannot apply");
            assert_eq!(doc(&h), before, "a refused preview leaves the drawing unchanged");
        } else {
            h.set("__page", json!("rotation"));
            let fields = h.fields();
            let ctx = h.fixture.ctx().clone();
            let refused = super::super::three_d::with_fields(&mut h.app(), |d| d.set_json_field(&ctx, key, json!("invalid")));
            assert!(refused.unwrap().is_err(), "an invalid Boolean is refused");
            assert_eq!(h.fields(), fields, "refusal keeps the draft");
        }
        h.set(key, on.clone());
        h.set("__page", json!("lighting"));
        assert!(enabled(&h, "Ambient Light"), "a valid edit restores the controls");
        h.ok();
        assert!(h.app().three_d_dialog().is_none(), "a valid edit applies after refusal");
        assert_eq!(stored(&h, effect)[key], on);
    }
}

#[test]
fn automated_bevel_null_clears_the_choice_and_companions() {
    for effect in [EXTRUDE, CLASSIC_EXTRUDE] {
        for page in ["object", "rotation"] {
            let mut h = drawn(SQUARE, effect);
            h.set("__page", json!(page));
            h.set("bevel", json!("step"));
            h.set("bevel", Value::Null);
            assert!(h.fields().get("bevel").is_none(), "null removes the choice on {effect}/{page}");
            // Companion fields belong to the Object page; the choice above is also settable off-page.
            h.set("__page", json!("object"));
            h.set("bevelName", json!("Draft"));
            h.set("bevelProfile", json!([[0, 0], [1, 1]]));
            assert_eq!(h.json("bevelName"), json!("Draft"));
            assert_eq!(h.json("bevelProfile"), json!([[0, 0], [1, 1]]));
            for key in ["bevelName", "bevelProfile"] {
                h.set(key, Value::Null);
                assert!(h.fields().get(key).is_none(), "null removes {key} on {effect}/{page}");
            }
            h.set("__page", json!("object"));
            assert_eq!(h.shown("Bevel Shape").as_deref(), Some("None"));
            assert!(h.fixture.tree().is_disabled_key(h.target("Bevel Inside").node));
            h.ok();
            assert!(h.app().three_d_dialog().is_none(), "the cleared draft applies");
            assert_eq!(stored(&h, effect)["bevel"], json!("none"));
        }
    }
}

#[test]
fn automated_bevel_objects_reach_engine_validation() {
    let dir = vectorcraft_testkit::TempDir::new("dialog-bevel-objects");
    let path = dir.join(vectorcraft_engine::cmd::bevels::FILE_NAME);
    let bevels = vectorcraft_engine::cmd::bevels::starter();
    std::fs::write(&path, vectorcraft_format::save_file(&bevels)).unwrap();
    for effect in [EXTRUDE, CLASSIC_EXTRUDE] {
        for page in ["object", "rotation"] {
            let mut app = app_with(SQUARE);
            // Load the fixture without opening a second document in the dialog's window.
            app.session.attach_bevels_file(path.to_string_lossy().into_owned());
            assert!(app.session.bevels.get("Example Bevel").is_some());
            let mut h = opened(app, json!({"effect": effect, "item": null}));
            h.set("preview", json!(true));
            let before = source(&h);
            h.set("__page", json!(page));
            for bad in [json!("missing"), json!(3.25), json!(true), json!([]), json!({"custom": 3}), json!({"custom": "Missing"})] {
                h.set("bevel", bad.clone());
                assert_eq!(h.json("bevel"), bad, "the draft is preserved for engine validation");
                h.ok();
                assert!(h.app().three_d_dialog().is_some(), "invalid custom bevel cannot apply");
                assert_eq!(doc(&h), before, "a refused draft leaves the drawing unchanged");
            }
            h.set("bevel", json!({"custom": "Example Bevel"}));
            let object = h.app().session.active().unwrap().selection.objects[0];
            let status = h.app().ui.status.clone();
            assert!(
                !doc(&h).node(object).unwrap().appearance.effects.is_empty(),
                "a valid bevel previews on {effect}/{page}: {status}; draft: {:?}",
                h.fields(),
            );
            assert_eq!(stored(&h, effect)["bevel"], json!("custom"));
            assert_eq!(stored(&h, effect)["bevelName"], json!("Example Bevel"));
            h.ok();
            assert!(h.app().three_d_dialog().is_none(), "a valid named bevel applies after refusal");
            assert_eq!(stored(&h, effect)["bevel"], json!("custom"));
            assert_eq!(stored(&h, effect)["bevelName"], json!("Example Bevel"));
        }
    }
}

#[test]
fn classic_cap_values_apply_from_every_hidden_page_after_a_refused_edit() {
    use craft::ui::dialog::StackDialog as _;

    for effect in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        for page in ["rotation", "lighting", "mapArt"] {
            for cap in [true, false] {
                let mut h = drawn(SQUARE, effect);
                let before = h.fields();
                let ctx = h.fixture.ctx().clone();
                let refused = super::super::three_d::with_fields(&mut h.app(), |d| d.set_json_field(&ctx, "cap", json!("invalid")));
                assert!(refused.unwrap().is_err(), "an invalid cap choice is refused");
                assert_eq!(h.fields(), before, "refusal preserves the draft");
                h.set("cap", json!(cap));
                h.set("__page", json!(page));
                h.ok();
                assert!(h.app().three_d_dialog().is_none(), "{effect}/{page} applies cap {cap}");
                assert_eq!(stored(&h, effect)["cap"], json!(cap));
            }
        }
    }
}

#[test]
fn the_bevel_reset_restores_the_bevel_settings_and_keeps_the_others() {
    let mut h = drawn(SQUARE, EXTRUDE);
    let before = source(&h);
    h.set("__page", json!("object"));
    let changed = json!({"bevel": "step", "bevelWidth": 12.0, "bevelHeight": 3.0, "bevelRepeat": 4, "bevelSpace": 30.0, "bevelInside": true, "bevelBothSides": true, "depth": 90.0, "twist": 45.0});
    for (key, value) in changed.as_object().unwrap() {
        h.set(key, value.clone());
    }
    h.set("__page", json!("rotation"));
    h.set("rotationX", json!(10.0));
    h.set("__page", json!("object"));
    // PLAN: assumed the button's name "Reset" (the bevel group's)
    h.press("Reset");
    let defaults = vectorcraft_effects::default_params(EXTRUDE).unwrap();
    let fields = h.fields();
    for key in ["bevel", "bevelWidth", "bevelHeight", "bevelRepeat", "bevelSpace", "bevelInside", "bevelBothSides"] {
        assert!(same(&h.json(key), &defaults[key]), "reset: {key}");
    }
    for (key, want) in [("depth", 90.0), ("twist", 45.0), ("rotationX", 10.0)] {
        assert_eq!(fields.number(key), Some(want), "kept: {key}");
    }
    h.ok();
    let params = stored(&h, EXTRUDE);
    assert_eq!((params["depth"].as_f64(), params["bevelBothSides"].clone(), params["bevel"].clone()), (Some(90.0), json!(false), json!("none")));
    undo(&h);
    assert_eq!(doc(&h), before);
}

/// The Bevel heading is a section named Bevel that holds its Reset, on its own line between Cap and Bevel Shape.
#[test]
fn the_bevel_heading_is_a_section_between_cap_and_bevel_shape() {
    use craft::ui::contract::Role;
    let mut h = drawn(SQUARE, EXTRUDE);
    h.set("__page", json!("object"));
    let (cap, reset, shape) = (h.target("Cap").rect, h.target("Reset").rect, h.target("Bevel Shape").rect);
    let tree = h.fixture.tree();
    let section = h.fixture.by_role(Role::GROUP).into_iter().find(|t| tree.name_of(t.node) == Some("Bevel")).map(|t| t.rect);
    assert!(section.is_some_and(|s| s.contains_rect(reset)), "a section named Bevel holds Reset: {section:?} {reset:?}");
    assert!(reset.top() >= cap.bottom(), "Reset is below Cap: {cap:?} {reset:?}");
    assert!(shape.top() >= reset.bottom(), "Bevel Shape is below Reset: {reset:?} {shape:?}");
    h.cancel();
}

/// In a millimeters document the 3D dialogs' depth and offset fields show the 72 pt they hold as 25.4 mm, and a
/// number typed there is read in millimeters and kept unrounded; Up steps by a millimeter step.
#[test]
fn a_3d_dialog_in_a_millimeters_document_shows_its_lengths_in_millimeters() {
    use craft::ui::contract::Role;
    let rows = [
        (CLASSIC_EXTRUDE, "object", "depth", "Depth"),
        (CLASSIC_REVOLVE, "object", "offset", "Offset"),
        (EXTRUDE, "object", "depth", "Depth"),
        (REVOLVE, "rotation", "offset", "Offset"),
    ];
    for (effect, page, key, name) in rows {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":300,"height":300,"units":"Millimeters"})).unwrap();
        app.run("path.create", json!({"d": SQUARE})).unwrap();
        let mut h = opened(app, json!({"effect": effect, "item": null}));
        h.set("__page", json!(page));
        h.set(key, json!(72.0));
        let field = |h: &ThreeD| {
            let tree = h.fixture.tree();
            h.fixture
                .by_role(Role::SPIN_BUTTON)
                .into_iter()
                .find(|t| tree.name_of(t.node) == Some(name))
                .unwrap_or_else(|| panic!("{effect}: no {name} field"))
        };
        let shown = h.fixture.tree().value_of(field(&h).node).map(str::to_owned);
        assert!(shown.as_deref().is_some_and(|s| s.contains("25.4") && s.contains("mm")), "{effect} {key}: 72 pt shows as 25.4 mm: {shown:?}");
        let target = field(&h);
        h.fixture.click(&target);
        // Tab commits the field and leaves the dialog open (Enter would press OK).
        h.fixture.key(Key::A, Modifiers::COMMAND).type_text("10").key(Key::Tab, Modifiers::NONE);
        h.settle();
        let stored = h.json(key);
        assert!(
            stored.as_f64().is_some_and(|points| (points - 10.0 * 72.0 / 25.4).abs() < 1e-3),
            "{effect} {key}: 10 mm is kept in points: {stored:?}"
        );
        // Up moves by the shown unit's own step, at least a tenth of a millimeter.
        let target = field(&h);
        h.fixture.click(&target);
        h.fixture.key(Key::ArrowUp, Modifiers::NONE).key(Key::Tab, Modifiers::NONE);
        h.settle();
        let moved = h.json(key).as_f64().zip(stored.as_f64()).map(|(after, before)| after - before);
        assert!(moved.is_some_and(|by| by >= 0.1 * 72.0 / 25.4 - 1e-6), "{effect} {key}: Up moves at least 0.1 mm: {moved:?}");
        h.cancel();
    }
}

#[test]
fn reset_all_keeps_map_art_and_its_options() {
    let mut h = drawn(SQUARE, CLASSIC_REVOLVE);
    let maps = json!([{"surface": 1, "symbol": "Mark"}]);
    // The maps and their options as the Map Art page leaves them.
    super::super::three_d::with_fields(&mut h.app(), |d| {
        d.set_field("mapArt", FieldValue::Json(maps.clone()));
        d.set_field("mapRuns", true.into());
        d.set_field("mapShade", true.into());
        d.set_field("mapInvisible", true.into());
    });
    h.set("__page", json!("rotation"));
    h.set("rotationX", json!(40.0));
    h.press("Reset all");
    assert_eq!(number(&h, "rotationX"), -21.88, "the view is reset");
    assert_eq!(h.json("mapArt"), maps, "the maps stay");
    let fields = h.fields();
    assert!(fields.bool("mapShade") == Some(true) && fields.bool("mapInvisible") == Some(true), "Shade Artwork and Invisible Geometry stay");
    assert_eq!(fields.bool("mapRuns"), Some(true), "the maps stay on the parts of the profile");
    h.cancel();
}

#[test]
fn light_list_stops_at_ten_and_cancel_restores_the_source() {
    let mut h = drawn("M150 40 L180 60 L180 140 L150 160", REVOLVE);
    let before = source(&h);
    h.set("__page", json!("lighting"));
    for _ in 0..11 {
        h.press("Add Light");
    }
    assert_eq!(h.json("lights").as_array().map(Vec::len), Some(10));
    assert_eq!(h.json("__light"), json!(9));
    h.cancel();
    assert_eq!(doc(&h), before);
}

#[test]
fn revolve_rotation_presets_preview_reset_cancel_and_commit_in_one_step() {
    for confirm in [false, true] {
        let mut app = app_with(SQUARE);
        app.session.doc_mut().unwrap().mark_saved();
        let before = app.session.doc().unwrap().doc.clone();
        let history = app.session.doc().unwrap().history.undo.len();
        let mut h = opened(app, json!({"effect": REVOLVE, "item": null}));
        let angles = |h: &ThreeD| ["rotationX", "rotationY", "rotationZ"].map(|key| number(h, key));
        assert_eq!(angles(&h), [0.0; 3], "Revolve still opens with an unrotated view");
        h.set("angle", json!(240.0));
        h.set("offset", json!(12.0));
        h.set("perspectiveAngle", json!(25.0));
        let mut unchanged = stored(&h, REVOLVE);

        h.set("preview", json!(false));
        h.press("Presets");
        // The long popup scrolls. Reach the isometric entries before pointing at one.
        for _ in 0..ROTATION_PRESETS.len() {
            if h.fixture.by_label("Isometric Right").is_some() {
                break;
            }
            h.fixture.key(Key::ArrowDown, Modifiers::NONE);
        }
        h.press("Isometric Right");
        h.settle();
        assert_eq!(h.shown("Presets").as_deref(), Some("Isometric Right"));
        assert_ne!(angles(&h), [0.0; 3]);
        assert_eq!(doc(&h), before, "choosing a view with Preview off leaves the document alone");
        h.set("preview", json!(true));
        let preview = stored(&h, REVOLVE);
        for key in ["rotationX", "rotationY", "rotationZ"] {
            assert_eq!(preview[key].as_f64(), Some(number(&h, key)), "the preview follows the chosen view");
            unchanged[key] = preview[key].clone();
        }
        assert_eq!(preview, unchanged, "a view preset preserves shape, perspective, material and lighting");

        h.set("rotationX", json!(11.0));
        assert_eq!(h.shown("Presets").as_deref(), Some("Custom"));
        h.press("Reset all");
        h.settle();
        assert_eq!(angles(&h), [0.0; 3]);
        assert_eq!(h.shown("Presets").as_deref(), Some("Front"));
        h.choose("Presets", "Front", "Off-Axis Front");
        let changed = doc(&h);
        assert_ne!(changed, before);
        if confirm {
            h.ok();
            assert_eq!(doc(&h), changed);
            assert_eq!(h.app().session.doc().unwrap().history.undo.len(), history + 1);
            undo(&h);
            assert_eq!(doc(&h), before);
            assert!(!h.app().session.doc().unwrap().is_dirty());
            h.app().run("edit.redo", json!({})).unwrap();
            h.settle();
            assert_eq!(doc(&h), changed);
        } else {
            h.cancel();
            assert_eq!(doc(&h), before);
            assert_eq!(h.app().session.doc().unwrap().history.undo.len(), history);
            assert!(!h.app().session.doc().unwrap().is_dirty());
        }
    }
}

#[test]
fn lighting_presets_preview_custom_edits_reset_and_commit_as_one_undo_step() {
    let mut h = drawn(SQUARE, REVOLVE);
    let before = source(&h);
    h.set("__page", json!("lighting"));
    let view = h.json("rotationX");
    let pick = |h: &mut ThreeD, from: &str, to: &str| h.choose("Presets", from, to);
    pick(&mut h, "Standard", "Right");
    assert_eq!(number(&h, "lightRotation"), 0.0);
    assert_eq!(h.json("rotationX"), view, "a preset keeps the view");
    h.set("lightHeight", json!(70.0));
    pick(&mut h, "Custom", "Diffuse");
    assert_eq!((number(&h, "lightSoftness"), number(&h, "ambient")), (100.0, 35.0));
    h.press("Add Light");
    pick(&mut h, "Custom", "Top Left");
    assert!(h.json("lights").is_null());
    assert_eq!((h.json("__light"), number(&h, "lightRotation")), (json!(0), 135.0));
    h.press("Reset all");
    pick(&mut h, "Standard", "Right");
    h.ok();
    undo(&h);
    assert_eq!(doc(&h), before);
}

/// The Lighting page's Environment, Environment Rotation and Environment Intensity set the effect's environment, which a
/// lighting preset leaves as it is, Reset all puts back and Shading off turns off.
#[test]
fn the_lighting_page_sets_the_environment() {
    for effect in [REVOLVE, EXTRUDE, INFLATE, ROTATE] {
        let mut h = drawn(SQUARE, effect);
        let before = source(&h);
        h.set("__page", json!("lighting"));
        assert_eq!(h.shown("Environment").as_deref(), Some("Studio"), "{effect}");
        h.set("environment", json!("sunset"));
        assert_eq!(h.shown("Environment").as_deref(), Some("Sunset"), "{effect}");
        h.set("environmentRotation", json!(90.0));
        h.set("environmentIntensity", json!(150.0));
        // A dialog stores a whole number as an integer (`form::typed_number`), so the settings are read as numbers.
        let environment = |h: &ThreeD| {
            let params = stored(h, effect);
            (params["environment"].clone(), params["environmentRotation"].as_f64(), params["environmentIntensity"].as_f64())
        };
        assert_eq!(environment(&h), (json!("sunset"), Some(90.0), Some(150.0)), "{effect}");
        assert_eq!(h.shown("Presets").as_deref(), Some("Standard"), "{effect}: the environment is no part of a preset");
        h.choose("Presets", "Standard", "Right");
        assert_eq!(environment(&h), (json!("sunset"), Some(90.0), Some(150.0)), "{effect}: a preset keeps the environment");
        let enabled = |h: &ThreeD, label: &str| !h.fixture.tree().is_disabled_key(h.target(label).node);
        for (shade, available) in [(false, false), (true, true)] {
            h.set("shade", json!(shade));
            for label in ["Environment", "Environment Rotation", "Environment Intensity"] {
                assert_eq!(enabled(&h, label), available, "{effect}: {label} with Shading {shade}");
            }
        }
        h.press("Reset all");
        assert_eq!(environment(&h), (json!("studio"), Some(0.0), Some(100.0)), "{effect}");
        h.set("environment", json!("night"));
        h.ok();
        assert_eq!(stored(&h, effect)["environment"], json!("night"), "{effect}");
        undo(&h);
        assert_eq!(doc(&h), before, "{effect}: one undo step");
    }
}

#[test]
fn lighting_presets_cancel_restores_an_existing_custom_light_rig() {
    let mut h = drawn("M150 40 L180 60 L180 140 L150 160", REVOLVE);
    h.ok();
    h.app()
        .run("effect.setParams", json!({"index":0,"item":null,"params":{"ambient":19,"lights":[{"color":"#ff8040"},{"color":"#4080ff"}]}}))
        .unwrap();
    let before = doc(&h);
    reopen(&mut h, json!({"effect":REVOLVE,"index":0,"item":null}));
    h.set("__page", json!("lighting"));
    h.choose("Presets", "Custom", "Right");
    assert_ne!(doc(&h), before);
    h.cancel();
    assert_eq!(doc(&h), before);
}

/// The light color of 3D and Materials and the custom shading color of 3D (Classic) show as color wells with the
/// stored color.
#[test]
fn the_light_color_and_the_custom_shading_color_are_color_wells() {
    let mut h = drawn(SQUARE, REVOLVE);
    h.set("__page", json!("lighting"));
    h.set("lightColor", json!("#ff8040"));
    assert_eq!(color_well(&h).as_deref(), Some("#ff8040"), "the light color is a well that shows the light's color");
    h.cancel();

    let mut h = drawn(SQUARE, CLASSIC_EXTRUDE);
    h.set("__page", json!("lighting"));
    h.set("surface", json!("plastic"));
    h.set("shadingColor", json!("custom"));
    h.set("shadingCustom", json!("#336699"));
    assert_eq!(color_well(&h).as_deref(), Some("#336699"), "the custom shading color is a well that shows the color");
    h.cancel();
}

/// In Revolve and Revolve (Classic), the Axis side reset mark sits at least `space.gap.inline` to the right of the
/// label's colon when Axis side is set to its default or to Right.
#[test]
fn a_3d_rows_reset_mark_stands_off_its_labels_colon() {
    const LABEL: &str = "Axis side";
    let mut h = ThreeD::new(app_with(SQUARE));
    h.settle();
    let gap = craft::ui::style::StyleCx::with_root(h.fixture.ctx(), |cx| cx.tokens.space.gap.inline);
    for (effect, edge) in [REVOLVE, CLASSIC_REVOLVE].into_iter().flat_map(|e| [(e, None), (e, Some("right"))]) {
        let case = format!("{effect}, edge {edge:?}");
        assert!(h.app().three_d_dialog().is_none(), "{case}: the previous dialog is closed");
        reopen(&mut h, json!({"effect": effect, "item": null}));
        h.set("__page", json!("object"));
        if let Some(edge) = edge {
            h.set("edge", json!(edge));
        }
        let shapes = h.fixture.frame_shapes();
        let texts = h.fixture.texts();
        let label = texts
            .iter()
            .find(|run| run.text.trim().trim_end_matches(':').trim_end() == LABEL)
            .unwrap_or_else(|| panic!("{case}: missing {LABEL} label"));
        let row = label.rect.y_range();
        let colon = if label.text.trim_end().ends_with(':') {
            label
        } else {
            texts
                .iter()
                .filter(|run| run.text.trim() == ":" && row.contains(run.rect.center().y) && run.rect.center().x > label.rect.center().x)
                .min_by(|a, b| a.rect.left().total_cmp(&b.rect.left()))
                .unwrap_or_else(|| panic!("{case}: missing {LABEL} colon"))
        };
        let mut marks = shapes.iter().filter_map(|shape| match shape {
            egui::Shape::Circle(mark) if row.contains(mark.center.y) => Some(mark),
            _ => None,
        });
        let mark = marks.next().unwrap_or_else(|| panic!("{case}: missing {LABEL} reset mark"));
        assert!(marks.next().is_none(), "{case}: multiple circles line up with the {LABEL} label");
        if edge.is_none() {
            assert_eq!(mark.fill.a(), 0, "{case}: the {LABEL} reset ring has a visible fill");
            assert!(mark.stroke.width > 0.0 && mark.stroke.color.a() > 0, "{case}: the {LABEL} reset ring needs a visible stroke");
        } else {
            assert!(mark.fill.a() > 0, "{case}: the {LABEL} reset dot needs a visible fill");
        }
        let apart = mark.visual_bounding_rect().left() - colon.rect.right();
        assert!(apart >= gap, "{case}: the {LABEL} reset mark is {apart} past the colon, less than {gap}");
        h.cancel();
    }
}

/// Rotation X, Y and Z keep a typed angle to a thousandth of a degree in every 3D effect's dialog, and OK applies it
/// as typed.
#[test]
fn a_typed_rotation_keeps_its_thousandths_in_every_3d_dialog() {
    use craft::ui::contract::Role;
    const ROWS: [(&str, &str); 3] = [("rotationX", "Rotation X"), ("rotationY", "Rotation Y"), ("rotationZ", "Rotation Z")];
    for effect in [REVOLVE, EXTRUDE, INFLATE, ROTATE, CLASSIC_EXTRUDE, CLASSIC_REVOLVE, CLASSIC_ROTATE] {
        let mut h = drawn(SQUARE, effect);
        h.set("__page", json!("rotation"));
        for (key, name) in ROWS {
            let field = |h: &ThreeD| {
                let tree = h.fixture.tree();
                h.fixture
                    .by_role(Role::SPIN_BUTTON)
                    .into_iter()
                    .find(|t| tree.name_of(t.node) == Some(name))
                    .unwrap_or_else(|| panic!("{effect}: no {name} field"))
            };
            let target = field(&h);
            h.fixture.click(&target);
            // Tab commits the field and leaves the dialog open (Enter would press OK).
            h.fixture.key(Key::A, Modifiers::COMMAND).type_text(&crate::tests::regional_text("35.264")).key(Key::Tab, Modifiers::NONE);
            h.settle();
            let typed = h.json(key).as_f64();
            assert!(typed.is_some_and(|v| (v - 35.264).abs() < 1e-9), "{effect} {key}: 35.264 is kept as typed: {typed:?}");
        }
        h.ok();
        let applied = stored(&h, effect);
        for (key, _) in ROWS {
            let v = applied[key].as_f64();
            assert!(v.is_some_and(|v| (v - 35.264).abs() < 1e-9), "{effect} {key}: OK applies 35.264: {v:?}");
        }
    }
}

/// The Up arrow in Rotation X, Y and Z steps by a tenth of a degree in Revolve and by a hundredth in the other 3D
/// effects, from a typed 35.264° to the next step.
#[test]
fn the_up_arrow_steps_a_rotation_by_its_old_step_in_every_3d_dialog() {
    use craft::ui::contract::Role;
    const ROWS: [(&str, &str); 3] = [("rotationX", "Rotation X"), ("rotationY", "Rotation Y"), ("rotationZ", "Rotation Z")];
    for (effect, expected) in [
        (REVOLVE, 35.3),
        (EXTRUDE, 35.27),
        (INFLATE, 35.27),
        (ROTATE, 35.27),
        (CLASSIC_EXTRUDE, 35.27),
        (CLASSIC_REVOLVE, 35.27),
        (CLASSIC_ROTATE, 35.27),
    ] {
        let mut h = drawn(SQUARE, effect);
        h.set("__page", json!("rotation"));
        for (key, name) in ROWS {
            let field = |h: &ThreeD| {
                let tree = h.fixture.tree();
                h.fixture
                    .by_role(Role::SPIN_BUTTON)
                    .into_iter()
                    .find(|t| tree.name_of(t.node) == Some(name))
                    .unwrap_or_else(|| panic!("{effect}: no {name} field"))
            };
            let target = field(&h);
            h.fixture.click(&target);
            h.fixture.key(Key::A, Modifiers::COMMAND).type_text(&crate::tests::regional_text("35.264")).key(Key::Tab, Modifiers::NONE);
            h.settle();
            let target = field(&h);
            h.fixture.click(&target);
            h.fixture.key(Key::ArrowUp, Modifiers::NONE);
            h.settle();
            let stepped = h.json(key).as_f64();
            assert!(stepped.is_some_and(|v| (v - expected).abs() < 1e-9), "{effect} {key}: Up moves 35.264 to {expected}: {stepped:?}");
        }
        h.cancel();
    }
}

/// Choosing an isometric preset applies its exact tilt, atan(1/√2), and opening the dialog again and pressing OK
/// leaves it unrounded. A document saved with a tilt of 35.26° still shows the preset's name.
#[test]
fn isometric_presets_keep_their_exact_tilt_and_their_name() {
    let tilt = 0.5f64.sqrt().atan().to_degrees();
    let mut app = app_with(SQUARE);
    app.run("effect.apply", json!({"effect": EXTRUDE, "item": null, "params": {"rotationX": 45.0, "rotationY": -35.26, "rotationZ": 30.0}})).unwrap();
    let mut h = opened(app, json!({"effect": EXTRUDE, "index": 0, "item": null}));
    h.set("__page", json!("rotation"));
    assert_eq!(h.shown("Presets").as_deref(), Some("Isometric Top"), "35.26° still matches Isometric Top");

    h.press("Presets");
    // The long popup scrolls. Reach the isometric entries before pointing at one.
    for _ in 0..ROTATION_PRESETS.len() {
        if h.fixture.by_label("Isometric Right").is_some() {
            break;
        }
        h.fixture.key(Key::ArrowDown, Modifiers::NONE);
    }
    h.press("Isometric Right");
    h.settle();
    h.ok();
    let applied = stored(&h, EXTRUDE);
    assert_eq!(applied["rotationY"].as_f64().map(|y| (y - tilt).abs() < 1e-12), Some(true), "Isometric Right tilts by atan(1/√2): {applied}");

    reopen(&mut h, json!({"effect": EXTRUDE, "index": 0, "item": null}));
    h.set("__page", json!("rotation"));
    assert_eq!(h.shown("Presets").as_deref(), Some("Isometric Right"));
    h.ok();
    assert_eq!(stored(&h, EXTRUDE), applied, "an untouched dialog keeps the exact angles");
}
