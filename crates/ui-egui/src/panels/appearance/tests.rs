use super::*;
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::{Panel, assert_shown_printable, previews_of};
use egui::vec2;
use vectorcraft_color::Color;

#[test]
fn halftone_inline_editor_normalizes_stored_style_case() {
    let mut app = app_with_a_selected_rectangle();
    let effect = vectorcraft_effects::addons::halftone::HALFTONE;
    app.run("effect.apply", json!({"effect": effect, "item": null, "params": {"style": "GRIDDOTS"}})).unwrap();
    let n = node(&app);
    assert_eq!(editor_params(&n.appearance.effects[0])["style"], json!("gridDots"));
}

/// A selected rectangle, for the panel's rows and footer.
fn app_with_a_selected_rectangle() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    app
}

/// The object the panel lists, as the document holds it now.
fn node(app: &VectorcraftApp) -> Arc<Node> {
    first_subject(app).expect("an object")
}

#[test]
fn activating_shared_contents_selects_members_of_both_groups() {
    let mut app = app_with_a_selected_rectangle();
    let mut members = Vec::new();
    let mut groups = Vec::new();
    for x in [0, 50] {
        let first = app.run("shape.rectangle", json!({"x": x, "y": 30, "width": 10, "height": 15})).unwrap()["id"].as_u64().unwrap();
        let second = app.run("shape.rectangle", json!({"x": x + 15, "y": 30, "width": 10, "height": 15})).unwrap()["id"].as_u64().unwrap();
        members.extend([first, second]);
        app.run("select.set", json!({"ids": [first, second]})).unwrap();
        groups.push(app.run("object.group", json!({})).unwrap()["id"].clone());
    }
    app.run("select.set", json!({"ids": groups})).unwrap();
    let owner = node(&app);
    activate(&mut app, &owner, RowKey::Contents);
    let mut selected: Vec<_> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
    selected.sort_unstable();
    assert_eq!(selected, members);
    // For a group in a compound shape the panel lists the shape, whose members the row selects.
    app.run("select.set", json!({"ids": groups})).unwrap();
    app.run("object.compoundShape.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [groups[0]]})).unwrap();
    let owner = node(&app);
    activate(&mut app, &owner, RowKey::Contents);
    assert_eq!(json!(app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect::<Vec<_>>()), json!(groups));
}

/// The panel's picked rows, lead and anchor.
fn picked(panel: &Panel) -> (Vec<RowKey>, Option<RowKey>, Option<RowKey>) {
    let app = panel.app();
    let s = &app.ui.appearance_panel.selection;
    (s.items.clone(), s.lead, s.anchor)
}

/// A row link opened by a real pointer click lays out its panel in a wider window than the dock.
fn row_popup_height(link: &str, id: &str, title: &str, window_height: f32) -> f32 {
    use std::{cell::Cell, rc::Rc};

    use craft::ui::contract::Role;
    use craft::ui::runtime::env::Env;

    let mut app = app_with_a_selected_rectangle();
    app.run("stroke.set", json!({"weight": 3})).unwrap();
    if crate::panel_docking::showing(&app.ui, id) {
        app.run("window.panel.close", json!({"panel": id})).unwrap();
    }
    let dock_width = Rc::new(Cell::new(0.0));
    let measured = Rc::clone(&dock_width);
    let mut panel = Panel::showing(app, move |app, ui| {
        let width = Env::of(ui).tokens.tokens().size.dock.column;
        measured.set(width);
        ui.allocate_ui(vec2(width, ui.available_height()), |ui| show(app, ui));
    });
    panel.room(vec2(1000.0, window_height)).frame();
    assert_eq!(panel.ctx().content_rect().height(), window_height);
    panel.click_role(link, Role::LINK);
    panel.advance(1.0);
    panel.frame();
    panel.frame();
    let dialog = panel.rect_role(title, Role::DIALOG);
    assert!(dialog.is_positive(), "{title} has visible bounds");
    assert!(dialog.width() + 0.5 >= dock_width.get(), "{title}: dialog width {} is below the dock width {}", dialog.width(), dock_width.get());
    dialog.height()
}

/// Appearance row editors have room for a dock column of controls and fit their height to the content.
#[test]
fn appearance_row_popups_use_dock_width_and_fit_their_contents() {
    for (link, id, title) in [("Fill:", "color", "Color"), ("Stroke:", "stroke", "Stroke"), ("Opacity:", "transparency", "Transparency")] {
        let short = row_popup_height(link, id, title, 760.0);
        let tall = row_popup_height(link, id, title, 1320.0);
        assert!((short - tall).abs() <= 1.0, "{title} must fit its content at either height, got {short} and {tall}");
    }
}

/// Every footer action is announced as a button named by its label, and none announces a pressed state: they are
/// plain actions. Add New Effect announces the menu it opens.
#[test]
fn the_footer_actions_are_buttons_without_a_pressed_state() {
    use craft::ui::contract::{PopupKind, Role};

    let panel = Panel::new(app_with_a_selected_rectangle(), show);
    for name in ["Add New Stroke", "Add New Fill", "Add New Effect", "Delete Selected Item", "Duplicate Selected Item", "Clear Appearance"] {
        assert!(panel.shows_role(name, Role::BUTTON), "{name} is a button");
        assert_eq!(panel.toggled(name), None, "{name} announces no pressed state");
    }
    assert_eq!(panel.popup_kind("Add New Effect"), Some(PopupKind::Menu));
    assert_eq!(panel.popup_kind("Clear Appearance"), None);
}

/// Duplicating rows picks the copies, each right above its original, as the Layers panel does:
/// the active row's copy becomes active, the anchor's copy the anchor.
#[test]
fn a_duplicate_highlights_the_copies_above_the_originals() {
    let mut app = app_with_a_selected_rectangle();
    for _ in 0..3 {
        app.run("effect.apply", json!({"effect": "distort.roughen"})).unwrap();
    }
    // Effects 0 and 2 picked, 2 active: the list reads copy, 0, 1, copy, 2 (top down), so the
    // copies are rows 0 and 3.
    app.run("appearance.setActiveItem", json!({ "index": null })).unwrap();
    app.ui.appearance_panel.owner = subject(&app);
    app.ui.appearance_panel.selection = Selection::new(vec![RowKey::Effect(2), RowKey::Effect(0)], Some(RowKey::Effect(2)), Some(RowKey::Effect(0)));
    let mut panel = Panel::new(app, show);
    panel.click("Duplicate Selected Item");
    assert_eq!(picked(&panel), (vec![RowKey::Effect(3), RowKey::Effect(0)], Some(RowKey::Effect(3)), Some(RowKey::Effect(0))));
    // [Fill, Stroke] both picked, the stroke active: paint order fill, copy, stroke, copy, so the
    // copies are 1 and 3 and the stroke's copy is active.
    {
        let mut app = panel.app();
        app.run("appearance.setActiveItem", json!({ "index": 1 })).unwrap();
        app.ui.appearance_panel.selection = Selection::new(vec![RowKey::Item(1), RowKey::Item(0)], Some(RowKey::Item(1)), Some(RowKey::Item(1)));
    }
    panel.click("Duplicate Selected Item");
    assert_eq!(picked(&panel), (vec![RowKey::Item(3), RowKey::Item(1)], Some(RowKey::Item(3)), Some(RowKey::Item(3))));
    assert_eq!(panel.app().session.appearance_item(), Some(3));
    // A row outside the picked ones (dropped on Duplicate): only its copy is picked and active.
    let mut app = panel.app();
    app.run("appearance.setActiveItem", json!({ "index": null })).unwrap();
    app.ui.appearance_panel.selection = Selection::single(RowKey::Effect(0));
    let n = node(&app);
    let sel = current_sel(&app, Some(&*n));
    app.run("effect.duplicate", json!({"item": null, "indices": [4]})).unwrap();
    highlight_copies(&mut app, &n, sel, Rows::Effects(None), &[4]);
    drop(app);
    assert_eq!(picked(&panel), (vec![RowKey::Effect(4)], Some(RowKey::Effect(4)), Some(RowKey::Effect(4))));
}

/// Removing other fills/strokes keeps a fill/stroke's Opacity row selected, renumbered with its
/// item (so the Transparency panel keeps editing it); removing that item clears the selection.
#[test]
fn removing_items_keeps_a_surviving_item_opacity_row_selected() {
    let mut app = app_with_a_selected_rectangle();
    app.run("appearance.duplicateItem", json!({ "indices": [0] })).unwrap();
    let remove = |app: &mut VectorcraftApp, k: usize| {
        let n = node(app);
        let sel = current_sel(app, Some(&*n));
        app.run("appearance.removeItem", json!({ "indices": [k] })).unwrap();
        highlight_after_removal(app, &n, sel, Rows::Items, &[k]);
    };
    select_row(&mut app, Sel::ItemOpacity(2));
    remove(&mut app, 0);
    assert_eq!(current_sel(&app, Some(&*node(&app))), Sel::ItemOpacity(1));
    assert_eq!(app.session.appearance_item(), Some(1));
    remove(&mut app, 1);
    assert_eq!(current_sel(&app, Some(&*node(&app))), Sel::None);
    assert_eq!(app.session.appearance_item(), None);
}

/// #5742: Delete in the list on a selected Opacity row sets it back to Default (100%, Normal): the
/// object's own, or a fill's, leaving the other untouched, in one undo step.
#[test]
fn deleting_an_opacity_row_sets_it_back_to_default() {
    let mut app = app_with_a_selected_rectangle();
    app.run("transparency.set", json!({"item": null, "opacity": 50, "blend": "Multiply"})).unwrap();
    app.run("transparency.set", json!({"item": 0, "opacity": 40, "blend": "Screen"})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Item(0));
    let mut panel = Panel::new(app, show);
    // A click on the fill's row gives the list the keyboard.
    panel.click("Fill");
    let pick = |panel: &mut Panel, sel: Sel| {
        select_row(&mut panel.app(), sel);
        panel.frame();
    };
    // The fill's Opacity row: only the fill goes back to Default, and the row stays selected.
    pick(&mut panel, Sel::ItemOpacity(0));
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    {
        let app = panel.app();
        let n = node(&app);
        assert_eq!((n.appearance.items[0].opacity(), n.appearance.items[0].blend()), (1.0, BlendMode::Normal));
        assert_eq!((n.opacity, n.blend), (0.5, BlendMode::Multiply));
        assert_eq!(current_sel(&app, Some(&*n)), Sel::ItemOpacity(0));
    }
    // The object's Opacity row.
    pick(&mut panel, Sel::Opacity);
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    let mut app = panel.app();
    let n = node(&app);
    assert_eq!(opacity_text(n.opacity, n.blend), "Default");
    // One step, so Undo brings the object's opacity back.
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(node(&app).opacity, 0.5);
}

/// An edit in an effect row's inline editor sends what it changed through `effect.setParams`, as
/// one undo step: Drop Shadow's Color or Darkness, and the choices the effect dialogs list
/// (Roughen's Points, Offset Path's Joins), found by the dialogs' labels. The editor lists earlier
/// parameters in their current form.
#[test]
fn the_effect_editor_sets_what_its_dialog_rows_change() {
    for (effect, field, pick, key, value) in [
        ("stylize.dropShadow", None, "Darkness", "shade", "darkness"),
        ("distort.roughen", Some("Points"), "Corner", "points", "corner"),
        ("path.offsetPath", Some("Joins"), "Round", "joins", "round"),
        // Rows of dialogs that hold a field the effect does not store: Warp's Style, Rasterize's Resolution preset.
        ("warp.flag", None, "Vertical", "orientation", "vertical"),
        ("rasterize", Some("Color Model"), "Grayscale", "colorModel", "grayscale"),
    ] {
        let mut app = app_with_a_selected_rectangle();
        app.run("effect.apply", json!({ "effect": effect })).unwrap();
        app.ui.appearance_panel.open.insert(RowKey::Effect(0));
        let mut panel = Panel::new(app, show);
        let undo = panel.app().session.active().unwrap().history.undo.len();
        if let Some(field) = field {
            panel.click(field);
        }
        panel.click(pick);
        let app = panel.app();
        assert_eq!(node(&app).appearance.effects[0].params[key], json!(value), "{effect}");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "{effect}: one undo step");
    }
    // A Scribble saved with one `variation` lists it as its Path Overlap and Spacing variations.
    let e = Effect { id: "stylize.scribble".into(), params: json!({"variation": 2, "angle": 270}), visible: true };
    let p = editor_params(&e);
    assert!(!p.contains_key("variation"), "{p:?}");
    assert_eq!((&p["overlapVariation"], &p["spacingVariation"], &p["curvinessVariation"]), (&json!(2), &json!(2), &json!(0.0)));
    assert_eq!(p["angle"].as_f64(), Some(-90.0));
    // Another effect lists its values over its defaults, as before.
    let e = Effect { id: "distort.twist".into(), params: json!({"angle": 270}), visible: true };
    assert_eq!(editor_params(&e).get("angle"), Some(&json!(270)));
}

