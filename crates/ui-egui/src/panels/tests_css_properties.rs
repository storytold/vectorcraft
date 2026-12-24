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

/// The accessible name of the code view.
const CODE: &str = "CSS code";

type Log = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// An app with a selected red 30 × 20 rectangle; files written go to the log.
fn app() -> (VectorcraftApp, Log) {
    let log = Log::default();
    let l = log.clone();
    let created = log.clone();
    let services = Services {
        write: Some(Box::new(move |path: &str, bytes: &[u8]| {
            l.lock().unwrap().push((path.to_string(), bytes.to_vec()));
            Ok(())
        })),
        write_new: Some(Arc::new(move |path, bytes| {
            created.lock().unwrap().push((path.to_string(), bytes.to_vec()));
            Ok(true)
        })),
        ..Services::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    (app, log)
}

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

/// A picture that is there already beside the style sheet is asked about before anything is written.
#[test]
fn export_asks_before_replacing_a_picture_that_is_there() {
    let (app, log) = app();
    let mut app = crate::testing::windowed(app);
    let png = std::path::Path::new("/tmp/site").join("star.png").to_string_lossy().into_owned();
    let there = ["/tmp/site/site.css".to_string(), png.clone()];
    app.services.exists = Some(std::sync::Arc::new(move |p: &str| there.iter().any(|t| t == p)));
    app.run("shape.star", json!({"cx": 100, "cy": 50, "radius1": 30, "radius2": 15})).unwrap();
    for proceed in [false, true] {
        let r = app.run("css.exportFile", json!({"path": "/tmp/site/site.css", "scope": "all", "rasterize": true})).unwrap();
        assert_eq!(r["pending"], crate::dialogs::confirm::REPLACE_FILES, "{r}");
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec!["/tmp/site/site.css".into(), png.clone()]));
        crate::tests::picks::answer_replace(&mut app, proceed);
        assert_eq!(log.lock().unwrap().len(), if proceed { 2 } else { 0 });
    }
}

/// Explicit paths need confirmation even when the stylesheet has no companion images.
#[test]
fn explicit_css_paths_ask_without_images_and_preserve_failures() {
    for (exists, proceed, fails) in [(true, false, false), (true, true, false), (false, true, false), (true, true, true)] {
        let (app, log) = app();
        let mut app = crate::testing::windowed(app);
        app.services.exists = Some(std::sync::Arc::new(move |_| exists));
        if fails {
            app.services.write = Some(Box::new(|_, _| Err("write refused".into())));
        }
        let r = app.run("css.exportFile", json!({"path": "/tmp/style.css"})).unwrap();
        if exists {
            assert_eq!(r["pending"], crate::dialogs::confirm::REPLACE_FILES);
            assert!(log.lock().unwrap().is_empty(), "no write before confirmation");
            crate::tests::picks::answer_replace(&mut app, proceed);
        } else {
            assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
        }
        if fails {
            assert!(app.ui.status.contains("write refused"), "{}", app.ui.status);
        } else {
            assert_eq!(!log.lock().unwrap().is_empty(), !exists || proceed);
        }
    }
}

/// A save picker already asks about the sheet, so only companion pictures need another question.
#[test]
fn a_picked_stylesheet_is_not_asked_about_again() {
    let (app, log) = app();
    let mut app = crate::testing::windowed(app);
    let picker = crate::tests::picks::scripted(&mut app);
    app.services.exists = Some(std::sync::Arc::new(|_| true));
    assert_eq!(app.run("css.exportFile", json!({})).unwrap()["pending"], "fileDialog");
    picker.answer_saved("/tmp/style.css", None);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
    assert_eq!(log.lock().unwrap().len(), 1, "the picked sheet is written");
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

/// The picked sheet is approved if present; one appearing during the picture question needs approval.
#[test]
fn a_picked_stylesheet_appearing_during_confirmation_is_checked() {
    for (existing, outcome) in [(false, "cancel"), (false, "accept"), (false, "fail"), (true, "accept")] {
        let (app, log) = app();
        let mut app = crate::testing::windowed(app);
        app.run("shape.star", json!({"cx": 100, "cy": 50, "radius1": 30, "radius2": 15})).unwrap();
        let picker = crate::tests::picks::scripted(&mut app);
        let late = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(existing));
        let exists = late.clone();
        app.services.exists = Some(std::sync::Arc::new(move |p: &str| p.ends_with("star.png") || exists.load(std::sync::atomic::Ordering::SeqCst)));
        app.run("css.exportFile", json!({"scope": "all", "rasterize": true})).unwrap();
        picker.answer_saved("/tmp/site/site.css", None);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        assert!(crate::dialogs::confirm::open_replace_files(&app).unwrap().iter().all(|p| p.ends_with("star.png")));
        late.store(true, std::sync::atomic::Ordering::SeqCst);
        crate::tests::picks::answer_replace(&mut app, true);
        if !existing {
            assert!(log.lock().unwrap().is_empty());
            assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec!["/tmp/site/site.css".to_string()]));
            if outcome == "fail" {
                app.services.write = Some(Box::new(|_, _| Err("write refused".into())));
            }
            crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        } else {
            assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
        }
        if outcome == "accept" {
            let paths: Vec<std::path::PathBuf> = log.lock().unwrap().iter().map(|(path, _)| path.into()).collect();
            assert_eq!(paths, [std::path::PathBuf::from("/tmp/site/site.css"), std::path::Path::new("/tmp/site").join("star.png")]);
        } else {
            assert!(log.lock().unwrap().is_empty());
        }
        if outcome == "fail" {
            assert!(app.ui.status.contains("write refused"), "{}", app.ui.status);
        }
    }
}

/// The stylesheet and a raster image cannot share a destination, even before it exists.
#[test]
fn css_exports_reject_duplicate_destination_identities() {
    for existing in [false, true] {
        let (app, log) = app();
        let mut app = crate::testing::windowed(app);
        app.services.exists = Some(Arc::new(move |_| existing));
        app.run("shape.star", json!({"cx": 100, "cy": 50, "radius1": 30, "radius2": 15})).unwrap();
        let error = app.run("css.exportFile", json!({"path": "/tmp/site/star.png", "scope": "all", "rasterize": true})).unwrap_err();
        assert!(error.contains("same file") && error.contains("star.png"), "{error}");
        assert!(log.lock().unwrap().is_empty());
        assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
    }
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
