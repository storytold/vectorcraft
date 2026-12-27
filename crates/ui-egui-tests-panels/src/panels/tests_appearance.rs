//! Headless frames of the Appearance panel and the panels that follow its active item.

use craft::ui::dialog::{DialogHost, DialogId, PromptChoice, StandardPrompt};
use vectorcraft_ui_egui::testing::steps::AppSteps;
// PLAN: assumed path of the hosted dialog type (`craft-ui-patterns` is not a dependency of this crate in the tree yet)
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel;
use crate::tests::synthetic::key_frame;
use craft::ui::contract::Role;

include!("../../../ui-egui/src/tests/support/panels/tests_appearance.rs");

/// Click at `pos` over three frames of `f` (hover, press, release).
pub(super) fn click(ctx: &egui::Context, app: &mut VectorcraftApp, pos: egui::Pos2, mut f: impl FnMut(&mut VectorcraftApp, &mut egui::Ui)) {
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    for e in [egui::Event::PointerMoved(pos), button(true), button(false)] {
        frame_events(ctx, app, vec![e], &mut f);
    }
}

/// The rect of the first drawn text equal to `s`.
pub(super) fn text_rect(texts: &[(String, egui::Rect)], s: &str) -> egui::Rect {
    texts.iter().find(|(t, _)| t == s).unwrap_or_else(|| panic!("`{s}` not drawn: {texts:?}")).1
}

/// One whole app frame in the app's window, so the dialog host and the effect dialogs' pump run as in production.
pub(super) fn app_frame(app: &mut VectorcraftApp) {
    key_frame(app, &window(app), vec![]);
}

/// The app's window context, or a new window for an app without one: every frame of a window draws in its context.
fn window(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().unwrap_or_else(crate::testing::ui_context)
}

/// The number the open effect dialog holds for `key` (0 when it holds none).
pub(super) fn dialog_number(app: &mut VectorcraftApp, key: &str) -> f64 {
    let id = effect_dialog_id(app);
    with_host(app, |host, _| host.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().number(key))).unwrap_or(0.0)
}

/// Sets `key` of the open effect dialog as the user editing that field would.
pub(super) fn set_dialog(app: &mut VectorcraftApp, key: &str, value: Value) {
    let id = effect_dialog_id(app);
    with_host(app, |host, ctx| host.set_json_field(ctx, id, key, value)).unwrap_or_else(|e| panic!("{key}: {e}"));
}

/// Presses OK on the open effect dialog and runs the frames that answer its held OK.
pub(super) fn confirm_dialog(app: &mut VectorcraftApp) {
    let id = effect_dialog_id(app);
    with_host(app, |host, ctx| host.confirm_by_id(ctx, id));
    app_frame(app);
    app_frame(app);
}

/// Cancels the open effect dialog and runs the frame that ends its preview.
pub(super) fn cancel_dialog(app: &mut VectorcraftApp) {
    let id = effect_dialog_id(app);
    with_host(app, |host, ctx| host.cancel_by_id(ctx, id));
    app_frame(app);
}

/// Answers the open Edit-or-Add-New question with `choice` (Edit is `Proceed`, Add New `Alternate`).
pub(super) fn answer_prompt(app: &mut VectorcraftApp, choice: PromptChoice) {
    with_host(app, |host, ctx| {
        let id = host.stack().top().expect("the Edit or Add New question is open");
        if let Some(prompt) = host.get_mut_by_id::<StandardPrompt>(id) {
            prompt.set_choice(choice);
        }
        host.confirm_by_id(ctx, id);
    });
    app_frame(app);
}

/// The Cmd+/ or Cmd+Alt+/ key pressed through the whole app frame.
fn press_slash(app: &mut VectorcraftApp, modifiers: egui::Modifiers) {
    let ev = egui::Event::Key { key: egui::Key::Slash, physical_key: None, pressed: true, repeat: false, modifiers };
    key_frame(app, &window(app), vec![ev]);
}

/// The name of the colour chip of the "Fill:" or "Stroke:" row.
fn chip_of(label: &str) -> String {
    // PLAN: assumed accessible name of the swatch chip
    format!("{} swatch", label.trim_end_matches(':'))
}