/// A plug-in's choice is a dropdown of the plug-in's own values, also when the parameter is
/// called `mode` and its value names a blend mode.
#[test]
fn a_plug_in_choice_lists_the_plug_ins_values() {
    use vectorcraft_plugins::wat as tpl;
    let params = r#"{"mode":{"type":"choice","options":["normal","screen","dots"],"default":"screen"}}"#;
    let src = tpl::module(&tpl::manifest("test.ui.inlinechoice", "effect", params), tpl::ECHO, "", 1);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap())})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("effect.apply", json!({"effect": "plugin.test.ui.inlinechoice"})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    let mode = |panel: &Panel| node(&panel.app()).appearance.effects[0].params["mode"].clone();
    panel.click("Mode");
    panel.click("dots");
    assert_eq!(mode(&panel), json!("dots"));
    panel.click("Mode");
    panel.click("screen");
    assert_eq!(mode(&panel), json!("screen"));
    // Once the plug-in is removed, its value shows as it is, not as a blend mode.
    panel.app().run("plugin.remove", json!({"id": "test.ui.inlinechoice"})).unwrap();
    panel.frame();
    assert_eq!(panel.value("Mode").as_deref(), Some("screen"));
}

/// A plug-in effect's editor labels its parameters, shows their values in their units and leaves
/// out those whose `visibleWhen` isn't met, as the effect's dialog does, and reads a typed number
/// list the same way.
#[test]
fn a_plug_in_effect_s_editor_follows_its_manifest() {
    use vectorcraft_plugins::wat as tpl;
    let params = r#"{"outline":{"type":"bool","default":true,"label":"Outline"},
            "spacing":{"type":"number","min":0.1,"max":10,"default":1.5,"label":"Spacing","unit":"mm","help":"Distance between the lines."},
            "angles":{"type":"numberList","min":0,"max":360,"default":[45,135],"minItems":1,"maxItems":4,"unit":"°"},
            "width":{"type":"number","min":0,"max":10,"default":0.5,"label":"Width","unit":"pt","visibleWhen":{"outline":[true]}}}"#;
    let src = tpl::module(&tpl::manifest("test.ui.inlinekeys", "effect", params), tpl::ECHO, "", 1);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap())})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("effect.apply", json!({"effect": "plugin.test.ui.inlinekeys"})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    for shown in ["Outline", "Spacing", "Angles", "Width"] {
        assert!(panel.shows(shown), "no {shown:?}");
    }
    assert!(!panel.shows("spacing") && !panel.shows("width"), "the labels replace the names");
    let spacing = panel.value_role("Spacing", craft::ui::contract::Role::SPIN_BUTTON);
    assert!(spacing.as_deref().is_some_and(|v| v.contains(&crate::tests::regional_text("1.5")) && v.contains("mm")), "{spacing:?}");
    assert!(panel.value("Angles").is_some_and(|v| v.contains("45, 135")), "{:?}", panel.value("Angles"));
    // Without the outline, its width isn't shown.
    panel.app().run("effect.setParams", json!({"item": null, "index": 0, "params": {"outline": false}})).unwrap();
    panel.frame();
    assert!(!panel.shows("Width") && panel.shows("Spacing"));
    // A list typed in the field: separated by a semicolon and a space, and clamped.
    panel.type_into("Angles", "10; 400 20");
    assert_eq!(node(&panel.app()).appearance.effects[0].params["angles"], json!([10.0, 360.0, 20.0]));
    panel.app().run("plugin.remove", json!({"id": "test.ui.inlinekeys"})).unwrap();
}

/// A plug-in effect's editor is named by the plug-in's name in the UI language, as its row is.
#[test]
fn a_plug_in_effect_s_editor_is_named_in_the_ui_language() {
    use vectorcraft_plugins::wat as tpl;
    let id = "test.ui.inlinename";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Hatch","version":"1","kind":"effect","params":{{"width":{{"type":"number","min":0,"max":10,"default":1,"label":"Width"}}}},
            "translations":{{"de":{{"name":"Schraffur"}}}}}}"#
    );
    let src = tpl::module(&manifest, tpl::ECHO, "", 1);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap())})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("effect.apply", json!({"effect": format!("plugin.{id}")})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    let group = craft::ui::contract::Role::GROUP;
    let en = panel.shows_role("Hatch", group);
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
    panel.frame();
    let de = (panel.shows_role("Schraffur", group), panel.shows_role("Hatch", group));
    crate::i18n::set_current(crate::i18n::Lang::EN);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
    assert!(en, "the editor in English");
    assert_eq!(de, (true, false), "the editor in German");
}

/// Glass with a loaded texture lists Loaded Texture in its Texture menu, as its dialog does.
#[test]
fn the_effect_editor_lists_a_loaded_glass_texture() {
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(4, 4, image::Rgba([90, 120, 150, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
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
    let stored = vectorcraft_engine::cmd::fileio::texture_image(&png).unwrap();
    let mut app = app_with_a_selected_rectangle();
    app.run("effect.apply", json!({"effect": "distort.glass"})).unwrap();
    app.run("effect.setParams", json!({"item": null, "index": 0, "params": {"texture": "loaded", "textureImage": stored}})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    assert_eq!(panel.value("Texture").as_deref(), Some("Loaded Texture"));
    panel.click("Texture");
    panel.click("Frosted");
    assert_eq!(node(&panel.app()).appearance.effects[0].params["texture"], json!("frosted"));
}

/// The command each reorder of the stack's rows runs, by where the rows land (`to`, a place
/// between the rows left once the moved ones are taken out, or the row they are dropped into):
/// fills/strokes alone and as blocks, across the Contents row, the Contents row itself, effects
/// within and across lists, and Alt copies. Places that change nothing or take no such rows run
/// nothing, and the list refuses them.
#[test]
fn drops_pick_the_command() {
    use super::RowKey::{Contents, ItemEffect, ItemOpacity, Object, Opacity};
    use vectorcraft_doc::FillLayer;
    let fx = |id: &str| Effect { id: id.into(), params: Value::Null, visible: true };
    let mv = |keys: &[RowKey], to: usize, copy: bool, parent: Option<RowKey>| ReorderMove::new(keys[0], keys.to_vec(), to, copy).in_group(parent);
    let fills = |count: usize, contents: usize| {
        let mut n = Node::group(NodeId(1), vec![]);
        n.appearance.items = (0..count).map(|_| AppearanceItem::Fill(FillLayer::new(Paint::None))).collect();
        n.appearance.set_contents_at(contents);
        n
    };
    let (item, effect) = (RowKey::Item, RowKey::Effect);
    let moves = |p: Value| Some(("appearance.moveItem", p));
    let copies = |p: Value| Some(("appearance.duplicateItem", p));
    let effects = |p: Value| Some(("effect.move", p));

    // A path [F0, S1 (twist, roughen), F2] with a Drop Shadow, the stroke open.
    let mut path = Node::path(NodeId(1), craft_geom::PathData::default(), Appearance::default_art());
    path.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::None)));
    path.appearance.items[1].effects_mut().extend([fx("distort.twist"), fx("distort.roughen")]);
    path.appearance.effects.push(fx("stylize.dropShadow"));
    let order = [Object, item(2), item(1), ItemOpacity(1), ItemEffect(1, 0), ItemEffect(1, 1), item(0), effect(0), Opacity];
    for (moved, want) in [
        (mv(&[item(0)], 1, false, None), moves(json!({"from": 0, "to": 2}))),
        (mv(&[item(0)], 1, true, None), copies(json!({"index": 0, "to": 3}))),
        (mv(&[item(2)], 8, true, None), copies(json!({"index": 2, "to": 0}))),
        (mv(&[item(1)], 3, false, None), None),
        (mv(&[item(1)], 3, false, Some(ItemEffect(1, 0))), None),
        (mv(&[ItemEffect(1, 0)], 5, false, None), effects(json!({"from": 0, "fromItem": 1, "to": 1, "toItem": 1, "copy": false}))),
        (mv(&[ItemEffect(1, 1)], 4, false, Some(item(1))), effects(json!({"from": 1, "fromItem": 1, "to": 0, "toItem": 1, "copy": false}))),
        (mv(&[ItemEffect(1, 0)], 3, false, Some(item(1))), effects(json!({"from": 0, "fromItem": 1, "to": 1, "toItem": 1, "copy": false}))),
        (mv(&[ItemEffect(1, 0)], 4, false, None), None),
        (mv(&[ItemEffect(1, 1)], 5, true, Some(item(0))), effects(json!({"from": 1, "fromItem": 1, "to": 0, "toItem": 0, "copy": true}))),
        (mv(&[ItemEffect(1, 1)], 7, false, None), effects(json!({"from": 1, "fromItem": 1, "to": 1, "toItem": null, "copy": false}))),
        (mv(&[effect(0)], 4, false, None), effects(json!({"from": 0, "fromItem": null, "to": 0, "toItem": 1, "copy": false}))),
        (mv(&[effect(0)], 2, false, None), None),
    ] {
        assert_eq!(reorder_command(&path, &order, &moved), want, "{moved:?}");
    }
    let drag = |keys: &[RowKey]| ListDrag::new(egui::Id::NULL, keys.to_vec(), keys[0]);
    assert!(accepts(&path, &order, None, &drag(&[effect(0)]), Some(&item(0)), 2, false), "into a fill's row");
    assert!(!accepts(&path, &order, None, &drag(&[effect(0)]), Some(&Object), 1, false), "where it is");

    // A group listed top-down S3, FA*, Contents, S1*, F0 (paint order F0 S1 FA S3, Contents above
    // two), FA and S1 dragged together.
    let group = fills(4, 2);
    let order = [Object, item(3), item(2), Contents, item(1), item(0), Opacity];
    let (from_above, from_below) = ([item(2), item(1)], [item(1), item(2)]);
    let block = |to: usize, contents: usize| json!({"indices": [1, 2], "to": to, "contents": contents});
    for (moved, want) in [
        (mv(&from_above, 1, false, Some(item(3))), moves(block(2, 1))),
        (mv(&from_above, 3, false, None), moves(block(1, 3))),
        (mv(&from_below, 2, false, None), moves(block(1, 1))),
        (mv(&from_above, 1, false, None), moves(block(2, 1))),
        (mv(&from_above, 4, false, None), moves(block(0, 3))),
        (mv(&from_above, 4, false, Some(item(0))), moves(block(0, 3))),
        (mv(&from_above, 2, false, Some(item(2))), None),
        (mv(&from_above, 1, true, None), copies(block(4, 2))),
        (mv(&from_above, 4, true, Some(item(0))), copies(block(0, 4))),
        (mv(&from_above, 3, true, None), copies(block(2, 4))),
    ] {
        assert_eq!(reorder_command(&group, &order, &moved), want, "{moved:?}");
    }

    // Effects a, b, c of a path, a and c dragged together.
    let mut abc = Node::path(NodeId(2), craft_geom::PathData::default(), Appearance::default_art());
    abc.appearance.effects.extend([fx("a"), fx("b"), fx("c")]);
    let order = [Object, item(1), item(0), effect(0), effect(1), effect(2), Opacity];
    let ac = [effect(0), effect(2)];
    for (moved, want) in [
        (mv(&ac, 4, false, None), effects(json!({"from": [0, 2], "fromItem": null, "to": 1, "toItem": null, "copy": false}))),
        (mv(&ac, 1, true, Some(item(1))), effects(json!({"from": [0, 2], "fromItem": null, "to": 0, "toItem": 1, "copy": true}))),
        (mv(&ac, 2, false, Some(effect(0))), None),
        (mv(&ac, 2, false, Some(effect(2))), None),
    ] {
        assert_eq!(reorder_command(&abc, &order, &moved), want, "{moved:?}");
    }

    // A group [F0 | F1 F2]: the Contents row sits above item 0.
    let group = fills(3, 1);
    let order = [Object, item(2), item(1), Contents, item(0), Opacity];
    for (moved, want) in [
        // Below the Contents row from above it, above it from below.
        (mv(&[item(2)], 3, false, None), moves(json!({"from": 2, "to": 1, "contents": 2}))),
        (mv(&[item(0)], 3, false, None), moves(json!({"from": 0, "to": 0, "contents": 0}))),
        // Above everything; below everything.
        (mv(&[item(0)], 1, false, None), moves(json!({"from": 0, "to": 2, "contents": 0}))),
        (mv(&[item(2)], 4, false, None), moves(json!({"from": 2, "to": 0, "contents": 2}))),
        // The row itself: into a row above it lands above that row, into one below it below; where
        // it is, nowhere new.
        (mv(&[Contents], 1, false, Some(item(2))), moves(json!({"from": "contents", "to": 3}))),
        (mv(&[Contents], 4, false, Some(item(0))), moves(json!({"from": "contents", "to": 0}))),
        (mv(&[Contents], 3, false, None), None),
        (mv(&[Contents], 2, false, Some(item(1))), moves(json!({"from": "contents", "to": 2}))),
    ] {
        assert_eq!(reorder_command(&group, &order, &moved), want, "{moved:?}");
    }
    assert!(!accepts(&group, &order, None, &drag(&[Contents]), Some(&Contents), 3, false), "where it is");
}

#[test]
fn groups_show_a_contents_row_and_type_a_characters_row_in_their_slot() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 30, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.run("appearance.addFill", json!({})).unwrap();
    app.run("appearance.addStroke", json!({})).unwrap();
    let mut panel = Panel::new(app, show);
    let top = |panel: &Panel, name: &str| panel.rect(name).top();
    assert!(top(&panel, "Stroke:") < top(&panel, "Fill:") && top(&panel, "Fill:") < top(&panel, "Contents"));
    panel.app().run("appearance.moveItem", json!({"from": "contents", "to": 1})).unwrap();
    panel.frame();
    assert!(top(&panel, "Stroke:") < top(&panel, "Contents") && top(&panel, "Contents") < top(&panel, "Fill:"));
    {
        let mut app = panel.app();
        let t = app.run("text.create", json!({"x": 0, "y": 60, "text": "Hi"})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [t]})).unwrap();
    }
    panel.frame();
    assert!(panel.shows("Characters") && !panel.shows("Contents") && !panel.shows("Fill:"));
    panel.app().run("appearance.addFill", json!({})).unwrap();
    panel.frame();
    assert!(top(&panel, "Fill:") < top(&panel, "Characters"));
}

