use super::*;
use crate::tests::panel_harness::{Panel, assert_shown_printable};
use egui::vec2;
use vectorcraft_color::Color;

include!("../../../../ui-egui/src/tests/support/panels/appearance/tests.rs");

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
