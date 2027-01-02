//! File → Place in the app: the Place dialog, files dropped on the window, the loaded place
//! cursor and the Control bar's image details.

use std::sync::Arc;

use egui::{Pos2, vec2};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_testkit::pdf::PdfPage;

use super::picks::{answer_dialog, open_dialogs, poll, scripted};
use crate::VectorcraftApp;
use crate::place::{DropSpot, DropTarget, FontDrop};
use crate::tests_folder::Folder;

include!("../tests/support/tests/place.rs");

#[test]
fn cancelling_browser_place_releases_the_picked_file_buffers() {
    let mut app = app();
    let picker = scripted(&mut app);
    let ctx = window(&app);
    let bytes = png(6, 4, 72.0);
    let undo = app.session.active().unwrap().history.undo.len();
    for name in ["first.png", "second.png"] {
        app.run("file.place", json!({})).unwrap();
        picker.answer_contents(&[(name, &bytes)]);
        crate::file_asks::poll(&mut app);
        assert_eq!(dialog_kind(&app).as_deref(), Some(crate::dialogs::place::KIND));
        assert_eq!(app.place.picked.len(), 1);
        let source = app.place.picked[0].0.clone();
        // Cancelling a replacement file picker leaves the existing Place selection usable.
        app.run("file.place", json!({})).unwrap();
        picker.cancel();
        crate::file_asks::poll(&mut app);
        assert_eq!(app.place.picked[0].0, source);
        dismiss(&mut app);
        crate::place::pump(&mut app, &ctx);
        assert!(app.place.picked.is_empty(), "a cancelled Place selection no longer owns file bytes");
        assert!(app.session.active().unwrap().doc.layers[0].children().unwrap().is_empty());
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }
}

#[test]
fn a_finished_replacement_places_only_its_own_browser_file_before_the_next_pump() {
    for old_ok in [false, true] {
        let mut app = app();
        let picker = scripted(&mut app);
        let ctx = window(&app);
        let old = png(6, 4, 72.0);
        let new = png(8, 5, 72.0);
        app.run("file.place", json!({})).unwrap();
        picker.answer_contents(&[("same.png", &old)]);
        crate::file_asks::poll(&mut app);
        let id = open_dialogs(&app).pop().unwrap().id;
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| {
            if old_ok {
                assert!(host.confirm_by_id(&ctx, id));
            } else {
                assert!(host.cancel_by_id(&ctx, id));
            }
        });
        // Both openings finish before the application takes a Place result.
        app.run("file.place", json!({})).unwrap();
        picker.answer_contents(&[("same.png", &new)]);
        crate::file_asks::poll(&mut app);
        let id = open_dialogs(&app).pop().unwrap().id;
        dialogs.with(|host| {
            host.set_json_field(&ctx, id, "link", json!(false)).unwrap();
            host.set_json_field(&ctx, id, "showImportOptions", json!(false)).unwrap();
            assert!(host.confirm_by_id(&ctx, id));
        });
        crate::place::pump(&mut app, &ctx);
        assert!(app.place.picked.is_empty());
        assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
        let image = selected_image(&app);
        assert!(matches!(&image.kind, NodeKind::Image(im) if (im.width, im.height) == (8, 5)));
        let status = app.ui.status.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        crate::place::pump(&mut app, &ctx);
        assert_eq!(app.ui.status, status, "no earlier result remains to report an error");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }
}

#[test]
fn an_old_place_ok_cannot_consume_a_newer_dialogs_browser_bytes() {
    let mut app = app();
    let picker = scripted(&mut app);
    let ctx = window(&app);
    let bytes = png(6, 4, 72.0);
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("old.png", &bytes)]);
    crate::file_asks::poll(&mut app);
    let id = open_dialogs(&app).pop().unwrap().id;
    assert!(app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id)), "Place closes when its answer is filed");
    assert_ne!(dialog_kind(&app).as_deref(), Some(crate::dialogs::place::KIND));
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("new.png", &bytes)]);
    crate::file_asks::poll(&mut app);
    app.ui.status = "new selection".into();
    crate::place::pump(&mut app, &ctx);
    assert_eq!(app.ui.status, "new selection", "the retired OK reports no stale error");
    assert_eq!(dialog_kind(&app).as_deref(), Some(crate::dialogs::place::KIND));
    assert_eq!(app.place.picked.len(), 1);
    assert_eq!(app.place.picked[0].1.as_slice(), bytes.as_slice());
    assert!(app.session.active().unwrap().doc.layers[0].children().unwrap().is_empty());
    answer(&mut app, &[("link", json!(false)), ("showImportOptions", json!(false))]);
    assert!(app.place.picked.is_empty());
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
}