#[test]
fn the_characters_fill_chip_applies_a_swatch_to_the_text_or_active_range_and_undo_restores_it() {
    use craft::ui::contract::Role;

    fn runs(node: &Node) -> Vec<(&str, String, String, f64)> {
        let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected text") };
        text.runs
            .iter()
            .map(|run| {
                (run.text.as_str(), run.style.fill.color().unwrap().to_hex(), run.style.stroke.color().unwrap().to_hex(), run.style.stroke_width)
            })
            .collect()
    }

    for active_range in [false, true] {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
        let id = app.run("text.create", json!({"x": 0, "y": 60, "text": "AAA BBB"})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 7, "fill": "#6224ad", "stroke": "#20a46d", "strokeWidth": 2})).unwrap();
        app.run("appearance.addFill", json!({})).unwrap();
        let object_fill = node(&app).appearance.items.iter().rposition(AppearanceItem::is_fill).expect("the new object fill");
        app.run("appearance.setItem", json!({"id": id, "index": object_fill, "color": "#ec8010"})).unwrap();
        app.run("swatch.new", json!({"name": "Character blue", "color": "#2979ff"})).unwrap();
        if active_range {
            app.select_tool("type");
            app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
            app.session.set_tool_option("select", &json!({"start": 4, "end": 7}));
            assert_eq!(super::super::character::text_editing(&app), Some((NodeId(id.as_u64().unwrap()), 4, 7)));
        }

        let before = node(&app);
        assert_eq!(runs(&before), [("AAA BBB", "#6224ad".into(), "#20a46d".into(), 2.0)]);
        assert_eq!(before.appearance.items[object_fill].paint().color().unwrap().to_hex(), "#ec8010");
        let steps = undo_steps(&app);
        let mut panel = Panel::new(app, show);
        assert!(panel.shows_role("Characters", Role::LINK));
        assert!(panel.shows_role("Characters fill swatch", Role::COLOR_WELL));
        assert!(panel.shows_role("Fill swatch", Role::COLOR_WELL));
        assert!(!panel.shows("Character blue"));
        if active_range {
            panel.click("Characters fill swatch");
        } else {
            panel.double_click("Characters fill swatch");
        }
        panel.click("Character blue");

        let mut app = panel.app();
        let after = node(&app);
        assert_eq!(after.appearance, before.appearance, "the object fill is unchanged");
        let expected = if active_range {
            vec![("AAA ", "#6224ad".into(), "#20a46d".into(), 2.0), ("BBB", "#2979ff".into(), "#20a46d".into(), 2.0)]
        } else {
            vec![("AAA BBB", "#2979ff".into(), "#20a46d".into(), 2.0)]
        };
        assert_eq!(runs(&after), expected);
        assert_eq!(undo_steps(&app), steps + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(node(&app), before);
    }
}

/// Add New Fill (button, menu or shortcut) with rows picked: the copy of the active row lands
/// right above it and is then the only picked row.
#[test]
fn add_new_fill_selects_the_new_fill_alone() {
    let mut app = app_with_a_selected_rectangle();
    app.run("appearance.addFill", json!({})).unwrap(); // [Fill, Stroke, Fill]
    // Rows 1 (the stroke) and 0 picked together, row 0 (picked last) active.
    app.run("appearance.setActiveItem", json!({ "index": 0 })).unwrap();
    app.ui.appearance_panel.owner = subject(&app);
    app.ui.appearance_panel.selection = Selection::new(vec![RowKey::Item(1), RowKey::Item(0)], Some(RowKey::Item(0)), Some(RowKey::Item(1)));
    let n = node(&app);
    assert_eq!(selected_items(&app, &n, current_sel(&app, Some(&*n))), [0, 1]);
    app.run("appearance.addFill", json!({})).unwrap();
    let n = node(&app);
    assert_eq!(n.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "fill", "stroke", "fill"]);
    let sel = current_sel(&app, Some(&*n));
    assert_eq!(sel, Sel::Item(1));
    assert_eq!(selected_items(&app, &n, sel), [1]);
}

#[test]
fn images_show_a_contents_row_with_new_fills_and_strokes_below_it() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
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
    app.run("file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Contents") && !panel.shows("Fill:") && !panel.shows("Stroke:"));
    panel.app().run("appearance.addStroke", json!({})).unwrap();
    panel.frame();
    assert!(panel.rect("Contents").top() < panel.rect("Stroke:").top());
}

#[test]
fn with_nothing_selected_it_lists_what_new_art_gets() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("appearance.addFill", json!({})).unwrap();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Fancy"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("No Selection") && panel.shows("Opacity: Default"));
    // A style clicked with nothing selected: the rows show what the next object gets.
    panel.app().run("graphicStyle.apply", json!({"name": "Fancy"})).unwrap();
    panel.app().run("stroke.set", json!({"dash": [3, 3]})).unwrap();
    panel.frame();
    // The added fill is on top: fill, stroke, fill.
    let new_art = panel.app().session.new_art();
    let rows = StackRows::new(None, &new_art, None, &HashSet::new()).keys();
    let items: Vec<&str> = rows
        .iter()
        .filter_map(|key| match key {
            RowKey::NewArtItem(i) => new_art.items.get(*i).map(AppearanceItem::kind_name),
            _ => None,
        })
        .collect();
    assert_eq!(items, ["fill", "stroke", "fill"]);
    assert!(panel.shows("Fill:") && panel.shows("Stroke:"));
    for want in ["No Selection: Fancy".to_string(), effect_label("stylize.dropShadow"), "Opacity: 50%".into(), "Dashed".into()] {
        assert!(panel.shows(&want), "no {want:?}");
    }
    // The style name follows the UI language's colon (#7991).
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    crate::i18n::set_current(fr);
    panel.frame();
    let want = format!("{}\u{a0}: Fancy", crate::i18n::tr(fr, "No Selection"));
    let shown = panel.shows(&want);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert!(shown, "no {want:?}");
}

/// In a CMYK document the object's thumbnail and its Fill and Stroke swatches show out-of-gamut RGB and Lab paints as
/// their nearest CMYK reproduction, a gradient's stops included; the object keeps the paints it has. An RGB document's
/// panel shows them as they are.
#[test]
fn a_cmyk_documents_object_rows_show_printable_colors() {
    let blue = Color::rgb8(0, 0, 255);
    let lab = vectorcraft_color::cms::lab::srgb_to_lab([0.0, 1.0, 0.0]);
    let green = Color::lab(lab.l, lab.a, lab.b);
    let mut app = app_with_a_selected_rectangle();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff", "keepModel": true})).unwrap();
    app.run("paint.setStroke", json!({"color": crate::panels::color_json(&green), "keepModel": true})).unwrap();
    let paints = |app: &VectorcraftApp| node(app).appearance.items.iter().map(|it| it.paint().clone()).collect::<Vec<_>>();
    let stored = paints(&app);
    assert_eq!(stored.iter().filter_map(Paint::color).collect::<Vec<_>>(), [blue, green]);
    let mut panel = Panel::new(app, show);
    // The fill shows in the thumbnail and its swatch, the stroke in its swatch alone.
    let printable = assert_shown_printable(&mut panel, blue, 2);
    assert_shown_printable(&mut panel, green, 1);
    assert_eq!(panel.value("Fill swatch"), Some(crate::panels::srgba(&printable).to_hex()), "the swatch reads the color it shows");
    assert_eq!(paints(&panel.app()), stored, "the object keeps its paints");

    let stops = json!([{"offset": 0.0, "color": "#ffffff"}, {"offset": 1.0, "color": "#0000ff"}]);
    panel.app().run("paint.setFill", json!({"gradient": {"stops": stops}, "keepModel": true})).unwrap();
    let stored = paints(&panel.app());
    let Paint::Gradient(gradient) = &stored[0] else { panic!("a gradient fill") };
    assert_eq!(gradient.gradient.stops[1].color, blue);
    assert_shown_printable(&mut panel, blue, 2);
    assert_eq!(paints(&panel.app()), stored, "the object keeps its gradient");

    panel.app().run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    panel.app().run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    panel.app().run("paint.setStroke", json!({"color": "#00ff00"})).unwrap();
    assert_eq!(previews_of(&mut panel, blue), 2, "an RGB document shows the fill itself");
    assert_eq!(previews_of(&mut panel, Color::rgb8(0, 255, 0)), 1, "an RGB document shows the stroke itself");
}

