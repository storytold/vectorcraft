//! The CSS Properties panel drawn headless: the selection's CSS in the code view, Generate CSS
//! for the whole document, the export options, and Copy Selected Style and Export through their UI
//! commands.

use std::sync::{Arc, Mutex};

use serde_json::json;
use vectorcraft_engine::Session;

use super::css_properties::show;
use crate::tests::panel_harness::Panel;
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/panels/tests_css_properties.rs");

#[test]
fn generate_css_shows_the_document_while_nothing_is_selected() {
    let (mut app, _) = app();
    app.run("shape.ellipse", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert!(panel.shows("No selection") && !panel.shows(CODE), "the empty state");
    panel.app().run("ui.cssProperties.generate", json!({})).unwrap();
    panel.frame();
    let text = panel.value(CODE).unwrap_or_default();
    assert!(text.contains(".rectangle {") && text.contains(".ellipse {") && text.contains("border-radius: 50%;"), "{text}");
}

/// In a panel as narrow as a docked one, the empty state's hint wraps inside the code well, and its
/// title is centered on the well.
#[test]
fn the_empty_state_wraps_inside_the_well() {
    let hint = "Select objects to see their CSS, or Generate CSS for the whole document.";
    let (mut app, _) = app();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    let well = panel.rect("CSS Properties");
    let runs = panel.painted(hint);
    assert_eq!(runs.len(), 1, "the empty state paints its hint once");
    assert!(runs[0].max.x <= well.max.x, "the hint {:?} ends inside the well {well:?}", runs[0]);
    let title = panel.painted("No selection");
    assert_eq!(title.len(), 1, "the empty state paints its title once");
    assert!((title[0].center().x - well.center().x).abs() < 1.0, "the title {:?} is centered on the well {well:?}", title[0]);
}

#[test]
fn export_says_in_the_status_bar_when_an_image_could_not_be_decoded() {
    const WARNING: &str = "an image couldn't be decoded and is missing from the picture";
    let (mut app, log) = app();
    app.run("css.exportFile", json!({"path": "/tmp/site/site.css", "scope": "all", "rasterize": true})).unwrap();
    assert_eq!(app.ui.status, "Exported /tmp/site/site.css");
    // A PNG whose header reads but whose pixel data is cut short.
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))).into();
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
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({}));
    let r = app.run("css.exportFile", json!({"path": "/tmp/site/site.css", "scope": "all", "rasterize": true})).unwrap();
    assert_eq!(r["warnings"], json!([WARNING]));
    assert_eq!(app.ui.status, format!("Exported /tmp/site/site.css with 1 note: {WARNING}"));
    assert_eq!(log.lock().unwrap().len(), 3, "the sheet and the image's picture are still written");
}

/// A commit collision preserves the completed stylesheet, including later external edits.
#[test]
fn css_exports_resume_only_unwritten_outputs_after_a_late_collision() {
    for outcome in ["accept", "cancel", "fail"] {
        let (app, _) = app();
        let mut app = crate::testing::windowed(app);
        let dir = vectorcraft_testkit::TempDir::new("css-commit-collision");
        let sheet = dir.join("site.css");
        let picture = dir.join("star.png");
        app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
        app.services.write = Some(Box::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
        let create = crate::testing::new_file_writer();
        app.services.write_new = Some(Arc::new(move |path, bytes| {
            if path.ends_with("star.png") {
                std::fs::write(path, b"late picture").map_err(|e| e.to_string())?;
                return Ok(false);
            }
            create(path, bytes)
        }));
        app.run("shape.star", json!({"cx": 100, "cy": 50, "radius1": 30, "radius2": 15})).unwrap();
        let r = app.run("css.exportFile", json!({"path": sheet, "scope": "all", "rasterize": true})).unwrap();
        assert_eq!(r["pending"], "replaceFiles");
        assert!(std::fs::read_to_string(&sheet).unwrap().contains("star.png"));
        assert_eq!(std::fs::read(&picture).unwrap(), b"late picture");
        std::fs::write(&sheet, b"completed sheet changed").unwrap();
        app.run("edit.clear", json!({})).unwrap();
        if outcome == "fail" {
            app.services.write = Some(Box::new(|_, _| Err("picture write refused".into())));
        }
        crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        assert_eq!(std::fs::read(&sheet).unwrap(), b"completed sheet changed");
        if outcome == "accept" {
            assert!(std::fs::read(&picture).unwrap().starts_with(b"\x89PNG"));
        } else {
            assert_eq!(std::fs::read(&picture).unwrap(), b"late picture");
            if outcome == "fail" {
                assert!(app.ui.status.contains("picture write refused"));
            }
        }
    }
}
