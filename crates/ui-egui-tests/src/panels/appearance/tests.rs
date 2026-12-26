use super::*;
use crate::tests::panel_harness::{Panel, assert_shown_printable};
use vectorcraft_color::Color;

include!("../../../../ui-egui/src/tests/support/panels/appearance/tests.rs");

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