#[test]
fn an_old_place_cancellation_keeps_a_newer_dialogs_browser_bytes() {
    let mut app = app();
    let picker = scripted(&mut app);
    let ctx = window(&app);
    let bytes = png(6, 4, 72.0);
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("old.png", &bytes)]);
    crate::file_asks::poll(&mut app);
    dismiss(&mut app);
    // Open the replacement before the application pump consumes the previous cancellation.
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("new.png", &bytes)]);
    crate::file_asks::poll(&mut app);
    crate::place::pump(&mut app, &ctx);
    assert_eq!(dialog_kind(&app).as_deref(), Some(crate::dialogs::place::KIND));
    assert_eq!(app.place.picked.len(), 1, "the replacement owns only its own source bytes");
    assert_eq!(app.place.picked[0].1.as_slice(), bytes.as_slice());
    answer(&mut app, &[("link", json!(false)), ("showImportOptions", json!(false))]);
    assert!(app.place.picked.is_empty(), "confirmation transfers the bytes out of the dialog cache");
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1, "the newer file still places");
}

/// A dropped file without a path, as a browser gives it.
#[derive(Debug)]
struct Nameless(Vec<u8>);

impl egui::DroppedFile for Nameless {
    fn path(&self) -> &std::path::Path {
        std::path::Path::new("")
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone())
    }
}

/// Font files dropped on Create Font join its import, over a canvas too. Other files go to the canvas.
#[test]
fn fonts_dropped_on_create_font_join_its_import() {
    let mut app = app();
    app.run("type.createFont", json!({})).unwrap();
    let ctx = window(&app);
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![], &[], false);
    }
    let dialog = ctx.memory(|memory| memory.areas().visible_layer_ids().into_iter().find(|layer| layer.order != egui::Order::Background));
    let dialog = dialog.and_then(|layer| ctx.memory(|memory| memory.area_rect(layer.id))).expect("Create Font shows");
    let folder = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let font_path = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let fonts = ["Inter-Medium.ttf", "SourceSans3-Regular.ttf"].map(font_path);

    frame(&mut app, &ctx, over(dialog), &[&fonts[0], &fonts[1]], false);
    crate::background::wait_lookups(&mut app);
    frame(&mut app, &ctx, vec![], &[], false);
    let import = format!("{:?}", app.ui.font_import);
    assert!(import.contains("Inter-Medium.ttf") && import.contains("SourceSans3-Regular.ttf"), "{import}");
    assert_eq!(app.session.documents().len(), 1, "the fonts were not opened");
    assert_eq!(app.ui.font_import_error, None);

    // A browser tells the size of a file at the drop and reads its bytes later.
    let (opened, fonts) = (crate::services::Inbox::default(), crate::place::FontInbox::default());
    (app.services.inbox, app.services.font_inbox) = (Some(opened.clone()), Some(fonts.clone()));
    let bytes = std::fs::read(folder.join("JetBrainsMono-Regular.ttf")).unwrap();
    let FontDrop::Reads(row) = app.font_drop("JetBrainsMono-Regular.ttf", bytes.len() as f64) else { panic!("Create Font waits for the font") };
    assert_eq!(app.font_drop("Large.ttf", 33.0 * 1024.0 * 1024.0), FontDrop::Refused);
    assert_eq!(app.font_drop("Large.svg", 33.0 * 1024.0 * 1024.0), FontDrop::Other);
    fonts.lock().unwrap().push((row, Some(bytes.clone())));
    // This font was dropped before Create Font opened, so it does not join the import.
    opened.lock().unwrap().push(("Earlier.ttf".into(), bytes));
    app.drain_inbox();
    crate::background::wait_lookups(&mut app);
    let import = format!("{:?}", app.ui.font_import);
    assert!(import.contains(r#""JetBrainsMono-Regular.ttf", "Large.ttf"]"#), "{import}");
    dismiss(&mut app);

    // A drawing dropped with a font opens.
    let dir = Folder::new("ui-create-font-mixed-drop");
    let svg_text = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><rect width="50" height="40"/></svg>"#;
    let svg = dir.file("drawing.svg", svg_text);
    frame(&mut app, &ctx, over(dialog), &[&font_path("SourceSans3-Bold.ttf"), &svg], false);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(svg.as_str()));
    let import = format!("{:?}", app.ui.font_import);
    assert!(import.contains("SourceSans3-Bold.ttf") && !import.contains("drawing.svg"), "{import}");

    // The bytes of files without a name tell a font from a drawing.
    let open = app.session.documents().len();
    let font = std::fs::read(folder.join("JetBrainsMono-Regular.ttf")).unwrap();
    let nameless = [svg_text.to_vec(), font].map(|bytes| Arc::new(Nameless(bytes)) as egui::DroppedFileHandle);
    frame_files(&mut app, &ctx, over(dialog), nameless.into(), false);
    assert_eq!(app.session.documents().len(), open + 1);
    let import = format!("{:?}", app.ui.font_import);
    assert!(import.contains("\"Font\""), "{import}");
    app.ui.font_studio.as_mut().unwrap().open = false;
    assert_ne!(app.drop_target("Closed.ttf", DropSpot::Unknown, false), DropTarget::Open, "a closed Create Font takes no fonts");
    assert_eq!(app.font_drop("Closed.ttf", 1024.0), FontDrop::Other);
}

