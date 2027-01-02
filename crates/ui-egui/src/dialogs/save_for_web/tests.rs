//! Save for Web (Legacy), driven through the hosted dialog and its pump as an agent drives it.

use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::dialog::{DialogId, StackDialog};
use craft::ui::patterns::form_dialogs::HostedSaveForWeb;
use craft::ui::shell::WindowDialogs;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::dialogs::tests_export::{answer_saves, save_panel};
use crate::{Services, VectorcraftApp};

include!("../../tests/support/dialogs/save_for_web/tests.rs");

/// The dialog's options and its colour table give every setting the engine has but the output settings, which
/// [`export_of`] adds: Save and Done lose none.
#[test]
fn the_dialog_gives_every_engine_setting() {
    let engine = WebSettings { include_artboard_fill: false, ..WebSettings::default() };
    let given = settings_of(None, &options_of(&engine, None), &serde_json::to_value(&engine.color_table).unwrap(), None);
    let settings = engine.to_json();
    let missing: Vec<&String> = settings.as_object().unwrap().keys().filter(|key| given.get(key.as_str()).is_none()).collect();
    assert_eq!(missing, ["outputSettings"], "missing from {given}");
    assert_eq!(given["includeArtboardFill"], false, "the value is the engine's, not the dialog's default");
}

#[test]
fn opens_on_the_artboard_tools_active_artboard_and_exports_it() {
    let mut outputs = Vec::new();
    for remembered in [false, true] {
        let dir = vectorcraft_testkit::temp_dir(if remembered { "sfw-active-remembered" } else { "sfw-active-default" });
        let mut app = two_artboards(&dir);
        if remembered {
            app.run("webExport.settings", json!({"artboard": 0, "quality": 70})).unwrap();
        }
        app.run("tool.select", json!({"tool": "artboard"})).unwrap();
        app.run("tool.setOption", json!({"key": "active", "value": 1})).unwrap();
        assert_eq!(app.view().unwrap().artboard, 1);
        app.run("file.saveForWeb", json!({})).unwrap();
        let initial = fields(&app)["artboard"].clone();
        set(&mut app, "format", json!("png24"));
        frame(&mut app);
        save(&mut app);
        let image = pixels(dir.join("Untitled-1.png"));
        outputs.push((remembered, initial, image.dimensions(), image.get_pixel(8, 8).0));
    }
    assert_eq!(outputs, [(false, json!(1), (32, 24), [0, 0, 255, 255]), (true, json!(1), (32, 24), [0, 0, 255, 255]),]);
}

/// The preview and saved pixels follow the chosen artboard, including an Original refresh after a trim toggle.
#[test]
fn explicit_artboard_changes_update_the_preview_and_saved_pixels() {
    let dir = vectorcraft_testkit::temp_dir("sfw-explicit-artboard");
    let mut app = two_artboards(&dir);
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app.run("tool.setOption", json!({"key": "active", "value": 1})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    for (index, size, color) in [(0, (60, 40), [255, 0, 0, 255]), (1, (32, 24), [0, 0, 255, 255])] {
        set(&mut app, "artboard", json!(index));
        settle(&mut app);
        let render = match &app.web_export.render {
            Some((_, Ok(r))) => r.clone(),
            other => panic!("the pane pictures are rendered again for artboard {index}: {:?}", other.as_ref().map(|(k, _)| k)),
        };
        assert_eq!((render.width, render.height), (size.0, size.1), "artboard {index}");
        assert!(render.rgba.as_chunks::<4>().0.iter().all(|pixel| *pixel == color));
        // Save through the same dialog: the file holds the pixels the panes were made from.
        save(&mut app);
        let image = pixels(dir.join("Untitled-1.png"));
        assert_eq!(image.dimensions(), size);
        assert_eq!(image.as_raw(), &render.rgba);
        if index == 0 {
            app.run("file.saveForWeb", json!({})).unwrap();
        }
    }

    with_trim_inner_lobes(false, || {
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "view", json!("twoUp"));
        set(&mut app, "artboard", json!(0));
        settle(&mut app);
        assert!(!app.web_export.variants.is_empty());
        set(&mut app, "view", json!("original"));
        set(&mut app, "artboard", json!(1));
        with_trim_inner_lobes(true, || settle(&mut app));
        let (_, render) = app.web_export.render.as_ref().unwrap();
        let render = render.as_ref().unwrap();
        assert_eq!((render.width, render.height), (32, 24));
        assert!(render.rgba.as_chunks::<4>().0.iter().all(|pixel| *pixel == [0, 0, 255, 255]));
        assert_eq!(app.web_export.original.unwrap().size, egui::vec2(32.0, 24.0));
    });
}