/// Cmd+/ and Cmd+Alt+/, pressed through the app's key stage, add a fill and a stroke to the selected
/// objects as the Appearance panel's Add New Fill and Add New Stroke buttons do, on a path and on
/// type. With nothing selected the buttons are off, and the keys leave the objects as they are.
#[test]
fn cmd_slash_adds_a_fill_and_cmd_alt_slash_a_stroke_as_the_panel_buttons_do() {
    /// A rectangle and a line of type, with the rectangle (`type_too`: both) selected.
    fn two_objects(type_too: bool) -> (VectorcraftApp, Vec<Value>) {
        let mut app = app_with_rect();
        let rect = first_selected(&app).expect("the rectangle").id.0;
        let text = run(&mut app, "text.create", json!({"x": 10, "y": 150, "text": "Hi"}))["id"].clone();
        let ids = if type_too { vec![json!(rect), text.clone()] } else { vec![json!(rect)] };
        run(&mut app, "select.set", json!({ "ids": ids }));
        (app, vec![json!(rect), text])
    }
    let stacks = |app: &VectorcraftApp, ids: &[Value]| -> Vec<vectorcraft_doc::Appearance> {
        let d = &app.session.active().expect("a document").doc;
        ids.iter().map(|id| (*d.node(vectorcraft_doc::NodeId(id.as_u64().expect("an id"))).expect("the object").appearance).clone()).collect()
    };
    let cmd = egui::Modifiers::COMMAND;
    for (type_too, mods, label, fill) in [
        (false, cmd, "Add New Fill", true),
        (false, cmd | egui::Modifiers::ALT, "Add New Stroke", false),
        (true, cmd, "Add New Fill", true),
        (true, cmd | egui::Modifiers::ALT, "Add New Stroke", false),
    ] {
        let (mut keyed, ids) = two_objects(type_too);
        let before = stacks(&keyed, &ids);
        press_slash(&mut keyed, mods);
        let (clicked, _) = two_objects(type_too);
        let mut panel = Panel::new(clicked, appearance::show);
        panel.frame();
        assert!(panel.enabled(label), "{label} is on with a selection");
        panel.click(label);
        let after = stacks(&keyed, &ids);
        assert_eq!(after, stacks(&panel.app(), &ids), "{label}: the key adds what the button adds");
        let selected = if type_too { 2 } else { 1 };
        for (i, (a, b)) in after.iter().zip(&before).enumerate() {
            let added = if i < selected { 1 } else { 0 };
            assert_eq!(a.items.len(), b.items.len() + added, "{label}, object {i}: {a:?}");
            if added == 1 {
                assert_eq!(a.items.last().map(|it| it.is_fill()), Some(fill), "{label}: on top of the stack");
            }
        }
    }
    // With nothing selected, both buttons are off and neither key changes the objects.
    let (mut app, ids) = two_objects(true);
    run(&mut app, "select.none", json!({}));
    let before = stacks(&app, &ids);
    let mut panel = Panel::new(app, appearance::show);
    panel.frame();
    assert!(!panel.enabled("Add New Fill") && !panel.enabled("Add New Stroke"));
    press_slash(&mut panel.app(), cmd);
    press_slash(&mut panel.app(), cmd | egui::Modifiers::ALT);
    assert_eq!(stacks(&panel.app(), &ids), before);
}

/// With nothing selected, Add New Fill and Add New Stroke are off in menus and the command palette
/// as the Appearance panel's buttons are, and their keys run nothing (no error in the status bar);
/// an empty `ids` list runs nothing either. Given ids, they still add to those objects.
#[test]
fn add_new_fill_and_stroke_are_off_without_a_selection() {
    let mut app = app_with_rect();
    let rect = first_selected(&app).expect("the rectangle").id;
    let items = |app: &VectorcraftApp| app.session.active().expect("a document").doc.node(rect).expect("the rectangle").appearance.items.len();
    assert!(crate::menus::enabled(&app, "appearance.addFill") && crate::menus::enabled(&app, "appearance.addStroke"));
    run(&mut app, "select.none", json!({}));
    let before = items(&app);
    for (id, modifiers) in
        [("appearance.addFill", egui::Modifiers::COMMAND), ("appearance.addStroke", egui::Modifiers::COMMAND | egui::Modifiers::ALT)]
    {
        assert!(!crate::menus::enabled(&app, id), "{id} is off");
        press_slash(&mut app, modifiers);
        crate::menus::invoke(&mut app, id, json!({}));
        assert_eq!((items(&app), app.ui.status.as_str()), (before, ""), "{id} ran nothing");
        crate::menus::invoke(&mut app, id, json!({"ids": []}));
        assert_eq!((items(&app), app.ui.status.as_str()), (before, ""), "{id} with no ids ran nothing");
    }
    crate::menus::invoke(&mut app, "appearance.addFill", json!({"ids": [rect.0]}));
    assert_eq!((items(&app), app.ui.status.as_str()), (before + 1, ""), "given ids, it adds a fill");
}