/// The swatch list a Fill swatch opens in a CMYK document shows out-of-gamut swatches, a gradient's stops included, as
/// printable colors, and repaints when the CMYK profile changes while it is open. Picking one applies the swatch's own
/// color.
#[test]
fn a_cmyk_documents_swatch_list_shows_printable_colors() {
    if !crate::testing::in_own_process("panels::appearance::tests::a_cmyk_documents_swatch_list_shows_printable_colors") {
        return;
    }
    let (blue, green) = (Color::rgb8(0, 0, 255), Color::rgb8(0, 255, 0));
    let mut app = app_with_a_selected_rectangle();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("swatch.new", json!({"name": "Vivid Blue", "color": "#0000ff", "keepModel": true})).unwrap();
    let stops = json!([{"offset": 0.0, "color": "#ffffff"}, {"offset": 1.0, "color": "#00ff00"}]);
    app.run("swatch.new", json!({"name": "Vivid Ramp", "gradient": {"stops": stops}, "keepModel": true})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Fill swatch");
    panel.frame();
    assert!(panel.shows("Vivid Blue") && panel.shows("Vivid Ramp"), "the list is open");
    let shown = [blue, green].map(|c| assert_shown_printable(&mut panel, c, 1).to_hex());
    panel.app().run("edit.colorSettings", json!({"cmyk": vectorcraft_color::cms::FOGRA52_CMYK})).unwrap();
    panel.frame();
    let again = [blue, green].map(|c| assert_shown_printable(&mut panel, c, 1).to_hex());
    assert_ne!(again, shown, "the other profile prints the colors differently");
    panel.click("Vivid Blue");
    assert_eq!(node(&panel.app()).appearance.fill_paint().color(), Some(blue), "the pick applies the stored color");
}

/// With nothing selected, the rows of a CMYK document show what new art gets as printable colors too.
#[test]
fn a_cmyk_documents_new_art_rows_show_printable_colors() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff", "keepModel": true})).unwrap();
    app.run("paint.setStroke", json!({"color": "#00ff00", "keepModel": true})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("No Selection"));
    let (blue, green) = (Color::rgb8(0, 0, 255), Color::rgb8(0, 255, 0));
    assert_shown_printable(&mut panel, blue, 2);
    assert_shown_printable(&mut panel, green, 1);
    let app = panel.app();
    let stored = (app.session.paint.fill.color(), app.session.paint.stroke.color());
    assert_eq!(stored, (Some(blue), Some(green)), "new art keeps its paints");
}

/// The Characters row of type in a CMYK document shows the characters' fill and stroke as printable colors.
#[test]
fn a_cmyk_documents_characters_row_shows_printable_colors() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    let id = app.run("text.create", json!({"x": 0, "y": 60, "text": "AAA"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff", "keepModel": true})).unwrap();
    app.run("paint.setStroke", json!({"color": "#00ff00", "keepModel": true})).unwrap();
    let (blue, green) = (Color::rgb8(0, 0, 255), Color::rgb8(0, 255, 0));
    let characters = |app: &VectorcraftApp| [false, true].map(|stroke| node(app).proxy_paint_only(stroke, None).and_then(Paint::color));
    assert_eq!(characters(&app), [Some(blue), Some(green)]);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Characters"));
    assert_shown_printable(&mut panel, blue, 1);
    assert_shown_printable(&mut panel, green, 1);
    assert_eq!(characters(&panel.app()), [Some(blue), Some(green)], "the characters keep their paints");
}

/// #4174: two circles with different fills and the same stroke, effect and opacity list the
/// object row with their kind, the "Mixed Appearances" note and what they share: the stroke, the
/// Feather and the opacity, not the fills. A path with type names them "Mixed Objects".
#[test]
fn a_mixed_selection_lists_what_its_objects_share() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let mut ids = vec![];
    for (x, color) in [(0, "#ffff00"), (150, "#ff0000")] {
        let id = app.run("shape.ellipse", json!({"x": x, "y": 50, "width": 100, "height": 100})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
        app.run("appearance.setItem", json!({"ids": [id], "index": 1, "color": "#0000ff", "weight": 11})).unwrap();
        app.run("effect.apply", json!({"ids": [id], "effect": "stylize.feather", "item": null})).unwrap();
        ids.push(id);
    }
    app.run("select.set", json!({"ids": ids})).unwrap();
    let kind = app.session.active().unwrap().doc.node(NodeId(ids[0].as_u64().unwrap())).unwrap().kind_label();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows(kind), "the object row names their kind");
    assert!(panel.shows("Mixed Appearances"));
    assert!(panel.shows("Stroke:") && !panel.shows("Fill:"), "the stroke, not the fills");
    assert!(panel.shows(&effect_row_label("stylize.feather")), "the shared effect");
    assert!(panel.shows("Opacity:"));
    // The object row shows no fill chip: the fills differ, as the Properties panel's "?" chip says.
    let fills_differ = |panel: &Panel| {
        let mut app = panel.app();
        let s = summary(&mut app).unwrap();
        s.mixed(&app).is_some_and(|m| m.fills_differ)
    };
    assert!(fills_differ(&panel));
    // Alike objects list their whole stack, without the note.
    panel.app().run("paint.setFill", json!({"ids": ids, "color": "#ffff00"})).unwrap();
    panel.frame();
    assert!(!panel.shows("Mixed Appearances") && panel.shows("Fill:"));
    assert!(!fills_differ(&panel));
    // A path and type.
    {
        let mut app = panel.app();
        let t = app.run("text.create", json!({"x": 0, "y": 180, "text": "Hi"})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [ids[0].clone(), t]})).unwrap();
    }
    panel.frame();
    assert!(panel.shows("Mixed Objects"));
}

#[test]
fn a_mixed_selection_reorders_its_identical_object_effect_lists() {
    let mut app = app_with_a_selected_rectangle();
    let a = node(&app).id;
    let b = app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [b], "color": "#ff0000"})).unwrap();
    app.run("select.set", json!({"ids": [a.0, b]})).unwrap();
    for effect in ["distort.twist", "distort.roughen"] {
        app.run("effect.apply", json!({"effect": effect, "item": null})).unwrap();
    }
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let order = |app: &VectorcraftApp| {
        [a, NodeId(b)]
            .map(|id| app.session.active().unwrap().doc.node(id).unwrap().appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>())
    };
    let before = order(&app);
    let undo = steps(&app);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Mixed Appearances"));
    let drag = |panel: &mut Panel| {
        let from = crate::panels::tests_appearance::row_spot(panel, &effect_row_label("distort.roughen"));
        let above = panel.rect(&effect_row_label("distort.twist"));
        panel.drag_between(from, egui::pos2(from.x, above.top() + 1.0), egui::Modifiers::NONE);
    };
    drag(&mut panel);
    {
        let mut app = panel.app();
        assert_eq!(order(&app), [vec!["distort.roughen", "distort.twist"], vec!["distort.roughen", "distort.twist"]]);
        assert_eq!(steps(&app), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(order(&app), before);
        app.run("effect.apply", json!({"ids": [b], "effect": "stylize.feather", "item": null})).unwrap();
    }
    let before = order(&panel.app());
    drag(&mut panel);
    assert_eq!(order(&panel.app()), before, "a common prefix does not make both lists reorderable");
}

#[test]
fn a_mixed_selection_reorders_shared_stroke_effects_at_different_item_indices() {
    let mut app = app_with_a_selected_rectangle();
    let a = node(&app).id;
    let b = app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("appearance.addFill", json!({})).unwrap();
    app.run("appearance.moveItem", json!({"from": 2, "to": 0})).unwrap();
    app.run("appearance.setItem", json!({"index": 0, "color": "#ff0000"})).unwrap();
    for (id, item) in [(a.0, 1), (b, 2)] {
        for effect in ["distort.twist", "distort.roughen"] {
            app.run("effect.apply", json!({"ids": [id], "item": item, "effect": effect})).unwrap();
        }
    }
    app.run("select.set", json!({"ids": [b, a.0]})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Item(2));

    let mut panel = Panel::new(app, show);
    let from = crate::panels::tests_appearance::row_spot(&mut panel, &effect_row_label("distort.roughen"));
    let above = panel.rect(&effect_row_label("distort.twist"));
    panel.drag_between(from, egui::pos2(from.x, above.top() + 1.0), egui::Modifiers::NONE);
    let app = panel.app();
    let doc = &app.session.active().unwrap().doc;
    for (id, item) in [(a, 1), (NodeId(b), 2)] {
        let effects = doc.node(id).unwrap().appearance.effects_at(Some(item)).unwrap();
        assert_eq!(effects.iter().map(|effect| effect.id.as_str()).collect::<Vec<_>>(), ["distort.roughen", "distort.twist"]);
    }
    assert_eq!(app.ui.appearance_panel.selection.lead, Some(RowKey::ItemEffect(2, 0)));
}

/// The [`summary`] the canvas cache holds for the active document, checked field by field against
/// what [`object_label`] and [`mixed`] work out from scratch.
fn fresh_summary(app: &mut VectorcraftApp) -> Arc<Summary> {
    let s = summary(app).unwrap();
    assert!(app.canvas.appearance_summary.as_ref().is_some_and(|held| Arc::ptr_eq(held, &s)), "the cache holds it");
    assert_eq!(s.label, object_label(app), "the kind label");
    let parts = |m: &Mixed| (m.shared.clone(), m.transparency, m.fills_differ, m.edit_rows);
    assert_eq!(s.mixed(app).map(parts), mixed(app).as_ref().map(parts), "the mixed summary");
    s
}