#[test]
fn save_remembers_and_writes_and_done_only_remembers() {
    let dir = vectorcraft_testkit::temp_dir("sfw-save");
    let (mut app, _) = app(&dir, false);
    app.run("file.saveForWeb", json!({})).unwrap();
    // A preset field loads the preset; the keys set after it win.
    set(&mut app, "preset", json!("JPEG, quality 50"));
    frame(&mut app);
    assert_eq!(fields(&app)["quality"].as_f64(), Some(50.0));
    set(&mut app, "quality", json!(70));
    save(&mut app);
    let path = dir.join("Untitled-1.jpg");
    assert!(std::fs::read(&path).unwrap().starts_with(&[0xFF, 0xD8]));
    assert_eq!(app.session.last_web_settings().quality, 70, "remembered");
    // It reopens on them; Done remembers without writing.
    app.run("file.saveForWeb", json!({})).unwrap();
    assert_eq!(fields(&app)["quality"].as_f64(), Some(70.0));
    set(&mut app, "format", json!("png24"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.session.last_web_settings().format, vectorcraft_engine::cmd::webexport::WebFormat::Png24);
    assert!(!dir.join("Untitled-1.png").exists());
    // Bad settings keep the dialog open, with nothing written and the reason in the status line.
    app.run("file.saveForWeb", json!({})).unwrap();
    app.web_export.table = json!({"locked": ["nope"]});
    app.status("");
    confirm(&mut app);
    assert!(is_open(&app));
    assert!(!app.ui.status.is_empty(), "the reason shows in the status line");
    assert!(!dir.join("Untitled-1.png").exists());
}

/// The panes and the saved file show the artboard's background color, and the remembered
/// `includeArtboardFill: false` leaves it out of both.
#[test]
fn the_panes_and_the_file_follow_the_remembered_artboard_fill() {
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill");
    let (mut app, _) = app(&dir, false);
    app.run("artboard.setProps", json!({"index": 0, "color": "#0000ff"})).unwrap();
    for (include, corner) in [(true, [0, 0, 255, 255]), (false, [0, 0, 0, 0])] {
        app.run("webExport.settings", json!({"format": "png24", "includeArtboardFill": include})).unwrap();
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "view", json!("twoUp"));
        settle(&mut app);
        assert!(!app.web_export.variants.is_empty(), "the panes asked for their pictures");
        let (_, render) = app.web_export.render.as_ref().unwrap();
        assert_eq!(render.as_ref().unwrap().rgba[..4], corner, "panes, includeArtboardFill {include}");
        save(&mut app);
        let path = dir.join("Untitled-1.png");
        assert_eq!(pixels(&path).get_pixel(0, 0).0, corner, "file, includeArtboardFill {include}");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(app.session.last_web_settings().include_artboard_fill, include, "remembered");
    }
}

/// The panes show the rendering the dialog opened with, and an image of another size is rendered for itself.
#[test]
fn the_panes_show_the_rendering_the_dialog_opened_with() {
    let dir = vectorcraft_testkit::temp_dir("sfw-one-rendering");
    let (mut app, _) = app(&dir, false);
    // No other rendering has this key.
    let rendering = |app: &VectorcraftApp| app.web_export.render.as_ref().expect("the dialog has a rendering").0.clone();
    app.run("file.saveForWeb", json!({})).unwrap();
    let opened = rendering(&app);
    set(&mut app, "view", json!("twoUp"));
    settle(&mut app);
    assert!(!app.web_export.variants.is_empty(), "the panes asked for their pictures");
    assert_eq!(rendering(&app), opened);
    set(&mut app, "percent", json!(50));
    settle(&mut app);
    assert_ne!(rendering(&app), opened);
}

/// A rendering that lacks a CMYK image, for want of memory for its inks, is made again while the dialog shows it. The panes
/// get another picture only once it looks different.
#[test]
fn a_rendering_without_an_image_is_made_again() {
    use vectorcraft_doc::cmyk::with_image_room;

    let dir = vectorcraft_testkit::temp_dir("sfw-rendered-again");
    let (mut app, _) = app(&dir, false);
    crate::testing::add_cmyk_photo(&mut app, [0, 191, 53, 67]);
    // The rendering the dialog has at this hour, with the key its panes go by, and how often it was made.
    let shown = |app: &mut VectorcraftApp, hour: u32| {
        let ctx = app.ui_ctx.clone().unwrap();
        let raw = egui::RawInput { time: Some(f64::from(hour) * 3600.0), ..Default::default() };
        crate::testing::part_frame(app, &ctx, raw, |_, _| {});
        settle(app);
        let Some((key, Ok(render))) = &app.web_export.render else { panic!("the dialog has a rendering") };
        (key.clone(), render.clone(), app.web_export.rendered.as_ref().unwrap().tries)
    };
    let without = with_image_room(1, || {
        app.run("file.saveForWeb", json!({})).unwrap();
        let first = shown(&mut app, 0);
        let again = shown(&mut app, 1);
        assert_eq!((again.0, again.2), (first.0.clone(), first.2 + 1), "it is made again and looks the same");
        first
    });
    // It can't be made for an artboard that the document doesn't have.
    let settings = app.web_export.rendered.as_ref().unwrap().settings.clone();
    app.web_export.rendered.as_mut().unwrap().settings.artboard = Some(99);
    let failed = shown(&mut app, 2);
    assert_eq!((failed.0, failed.2), (without.0.clone(), without.2 + 2), "one that can't be made leaves the one shown");
    assert!(failed.1.rgba == without.1.rgba);
    app.web_export.rendered.as_mut().unwrap().settings = settings;
    let with = shown(&mut app, 3);
    assert!(with.1.rgba != without.1.rgba, "it is made again with the image");
    assert_ne!(with.0, without.0, "which the panes take");
    assert!(app.web_export.original.is_some(), "and the Original pane");
    let kept = shown(&mut app, 4);
    assert_eq!((kept.0, kept.2), (with.0, with.2), "it stays");
}