#[test]
fn transform_effect_name_edits_the_displayed_appearance_target() {
    for target_kind in ["object", "group", "layer"] {
        let mut app = app_with_rect();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        if target_kind == "group" {
            let group = app.run("object.group", json!({})).unwrap()["id"].clone();
            app.run("layer.target", json!({"id": group})).unwrap();
        } else if target_kind == "layer" {
            let layer = app.session.doc().unwrap().doc.layers[0].id;
            app.run("layer.target", json!({"id": layer.0})).unwrap();
        }
        let target = app.session.doc().unwrap().selection.subjects()[0];
        app.run("effect.apply", json!({"effect": "distort.transform", "item": null, "params": {"moveH": 12}})).unwrap();
        let mut panel = Panel::new(app, appearance::show);
        panel.click_role("Transform", Role::LINK);
        let mut app = panel.app();
        assert!(dialog_open(&app), "Transform did not open for {target_kind}");
        assert_eq!(dialog_number(&mut app, "moveH"), 12.0);
        set_dialog(&mut app, "moveH", json!(35));
        app_frame(&mut app);
        assert!(app.session.in_interaction());
        let rendered = vectorcraft_testkit::raster::render_artboard(&app.session.doc().unwrap().doc);
        assert_eq!(rendered.over_white(30, 50), [255, 255, 255], "{target_kind}: original position");
        assert_eq!(rendered.over_white(130, 50), [255, 0, 0], "{target_kind}: transformed position");
        confirm_dialog(&mut app);
        let node = app.session.doc().unwrap().doc.node(target).unwrap();
        assert_eq!(node.appearance.effects.len(), 1);
        assert_eq!(node.appearance.effects[0].params["moveH"].as_f64(), Some(35.0));
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc.node(target).unwrap().appearance.effects[0].params["moveH"].as_f64(), Some(12.0));
    }
}

#[test]
fn transform_effect_dialog_reads_the_selected_compound_members_owner() {
    for item in [None, Some(0)] {
        let mut app = app_with_rect();
        let member = app.session.doc().unwrap().selection.subjects()[0];
        let other = app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [member.0, other]})).unwrap();
        let compound = app.run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "distort.transform", "item": item, "params": {"moveH": 12, "copies": 2}})).unwrap();
        app.run("select.set", json!({"ids": [member.0]})).unwrap();
        app.run("effect.dialog", json!({"effect": "distort.transform", "item": item, "index": 0})).unwrap();
        assert_eq!(dialog_number(&mut app, "moveH"), 12.0);
        assert_eq!(dialog_number(&mut app, "copies"), 2.0);
        set_dialog(&mut app, "moveH", json!(35));
        app_frame(&mut app);
        confirm_dialog(&mut app);
        let effects = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(compound)).unwrap().appearance;
        assert_eq!(effects.effects_at(item).unwrap()[0].params["moveH"].as_f64(), Some(35.0));
        assert_eq!(effects.effects_at(item).unwrap()[0].params["copies"].as_f64(), Some(2.0));
        app.run("edit.undo", json!({})).unwrap();
        let reply = app.run("effect.dialog", json!({"effect": "distort.transform", "item": item})).unwrap();
        assert_eq!(reply, json!({"pending": "effectExists"}));
        answer_prompt(&mut app, PromptChoice::Proceed);
        assert_eq!(dialog_number(&mut app, "moveH"), 12.0);
        set_dialog(&mut app, "moveH", json!(60));
        app_frame(&mut app);
        cancel_dialog(&mut app);
        let effects = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(compound)).unwrap().appearance;
        assert_eq!(effects.effects_at(item).unwrap()[0].params["moveH"].as_f64(), Some(12.0));
    }
}