/// The object row's kind and the Mixed Appearances summary are worked out once per document
/// revision and list of subjects: a repaint with nothing changed reuses them, and they follow an
/// edit, Undo and Redo, a selection that changes only in the middle, a target circle and another
/// document at the same revision.
#[test]
fn the_selection_summary_is_reused_until_the_document_or_its_subjects_change() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let art = |app: &mut VectorcraftApp| -> (Vec<NodeId>, NodeId) {
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let r = (0..3).map(|i| id(app.run("shape.rectangle", json!({"x": i * 30, "y": 0, "width": 20, "height": 20})).unwrap())).collect();
        (r, id(app.run("text.create", json!({"x": 0, "y": 100, "text": "Hi"})).unwrap()))
    };
    let (r, t) = art(&mut app);
    app.run("select.set", json!({"ids": r})).unwrap();
    let s = fresh_summary(&mut app);
    assert!(s.mixed(&app).is_none(), "alike rectangles");
    assert!(Arc::ptr_eq(&s, &fresh_summary(&mut app)), "a repaint with nothing changed reuses the summary");
    // An edit of the middle object, then Undo and Redo.
    app.run("transparency.set", json!({"ids": [r[1]], "opacity": 50})).unwrap();
    assert!(fresh_summary(&mut app).mixed(&app).is_some_and(|m| m.transparency), "the middle one's opacity differs");
    app.run("edit.undo", json!({})).unwrap();
    assert!(fresh_summary(&mut app).mixed(&app).is_none(), "undone");
    app.run("edit.redo", json!({})).unwrap();
    assert!(fresh_summary(&mut app).mixed(&app).is_some(), "redone");
    // The middle id changes at the same revision, length, first and last id.
    app.session.active_mut().unwrap().selection.objects[1] = t;
    assert_eq!(fresh_summary(&mut app).label, "Mixed Objects");
    // A target circle with the selected objects unchanged, and back.
    let layer = app.session.active().unwrap().doc.default_layer().unwrap();
    app.session.active_mut().unwrap().selection.target = Some(layer);
    assert_eq!(fresh_summary(&mut app).label, "Layer");
    app.session.active_mut().unwrap().selection.target = None;
    assert_eq!(fresh_summary(&mut app).label, "Mixed Objects");
    // Another document with the same ids selected at the same revision, where the first object's
    // opacity differs instead.
    let revision = app.session.active().unwrap().revision;
    assert!(fresh_summary(&mut app).mixed(&app).is_some_and(|m| !m.transparency));
    let (r2, t2) = art(&mut app);
    assert_eq!((&r2, t2), (&r, t), "the second document numbers its objects alike");
    app.run("transparency.set", json!({"ids": [r[0]], "opacity": 50})).unwrap();
    let st = app.session.active_mut().unwrap();
    st.selection.objects = vec![r[0], t, r[2]];
    st.selection.target = None;
    st.revision = revision;
    assert!(fresh_summary(&mut app).mixed(&app).is_some_and(|m| m.transparency), "the second document's own summary");
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert!(fresh_summary(&mut app).mixed(&app).is_some_and(|m| !m.transparency), "the first document's again");
}

/// A fill row held across File › Revert and released on Duplicate Selected Item leaves the restored object's
/// appearance as it is; the same drag started after the revert still duplicates the row.
#[test]
fn an_appearance_row_held_across_file_revert_is_not_dropped_on_the_footer() {
    use craft::ui::runtime::drag;

    let mut app = app_with_a_selected_rectangle();
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let id = app.session.active().unwrap().selection.objects[0];
    let folder = vectorcraft_testkit::TempDir::new("appearance-rows-revert");
    let path = folder.join("drawing.vectorcraft");
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    let items = |panel: &Panel| node(&panel.app()).appearance.items.len();

    let mut panel = Panel::new(app, show);
    let hold = |panel: &mut Panel| {
        let (from, to) = (panel.rect("Fill").center(), panel.rect("Duplicate Selected Item").center());
        panel.drag_hold_between(from, to);
    };
    hold(&mut panel);
    assert!(drag::mark(panel.ctx()).is_some(), "Duplicate Selected Item takes rows of the current contents");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.app().run("select.set", json!({ "ids": [id.0] })).unwrap();
    panel.frame();
    let before = items(&panel);
    assert!(drag::mark(panel.ctx()).is_none(), "the footer refuses rows of the contents File › Revert replaced");
    panel.release();
    assert_eq!(items(&panel), before, "the stale row duplicates nothing");

    hold(&mut panel);
    panel.release();
    assert_eq!(items(&panel), before + 1, "a drag started after the revert still duplicates the row");
}

/// A floating group at the narrowest panel width shows the "Stroke:" and "Fill:" links whole, as wide as a wide group
/// shows them: the stroke weight beside them is a small field inside the panel, and the stroke and fill swatches still
/// stand in one column, in points and in millimeters.
#[test]
fn the_narrowest_group_shows_the_stroke_and_fill_labels_whole() {
    use crate::panel_docking::APPEARANCE_MIN_WIDTH;
    use crate::tests::panel_harness::{Place, floated};
    let one = |shown: &crate::tests::panel_harness::Shown, name: &str, width: f32| {
        let rects = shown.rects(name);
        assert_eq!(rects.len(), 1, "one {name:?} at {width} pt: {rects:?}");
        rects[0]
    };
    let links = |width: f32, unit: &str| {
        let mut app = app_with_a_selected_rectangle();
        app.session.prefs.units_stroke = unit.into();
        let shown = floated(app, "appearance", "en", Place::Floating(width), &["Stroke:", "Fill:"]);
        let [stroke, fill] = ["Stroke:", "Fill:"].map(|name| one(&shown, name, width).width());
        let [stroke_well, fill_well] = ["Stroke swatch", "Fill swatch"].map(|name| one(&shown, name, width).left());
        assert!((stroke_well - fill_well).abs() < 0.5, "the swatches stand at {stroke_well} and {fill_well} pt at {width} pt");
        let weight = one(&shown, "Weight", width);
        assert!(shown.body.contains_rect(weight), "the weight field {weight:?} stands inside the panel {:?} at {width} pt", shown.body);
        ([stroke, fill], format!("stroke swatch at {stroke_well} pt, weight {weight:?}"))
    };
    // Millimeters give the weight field its widest values ("352.7778 mm").
    for unit in ["points", "millimeters"] {
        let (wide, _) = links(400.0, unit);
        let (narrow, row) = links(APPEARANCE_MIN_WIDTH, unit);
        for (at, name) in ["Stroke:", "Fill:"].iter().enumerate() {
            assert!(
                narrow[at] >= wide[at] - 0.5,
                "{name:?} is {} pt wide at {APPEARANCE_MIN_WIDTH} pt and {} pt at 400 pt in {unit} ({row})",
                narrow[at],
                wide[at]
            );
        }
    }
}

/// The stroke row's weight shows two decimals below 10 and one from 10 on, in the unit the field shows, and more where
/// those would hide a 1 pt step or show a thin stroke as zero. Enter on the displayed value leaves the weight alone,
/// a typed weight keeps all its digits, and Alt with Up Arrow still steps by a tenth.
#[test]
fn the_stroke_row_weight_drops_decimals_but_keeps_the_weight() {
    use craft::ui::contract::Role;
    let stroke_width = |app: &VectorcraftApp| node(app).appearance.stroke().unwrap().width;
    let mut app = app_with_a_selected_rectangle();
    app.session.prefs.units_stroke = "millimeters".into();
    app.run("stroke.set", json!({"weight": 1.0})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(crate::panel_docking::PANEL_MIN_WIDTH, 900.0)).frame();
    assert_eq!(panel.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("0.35 mm"), "1 pt reads to two decimals");

    let before = node(&panel.app());
    panel.click_role("Weight", Role::SPIN_BUTTON);
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(Arc::ptr_eq(&before, &node(&panel.app())), "Enter on the shown 0.35 mm leaves the 1 pt weight as it is");

    panel.type_into("Weight", "0.3528");
    let typed = stroke_width(&panel.app());
    assert!((typed - 0.3528 / 25.4 * 72.0).abs() < 1e-6, "a typed 0.3528 mm commits all its digits, not 0.35 mm: {typed} pt");

    panel.type_into("Weight", "invalid");
    assert_eq!(stroke_width(&panel.app()), typed, "invalid input preserves the precise weight");
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);

    // Meters are not a weight unit the field shows, so it shows points, to the decimals of points. In inches a 1 pt
    // step from 720 pt still changes the shown value, and a hairline does not read as zero.
    for (unit, pt, shown) in [
        ("millimeters", 72.0, "25.4 mm"),
        ("millimeters", 1000.0, "352.8 mm"),
        ("inches", 0.0, "0 in"),
        ("inches", 0.25, "0.003 in"),
        ("inches", 0.02, "0.0003 in"),
        ("inches", 720.0, "10 in"),
        ("inches", 721.0, "10.01 in"),
        ("meters", 120.4, "120.4 pt"),
    ] {
        panel.app().session.prefs.units_stroke = unit.into();
        panel.app().run("stroke.set", json!({"weight": pt})).unwrap();
        panel.frame();
        assert_eq!(panel.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some(shown), "{pt} pt in {unit}");
    }

    panel.app().session.prefs.units_stroke = "points".into();
    panel.app().run("stroke.set", json!({"weight": 120.25})).unwrap();
    panel.click_part("Weight", NumberField::STEP_UP, egui::Modifiers::ALT);
    let stepped = stroke_width(&panel.app());
    assert!(stepped > 120.25 && stepped < 121.0, "Alt with Up Arrow steps 120.25 pt by a tenth, not a whole point: {stepped} pt");
}

#[test]
fn fine_steps_in_inches_follow_the_tenth_point_grid() {
    use craft::ui::contract::Role;

    let mut app = app_with_a_selected_rectangle();
    app.session.prefs.units_stroke = "inches".into();
    app.run("stroke.set", json!({"weight": 720.0})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(crate::panel_docking::PANEL_MIN_WIDTH, 900.0)).frame();
    let width = |panel: &Panel| node(&panel.app()).appearance.stroke().unwrap().width;
    assert_eq!(panel.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("10 in"));

    panel.click_part("Weight", NumberField::STEP_UP, egui::Modifiers::ALT);
    let up = width(&panel);
    assert!((up - 720.1).abs() < 1e-9, "Alt with the up arrow reaches the next tenth-point step: {up} pt");
    assert_eq!(panel.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("10 in"));

    panel.click_part("Weight", NumberField::STEP_DOWN, egui::Modifiers::ALT);
    let down = width(&panel);
    assert!((down - 720.0).abs() < 1e-9, "Alt with the down arrow returns to the previous tenth-point step: {down} pt");

    panel.app().run("stroke.set", json!({"weight": 1000.0})).unwrap();
    panel.frame();
    panel.click_part("Weight", NumberField::STEP_UP, egui::Modifiers::ALT);
    assert_eq!(width(&panel), 1000.0, "a fine step cannot exceed the field's upper limit");
}

#[test]
fn the_stroke_row_weight_skips_a_preset_with_the_same_display() {
    use craft::ui::contract::Role;
    use vectorcraft_doc::Unit;

    let mut app = app_with_a_selected_rectangle();
    app.session.prefs.units_stroke = "millimeters".into();
    let original = Unit::Millimeters.to_pt(0.349);
    app.run("stroke.set", json!({"weight": original})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(crate::panel_docking::PANEL_MIN_WIDTH, 900.0)).frame();
    assert_eq!(panel.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("0.35 mm"));

    panel.click_part("Weight", NumberField::STEP_UP, egui::Modifiers::NONE);
    let stepped = node(&panel.app()).appearance.stroke().unwrap().width;
    assert!((Unit::Millimeters.from_pt(stepped) - 0.5).abs() < 1e-9, "Up reaches the next visible preset: {stepped} pt");
    assert_eq!(panel.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("0.5 mm"));

    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(node(&panel.app()).appearance.stroke().unwrap().width, original);
}

#[test]
fn scrubbing_the_stroke_row_weight_preserves_its_fraction() {
    use craft::ui::contract::Role;
    use craft::ui::runtime::env::{ScrubDrags, with_env};

    let mut app = app_with_a_selected_rectangle();
    app.session.prefs.units_stroke = "points".into();
    app.run("stroke.set", json!({"weight": 120.24})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, |app, ui| {
        with_env(
            ui,
            |env| {
                env.values.set(ScrubDrags::FieldAndLabel);
            },
            |ui| show(app, ui),
        );
    });
    panel.room(egui::vec2(crate::panel_docking::PANEL_MIN_WIDTH, 900.0)).frame();
    assert_eq!(panel.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("120.2 pt"));

    panel.drag_hold_role("Weight", Role::SPIN_BUTTON, egui::vec2(20.0, 0.0));
    panel.release();
    let scrubbed = node(&panel.app()).appearance.stroke().unwrap().width;
    assert!((scrubbed - 140.24).abs() < 1e-9, "scrubbing by 20 points keeps the fractional weight: {scrubbed} pt");
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);

    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(node(&panel.app()).appearance.stroke().unwrap().width, 120.24);
}