/// Browser file names are labels, not unique source identities. Both the bytes and the cursor
/// thumbnail must follow each selection through cycling, placement and discarding another file.
#[test]
fn browser_place_keeps_same_named_files_and_their_cursor_thumbnails_distinct() {
    let mut app = app();
    let ctx = window(&app);
    let picker = scripted(&mut app);
    let (a, b) = (png(8, 5, 72.0), png(3, 2, 72.0));
    let load = |app: &mut VectorcraftApp| {
        app.run("file.place", json!({})).unwrap();
        picker.answer_contents(&[("same.png", &a), ("same.png", &b)]);
        poll(app, &ctx);
        assert_eq!(
            fields(app)["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect::<Vec<_>>(),
            ["same.png", "same.png"]
        );
        answer(app, &[("link", json!(false)), ("showImportOptions", json!(false))]);
        assert_eq!(app.session.tool_options()["count"], 2);
    };
    let thumbnail = |app: &VectorcraftApp| {
        let options = app.session.tool_options();
        let (source, image) = app.place.cursor_thumbnail(&options).expect("the selected entry has its own thumbnail");
        (source, image.size)
    };
    let placed = |app: &VectorcraftApp, size| {
        let node = selected_image(app);
        assert_eq!(node.name.as_deref(), Some("same.png"));
        let NodeKind::Image(image) = node.kind else { panic!("Place selects the raster just placed") };
        assert_eq!((image.width, image.height), size);
    };
    load(&mut app);
    let first = thumbnail(&app);
    tool_key(&mut app, vectorcraft_tools::ToolKey::Right);
    let second = thumbnail(&app);
    assert_eq!((first.0, second.0), (0, 1));
    assert_ne!(first.1, second.1, "the distinct image proportions have distinct thumbnails");
    tool_key(&mut app, vectorcraft_tools::ToolKey::Left);
    click(&mut app);
    placed(&app, (8, 5));
    assert_eq!(thumbnail(&app), second, "removing the first entry must not shift the thumbnail identity");
    click(&mut app);
    placed(&app, (3, 2));

    load(&mut app);
    tool_key(&mut app, vectorcraft_tools::ToolKey::Escape);
    assert_eq!(thumbnail(&app), second, "discarding the first entry preserves the second thumbnail");
    click(&mut app);
    placed(&app, (3, 2));
}

/// A dropped file of each kind File → Open opens in a place of its own (a library, a script, a
/// shortcut set) opens there wherever it is dropped: on the canvas, off it, and where the platform
/// doesn't say.
#[test]
fn a_dropped_file_of_each_library_kind_opens_in_its_destination() {
    let set = "/Menus {\n /Acme\\ Undo { /Modifiers 11 /Key 902 }\n}\n";
    let library = json!({"name": "Dropped", "colors": [{"name": "Red", "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}}]}).to_string();
    type Opened = fn(&VectorcraftApp, &str) -> bool;
    let checked_script: Opened =
        |app, _| app.dialogs().is_some_and(|d| d.with(|h| h.get::<craft::ui::patterns::form_dialogs::HostedReport>().is_some()));
    let kinds: [(&str, Vec<u8>, Opened); 6] = [
        ("dropped.gpl", b"GIMP Palette\nName: Dropped\n#\n255   0   0\tRed\n".to_vec(), |app, path| {
            crate::panels::library_panel::last_open(&app.ui).is_some_and(|o| o.id == format!("loaded/{path}"))
        }),
        ("dropped.jsx", b"#target acme\napp.executeMenuCommand('acmecopyall');\n".to_vec(), checked_script),
        ("dropped.js", b"var color = 1;\n".to_vec(), checked_script),
        ("dropped.mjs", b"export default 1;\n".to_vec(), checked_script),
        ("dropped.vclibrary", library.into_bytes(), |app, _| app.ui.status == "Imported library Dropped"),
        // PLAN: `DialogState::snapshot(..).review` (shortcuts-w8) is not asserted; the dialog open is
        ("dropped.kys", set.as_bytes().to_vec(), |app, _| app.shortcuts_dialog.is_some()),
    ];
    let dir = Folder::new("ui-place-opens");
    for (name, bytes, opened) in kinds {
        let path = dir.file(name, &bytes);
        for route in 0..4 {
            let mut app = app();
            let ctx = window(&app);
            let rect = laid_out(&mut app, &ctx);
            match route {
                0 => frame(&mut app, &ctx, over(rect), &[&path], false),
                1 => frame(&mut app, &ctx, off(), &[&path], false),
                _ => {
                    let spot = if route == 2 { DropSpot::Unknown } else { DropSpot::Canvas(app.canvas_view().unwrap().to_doc(rect.center())) };
                    let target = app.drop_target(name, spot, false);
                    assert_eq!(target, DropTarget::Open, "{name}");
                    crate::place::drop_files(&mut app, vec![(target, (name.into(), Some(path.clone()), vec![]))]);
                }
            }
            assert!(opened(&app, &path), "{name}, route {route}: {}", app.ui.status);
            assert_eq!((app.session.documents().len(), images(&app, 0)), (1, 0), "{name}: neither opened as a document nor placed");
        }
    }
    let app = app();
    for name in [
        "a.vcswatches",
        "a.gpl",
        "a.ase",
        "a.acb",
        "a.vcstyles",
        "a.vclibrary",
        "a.vcflattener",
        "a.vcpdfpresets",
        "a.vcprintpresets",
        "a.vcperspective",
        "a.vcexportpresets",
        "a.wasm",
        "a.js",
        "a.mjs",
        "a.jsx",
        "a.jsxinc",
        "a.jsxbin",
    ] {
        for spot in [DropSpot::Unknown, DropSpot::Elsewhere, DropSpot::Canvas(craft_geom::Point::new(1.0, 1.0))] {
            assert_eq!(app.drop_target(name, spot, true), DropTarget::Open, "{name}");
        }
    }
}

#[test]
fn a_mixed_canvas_drop_places_the_artwork_and_opens_the_palette() {
    let mut app = app();
    let ctx = window(&app);
    let rect = laid_out(&mut app, &ctx);
    let dir = Folder::new("ui-place-image-and-palette");
    let palette = dir.file("mixed.gpl", b"GIMP Palette\nName: Mixed Drop\n#\n255   0   0\tRed\n");
    let png = dir.file("artwork.png", &png(20, 10, 72.0));
    let pos = rect.center() + vec2(60.0, -40.0);
    let want = app.canvas_view().unwrap().to_doc(pos);

    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)], &[&palette, &png], false);

    let placed = selected_image(&app);
    let center = placed.geometric_bounds().unwrap().center();
    assert!((center.x - want.x).abs() < 1e-6 && (center.y - want.y).abs() < 1e-6, "{center:?} vs {want:?}");
    assert_eq!((app.session.documents().len(), images(&app, 0)), (1, 1));
    assert!(
        crate::panels::library_panel::last_open(&app.ui).is_some_and(|library| library.id == format!("loaded/{palette}")),
        "the same canvas drop must open the palette: {}",
        app.ui.status
    );
}

#[test]
fn the_place_dialog_lists_the_files_and_loads_the_cursor_with_several() {
    let mut app = app();
    let ctx = window(&app);
    let dir = Folder::new("ui-place-dialog");
    let a = dir.file("a.png", &png(300, 150, 300.0));
    let b = dir.file("b.png", &png(10, 10, 72.0));
    app.run("file.place", json!({"paths": [a, b]})).unwrap();
    assert!(flag(&app, "link") && !flag(&app, "__replace"), "Link on; Replace needs one file and one selected object");
    assert_eq!(fields(&app)["__info"][0], "300 × 150 px, 300 ppi, RGB (72 pt × 36 pt)");
    answer(&mut app, &[]);
    assert!(dialog_kind(&app).is_none());
    assert_eq!(app.session.tool_id(), "place");
    assert_eq!(app.session.tool_options()["count"], 2);
    // The cursor carries the thumbnails of the files.
    frame(&mut app, &ctx, vec![], &[], false);
    frame(&mut app, &ctx, vec![], &[], false);
    let thumbs = app.place.thumbnails();
    assert!(thumbs.contains(&"a.png") && thumbs.contains(&"b.png"), "{thumbs:?}");
}

/// `file.place` takes one file or a list of files: a list beside a file is refused, and a null list beside one is left out.
/// A saved step with both places the one file when it is played.
#[test]
fn place_takes_a_file_or_a_list_of_files() {
    let mut app = app();
    let dir = Folder::new("ui-place-file-or-list");
    let bytes = png(30, 15, 72.0);
    let path = dir.file("a.png", &bytes);
    let given = [json!({"path": path}), json!({"name": "b.png", "dataBase64": vectorcraft_format::base64_encode(&bytes)})];
    for file in given {
        for paths in [json!([path]), json!([])] {
            let placed = images(&app, 0);
            let mut both = file.clone();
            both["paths"] = paths;
            let error = app.run("file.place", both.clone()).unwrap_err();
            assert_eq!(error, "give one file (`path` or `dataBase64`) or `paths`, not both", "{file}");
            assert!(dialog_kind(&app).is_none() && images(&app, 0) == placed, "{file}");
            app.replay("file.place", both.clone()).unwrap_or_else(|e| panic!("{both}: {e}"));
            assert!(dialog_kind(&app).is_none() && images(&app, 0) == placed + 1, "{both}");
        }
        let placed = images(&app, 0);
        let mut one = file.clone();
        one["paths"] = json!(null);
        app.run("file.place", one).unwrap();
        assert_eq!(images(&app, 0), placed + 1, "{file}");
    }
}

/// A misspelled key of `file.place` is refused before the app asks for a file, opens a dialog or places the file. A saved
/// step with such a key still places its file when it is played.
#[test]
fn place_refuses_a_misspelled_key_before_a_dialog_opens() {
    let mut app = app();
    let picker = scripted(&mut app);
    let dir = Folder::new("ui-place-misspelled-key");
    let picture = dir.file("a.png", &png(30, 15, 72.0));
    let notes = dir.file("notes.txt", b"Two lines\nof text");
    for file in [json!({}), json!({"paths": [picture]}), json!({"path": notes}), json!({"path": picture})] {
        let mut misspelled = file.clone();
        misspelled["lnk"] = json!(false);
        let error = app.run("file.place", misspelled).unwrap_err();
        assert!(error.contains("`lnk`; did you mean `link`?"), "{file}: {error}");
        assert_eq!((picker.requests().len(), dialog_kind(&app), images(&app, 0)), (0, None, 0), "{file}");
    }
    let mut saved = json!({"path": picture});
    saved["lnk"] = json!(false);
    app.replay("file.place", saved).unwrap();
    assert_eq!(images(&app, 0), 1);
}

/// The centre of the Control bar's control whose accessible name starts with `name`, read from the accessibility tree
/// of one Control bar frame.
fn control_named(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) -> Pos2 {
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(Pos2::ZERO, crate::tests_removeanchors::CONTROL_ROOM);
    let raw = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
    let out = crate::testing::part_frame(app, ctx, raw, crate::chrome::control_bar);
    out.platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .find_map(|(_, n)| {
            let b = n.bounds().filter(|_| n.label().is_some_and(|l| l.starts_with(name)))?;
            Some(egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        })
        .unwrap_or_else(|| panic!("no control named {name}"))
}

#[test]
fn the_control_bar_and_properties_trace_a_selected_image() {
    use crate::panels::image_trace::selected_trace;
    let selected_preset = |app: &VectorcraftApp| selected_trace(app).map(|t| t.0);
    use crate::tests_removeanchors::{at, click_control, control_frame, has, properties_frame};
    let mut app = app();
    let data = vectorcraft_format::base64_encode(&png(30, 30, 72.0));
    app.run("file.place", json!({"name": "red.png", "dataBase64": data, "link": false})).unwrap();
    let ctx = window(&app);
    let bar = control_frame(&mut app, &ctx, vec![]);
    for s in ["Embedded", "Unembed…", "Image Trace", "Mask", "Crop Image", "Opacity:"] {
        assert!(has(&bar, s), "{s}");
    }
    assert!(!has(&bar, "Stroke:"), "an image has no Fill and Stroke in the Control bar");
    let props = properties_frame(&mut app, 260.0);
    for s in ["Unembed…", "Image Trace", "Mask", "Crop Image"] {
        assert!(has(&props, s), "Properties: {s}");
    }
    // The button's arrow lists the presets; choosing one traces the image with it.
    let arrow = control_named(&mut app, &ctx, "Tracing Presets");
    click_control(&mut app, &ctx, arrow);
    click_label(&mut app, &ctx, "6 Colors");
    assert_eq!(selected_preset(&app).as_deref(), Some("6 Colors"));
    // The button itself traces with the Default preset.
    app.run("edit.undo", json!({})).unwrap();
    click_label(&mut app, &ctx, "Image Trace");
    assert_eq!(selected_preset(&app).as_deref(), Some("Default"));
    // An Image Trace object: its preset (another traces it again), view, the panel and Expand.
    let bar = control_frame(&mut app, &ctx, vec![]);
    // A field's colon is drawn as a text run of its own, after its label.
    for s in ["Image Tracing", "Preset", "Default", "View", "Tracing Result", "Expand"] {
        assert!(has(&bar, s), "{s}");
    }
    let props = properties_frame(&mut app, 260.0);
    assert!(has(&props, "Release") && has(&props, "View"));
    // Another view redraws it without tracing again.
    let traced = app.session.active().unwrap().selection.objects.clone();
    click_control(&mut app, &ctx, at(&bar, "Tracing Result"));
    click_label(&mut app, &ctx, "Outlines with Source Image");
    assert_eq!(selected_trace(&app).map(|t| t.1), Some(vectorcraft_doc::TraceView::OutlinesWithSource));
    assert_eq!(app.session.active().unwrap().selection.objects, traced, "the same object");
    let bar = control_frame(&mut app, &ctx, vec![]);
    click_control(&mut app, &ctx, at(&bar, "Default"));
    click_label(&mut app, &ctx, "3 Colors");
    assert_eq!(selected_preset(&app).as_deref(), Some("3 Colors"));
    click_label(&mut app, &ctx, "Expand");
    let st = app.session.active().unwrap();
    let g = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(selected_trace(&app).is_none() && g.children().unwrap().iter().all(|c| !matches!(c.kind, NodeKind::Image(_))), "expanded");
}

#[test]
fn links_tooltip_for_documents_and_images_says_what_link_off_gives_a_document() {
    let mixed = crate::dialogs::place::link_tip(true, true);
    let documents = mixed.lines().find(|l| l.contains("PDF")).unwrap_or_else(|| panic!("no line for PDF documents: {mixed}"));
    assert!(documents.contains("one locked object") && documents.contains("editable copy"), "{mixed}");
    // Images alone keep the image wording, with nothing about documents.
    assert!(!crate::dialogs::place::link_tip(false, true).contains("locked object"));
}

/// A one-artboard document with a rectangle, as `format` (`pdf` or `ai`).
fn rectangle_file(format: &str) -> Vec<u8> {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    let r = src.execute("document.serialize", &json!({"format": format})).unwrap();
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

#[test]
fn a_document_placed_without_link_says_how_to_edit_its_clip_group() {
    let mut app = app();
    let ctx = window(&app);
    let dir = Folder::new("ui-place-clip-hint");
    let ps = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n1 0 0 setrgbcolor 10 10 50 50 rectfill\nshowpage\n%%EOF\n";
    let files = [dir.file("flyer.pdf", &rectangle_file("pdf")), dir.file("flyer.ai", &rectangle_file("ai")), dir.file("flyer.eps", ps)];
    for path in &files {
        app.status("");
        place_picked(&mut app, &ctx, path);
        answer(&mut app, &[("link", json!(false))]);
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().kind_label(), "Clip Group", "{path}");
        // A placed PDF page also notes that art past the page was clipped; the hint comes first.
        let hint = app.ui.status == crate::placing::PLACED_CLIP_GROUP
            || app
                .ui
                .status
                .starts_with("Placed in a clip group (double-click it to edit its contents, or use Object › Clipping Mask › Release) with 1 note: ");
        assert!(hint, "{path}: {}", app.ui.status);
    }
    // The EPS file, placed last, has no notes: the hint alone.
    assert_eq!(app.ui.status, crate::placing::PLACED_CLIP_GROUP);
    // An image is selected with one click: no hint.
    app.status("");
    place_picked(&mut app, &ctx, &dir.file("pic.png", &png(10, 10, 72.0)));
    answer(&mut app, &[("link", json!(false))]);
    assert_eq!(app.ui.status, "");
    // With Link the document is one locked object: no hint either.
    place_picked(&mut app, &ctx, &files[0]);
    answer(&mut app, &[("link", json!(true))]);
    assert!(app.ui.status.starts_with("Placed with 1 note: "), "{}", app.ui.status);
}

#[test]
fn an_image_clipped_by_its_files_clipping_path_gives_no_clip_group_hint() {
    let mut app = app();
    let dir = Folder::new("ui-place-clip-hint-image");
    let path = dir.file("flyer.pdf", &rectangle_file("pdf"));
    let mut r = app.run("file.place", json!({"path": path, "link": false})).unwrap();
    assert!(crate::placing::in_clip_group(&app, &r), "{r}");
    // The same clip group, named as an image's by the reply (a PSD or DCS file's clipping path).
    r["image"] = json!(r["ids"][0]);
    assert!(!crate::placing::in_clip_group(&app, &r), "{r}");
}

#[test]
fn template_art_placed_from_a_document_gives_no_clip_group_hint() {
    let mut app = app();
    let ctx = window(&app);
    let dir = Folder::new("ui-place-clip-hint-template");
    place_picked(&mut app, &ctx, &dir.file("flyer.pdf", &rectangle_file("pdf")));
    answer(&mut app, &[("link", json!(false)), ("template", json!(true))]);
    let st = app.session.active().unwrap();
    assert!(st.selection.objects.is_empty(), "template art is locked and not selected");
    assert!(app.ui.status.starts_with("Placed with 1 note: "), "{}", app.ui.status);
    // A linked template document embedded later stays on its locked layer: no hint either.
    let path = dir.file("linked.pdf", &rectangle_file("pdf"));
    let r = app.run("file.place", json!({"path": path, "link": true, "template": true})).unwrap();
    let id = r["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![id]);
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind_label(), "Clip Group");
    assert_eq!(app.ui.status, "Embedded 1 linked file");
}

#[test]
fn embedding_a_placed_document_says_how_to_edit_its_clip_group() {
    let mut app = app();
    let dir = Folder::new("ui-embed-clip-hint");
    let path = dir.file("flyer.pdf", &rectangle_file("pdf"));
    let r = app.run("file.place", json!({"path": path, "link": true})).unwrap();
    let id = r["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![id]);
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind_label(), "Clip Group");
    assert!(app.ui.status.starts_with("Embedded 1 linked file; placed art is in a clip group"), "{}", app.ui.status);
    // Break Link expands a placed document the same way.
    let r = app.run("file.place", json!({"path": path, "link": true})).unwrap();
    crate::panels::links::break_link(&mut app, vec![r["ids"][0].as_u64().unwrap()]);
    assert!(app.ui.status.starts_with("Broke 1 link; placed art is in a clip group"), "{}", app.ui.status);
    // A linked image becomes an embedded image, not a clip group.
    let png = dir.file("pic.png", &png(10, 10, 72.0));
    let r = app.run("file.place", json!({"path": png, "link": true})).unwrap();
    crate::panels::links::embed_images(&mut app, vec![r["ids"][0].as_u64().unwrap()]);
    assert_eq!(app.ui.status, "Embedded 1 image");
}

/// Partial success keeps both the unreadable-file warning and the editing instructions.
fn embedding_with_missing_links(break_link: bool) {
    for template in [false, true] {
        for documents in 0..=2 {
            let mut app = app();
            let dir = Folder::new("ui-embed-partial-clip-hint");
            let path = dir.file("flyer.pdf", &rectangle_file("pdf"));
            let mut ids = Vec::new();
            for _ in 0..documents {
                let r = app.run("file.place", json!({"path": path, "link": true, "template": template})).unwrap();
                ids.push(r["ids"][0].as_u64().unwrap());
            }
            let image = dir.file("missing.png", &png(10, 10, 72.0));
            let r = app.run("file.place", json!({"path": image, "link": true})).unwrap();
            let missing = r["ids"][0].as_u64().unwrap();
            // A saved preview with its original file unavailable.
            app.session
                .edit("Use preview", |doc, _| {
                    let NodeKind::Image(im) = &doc.node(vectorcraft_doc::NodeId(missing)).unwrap().kind else { panic!("image") };
                    let key = im.key.clone();
                    let blob = doc.images.get_mut(&key).unwrap();
                    blob.proxy = Some(blob.bytes.clone());
                    Ok(())
                })
                .unwrap();
            std::fs::remove_file(&image).unwrap();
            ids.push(missing);
            if break_link {
                crate::panels::links::break_link(&mut app, ids.clone());
            } else {
                crate::panels::links::embed_images(&mut app, ids.clone());
            }
            let status = &app.ui.status;
            let verb = if break_link { "Broke" } else { "Embedded" };
            assert!(status.starts_with(&format!("{verb} {documents} ")) && status.contains("relink"), "{status}");
            assert!(status.contains("1 missing") || status.contains("1 can't be read"), "{status}");
            assert_eq!(status.contains("Object › Clipping Mask › Release"), documents > 0 && !template, "{status}");
            assert_eq!(status.contains("double-click"), documents > 0 && !template, "{status}");
            for id in ids.iter().take(documents) {
                assert_eq!(crate::placing::editable_clip_group(&app.session.active().unwrap().doc, vectorcraft_doc::NodeId(*id)), !template);
            }
            let info = app.run("links.info", json!({"id": missing})).unwrap();
            assert_eq!(info["status"], "missing", "{info}");
            // A command error must remain an error, without successful-placement guidance.
            if break_link {
                crate::panels::links::break_link(&mut app, vec![u64::MAX]);
            } else {
                crate::panels::links::embed_images(&mut app, vec![u64::MAX]);
            }
            assert!(app.ui.status.contains("not an image or a placed document"), "{}", app.ui.status);
            assert!(!app.ui.status.contains("double-click"), "{}", app.ui.status);
        }
    }
}

#[test]
fn embedding_documents_keeps_clip_group_guidance_when_some_links_are_missing() {
    embedding_with_missing_links(false);
}

#[test]
fn breaking_links_keeps_clip_group_guidance_when_some_links_are_missing() {
    embedding_with_missing_links(true);
}

/// Notes retain their count and full hover details alongside both editing instructions.
#[test]
fn placed_clip_group_notes_keep_release_guidance_and_hover_details() {
    let mut app = app();
    let dir = Folder::new("ui-place-notes-clip-hint");
    let path = dir.file("flyer.pdf", &rectangle_file("pdf"));
    for linked in [false, true] {
        let mut r = app.run("file.place", json!({"path": path, "link": linked})).unwrap();
        for notes in [vec!["First note"], vec!["First note", "Second note"]] {
            r["warnings"] = json!(notes);
            crate::placing::Placed::of(&app, &r).report(&mut app);
            assert_eq!(app.ui.status.contains("Object › Clipping Mask › Release"), !linked, "{}", app.ui.status);
            assert_eq!(app.ui.status.contains("double-click"), !linked, "{}", app.ui.status);
            assert!(app.ui.status.contains(&format!("with {} note", notes.len())), "{}", app.ui.status);
            assert!(app.ui.status.ends_with(": First note"), "{}", app.ui.status);
            assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes.into_iter().map(str::to_string).collect())));
        }
    }
}