#[test]
fn transform_effect_dialog_keeps_the_active_items_selection_anchor() {
    for item in [None, Some(json!(0)), Some(Value::Null)] {
        let mut app = app_with_rect();
        let back = app.session.doc().unwrap().selection.subjects()[0];
        for at in [json!(0), Value::Null] {
            app.run("effect.apply", json!({"effect": "distort.transform", "item": at, "params": {"moveH": 99}})).unwrap();
        }
        let front = app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 20, "height": 20})).unwrap()["id"].clone();
        for at in [json!(0), Value::Null] {
            app.run("effect.apply", json!({"effect": "distort.transform", "item": at, "params": {"moveH": 12}})).unwrap();
        }
        app.run("select.set", json!({"ids": [front, back.0]})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
        let mut p = json!({"effect": "distort.transform"});
        if let Some(item) = &item {
            p["item"] = item.clone();
        }
        assert_eq!(app.run("effect.dialog", p).unwrap(), json!({"pending": "effectExists"}));
        answer_prompt(&mut app, PromptChoice::Proceed);
        let expected = if item.is_none() { 12.0 } else { 99.0 };
        assert_eq!(dialog_number(&mut app, "moveH"), expected);
    }
}

#[test]
fn explicit_effect_items_use_paint_order_with_a_selected_compound_member() {
    let mut app = app_with_rect();
    let back = app.session.doc().unwrap().selection.subjects()[0];
    for item in [json!(0), Value::Null] {
        app.run("effect.apply", json!({"effect": "distort.transform", "item": item, "params": {"moveH": 99}})).unwrap();
    }
    let member = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 80})).unwrap()["id"].clone();
    let inner = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [member, inner]})).unwrap();
    app.run("object.compoundPath.make", json!({})).unwrap();
    for item in [json!(0), Value::Null] {
        app.run("effect.apply", json!({"effect": "distort.transform", "item": item, "params": {"moveH": 12}})).unwrap();
    }
    app.run("select.set", json!({"ids": [member, back.0]})).unwrap();
    for item in [json!(0), Value::Null] {
        app.run("effect.dialog", json!({"effect": "distort.transform", "item": item, "index": 0})).unwrap();
        assert_eq!(dialog_number(&mut app, "moveH"), 99.0);
        cancel_dialog(&mut app);
    }
}

#[test]
fn editing_an_active_effect_keeps_aligned_rows_in_mixed_stacks() {
    let mut app = app_with_rect();
    let back = app.session.doc().unwrap().selection.subjects()[0];
    app.run("appearance.addStroke", json!({})).unwrap();
    app.run("appearance.moveItem", json!({"from": 2, "to": 0})).unwrap();
    app.run("effect.apply", json!({"effect": "distort.transform", "item": 0, "params": {"moveH": 99}})).unwrap();
    app.run("effect.apply", json!({"effect": "distort.transform", "item": 1, "params": {"moveH": 12}})).unwrap();
    let front = app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "distort.transform", "item": 0, "params": {"moveH": 12}})).unwrap();
    app.run("select.set", json!({"ids": [front, back.0]})).unwrap();
    app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
    app.run("effect.dialog", json!({"effect": "distort.transform", "index": 0})).unwrap();
    assert_eq!(dialog_number(&mut app, "moveH"), 12.0);
    set_dialog(&mut app, "moveH", json!(35));
    app.run("appearance.setActiveItem", json!({"index": null})).unwrap();
    app_frame(&mut app);
    confirm_dialog(&mut app);
    let doc = &app.session.doc().unwrap().doc;
    let front = &doc.node(vectorcraft_doc::NodeId(front)).unwrap().appearance;
    let back = &doc.node(back).unwrap().appearance;
    assert_eq!(front.effects_at(Some(0)).unwrap()[0].params["moveH"], 35);
    assert_eq!(back.effects_at(Some(1)).unwrap()[0].params["moveH"], 35);
    assert_eq!(back.effects_at(Some(0)).unwrap()[0].params["moveH"], 99);
}