/// The panel's subject is the `Arc` the document holds for the selected object, a targeted group
/// or a targeted layer, not a copy of it; nothing with nothing selected.
#[test]
fn first_subject_is_the_node_the_document_holds() {
    let mut app = app_with_a_selected_rectangle();
    let held = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        super::super::layers::node_arc(&st.doc, st.selection.subjects()[0]).unwrap()
    };
    assert!(std::sync::Arc::ptr_eq(&first_subject(&app).expect("the rectangle"), &held(&app)), "the selected object");
    let group = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("layer.target", json!({ "id": group })).unwrap();
    let n = first_subject(&app).expect("the group");
    assert_eq!(n.id.0, group.as_u64().unwrap());
    assert!(std::sync::Arc::ptr_eq(&n, &held(&app)), "the targeted group");
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("layer.target", json!({ "id": layer.0 })).unwrap();
    let n = first_subject(&app).expect("the layer");
    assert_eq!(n.id, layer);
    assert!(std::sync::Arc::ptr_eq(&n, &held(&app)), "the targeted layer");
    app.run("select.none", json!({})).unwrap();
    assert!(first_subject(&app).is_none(), "nothing selected");
}

#[test]
fn deleting_the_displayed_fill_targets_the_selected_group_when_its_child_was_selected_first() {
    let mut app = app_with_a_selected_rectangle();
    let child = node(&app).id;
    let group = NodeId(app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap());
    app.run("appearance.addStroke", json!({"id": group.0})).unwrap();
    app.run("appearance.addFill", json!({"id": group.0})).unwrap();
    app.run("appearance.setItem", json!({"id": group.0, "index": 0, "color": "#008800", "weight": 7})).unwrap();
    app.run("appearance.setItem", json!({"id": group.0, "index": 1, "color": "#aa0000"})).unwrap();
    app.run("appearance.setItem", json!({"id": child.0, "index": 0, "color": "#aa0000"})).unwrap();
    app.run("select.set", json!({"ids": [child.0]})).unwrap();
    app.run("select.add", json!({"ids": [group.0]})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.subjects(), &[child, group]);
    let child_appearance = st.doc.node(child).unwrap().appearance.clone();

    let mut panel = Panel::new(app, show);
    panel.click("Fill");
    panel.click("Delete Selected Item");

    let app = panel.app();
    let st = app.session.active().unwrap();
    let remaining: Vec<_> = st.doc.node(group).unwrap().appearance.items.iter().map(|item| item.is_fill()).collect();
    assert_eq!(remaining, vec![false], "deleting the displayed Fill must leave only the group's Stroke");
    assert_eq!(st.doc.node(child).unwrap().appearance, child_appearance);
    assert!(panel.shows("Contents"), "the selected group's stack includes its Contents row");
    drop(app);

    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().run("appearance.setItem", json!({"id": group.0, "index": 1, "opacity": 35})).unwrap();
    panel.frame();
    panel.click("Fill");
    let app = panel.app();
    assert_eq!(app.session.appearance_item(), Some(1));
    assert_eq!(app.session.proxy_opacity(false), Some(0.35), "the Fill opacity reads the group's active row");
}

#[test]
fn the_displayed_compound_contents_row_targets_its_members() {
    let mut app = app_with_a_selected_rectangle();
    let first = node(&app).id.0;
    let other = app.run("shape.rectangle", json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [first, other]})).unwrap();
    app.run("object.compoundShape.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [other]})).unwrap();
    let shown = node(&app);
    activate(&mut app, &shown, RowKey::Contents);
    let selection = &app.session.active().unwrap().selection.objects;
    assert_eq!(selection, &[NodeId(first), NodeId(other)]);
}

#[test]
fn a_compound_members_panel_names_and_redefines_the_compounds_style() {
    let mut app = app_with_a_selected_rectangle();
    let first = node(&app).id.0;
    let member = app.run("shape.rectangle", json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [first, member]})).unwrap();
    let owner = app.run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("graphicStyle.new", json!({"name": "Fancy", "id": owner})).unwrap();
    app.run("select.set", json!({"ids": [member]})).unwrap();
    let label = format!("{} Fancy", crate::i18n::colon(tl!(node(&app).kind_label())));
    let panel = Panel::new(app, show);
    assert!(panel.shows(&label), "no {label:?}");

    let mut app = panel.app();
    app.run("paint.setFill", json!({"color": "#cc3300", "ids": [owner]})).unwrap();
    assert!(app.session.graphic_style_of(NodeId(owner)).is_some_and(|(_, linked)| !linked));
    let command = menu_rows(&app)
        .into_iter()
        .find_map(|row| match row {
            PanelRow::Command(c) if c.id == "graphicStyle.redefine" => Some(c),
            _ => None,
        })
        .unwrap();
    assert_eq!(command.params, CommandRef::new("graphicStyle.redefine").params);
    let mut states = CommandStates::new();
    menu_states(&app, &mut states);
    assert!(states.get(&command).is_some_and(CommandState::is_enabled));
    app.run(&command.id, command.params).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.graphic_style("Fancy").unwrap().appearance.fill_paint(), node(&app).appearance.fill_paint());
    assert!(app.session.graphic_style_of(NodeId(owner)).is_some_and(|(_, linked)| linked));
    assert!(app.session.graphic_style_of(NodeId(member)).is_none());
    assert_eq!(st.selection.objects, [NodeId(member)]);
}

#[test]
fn a_compound_members_active_row_edits_the_stack_that_draws_it() {
    for command in ["object.compoundPath.make", "object.compoundShape.make"] {
        let mut app = app_with_a_selected_rectangle();
        let first = node(&app).id.0;
        let member = app.run("shape.rectangle", json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [first, member]})).unwrap();
        let owner = app.run(command, json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [owner]})).unwrap();
        app.run("appearance.addStroke", json!({})).unwrap();
        let row = node(&app).appearance.items.iter().rposition(|item| !item.is_fill()).unwrap();
        app.run("stroke.set", json!({"item": row, "weight": 7})).unwrap();
        let member_appearance = app.session.active().unwrap().doc.node(NodeId(member)).unwrap().appearance.clone();

        app.run("select.set", json!({"ids": [member]})).unwrap();
        assert_eq!(node(&app).id, NodeId(owner), "the panel shows the compound's rows");
        app.run("appearance.setActiveItem", json!({"index": row})).unwrap();
        assert_eq!(app.session.appearance_item(), Some(row));
        assert_eq!(crate::panels::current_stroke(&app).unwrap().width, 7.0);
        app.run("stroke.set", json!({"weight": 13})).unwrap();
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects, [NodeId(member)], "the member stays selected");
        assert_eq!(st.doc.node(NodeId(member)).unwrap().appearance, member_appearance);
        assert_eq!(node(&app).appearance.stroke_at(Some(row)).unwrap().width, 13.0);
        assert_eq!(crate::panels::current_stroke(&app).unwrap().width, 13.0);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(node(&app).appearance.stroke_at(Some(row)).unwrap().width, 7.0);

        app.run("appearance.addFill", json!({})).unwrap();
        let fill = node(&app).appearance.items.iter().rposition(|item| item.is_fill()).unwrap();
        app.run("appearance.setActiveItem", json!({"index": fill})).unwrap();
        app.run("paint.setFill", json!({"color": "#cc3300"})).unwrap();
        let paint = crate::panels::current_paints(&app).0;
        assert_eq!(paint.color().map(|color| color.to_hex()), Some("#cc3300".into()));
        assert_eq!(node(&app).appearance.fill_at(Some(fill)).unwrap().paint, paint);
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects, [NodeId(member)]);
        assert_eq!(st.doc.node(NodeId(member)).unwrap().appearance, member_appearance);

        let lower = node(&app).appearance.items.iter().position(|item| item.is_fill()).unwrap();
        assert_ne!(lower, fill, "the compound has two independently editable fills");
        select_row(&mut app, Sel::ItemOpacity(fill));
        let shown = node(&app);
        assert_eq!(current_sel(&app, Some(&shown)), Sel::ItemOpacity(fill));
        set_active(&mut app, Sel::Item(fill));
        app.ui.appearance_panel.selection =
            Selection::new(vec![RowKey::Item(lower), RowKey::Item(fill)], Some(RowKey::Item(fill)), Some(RowKey::Item(lower)));
        assert_eq!(selected_items(&app, &shown, current_sel(&app, Some(&shown))), [lower, fill]);
        let source = app.run("shape.rectangle", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"ids": [source], "color": "#0084ff"})).unwrap();
        app.run("select.set", json!({"ids": [member]})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": lower})).unwrap();
        app.run("appearance.copyFrom", json!({"source": source, "apply": {"appearance": {"fill": {"overprint": false}}}})).unwrap();
        let shown = node(&app);
        assert_eq!(shown.appearance.fill_at(Some(lower)).unwrap().paint.color().map(|c| c.to_hex()), Some("#0084ff".into()));
        assert_eq!(shown.appearance.fill_at(Some(fill)).unwrap().paint, paint);
        app.run("appearance.reduceToBasic", json!({})).unwrap();
        let basic = node(&app);
        assert_eq!(basic.appearance.items.iter().filter(|item| item.is_fill()).count(), 1);
        assert_eq!(basic.appearance.fill_paint().color().map(|c| c.to_hex()), Some("#0084ff".into()));
    }
}

/// The fills of `id` as hex colors, bottom first.
fn fill_colors(app: &VectorcraftApp, id: u64) -> Vec<String> {
    let n = app.session.active().unwrap().doc.node(NodeId(id)).unwrap();
    n.appearance.items.iter().filter(|it| it.is_fill()).filter_map(|it| it.paint().color().map(|c| c.to_hex())).collect()
}