/// A PDF the place cursor places embedded without asking takes the Import PDF Text As preference.
#[test]
fn the_place_cursors_embedded_pdf_takes_the_pdf_text_preference() {
    use vectorcraft_testkit::pdf::{first_extra, pdf_with};
    let mut app = app();
    let dir = Folder::new("ui-place-cursor-pdf-text");
    let font = format!("/Font << /F1 {} 0 R >>", first_extra(1));
    let page = PdfPage { resources: font, ..PdfPage::new(100.0, 100.0, "BT /F1 20 Tf 1 0 0 1 10 40 Tm (AB) Tj ET") };
    let one = dir.file("one.pdf", &pdf_with(&[page], &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"], None));
    let a = dir.file("a.png", &png(10, 10, 72.0));
    // (type objects, paths and compound paths)
    let count = |app: &VectorcraftApp| {
        let (mut types, mut paths) = (0, 0);
        app.session.active().unwrap().doc.walk(|node| {
            types += usize::from(matches!(node.kind, NodeKind::Text(_)));
            paths += usize::from(matches!(node.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
        });
        (types, paths)
    };
    for (pref, want) in [("outlines", 0), ("text", 1)] {
        let before = count(&app);
        app.run("prefs.set", json!({"key": "pdfTextAs", "value": pref})).unwrap();
        app.run("file.place.queue", json!({"paths": [a, one]})).unwrap();
        crate::place::place_from_cursor(&mut app, &json!({"path": one, "link": false, "rect": [10, 10, 110, 110]}));
        assert_eq!(dialog_kind(&app), None, "{pref}");
        let (types, paths) = count(&app);
        assert_eq!(types, want, "{pref}");
        if want == 0 {
            assert!(paths > before.1, "outlines: the glyphs are placed as paths");
        }
    }
}

#[test]
fn spot_psd_links_still_offer_embed() {
    use crate::place::{LinkAction, SeveralImages, is_dcs_image};
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let dir = Folder::new("spot-psd-embed");
    let path = dir.file("art.png", &png(1, 1, 72.0));
    let mut app = app();
    let mut ids = Vec::new();
    for _ in 0..2 {
        let r = app.run("file.place", json!({"path":path,"link":true})).unwrap();
        ids.push(r["ids"][0].as_u64().unwrap());
    }
    let plates = Separated::new(1, 1, vec![InkPlate { name: "Test Ink".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![255] }]).unwrap();
    let st = app.session.doc_mut().unwrap();
    let NodeKind::Image(im) = &st.doc.node(vectorcraft_doc::NodeId(ids[0])).unwrap().kind else { panic!("placed image") };
    let key = im.key.clone();
    Arc::make_mut(&mut st.doc).images.insert(key, vectorcraft_doc::ImageBlob::psd_separated_tiff(&plates, None, None, None).unwrap());
    app.run("select.set", json!({"ids":ids})).unwrap();
    assert!(LinkAction::shown(true, is_dcs_image(&app, ids[0])).contains(&LinkAction::Embed));
    let selected = SeveralImages::selected(&app).unwrap();
    assert_eq!(selected.linked, ids);
    assert!(selected.shown(&app).contains(&LinkAction::Embed));
}