#[test]
fn implicit_effect_dialog_edits_the_active_row_on_differently_painted_objects() {
    for prompt in [false, true] {
        let mut app = app_with_rect();
        let back = app.session.doc().unwrap().selection.subjects()[0].0;
        let front = app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("appearance.setItem", json!({"id": front, "index": 0, "color": "#123456"})).unwrap();
        app.run("effect.apply", json!({"ids": [back, front], "effect": "distort.transform", "item": 0, "params": {"moveH": 12}})).unwrap();
        if prompt {
            app.run("effect.setParams", json!({"id": back, "item": 0, "index": 0, "params": {"copies": 2}})).unwrap();
        }
        let other = app.run("shape.rectangle", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"id": other, "effect": "distort.twist", "item": 0})).unwrap();
        app.run("select.set", json!({"ids": [front, back, other]})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();

        let mut p = json!({"effect": "distort.transform"});
        if !prompt {
            p["index"] = json!(0);
        }
        app.run("effect.dialog", p).unwrap();
        app.run("appearance.setActiveItem", json!({"index": null})).unwrap();
        if prompt {
            answer_prompt(&mut app, PromptChoice::Proceed);
        }
        assert_eq!(dialog_number(&mut app, "moveH"), 12.0);
        set_dialog(&mut app, "moveH", json!(35));
        app_frame(&mut app);
        confirm_dialog(&mut app);

        let doc = &app.session.doc().unwrap().doc;
        let params = |id| &doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects_at(Some(0)).unwrap()[0].params;
        for id in [back, front] {
            let params = params(id);
            assert_eq!(params["moveH"], 35, "object {id}");
            if prompt && id == back {
                assert_eq!(params["copies"], 2);
            }
        }
        assert!(params(other).get("moveH").is_none());
    }
}