/// Two objects, the upper one selected first: the panel lists its rows, and a row's eye, Duplicate and Delete change that
/// row and the equal one of the object below, plain objects and compound members alike.
#[test]
fn row_edits_follow_the_listed_object_when_it_paints_above_the_others() {
    for compound in [false, true] {
        let mut app = app_with_a_selected_rectangle();
        let mut objects = Vec::new();
        for (x, fills) in [(0, &["#ff0000", "#0000ff"][..]), (50, &["#0000ff"][..])] {
            let mut rect = |x: i32| app.run("shape.rectangle", json!({"x": x, "y": 30, "width": 10, "height": 15})).unwrap()["id"].as_u64().unwrap();
            let (member, other) = (rect(x), rect(x + 15));
            let owner = if compound {
                app.run("select.set", json!({"ids": [member, other]})).unwrap();
                app.run("object.compoundShape.make", json!({})).unwrap()["id"].as_u64().unwrap()
            } else {
                member
            };
            app.run("appearance.clear", json!({"ids": [owner]})).unwrap();
            app.run("appearance.removeItem", json!({"ids": [owner], "indices": [0, 1]})).unwrap();
            for (index, color) in fills.iter().enumerate() {
                app.run("appearance.addFill", json!({"ids": [owner]})).unwrap();
                app.run("appearance.setItem", json!({"ids": [owner], "index": index, "color": color})).unwrap();
            }
            objects.push((member, owner));
        }
        let [(below, below_owner), (above, above_owner)] = objects[..] else { panic!("two objects") };
        app.run("select.set", json!({"ids": [above, below]})).unwrap();
        assert_eq!(node(&app).id.0, above_owner, "the panel lists the object selected first");
        let visible = |app: &VectorcraftApp, id: u64| {
            let n = app.session.active().unwrap().doc.node(NodeId(id)).unwrap();
            n.appearance.items.iter().map(vectorcraft_doc::AppearanceItem::visible).collect::<Vec<_>>()
        };

        toggle_eye(&mut app, RowKey::Item(0), false);
        assert_eq!((visible(&app, below_owner), visible(&app, above_owner)), (vec![true, false], vec![false]), "compound: {compound}");
        app.run("edit.undo", json!({})).unwrap();

        select_row(&mut app, Sel::Item(0));
        let listed = node(&app);
        duplicate_selected(&mut app, Some(&listed), Sel::Item(0)).unwrap();
        assert_eq!(fill_colors(&app, below_owner), ["#ff0000", "#0000ff", "#0000ff"], "compound: {compound}");
        assert_eq!(fill_colors(&app, above_owner), ["#0000ff", "#0000ff"], "compound: {compound}");
        app.run("edit.undo", json!({})).unwrap();

        select_row(&mut app, Sel::Item(0));
        let listed = node(&app);
        delete_selected(&mut app, Some(&listed), Sel::Item(0)).unwrap();
        assert_eq!(fill_colors(&app, below_owner), ["#ff0000"], "compound: {compound}");
        assert!(fill_colors(&app, above_owner).is_empty(), "compound: {compound}");
    }
}

/// The effects of the selected objects, by object.
fn effects_of_selection(app: &VectorcraftApp) -> Vec<Vec<Effect>> {
    let st = app.session.active().unwrap();
    st.selection.subjects().iter().map(|id| st.doc.node(*id).unwrap().appearance.effects.clone()).collect()
}

/// The undo steps of the active document.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// A Style picked in a Warp effect's editor changes the applied Warp to that style in place, as its dialog's OK does:
/// the style is the effect's id, which the editor sends as `warpStyle`, not as a parameter.
#[test]
fn a_style_picked_in_a_warp_effect_s_editor_changes_the_applied_warp() {
    let mut app = app_with_a_selected_rectangle();
    app.run("effect.apply", json!({"effect": "warp.flag", "params": {"bend": 30}})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    let undo = undo_steps(&panel.app());
    assert_eq!(panel.value("Style").as_deref(), Some("Flag"));
    panel.click("Style");
    panel.click("Arch");
    panel.frame();
    let e = node(&panel.app()).appearance.effects[0].clone();
    assert_eq!((e.id.as_str(), e.params["bend"].as_f64()), ("warp.arch", Some(30.0)), "the style changes and the bend stays");
    assert_eq!(undo_steps(&panel.app()), undo + 1, "one undo step");
    assert_eq!(panel.value("Style").as_deref(), Some("Arch"));
}

/// A Warp row that several objects share takes the Style picked in its editor in each object, wherever the Warp is in
/// that object's list, and their other effects stay as they are.
#[test]
fn a_style_picked_for_a_shared_warp_row_changes_each_object_s_warp() {
    let mut app = app_with_a_selected_rectangle();
    let a = node(&app).id;
    let b = app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"ids": [b], "effect": "stylize.feather", "item": null})).unwrap();
    app.run("effect.apply", json!({"ids": [a.0, b], "effect": "warp.flag", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [a.0, b]})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Mixed Appearances"));
    let undo = undo_steps(&panel.app());
    panel.click("Style");
    panel.click("Arch");
    panel.frame();
    let ids: Vec<Vec<String>> = effects_of_selection(&panel.app()).iter().map(|fx| fx.iter().map(|e| e.id.clone()).collect()).collect();
    assert_eq!(ids, [vec!["warp.arch"], vec!["stylize.feather", "warp.arch"]]);
    assert_eq!(undo_steps(&panel.app()), undo + 1, "one undo step");
}

/// A Rasterize effect's editor shows the resolution the effect has as its dialog does, as the preset that names it, and
/// a preset picked there sets the effect's resolution, or has it use the document's.
#[test]
fn a_rasterize_effect_s_editor_shows_its_resolution_and_sets_the_one_picked() {
    let mut app = app_with_a_selected_rectangle();
    app.run("effect.apply", json!({"effect": "rasterize", "params": {"resolution": 300, "useDocumentResolution": false}})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    let resolution = |panel: &Panel| {
        let p = node(&panel.app()).appearance.effects[0].params.clone();
        (p["resolution"].as_f64(), p["useDocumentResolution"].as_bool())
    };
    let undo = undo_steps(&panel.app());
    assert_eq!(panel.value("Resolution").as_deref(), Some("High (300 ppi)"));
    panel.click("Resolution");
    panel.click("Medium (150 ppi)");
    panel.frame();
    assert_eq!(resolution(&panel), (Some(150.0), Some(false)));
    assert_eq!(undo_steps(&panel.app()), undo + 1, "one undo step");
    assert_eq!(panel.value("Resolution").as_deref(), Some("Medium (150 ppi)"));
    panel.click("Resolution");
    panel.click("Use Document Raster Effects Resolution");
    panel.frame();
    assert_eq!(resolution(&panel).1, Some(true));
    assert_eq!(panel.value("Resolution").as_deref(), Some("Use Document Raster Effects Resolution"));
}

/// Picks `choice` as the Resolution of the Rasterize editor the panel shows.
fn pick_resolution(panel: &mut Panel, choice: &str) {
    panel.click("Resolution");
    panel.click(choice);
    panel.frame();
}

/// Other picked as a Rasterize effect's Resolution stays picked in its editor, where the effect stores only a
/// resolution, and shows the field that takes any resolution, also through the editor's own edits; a preset picked
/// after it puts the field away.
#[test]
fn other_picked_in_a_rasterize_effect_s_editor_shows_the_field_for_any_resolution() {
    let mut app = app_with_a_selected_rectangle();
    app.run("effect.apply", json!({"effect": "rasterize"})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    let spin = craft::ui::contract::Role::SPIN_BUTTON;
    let params = |panel: &Panel| node(&panel.app()).appearance.effects[0].params.clone();
    assert!(!panel.shows_role("Resolution", spin), "no field while the document's resolution is used");
    pick_resolution(&mut panel, "Other");
    assert_eq!(params(&panel)["useDocumentResolution"], json!(false));
    assert!(panel.shows_role("Resolution", spin), "the field of the effect's own resolution");
    // Another setting changed in the editor, and the effect hidden, leave Other picked.
    panel.click("White");
    panel.frame();
    assert_eq!(params(&panel)["background"], json!("white"));
    panel.app().run("effect.setParams", json!({"item": null, "index": 0, "visible": false})).unwrap();
    panel.frame();
    assert!(panel.shows_role("Resolution", spin), "Other stays through the editor's own edit and the eye");
    panel.type_into("Resolution", "200");
    panel.frame();
    assert_eq!(params(&panel)["resolution"].as_f64(), Some(200.0));
    pick_resolution(&mut panel, "High (300 ppi)");
    assert_eq!(params(&panel)["resolution"].as_f64(), Some(300.0));
    assert!(!panel.shows_role("Resolution", spin), "a preset needs no field");
}

/// Other and the preset that names the same resolution are one resolution: going from one to the other leaves the
/// effect as it is stored, a resolution written as 300.0 included, and adds no undo step.
#[test]
fn other_over_a_preset_s_resolution_leaves_the_effect_as_stored() {
    let mut app = app_with_a_selected_rectangle();
    app.run("effect.apply", json!({"effect": "rasterize", "params": {"resolution": 300.0, "useDocumentResolution": false}})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    let undo = undo_steps(&panel.app());
    let stored = node(&panel.app()).appearance.effects.clone();
    assert!(stored[0].params["resolution"].is_f64(), "stored as a float");
    pick_resolution(&mut panel, "Other");
    assert_eq!(panel.value("Resolution").as_deref(), Some("Other"));
    pick_resolution(&mut panel, "High (300 ppi)");
    assert_eq!(panel.value("Resolution").as_deref(), Some("High (300 ppi)"));
    let after = node(&panel.app()).appearance.effects.clone();
    assert_eq!((undo_steps(&panel.app()), after), (undo, stored));
}

/// Other belongs to the effect it was picked for while its editor stays shown: another Rasterize effect that takes the
/// row, a change made to the effect elsewhere, an editor closed and opened again, and another object's Rasterize effect
/// each show the preset that names their resolution.
#[test]
fn other_ends_with_its_effect_s_editor() {
    let mut app = app_with_a_selected_rectangle();
    let a = node(&app).id;
    app.run("effect.apply", json!({"effect": "rasterize", "params": {"resolution": 300, "useDocumentResolution": false, "background": "white"}}))
        .unwrap();
    app.run("effect.apply", json!({"effect": "rasterize", "params": {"resolution": 300, "useDocumentResolution": false}})).unwrap();
    let b = app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"ids": [b], "effect": "rasterize", "item": null, "params": {"resolution": 300, "useDocumentResolution": false}}))
        .unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    let shown = |panel: &Panel| panel.value("Resolution");
    let high = Some("High (300 ppi)".to_string());
    // The other Rasterize effect moved into the row.
    pick_resolution(&mut panel, "Other");
    assert_eq!(shown(&panel).as_deref(), Some("Other"));
    panel.app().run("effect.move", json!({"from": 0, "to": 1, "fromItem": null})).unwrap();
    panel.frame();
    assert_eq!(shown(&panel), high, "another effect in the row");
    // The effect changed and changed back by a command.
    pick_resolution(&mut panel, "Other");
    for resolution in [150, 300] {
        panel.app().run("effect.setParams", json!({"item": null, "index": 0, "params": {"resolution": resolution}})).unwrap();
        panel.frame();
    }
    assert_eq!(shown(&panel), high, "the effect changed elsewhere");
    // The editor closed and opened again.
    pick_resolution(&mut panel, "Other");
    panel.app().ui.appearance_panel.open.remove(&RowKey::Effect(0));
    panel.frame();
    panel.app().ui.appearance_panel.open.insert(RowKey::Effect(0));
    panel.frame();
    assert_eq!(shown(&panel), high, "the editor was closed");
    // Another object's effect in the same row, and back.
    pick_resolution(&mut panel, "Other");
    for id in [b, a.0] {
        panel.app().run("select.set", json!({"ids": [id]})).unwrap();
        panel.frame();
        assert_eq!(shown(&panel), high, "another selection");
    }
    // A second object with an equal effect added to the selection, the first object still first.
    panel.app().run("effect.remove", json!({"item": null, "index": 1})).unwrap();
    panel.frame();
    pick_resolution(&mut panel, "Other");
    assert_eq!(shown(&panel).as_deref(), Some("Other"));
    panel.app().run("select.set", json!({"ids": [a.0, b]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Mixed Appearances"), "the two objects are alike");
    assert_eq!(shown(&panel), high, "a wider selection");
}

/// A plug-in effect's parameter that has the name of a field of another effect's dialog (a Warp's `style` and
/// `styleChosen`, Rasterize's `resolutionPreset`) is the plug-in's parameter: its editor sets it.
#[test]
fn a_plug_in_parameter_named_as_another_dialog_s_field_is_set() {
    use vectorcraft_plugins::wat as tpl;
    let params = r#"{"styleChosen":{"type":"bool","default":false,"label":"Chosen"},
        "style":{"type":"choice","options":["plain","fancy"],"default":"plain","label":"Look"},
        "resolutionPreset":{"type":"choice","options":["low","high"],"default":"low","label":"Quality"}}"#;
    let src = tpl::module(&tpl::manifest("test.ui.rowonlykeys", "effect", params), tpl::ECHO, "", 1);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap())})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("effect.apply", json!({"effect": "plugin.test.ui.rowonlykeys"})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Effect(0));
    let mut panel = Panel::new(app, show);
    panel.click("Chosen");
    panel.click("Look");
    panel.click("fancy");
    panel.click("Quality");
    panel.click("high");
    let p = node(&panel.app()).appearance.effects[0].params.clone();
    panel.app().run("plugin.remove", json!({"id": "test.ui.rowonlykeys"})).unwrap();
    assert_eq!((&p["styleChosen"], &p["style"], &p["resolutionPreset"]), (&json!(true), &json!("fancy"), &json!("high")), "{p}");
}