/// A rendering that gains its image keeps a size result measured with the image and drops one measured without it.
#[test]
fn a_recovered_rendering_keeps_a_size_result_measured_with_the_image() {
    use vectorcraft_doc::cmyk::with_image_room;

    let dir = vectorcraft_testkit::temp_dir("sfw-size-result-after-retry");
    let shown = |app: &VectorcraftApp| {
        let Some((_, Ok(render))) = &app.web_export.render else { panic!("the dialog has a rendering") };
        render.clone()
    };
    for (has_image, ink) in [(true, [0, 163, 29, 61]), (false, [0, 173, 47, 79])] {
        let (mut app, _) = app(&dir, false);
        crate::testing::add_cmyk_photo(&mut app, ink);
        let without = with_image_room(1, || {
            app.run("file.saveForWeb", json!({})).unwrap();
            settle(&mut app);
            shown(&app)
        });
        let search = |app: &mut VectorcraftApp| {
            set(app, "optimizeOpen", json!(true));
            settle(app);
            set(app, "optimizeStart", json!("current"));
            set(app, "optimizeK", json!(64));
            set(app, "optimizeGo", json!(true));
            settle(app);
        };
        if has_image {
            search(&mut app);
        } else {
            with_image_room(1, || search(&mut app));
        }
        assert_eq!(shown(&app).rgba, without.rgba, "the panes still lack the image");
        let result = app.web_export.optimized.clone().expect("the search measured a size");

        let ctx = app.ui_ctx.clone().unwrap();
        let raw = egui::RawInput { time: Some(3600.0), ..Default::default() };
        crate::testing::part_frame(&mut app, &ctx, raw, |_, _| {});
        settle(&mut app);
        assert_ne!(shown(&app).rgba, without.rgba, "the panes gain the image");
        assert_eq!(app.web_export.optimized, has_image.then_some(result));
    }
}

/// A dialog that is closed while its rendering lacks a CMYK image, for want of memory for its inks, and opened again once
/// there is memory shows the image at once: the panes and the Original pane take no picture of the rendering before.
#[test]
fn a_dialog_opened_again_shows_the_image_it_lacked() {
    let dir = vectorcraft_testkit::temp_dir("sfw-opened-again");
    let (mut app, _) = app(&dir, false);
    crate::testing::add_cmyk_photo(&mut app, [0, 179, 41, 73]);
    // The rendering of a dialog opened now, with the key its pictures go by.
    let opened = |app: &mut VectorcraftApp| {
        app.run("file.saveForWeb", json!({})).unwrap();
        settle(app);
        let Some((key, Ok(render))) = &app.web_export.render else { panic!("the dialog has a rendering") };
        (key.clone(), render.clone())
    };
    let close = |app: &mut VectorcraftApp| {
        let (ctx, id) = (app.ui_ctx().clone().unwrap(), id(app));
        host(app).with(|h| h.cancel_by_id(&ctx, id));
        settle(app);
        assert!(!is_open(app) && app.web_export.render.is_none());
    };
    let without = vectorcraft_doc::cmyk::with_image_room(1, || opened(&mut app));
    close(&mut app);
    let with = opened(&mut app);
    assert!(with.1.rgba != without.1.rgba, "it has the image");
    assert_ne!(with.0, without.0, "so its pictures are others");

    close(&mut app);
    let doc = &app.session.active().unwrap().doc;
    let files: Vec<_> = doc.images.values().map(|blob| blob.bytes.clone()).collect();
    vectorcraft_render::forget_closed_images(&files);
    let without_again = vectorcraft_doc::cmyk::with_image_room(1, || opened(&mut app));
    assert_eq!(without_again.1.rgba, without.1.rgba, "the image is missing again");
    assert_ne!(without_again.0, with.0, "the previous pictures had the image");
}

/// The Original view asks for no encodes, and its picture still follows Include Artboard Fill.
#[test]
fn the_original_view_follows_the_artboard_fill() {
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill-original");
    let (mut app, _) = app(&dir, false);
    app.run("artboard.setProps", json!({"index": 0, "color": "#0000ff"})).unwrap();
    app.run("webExport.settings", json!({"format": "png24", "includeArtboardFill": true})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "view", json!("original"));
    settle(&mut app);
    for (include, corner) in [(false, [0, 0, 0, 0]), (true, [0, 0, 255, 255])] {
        set(&mut app, "includeArtboardFill", json!(include));
        settle(&mut app);
        let (_, render) = app.web_export.render.as_ref().unwrap();
        assert_eq!(render.as_ref().unwrap().rgba[..4], corner, "includeArtboardFill {include}");
        assert!(app.web_export.original.is_some(), "the Original pane has the new picture");
    }
}