#[test]
fn editing_an_effect_keeps_its_original_item_when_the_active_row_changes() {
    for prompt in [false, true] {
        let mut app = app_with_rect();
        let id = app.session.doc().unwrap().selection.subjects()[0];
        app.run("effect.apply", json!({"effect": "distort.transform", "item": null, "params": {"moveH": 99}})).unwrap();
        app.run("effect.apply", json!({"effect": "distort.transform", "item": 0, "params": {"moveH": 12}})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
        let mut p = json!({"effect": "distort.transform"});
        if !prompt {
            p["index"] = json!(0);
        }
        app.run("effect.dialog", p).unwrap();
        app.run("appearance.setActiveItem", json!({"index": null})).unwrap();
        if prompt {
            answer_prompt(&mut app, PromptChoice::Proceed);
        }
        assert_eq!(dialog_number(&mut app, "moveH"), 12.0);
        set_dialog(&mut app, "moveH", json!(35));
        app_frame(&mut app);
        confirm_dialog(&mut app);
        let appearance = &app.session.doc().unwrap().doc.node(id).unwrap().appearance;
        assert_eq!(appearance.effects_at(Some(0)).unwrap()[0].params["moveH"].as_f64(), Some(35.0));
        assert_eq!(appearance.effects[0].params["moveH"].as_f64(), Some(99.0));
    }
}

#[test]
fn new_effects_keep_implicit_item_targeting_until_confirmation() {
    for prompt in [false, true] {
        let mut app = app_with_rect();
        let id = app.session.doc().unwrap().selection.subjects()[0];
        app.run("effect.apply", json!({"effect": "distort.transform", "item": null, "params": {"moveH": 99}})).unwrap();
        app.run("effect.apply", json!({"effect": "distort.transform", "item": 0, "params": {"moveH": 12}})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
        app.run("effect.dialog", json!({"effect": if prompt { "distort.transform" } else { "distort.roughen" }})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": null})).unwrap();
        if prompt {
            answer_prompt(&mut app, PromptChoice::Alternate);
        }
        confirm_dialog(&mut app);
        let appearance = &app.session.doc().unwrap().doc.node(id).unwrap().appearance;
        assert_eq!(appearance.effects_at(Some(0)).unwrap().len(), 1);
        assert_eq!(appearance.effects.len(), 2);
    }
}

#[test]
fn transform_effect_preview_commit_cancel_and_undo_cover_artwork_targets() {
    use vectorcraft_testkit::raster::{Image, render_artboard};
    let rightmost =
        |image: &Image| (0..image.width).rev().find(|&x| (0..image.height).any(|y| image.over_white(x, y).iter().any(|&c| c < 245))).unwrap();
    for kind in ["object", "fill", "stroke", "group", "layer", "text", "image"] {
        for preview in [true, false] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
            match kind {
                "text" => {
                    app.run("text.create", json!({"x": 20, "y": 80, "size": 20, "text": "HI"})).unwrap();
                }
                "image" => {
                    let mut png = Vec::new();
                    {
                        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(20, 20, image::Rgba([255, 0, 0, 255]))).into();
                        let (__w, __h) = (__dyn.width(), __dyn.height());
                        let (__layout, __sample, __raw) = match __dyn {
                            image::DynamicImage::ImageLuma8(b) => {
                                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw())
                            }
                            image::DynamicImage::ImageLumaA8(b) => {
                                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw())
                            }
                            image::DynamicImage::ImageRgb8(b) => {
                                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw())
                            }
                            image::DynamicImage::ImageRgba8(b) => {
                                (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw())
                            }
                            image::DynamicImage::ImageLuma16(b) => (
                                craft_image_codecs::ChannelLayout::Gray,
                                craft_image_codecs::SampleType::U16,
                                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                            ),
                            image::DynamicImage::ImageLumaA16(b) => (
                                craft_image_codecs::ChannelLayout::GrayA,
                                craft_image_codecs::SampleType::U16,
                                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                            ),
                            image::DynamicImage::ImageRgb16(b) => (
                                craft_image_codecs::ChannelLayout::Rgb,
                                craft_image_codecs::SampleType::U16,
                                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                            ),
                            image::DynamicImage::ImageRgba16(b) => (
                                craft_image_codecs::ChannelLayout::Rgba,
                                craft_image_codecs::SampleType::U16,
                                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                            ),
                            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
                        };
                        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
                        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                            .map(|__b| png.extend_from_slice(&__b))
                    }
                    .unwrap();
                    app.run(
                        "file.place",
                        json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false, "at": [30, 70]}),
                    )
                    .unwrap();
                }
                _ => {
                    app.run("shape.rectangle", json!({"x": 20, "y": 60, "width": 20, "height": 20})).unwrap();
                }
            }
            if kind != "image" {
                app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
            }
            if kind == "stroke" {
                app.run("paint.setFill", json!({"none": true})).unwrap();
                app.run("stroke.set", json!({"weight": 4})).unwrap();
            }
            if kind == "group" {
                app.run("object.group", json!({})).unwrap();
            } else if kind == "layer" {
                let layer = app.session.doc().unwrap().doc.layers[0].id;
                app.run("layer.target", json!({"id": layer.0})).unwrap();
            }
            let item = match kind {
                "fill" => Some(0),
                "stroke" => Some(1),
                _ => None,
            };
            app.run("effect.apply", json!({"effect": "distort.transform", "item": item})).unwrap();
            let baseline = render_artboard(&app.session.doc().unwrap().doc);
            let mut panel = Panel::new(app, appearance::show);
            // The row's disclosure shows its effect rows.
            if let Some(i) = item {
                panel.click(if i == 0 { "Expand Fill" } else { "Expand Stroke" });
            }
            panel.click_role("Transform", Role::LINK);
            let mut app = panel.app();
            assert!(dialog_open(&app), "{kind}: dialog did not open");
            set_dialog(&mut app, "moveH", json!(40));
            set_dialog(&mut app, "copies", json!(2));
            set_dialog(&mut app, "preview", json!(preview));
            app_frame(&mut app);
            let painted = render_artboard(&app.session.doc().unwrap().doc);
            if preview {
                assert!(rightmost(&painted) >= rightmost(&baseline) + 75, "{kind}: preview must draw both copies");
            } else {
                assert_eq!(painted.rgba, baseline.rgba, "{kind}: Preview off");
            }
            confirm_dialog(&mut app);
            assert!(!dialog_open(&app), "{kind}: OK closes the dialog");
            let committed = render_artboard(&app.session.doc().unwrap().doc);
            assert!(rightmost(&committed) >= rightmost(&baseline) + 75, "{kind}: OK must draw both copies");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(render_artboard(&app.session.doc().unwrap().doc).rgba, baseline.rgba, "{kind}: undo");
            let undo = app.session.active().unwrap().history.undo.len();
            app.run("effect.dialog", json!({"effect": "distort.transform", "item": item, "index": 0})).unwrap();
            set_dialog(&mut app, "moveH", json!(40));
            set_dialog(&mut app, "copies", json!(2));
            app_frame(&mut app);
            cancel_dialog(&mut app);
            assert_eq!(render_artboard(&app.session.doc().unwrap().doc).rgba, baseline.rgba, "{kind}: Cancel");
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "{kind}: Cancel must preserve undo history");
        }
    }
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

/// A link to a panel that shows already (floating in front of its window) opens no popup: the
/// panel is in sight as it is.
#[test]
fn a_row_link_to_a_panel_in_sight_opens_no_popup() {
    let mut app = app_with_rect();
    app.run("window.panel.float", json!({"panel": "stroke"})).unwrap();
    assert!(crate::panel_docking::showing(&app.ui, "stroke"));
    let mut panel = Panel::new(app, appearance::show);
    panel.click("Stroke:");
    panel.frame();
    assert_eq!(panel.app().ui.transient_panel, None);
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