/// The rows of an effect's editor fill in a default for each field the effect's values lack and report that as an
/// edit, so a field of a dialog's rows that the effect does not store (a Warp's Style, Rasterize's resolution preset)
/// must not reach `effect.setParams`, which refuses the whole edit for it. For every built-in effect that has settings
/// (Free Distort aside, whose editor is a button), with the values the app applies it with, the editor has rows and
/// [`editor_edit`] sends nothing for the defaults alone. This checks what the editor would send, not the panel's
/// events.
#[test]
fn an_effect_s_editor_sends_nothing_for_the_defaults_its_rows_fill_in() {
    let mut app = app_with_a_selected_rectangle();
    for info in vectorcraft_effects::effect_catalog() {
        let defaults = vectorcraft_effects::default_params(info.id).unwrap_or_default();
        if info.id == crate::dialogs::free_distort::FREE_DISTORT || defaults.as_object().is_none_or(serde_json::Map::is_empty) {
            continue;
        }
        // An effect that takes more than its defaults to apply (an SVG filter's XML) is checked over its defaults.
        let e = match app.run("effect.apply", json!({"effect": info.id, "item": null})) {
            Ok(_) => {
                let e = node(&app).appearance.effects[0].clone();
                app.run("effect.remove", json!({"item": null, "index": 0})).unwrap();
                e
            }
            Err(_) => Effect { id: info.id.to_string(), params: defaults, visible: true },
        };
        let values = editor_params(&e);
        let rows = editor_rows(&app, &e, &values);
        assert!(!rows.is_empty(), "{}: no rows", e.id);
        let shown = fields_of(&rows, &values);
        let mut filled = shown.clone();
        craft::ui::patterns::form_dialogs::open_fields(&rows, &mut filled);
        assert_eq!(editor_edit(&e.id, &rows, &shown, &filled), (serde_json::Map::new(), None), "{}", e.id);
    }
}

/// A plug-in effect's parameter named `texturePath`, a texture effect's Load Texture… field, is the plug-in's: its
/// editor lists it.
#[test]
fn a_plug_in_parameter_named_texture_path_has_an_editor_row() {
    use vectorcraft_plugins::wat as tpl;
    let params = r#"{"texturePath":{"type":"string","default":"x","label":"Path"},
        "on":{"type":"bool","default":false,"label":"On"}}"#;
    let src = tpl::module(&tpl::manifest("test.ui.pathkey", "effect", params), tpl::ECHO, "", 1);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap())})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("effect.apply", json!({"effect": "plugin.test.ui.pathkey"})).unwrap();
    let e = node(&app).appearance.effects[0].clone();
    let keys: Vec<String> = editor_rows(&app, &e, &editor_params(&e)).iter().map(|row| row.key.to_string()).collect();
    app.run("plugin.remove", json!({"id": "test.ui.pathkey"})).unwrap();
    assert!(keys.iter().any(|k| k == "on"), "{keys:?}");
    assert!(keys.iter().any(|k| k == "texturePath"), "{keys:?}");
}

/// Frame rows retain editable item opacity while refusing object opacity and unsupported effects.
#[test]
fn type_path_review_panel_exposes_only_supported_edits() {
    let mut app = app_with_a_selected_rectangle();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
    app.run("graphicStyle.redefine", json!({"name": "Default Graphic Style"})).unwrap();
    let id = app.run("text.create", json!({"x": 0, "y": 0, "text": "Hi", "area": {"width": 80, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    app.run("select.typePath", json!({"ids": [id]})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("paint.default", json!({})).unwrap();
    app.ui.appearance_panel.open.insert(RowKey::Item(0));
    let n = node(&app);
    let mut rows = StackRows::new(Some(&n), &app.session.new_art(), None, &app.ui.appearance_panel.open);
    assert!(rows.keys().contains(&RowKey::Opacity));
    rows.restrict_type_path();
    assert!(!rows.keys().contains(&RowKey::Opacity));
    assert!(rows.keys().contains(&RowKey::ItemOpacity(0)));
    let before = app.session.doc().unwrap().doc.clone();
    toggle_eye(&mut app, RowKey::Effect(0), false);
    assert_eq!(app.session.doc().unwrap().doc, before);
    toggle_eye(&mut app, RowKey::Item(0), false);
    assert_ne!(app.session.doc().unwrap().doc, before);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Fill:"));
    assert!(panel.shows_role("Fill:", craft::ui::contract::Role::LINK));
    assert_eq!(panel.count_named("Opacity:"), 1, "only the open fill row exposes opacity");
    let effect = effect_row_label("stylize.dropShadow");
    assert!(panel.shows_role(&effect, craft::ui::contract::Role::TREE_ITEM));
    assert!(!panel.shows_role(&effect, craft::ui::contract::Role::LINK));
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.frame();
    assert!(panel.shows("Type"));
}

/// A type-path thumbnail never starts a drag that would copy character paint.
#[test]
fn type_path_review_thumbnail_refuses_character_appearance_drag() {
    use craft::ui::runtime::drag;
    let app = app_with_a_selected_rectangle();
    let mut panel = Panel::new(app, show);
    let thumbnail = |panel: &Panel, label: &str| {
        panel.part_rect_role(label, craft::ui::contract::Role::TREE_ITEM, ThumbTarget::First.part()).expect("the object thumbnail").center()
    };
    let from = thumbnail(&panel, "Rectangle");
    panel.drag_hold_between(from, from + egui::vec2(90.0, 90.0));
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "an ordinary object still supplies its appearance");
    panel.release();
    {
        let mut app = panel.app();
        let id = app.run("text.create", json!({"x": 0, "y": 0, "text": "Hi", "area": {"width": 80, "height": 60}})).unwrap()["id"].as_u64().unwrap();
        app.run("select.typePath", json!({"ids": [id]})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    }
    panel.frame();
    let from = thumbnail(&panel, "Path");
    panel.drag_hold_between(from, from + egui::vec2(90.0, 90.0));
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_none());
}

#[test]
fn aligned_eye_edits_the_displayed_group_without_changing_its_selected_child() {
    let mut app = app_with_a_selected_rectangle();
    let child = node(&app).id.0;
    let sibling = app.run("shape.rectangle", json!({"x": 30, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [child, sibling]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("appearance.addFill", json!({"id": group})).unwrap();
    app.run("appearance.setItem", json!({"id": group, "index": 0, "color": "#ffffff"})).unwrap();
    let eye_enabled = |app: &VectorcraftApp| {
        let node = node(app);
        let mix = mixed(app);
        let rows = panel_rows(app, Some(&node), &app.session.new_art(), mix.as_ref(), mix.as_ref().is_none_or(|m| m.edit_rows));
        let fill = rows.keys().iter().position(|row| *row == RowKey::Item(0)).expect("shared fill");
        rows.toggle_enabled(fill, &EYE)
    };
    app.run("select.set", json!({"ids": [child, group]})).unwrap();
    let child_appearance = app.session.active().unwrap().doc.node(NodeId(child)).unwrap().appearance.clone();
    assert_eq!(node(&app).id.0, group.as_u64().unwrap(), "the displayed stack belongs to the effective group");
    assert!(eye_enabled(&app));
    assert!(node(&app).appearance.items[0].visible());
    app.run("appearance.setItem", json!({"index": 0, "visible": false, "aligned": true})).unwrap();
    assert!(!node(&app).appearance.items[0].visible());
    assert_eq!(app.session.active().unwrap().doc.node(NodeId(child)).unwrap().appearance, child_appearance);
    app.run("select.set", json!({"ids": [group, child]})).unwrap();
    assert!(eye_enabled(&app));
    toggle_eye(&mut app, RowKey::Item(0), true);
    assert!(node(&app).appearance.items[0].visible());
    assert_eq!(app.session.active().unwrap().doc.node(NodeId(child)).unwrap().appearance, child_appearance);
}

#[test]
fn review_appearance_summary_follows_the_target_circle_with_the_same_subject() {
    let mut app = app_with_a_selected_rectangle();
    let member = node(&app).id.0;
    let other = app.run("shape.rectangle", json!({"x": 30, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [member, other]})).unwrap();
    let compound = app.run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [member]})).unwrap();
    let ordinary = fresh_summary(&mut app);
    assert_eq!(node(&app).id.0, compound);
    // Keep the revision and subject ID fixed to check the cache's selection key.
    app.session.active_mut().unwrap().selection.target = Some(NodeId(member));
    let targeted = fresh_summary(&mut app);
    assert_eq!(node(&app).id.0, member);
    assert_ne!(targeted.label, ordinary.label);
    assert!(Arc::ptr_eq(&targeted, &fresh_summary(&mut app)));
    app.session.active_mut().unwrap().selection.target = None;
    assert_eq!(fresh_summary(&mut app).label, ordinary.label);
}

#[test]
fn review_type_path_eyes_use_frame_rows_when_the_text_stacks_differ() {
    let mut app = app_with_a_selected_rectangle();
    let ids =
        [0, 50].map(|x| app.run("text.create", json!({"x": x, "y": 25, "text": "Hi", "area": {"width": 40, "height": 60}})).unwrap()["id"].clone());
    app.run("appearance.addFill", json!({"id": ids[1]})).unwrap();
    app.run("select.typePath", json!({"ids": ids})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    assert!(stacks_differ(&app));
    assert!(can_edit_rows(&app));
    toggle_eye(&mut app, RowKey::Item(0), false);
    for id in ids {
        app.run("select.typePath", json!({"ids": [id]})).unwrap();
        assert!(!node(&app).appearance.items[0].visible());
    }
}

/// An aligned effect edit run in the window that leaves a selected object out says so in the status bar: the Gaussian
/// Blur of the first rectangle is hidden, the second rectangle's Feather is not, and the status bar holds the reply's
/// warning.
#[test]
fn an_aligned_effect_edit_that_leaves_an_object_out_says_so_in_the_status_bar() {
    let mut app = app_with_a_selected_rectangle();
    let first = app.session.doc().unwrap().selection.subjects()[0].0;
    let second = app.run("shape.rectangle", json!({"x": 40, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"ids": [first], "effect": "blur.gaussian", "item": null})).unwrap();
    app.run("effect.apply", json!({"ids": [second], "effect": "stylize.feather", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [first, second]})).unwrap();
    app.ui.status.clear();
    let reply = app.run("effect.setParams", json!({"ids": [first, second], "index": 0, "item": null, "aligned": true, "visible": false})).unwrap();
    let visible = |id: u64| app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.effects[0].visible;
    assert_eq!((visible(first), visible(second)), (false, true));
    assert_eq!(reply["skipped"], json!([second]), "{reply}");
    assert_eq!(Some(app.ui.status.as_str()), reply["warning"].as_str(), "the status bar says what the reply warns of: {reply}");
}