/// A preset picked in the dialog puts its own artboard fill and transparency dither in the panes, the
/// saved file and the remembered settings: the file is the one `document.exportForWeb` writes with
/// the preset.
#[test]
fn a_picked_preset_exports_its_artboard_fill_and_transparency_dither() {
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill-preset");
    let (mut app, _) = app(&dir, false);
    app.run("artboard.setProps", json!({"index": 0, "color": "#0000ff"})).unwrap();
    app.run("webExport.settings", json!({"format": "gif", "transparencyDither": "none", "includeArtboardFill": true})).unwrap();
    app.run(
        "webExport.presets.save",
        json!({"name": "No fill", "transparencyDither": "diffusion", "transparencyDitherAmount": 42, "includeArtboardFill": false}),
    )
    .unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    assert_eq!(fields(&app)["includeArtboardFill"], true, "the dialog opens on the remembered value");
    set(&mut app, "preset", json!("No fill"));
    let picked = fields(&app);
    assert_eq!(picked["includeArtboardFill"], false);
    assert_eq!(picked["transparencyDither"], "diffusion");
    assert_eq!(picked["transparencyDitherAmount"], 42);
    set(&mut app, "view", json!("twoUp"));
    settle(&mut app);
    let (_, render) = app.web_export.render.as_ref().unwrap();
    assert_eq!(render.as_ref().unwrap().rgba[..4], [0, 0, 0, 0], "the panes have no background color");
    save(&mut app);
    let written = std::fs::read(dir.join("Untitled-1.gif")).unwrap();
    let expected = app.session.execute("document.exportForWeb", &json!({"preset": "No fill"})).unwrap();
    assert_eq!(expected["files"][0]["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode), Some(written));
    let remembered = app.session.last_web_settings();
    assert!(!remembered.include_artboard_fill, "remembered");
    assert_eq!((remembered.transparency_dither.id(), remembered.transparency_dither_amount), ("diffusion", 42));
}

/// The panes and the saved file draw pure CMYK black as Appearance of Black › Printing / Exporting
/// says. A change of that preference while the dialog is open draws the panes and the Original
/// picture again and drops the Optimize to File Size result.
#[test]
fn the_panes_and_the_file_follow_the_black_output_preference() {
    let dir = vectorcraft_testkit::temp_dir("sfw-black-output");
    let (mut app, _) = app(&dir, false);
    app.run("file.new", json!({"width": 60, "height": 40, "colorMode": "cmyk", "name": "Black"})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    app.run("webExport.settings", json!({"format": "png24"})).unwrap();
    let pane = |app: &VectorcraftApp| {
        let (_, render) = app.web_export.render.as_ref().unwrap();
        render.as_ref().unwrap().rgba[..3] == [0, 0, 0]
    };
    for (value, rich) in [("accurate", false), ("rich", true)] {
        app.run("prefs.set", json!({"key": "blackOutput", "value": value})).unwrap();
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "view", json!("twoUp"));
        settle(&mut app);
        assert_eq!(pane(&app), rich, "panes, {value}");
        save(&mut app);
        let path = dir.join("Black.png");
        assert_eq!(pixels(&path).get_pixel(30, 20).0[..3] == [0, 0, 0], rich, "file, {value}");
        std::fs::remove_file(&path).unwrap();
    }

    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "view", json!("twoUp"));
    settle(&mut app);
    assert!(pane(&app));
    app.web_export.optimized = Some(json!({"art": art_key(&app)}));
    frame(&mut app);
    assert!(app.web_export.optimized.is_some(), "the result holds for the art it measured");
    app.run("prefs.set", json!({"key": "blackOutput", "value": "accurate"})).unwrap();
    frame(&mut app);
    assert!(!pane(&app), "the open dialog's panes follow the preference");
    assert!(app.web_export.original.is_some(), "the Original pane has the new picture");
    assert!(app.web_export.optimized.is_none(), "the size measured with the other black is dropped");
}

/// The dialog's image and slices hold the brush art of a placed file that has not been read when the
/// dialog opens, as the files Save writes do.
#[test]
fn opening_holds_the_brush_art_of_a_placed_file_not_read_yet() {
    use vectorcraft_color::{Color, Paint};
    // The file: a line drawn with a 20 pt nib, placed by its bounds, which are 1 pt wide.
    let mut file = Document::new(100.0, 100.0);
    let mut lib = vectorcraft_brush::library(&file);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    nib.size = 20.0;
    vectorcraft_brush::store(&mut file, &lib);
    let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = craft_geom::shapes::line(craft_geom::Point::new(50.0, 40.0), craft_geom::Point::new(50.0, 60.0));
    let (id, layer) = (file.alloc_id(), file.layers[0].id);
    file.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, line, look)).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("sfw-placed-nib");
    let path = dir.join("nib.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&file)).unwrap();

    let (mut app, _) = app(&dir, false);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("file.place", json!({"path": path.to_string_lossy(), "at": [200, 150], "crop": "bounding"})).unwrap();
    app.run("object.slice.create", json!({"x": 198, "y": 148, "width": 4, "height": 4})).unwrap();
    app.run("object.slice.clipToArtboard", json!({"on": false})).unwrap();
    // Placing the file read it. Preparing the document with previews only lets the read go.
    let doc = app.session.active().unwrap().doc.clone();
    drop(vectorcraft_doc::placed_document::with_previews(|| doc.with_placed_art().into_owned()));
    assert!(vectorcraft_render::encode::output_bounds(&doc).unwrap().x0 > 195.0, "only the line's box is measured");

    // The nib paints 10 pt to each side of the line, from 130 to 170 pt down.
    let covered = web_slices(&mut app).iter().map(|s| s.rect).reduce(egui::Rect::union).unwrap();
    let nib = egui::Rect::from_min_max(egui::pos2(190.0, 130.0), egui::pos2(210.0, 170.0));
    assert!((covered.min - nib.min).length() < 1.0 && (covered.max - nib.max).length() < 1.0, "{covered:?}");
    let natural = WebSettings { clip_to_artboard: false, ..WebSettings::default() };
    let (_, image) = render_for(&mut app, &natural).unwrap();
    assert!(image.width.abs_diff(20) <= 1 && image.height.abs_diff(40) <= 1, "{} × {}", image.width, image.height);
}

