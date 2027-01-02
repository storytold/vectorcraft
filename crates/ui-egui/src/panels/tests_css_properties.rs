//! The CSS Properties panel drawn headless: the selection's CSS in the code view, Generate CSS
//! for the whole document, the export options, and Copy Selected Style and Export through their UI
//! commands.

use std::sync::{Arc, Mutex};

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_svg::{CssOptions, CssUnits};

use super::css_properties::show;
use crate::tests::panel_harness::Panel;
use crate::{Services, VectorcraftApp};

include!("../tests/support/panels/tests_css_properties.rs");

#[test]
fn the_code_view_shows_the_selections_css_with_the_options() {
    let (app, _) = app();
    let mut panel = Panel::new(app, show);
    panel.frame();
    let text = panel.value(CODE).unwrap_or_default();
    assert!(text.contains(".rectangle {") && text.contains("background-color: #ff0000;") && text.contains("width: 30px;"), "{text}");
    panel.app().ui.css_properties_panel.options = CssOptions { units: CssUnits::Pt, position: true, ..CssOptions::default() };
    panel.frame();
    let text = panel.value(CODE).unwrap_or_default();
    assert!(text.contains("width: 30pt;") && text.contains("left: 10pt;"), "{text}");
}

#[test]
fn copy_and_export_go_through_the_ui_commands() {
    let (mut app, log) = app();
    let r = app.run("css.copy", json!({})).unwrap();
    assert_eq!(r["rules"], json!(1));
    assert!(app.clipboard_out.as_deref().is_some_and(|c| c.starts_with(".rectangle {") && c.contains("#ff0000")));
    app.run("select.none", json!({})).unwrap();
    assert!(app.run("css.copy", json!({})).is_err(), "nothing selected: nothing to copy");
    // Export All with a star rasterized: the sheet and the star's picture beside it.
    app.run("shape.star", json!({"cx": 100, "cy": 50, "radius1": 30, "radius2": 15})).unwrap();
    let r = app.run("css.exportFile", json!({"path": "/tmp/site/site.css", "scope": "all", "rasterize": true})).unwrap();
    assert_eq!(r["rules"], json!(2));
    let png = std::path::Path::new("/tmp/site").join("star.png").to_string_lossy().into_owned();
    assert_eq!(r["images"], json!([png]));
    let log = log.lock().unwrap();
    let names: Vec<&str> = log.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(names, ["/tmp/site/site.css", png.as_str()]);
    let css = String::from_utf8(log[0].1.clone()).unwrap();
    assert!(css.contains(".rectangle {") && css.contains("background-image: url(star.png);"), "{css}");
    assert!(log[1].1.starts_with(b"\x89PNG"));
}

#[test]
fn invalid_copy_scopes_and_export_paths_are_refused_before_output() {
    let (mut app, log) = app();
    let picker = crate::tests::picks::scripted(&mut app);
    app.clipboard_out = Some("previous clipboard text".into());
    for (scope, expected) in [
        (json!(null), "`scope` must be a string"),
        (json!(5), "`scope` must be a string"),
        (json!("page"), "scope must be selection or all (got page)"),
    ] {
        let err = app.run("css.copy", json!({ "scope": scope })).unwrap_err();
        assert!(err.ends_with(expected), "{err}");
        assert_eq!(app.clipboard_out.as_deref(), Some("previous clipboard text"));
    }
    for path in [json!(null), json!(5)] {
        let err = app.run("css.exportFile", json!({ "path": path })).unwrap_err();
        assert!(err.ends_with("`path` must be a string"), "{err}");
        assert!(picker.requests().is_empty() && crate::tests::picks::open_dialogs(&app).is_empty());
        assert!(log.lock().unwrap().is_empty());
    }
}

/// Copied CSS reports what `css.selection` and `css.generate` warn about and the objects they leave
/// out: in the reply, and the warnings also in the status bar.
#[test]
fn copy_reports_the_warnings_of_the_css() {
    let (mut app, _) = app();
    let r = app.run("css.copy", json!({})).unwrap();
    assert_eq!((&r["warnings"], &r["skipped"]), (&json!([]), &json!(0)));
    assert_eq!(app.ui.status, "Copied the CSS of 1 object");
    // CSS has no star: its rule is only its box.
    let star = app.run("shape.star", json!({"cx": 100, "cy": 50, "radius1": 30, "radius2": 15})).unwrap()["id"].clone();
    app.run("layer.setProps", json!({"id": star, "name": "Badge"})).unwrap();
    for p in [json!({"unnamed": false}), json!({"scope": "all", "unnamed": false})] {
        let id = if p["scope"] == "all" { "css.generate" } else { "css.selection" };
        let made = app.session.execute(id, &p).unwrap();
        let r = app.run("css.copy", p.clone()).unwrap();
        assert_eq!((&r["warnings"], &r["skipped"]), (&made["warnings"], &made["skipped"]), "{p}");
        let notes = crate::io::notes_of(&r);
        assert_eq!(notes.len(), 1, "{r}");
        assert_eq!(app.ui.status, format!("Copied with 1 note: {}", notes[0]));
        assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)));
    }
    assert_eq!(app.run("css.copy", json!({"scope": "all", "unnamed": false})).unwrap()["skipped"], json!(1), "the rectangle has no name");
    // Rasterized, its rule refers to a picture that the clipboard doesn't hold.
    let r = app.run("css.copy", json!({"rasterize": true})).unwrap();
    assert!(r["css"].as_str().unwrap().contains("url(Badge.png)"), "{r}");
    assert_eq!(r["warnings"], json!([super::css_properties::PICTURES_NOT_COPIED]));
}

#[test]
fn rasterized_copy_keeps_both_notes_for_the_hover() {
    let (mut app, _) = app();
    app.run("paint.setFill", json!({"gradient": {"kind": "diamond"}})).unwrap();
    app.run("shape.star", json!({"cx": 100, "cy": 50, "radius1": 30, "radius2": 15})).unwrap();
    let r = app.run("css.copy", json!({"scope": "all", "rasterize": true})).unwrap();
    let notes = ["diamond gradients are written as radial gradients through their corners", super::css_properties::PICTURES_NOT_COPIED];
    assert_eq!(r["warnings"], json!(notes));
    assert_eq!(app.ui.status, format!("Copied with 2 notes: {}", notes[0]));
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes.map(str::to_owned).to_vec())));
}

/// A CSS export with several notes: the status bar names the first, counts them, and keeps every
/// one of them for its hover.
#[test]
fn export_keeps_every_note_for_the_hover() {
    let (mut app, _) = app();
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
    // Type painted with a gradient is rasterized, and its picture is drawn in the fallback font.
    app.run("text.create", json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})).unwrap();
    let r = app.run("css.exportFile", json!({"path": "/tmp/site/site.css", "scope": "all", "rasterize": true})).unwrap();
    let notes = crate::io::notes_of(&r);
    assert_eq!(notes.len(), 2, "{r}");
    assert_eq!(app.ui.status, format!("Exported /tmp/site/site.css with 2 notes: {}", notes[0]));
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)));
}