/// The slices the dialog opens with are those of the art in its image. While the Dimension tool waits
/// for its second point, both are made from the type laid out in the fonts now, and the open document
/// stays.
#[test]
fn opening_has_the_slices_of_type_laid_out_in_the_fonts_now_between_a_tools_clicks() {
    use vectorcraft_doc::{NodeId, NodeKind, TextKind};
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_engine::tools::{PointerEvent, PointerKind};
    let dir = vectorcraft_testkit::TempDir::new("sfw-slices-fonts");
    let (mut app, _) = app(&dir, false);
    app.run("file.new", json!({"width": 600, "height": 600})).unwrap();
    let area = json!({"width": 170, "height": 40, "fit": "autoHeight"});
    let story = json!({"x": 10, "y": 10, "text": "word ".repeat(40), "size": 13, "area": area});
    let id = NodeId(app.run("text.create", story).unwrap()["id"].as_u64().unwrap());
    app.run("object.slice.create", json!({"x": 20, "y": 20, "width": 30, "height": 20})).unwrap();
    app.run("object.slice.clipToArtboard", json!({"on": false})).unwrap();
    let natural = WebSettings { clip_to_artboard: false, ..WebSettings::default() };
    let covered = |slices: &[WebSlice]| slices.iter().map(|s| s.rect).reduce(egui::Rect::union).unwrap();
    let (laid_out, image) = (covered(&web_slices(&mut app)), render_for(&mut app, &natural).unwrap().1);

    let view = ViewInfo::default();
    app.session.select_tool("dimension", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 400.0, 400.0), view).unwrap();
    }
    assert!(app.session.tool_busy(), "the first point waits for the second");
    // A frame as other fonts sized it, too short for the lines. The slices cover the letters drawn, not the frame.
    let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    if let Some(NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind)
        && let TextKind::Area { frame } = &mut text.kind
    {
        let b = frame.bounds().unwrap();
        let sized = craft_geom::Rect::new(b.x0, b.y0, b.x1, b.y0 + 40.0);
        *frame = craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&sized, 0.1));
        text.cached_bounds = Some(sized);
    }
    doc.type_measured.set(0);
    let open = app.session.doc().unwrap().doc.clone();
    let bottom = vectorcraft_render::encode::slice_layout(&open).iter().map(|a| a.rect.y1).fold(0.0, f64::max);
    assert!(bottom < f64::from(laid_out.max.y) - 50.0, "the open document has the other fonts' frame: {bottom} and {laid_out:?}");

    let now = covered(&web_slices(&mut app));
    let drawn = render_for(&mut app, &natural).unwrap().1;
    assert_eq!((drawn.width, drawn.height), (image.width, image.height));
    assert!((now.min - laid_out.min).length() < 0.01 && (now.max - laid_out.max).length() < 0.01, "{now:?} is not {laid_out:?}");
    assert!(app.session.tool_busy() && Arc::ptr_eq(&app.session.doc().unwrap().doc, &open), "the open document was replaced");
}

#[test]
fn preview_in_browser_stays_in_its_folder_and_is_the_persons_to_open() {
    // The document title "../..", joined from its two steps.
    let parents = ["..", ".."].join("/");
    for (title, name) in
        [("Poster", "Poster"), (parents.as_str(), "Untitled"), ("..", "Untitled"), ("a/..", "Untitled"), ("..\\x", "Untitled"), (" ", "Untitled")]
    {
        assert_eq!(preview_folders::preview_name(title), name, "{title}");
    }
    // A name some system does not allow is made valid, and a valid one with a dot stays whole.
    for (title, name) in [("project.v2", "project.v2"), ("project.v2?", "project.v2-"), ("nul", "nul-"), ("project. ", "project")] {
        assert_eq!(preview_folders::preview_name(title), name, "{title}");
    }
    let dir = vectorcraft_testkit::temp_dir("sfw-browser-automation");
    let (mut app, _) = app(&dir, false);
    app.ui.answering_control = true;
    assert!(app.run("file.saveForWeb.browser", json!({"format": "jpg"})).unwrap_err().contains("opens another app"));
    app.ui.answering_control = false;
    assert!(opened(&mut app).is_empty());
}

/// A preview whose export fails opens nothing and removes the folder made for it.
#[test]
fn a_failed_browser_preview_removes_its_folder() {
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-failed");
    preview_folders::TEST_TMP.set(Some(tmp.clone()));
    let (mut app, _) = app(&tmp, false);
    assert!(app.run("file.saveForWeb.browser", json!({"format": "bogus"})).is_err());
    assert!(opened(&mut app).is_empty());
    let left: Vec<_> =
        std::fs::read_dir(tmp.join("VectorCraft Save for Web")).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
}

/// Making a preview's folder removes the preview folders in its root that are `keep` old or
/// older, and keeps younger ones.
#[test]
fn a_browser_preview_removes_old_previews() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-old").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let earlier = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    std::fs::create_dir_all(format!("{earlier}/images")).unwrap();
    std::fs::write(format!("{earlier}/images/Untitled-1.gif"), b"GIF89a").unwrap();
    std::fs::write(root.join("Untitled-1.html"), b"<html>").unwrap();
    // The folder and the page are younger than an hour, so both stay.
    let kept = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    assert!(std::path::Path::new(&earlier).exists() && root.join("Untitled-1.html").exists());
    // With a `keep` of zero every entry is old enough: both preview folders go, and the page, which
    // no preview made, stays beside the new folder.
    let next = preview_folders::preview_folder(&root, std::time::Duration::ZERO).unwrap();
    assert!(!std::path::Path::new(&earlier).exists() && !std::path::Path::new(&kept).exists() && root.join("Untitled-1.html").exists());
    assert!(std::path::Path::new(&next).is_dir());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
}

/// Old entries of the root that aren't preview folders stay: a file, folders whose names aren't
/// `<digits>-<digits>`, and a file with a preview folder's name.
#[test]
fn a_browser_preview_removes_only_preview_folders() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-filter").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let earlier = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    let folders = ["notes", "12-", "-3", "12-3a", "a12-3", "12_3"];
    for name in folders {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let files = ["Untitled-1.html", "12-3"];
    for name in files {
        std::fs::write(root.join(name), b"kept").unwrap();
    }
    let next = preview_folders::preview_folder(&root, std::time::Duration::ZERO).unwrap();
    assert!(!std::path::Path::new(&earlier).exists() && std::path::Path::new(&next).is_dir());
    for name in folders {
        assert!(root.join(name).is_dir(), "{name}");
    }
    for name in files {
        assert_eq!(std::fs::read(root.join(name)).unwrap(), b"kept", "{name}");
    }
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), folders.len() + files.len() + 1);
}

/// When `VectorCraft Save for Web` in the temporary folder is a file, the preview goes to a new
/// folder of its own in the temporary folder, and the file stays as it was.
#[test]
fn a_browser_preview_goes_beside_a_root_that_is_not_a_folder() {
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-file-root");
    let root = tmp.join("VectorCraft Save for Web");
    std::fs::write(&root, b"a file").unwrap();
    let keep = std::time::Duration::ZERO;
    let e = preview_folders::preview_folder(&root, keep).unwrap_err();
    assert!(e.ends_with(": it is not a folder"), "{e}");
    let dir = preview_folders::preview_folder_in(&tmp, keep).unwrap();
    let dir = std::path::Path::new(&dir);
    assert!(dir.is_dir() && dir.parent() == Some(tmp.as_path()), "{}", dir.display());
    assert!(dir.file_name().unwrap().to_string_lossy().starts_with("VectorCraft Save for Web "), "{}", dir.display());
    assert_eq!(std::fs::read(&root).unwrap(), b"a file");
}

/// Outside Windows a `\` is a character of a folder's name, so the path names the folder made.
#[cfg(not(windows))]
#[test]
fn a_browser_preview_goes_in_a_temp_folder_with_a_backslash_in_its_name() {
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-backslash").join("a\\b");
    std::fs::create_dir(&tmp).unwrap();
    let dir = preview_folders::preview_folder_in(&tmp, std::time::Duration::ZERO).unwrap();
    assert!(std::path::Path::new(&dir).is_dir() && std::path::Path::new(&dir).starts_with(&tmp), "{dir}");
}

/// The folders that previews made beside a root they couldn't use are removed once they are
/// `keep` old, both while the root still can't be used and once it can be used again; younger
/// ones and other entries stay.
#[test]
fn a_browser_preview_removes_old_folders_made_beside_the_root() {
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-beside-old");
    let root = tmp.join("VectorCraft Save for Web");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::write(&root, b"a file").unwrap();
    let hour = std::time::Duration::from_secs(3600);
    let first = preview_folders::preview_folder_in(&tmp, hour).unwrap();
    let second = preview_folders::preview_folder_in(&tmp, hour).unwrap();
    assert!(std::path::Path::new(&first).is_dir() && std::path::Path::new(&second).is_dir(), "{first} {second}");
    let others = ["VectorCraft Save for Web 7-7", "VectorCraft Save for Web 7-7.html", "VectorCraft Save for Web notes"];
    std::fs::write(tmp.join(others[0]), b"kept").unwrap();
    std::fs::write(tmp.join(others[1]), b"kept").unwrap();
    std::fs::create_dir_all(tmp.join(others[2])).unwrap();
    let third = preview_folders::preview_folder_in(&tmp, std::time::Duration::ZERO).unwrap();
    assert_eq!(std::path::Path::new(&third).parent(), Some(tmp.as_path()), "{third}");
    assert!(!std::path::Path::new(&first).exists() && !std::path::Path::new(&second).exists(), "{first} {second}");
    std::fs::remove_file(&root).unwrap();
    let dir = preview_folders::preview_folder_in(&tmp, std::time::Duration::ZERO).unwrap();
    assert_eq!(std::path::Path::new(&dir).parent(), Some(root.as_path()), "{dir}");
    assert!(!std::path::Path::new(&third).exists(), "{third}");
    for name in others {
        assert!(tmp.join(name).exists(), "{name}");
    }
}

/// The unix mode bits of `path`, not following a link.
#[cfg(unix)]
fn mode(path: impl AsRef<std::path::Path>) -> u32 {
    std::os::unix::fs::MetadataExt::mode(&std::fs::symlink_metadata(path).unwrap()) & 0o777
}

/// A root and a preview folder that a preview makes are open to their owner only (0o700).
#[cfg(unix)]
#[test]
fn a_browser_preview_makes_private_folders() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-private");
    let root = tmp.join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let dir = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    assert_eq!((mode(&root), mode(&dir)), (0o700, 0o700));
    // Beside a root it can't use, too.
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
    let shared = tmp.join("VectorCraft Save for Web");
    let _ = std::fs::remove_dir_all(&shared);
    std::fs::rename(&root, &shared).unwrap();
    let own = preview_folders::preview_folder_in(&tmp, std::time::Duration::from_secs(3600)).unwrap();
    assert_eq!(std::path::Path::new(&own).parent(), Some(tmp.as_path()), "{own}");
    assert_eq!(mode(&own), 0o700);
}

/// A root that is a link is refused: nothing in the folder it points to is removed or added, and
/// the preview goes to a new folder of its own in the temporary folder.
#[cfg(unix)]
#[test]
fn a_browser_preview_refuses_a_linked_root() {
    use std::os::unix::fs::symlink;
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-linked-root");
    let elsewhere = tmp.join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("5-1")).unwrap();
    let root = tmp.join("VectorCraft Save for Web");
    let _ = std::fs::remove_file(&root);
    symlink(&elsewhere, &root).unwrap();
    let keep = std::time::Duration::ZERO;
    let e = preview_folders::preview_folder(&root, keep).unwrap_err();
    assert!(e.ends_with(": it is a link"), "{e}");
    let dir = preview_folders::preview_folder_in(&tmp, keep).unwrap();
    assert_eq!(std::path::Path::new(&dir).parent(), Some(tmp.as_path()));
    let left: Vec<String> = std::fs::read_dir(&elsewhere).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left, ["5-1"]);
}

/// A root that users other than its owner can write to is refused, and the old preview folder in
/// it stays.
#[cfg(unix)]
#[test]
fn a_browser_preview_refuses_a_root_others_can_write_to() {
    use std::os::unix::fs::PermissionsExt;
    let root = vectorcraft_testkit::temp_dir("sfw-browser-shared-root").join("previews");
    let keep = std::time::Duration::ZERO;
    for bits in [0o777, 0o770, 0o703] {
        let _ = std::fs::remove_dir_all(&root);
        let earlier = preview_folders::preview_folder(&root, keep).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(bits)).unwrap();
        let e = preview_folders::preview_folder(&root, keep).unwrap_err();
        assert!(e.ends_with(": other users can write to it"), "{bits:o}: {e}");
        assert!(std::path::Path::new(&earlier).is_dir(), "{bits:o}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "{bits:o}");
    }
}

/// An old link named like a preview folder stays, and so does the folder it points to, with what
/// it holds.
#[cfg(unix)]
#[test]
fn a_browser_preview_leaves_a_link_named_like_a_preview_folder() {
    use std::os::unix::fs::symlink;
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-link-entry");
    let root = tmp.join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let outside = tmp.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("page.html"), b"kept").unwrap();
    preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    symlink(&outside, root.join("9-9")).unwrap();
    preview_folders::preview_folder(&root, std::time::Duration::ZERO).unwrap();
    assert!(std::fs::symlink_metadata(root.join("9-9")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(outside.join("page.html")).unwrap(), b"kept");
}

/// A root and a preview folder that another user owns are refused and left alone. Only root can
/// give a folder to another user, so the test skips itself for other users.
#[cfg(unix)]
#[test]
fn a_browser_preview_leaves_what_another_user_owns() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-other-user").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let keep = std::time::Duration::ZERO;
    let theirs = preview_folders::preview_folder(&root, keep).unwrap();
    let other = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&root).unwrap()) + 1;
    if std::os::unix::fs::chown(&theirs, Some(other), None).is_err() {
        eprintln!("skipped: only root can give a folder to another user");
        return;
    }
    preview_folders::preview_folder(&root, keep).unwrap();
    assert!(std::path::Path::new(&theirs).is_dir());
    std::os::unix::fs::chown(&root, Some(other), None).unwrap();
    let e = preview_folders::preview_folder(&root, keep).unwrap_err();
    assert!(e.ends_with(": it belongs to another user"), "{e}");
}

/// A folder that an earlier process with the same id left, younger than `keep`, is not reused:
/// the preview makes a new, empty one.
#[test]
fn a_browser_preview_skips_a_folder_an_earlier_process_left() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-reused").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let keep = std::time::Duration::from_secs(3600);
    let earlier = preview_folders::preview_folder(&root, keep).unwrap();
    let count: u64 = earlier.rsplit('-').next().unwrap().parse().unwrap();
    // The next 200 names, as an earlier process with the same id would have left them.
    for n in count + 1..=count + 200 {
        let left = root.join(format!("{}-{n}", std::process::id()));
        std::fs::create_dir_all(left.join("images")).unwrap();
        std::fs::write(left.join("Untitled-1.html"), b"<html>").unwrap();
    }
    let next = preview_folders::preview_folder(&root, keep).unwrap();
    assert_ne!(next, earlier);
    assert_eq!(std::fs::read_dir(&next).unwrap().count(), 0, "{next}");
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 202);
}

/// Save for Web reports a missing image when saving, previewing in the browser or optimizing.
#[test]
fn saving_says_in_the_status_bar_when_an_image_could_not_be_decoded() {
    const NOTE: &str = "with 1 note: an image couldn't be decoded and is missing from the picture";
    // A PNG whose header reads but whose pixel data is cut short: the renderer draws nothing for it.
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
    let place = |app: &mut VectorcraftApp| vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({"at": [30, 20]}));
    let dir = vectorcraft_testkit::temp_dir("sfw-undecoded");
    let (mut desktop, _) = app(&dir, false);
    desktop.run("file.saveForWeb", json!({"format": "png24"})).unwrap();
    // The save panel answers on the next poll.
    answer_saves(&mut desktop);
    // The path is last: a note would follow it.
    assert!(desktop.ui.status.starts_with("Saved ") && desktop.ui.status.ends_with(".png"), "{}", desktop.ui.status);
    place(&mut desktop);
    for p in [json!({"format": "png24"}), json!({"format": "jpg", "output": "html"})] {
        desktop.status("");
        desktop.run("file.saveForWeb", p.clone()).unwrap();
        answer_saves(&mut desktop);
        assert!(desktop.ui.status.starts_with("Saved ") && desktop.ui.status.ends_with(NOTE), "{p}: {}", desktop.ui.status);
    }
    desktop.status("");
    desktop.run("file.saveForWeb.browser", json!({"format": "gif"})).unwrap();
    assert!(desktop.ui.status.ends_with(NOTE), "Preview in Browser: {}", desktop.ui.status);
    let warning = NOTE.strip_prefix("with 1 note: ").unwrap();
    desktop.run("file.saveForWeb", json!({})).unwrap();
    settle(&mut desktop);
    set(&mut desktop, "optimizeOpen", json!(true));
    settle(&mut desktop);
    desktop.status("");
    set(&mut desktop, "optimizeK", json!(64));
    set(&mut desktop, "optimizeGo", json!(true));
    settle(&mut desktop);
    assert!(desktop.web_export.optimized.is_some());
    assert_eq!(desktop.ui.status, warning);
    assert_eq!(desktop.ui.status_notes.as_ref().unwrap().1.as_slice(), &[warning]);
    let (mut web, _) = app(&dir, true);
    place(&mut web);
    web.run("file.saveForWeb", json!({"format": "png8"})).unwrap();
    assert!(web.ui.status.ends_with(NOTE), "download: {}", web.ui.status);
}

#[test]
fn optimize_to_file_size_takes_the_settings_that_fit() {
    let dir = vectorcraft_testkit::temp_dir("sfw-optimize");
    let (mut app, _) = app(&dir, false);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("jpeg"));
    set(&mut app, "quality", json!(100));
    set(&mut app, "matte", json!([0x12, 0x34, 0x56]));
    settle(&mut app);
    let full = encoded_bytes(&mut app, json!({"format": "jpg", "quality": 100, "matte": "#123456"}));
    set(&mut app, "optimizeOpen", json!(true));
    settle(&mut app);
    // A size of 0 is refused: the settings and the rows stay.
    let start = fields(&app)["optimizeK"].as_f64();
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let dialog = id(&app);
    assert!(host(&app).with(|h| h.set_json_field(&ctx, dialog, "optimizeK", json!(0))).is_err());
    set(&mut app, "optimizeStart", json!("current"));
    settle(&mut app);
    assert_eq!(fields(&app)["quality"].as_f64(), Some(100.0));
    assert_eq!(fields(&app)["optimizeK"].as_f64(), start);
    assert!(app.web_export.optimized.is_none());
    // OK takes the settings found and closes the rows.
    set(&mut app, "optimizeK", json!(full as f64 * 0.8 / 1024.0));
    set(&mut app, "optimizeGo", json!(true));
    settle(&mut app);
    let found = app.web_export.optimized.clone().expect("the search ran");
    assert_eq!(found["achieved"], json!(true), "{found}");
    let quality = fields(&app)["quality"].as_u64().unwrap();
    assert!(quality < 100, "{found}");
    assert_eq!(app.web_export.matte.as_deref(), Some("#123456"), "the matte of the settings found");
    assert!(fields(&app).get("optimizeK").is_none(), "the rows closed");
    assert!(optimized_result(&app.web_export.optimized, &art_key(&app)).is_some());
    // Save writes the size found.
    save(&mut app);
    let written = std::fs::read(dir.join("Untitled-1.jpg")).unwrap();
    assert_eq!(written.len() as u64, found["bytes"].as_u64().unwrap());
    assert!(written.len() as u64 <= found["targetBytes"].as_u64().unwrap());
    assert_eq!(app.session.last_web_settings().quality as u64, quality);
    // The result drops when the art it measured changes: a new shape, a cleared selection (which
    // decides the slices Save writes, and leaves the revision as it is) or a selected slice.
    let plant = |app: &mut VectorcraftApp| {
        let mut current = found.clone();
        current["art"] = json!(art_key(app));
        app.web_export.optimized = Some(current);
        frame(app);
        assert!(app.web_export.optimized.is_some(), "the result holds for the art it measured");
    };
    app.run("file.saveForWeb", json!({})).unwrap();
    plant(&mut app);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    frame(&mut app);
    assert!(app.web_export.optimized.is_none(), "a new shape drops it");
    plant(&mut app);
    let st = app.session.active_mut().unwrap();
    assert!(!st.selection.objects.is_empty());
    st.selection.objects.clear();
    frame(&mut app);
    assert!(app.web_export.optimized.is_none(), "a cleared selection drops it");
    plant(&mut app);
    let st = app.session.active_mut().unwrap();
    let any = st.doc.layers[0].id;
    st.selection.slices.push(any);
    frame(&mut app);
    assert!(app.web_export.optimized.is_none(), "a selected slice drops it");
}
