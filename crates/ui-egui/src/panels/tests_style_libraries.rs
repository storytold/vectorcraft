//! Headless frames of graphic style libraries in the library panel: clicking a style adds and
//! applies it, the Window menu and the Graphic Styles panel open libraries, and Save Graphic Style
//! Library writes `.vcstyles` files that open as libraries.

use egui::{Event, Modifiers, Pos2, Rect, vec2};
use serde_json::{Value, json};
use vectorcraft_doc::style_libs::STYLE_LIBRARIES;
use vectorcraft_engine::Session;

use super::graphic_styles::{GraphicStyleLibraries, library_thumbnail};
use super::library_panel::tests::{click, confirm_save, context, menu_library_ids, save_to_tmp};
use super::library_panel::{self, LibraryKind, last_open};
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

fn app_with(services: crate::Services) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

fn app() -> VectorcraftApp {
    app_with(Default::default())
}

/// One frame of `draw` with `events` and `modifiers` held; the texts it painted.
fn frame(ctx: &egui::Context, events: Vec<Event>, modifiers: Modifiers, time: f64, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
    let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
    let events = std::iter::once(Event::ModifiersChanged(modifiers)).chain(events).collect();
    let input = egui::RawInput { events, time: Some(time), screen_rect, ..Default::default() };
    let mut out = ctx.run_ui(input, &mut draw);
    out.textures_delta.clear();
    crate::tests_labels::text_shapes(&out).into_iter().map(|(t, _)| t.galley.text().to_string()).collect()
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

#[test]
fn clicking_a_library_style_adds_and_applies_it_in_one_step() {
    let mut app = app();
    let ctx = context();
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let r = app.run("window.graphicStyleLibrary", json!({"library": "Shadows and Glows"})).unwrap();
    assert_eq!((r["open"].as_str(), r["name"].as_str()), (Some("shadows-glows"), Some("Shadows and Glows")));
    assert_eq!(last_open(&app.ui).map(|p| (p.kind.as_str(), p.id.as_str())), Some(("graphicStyles", "shadows-glows")));
    let undo = undo_len(&app);
    click(&mut app, &ctx, "Halo", Modifiers::NONE, 0.0);
    let (g, linked) = app.session.selection_graphic_style().expect("applied to the selection");
    assert_eq!((g.name.as_str(), linked), ("Halo", true));
    assert_eq!(undo_len(&app), undo + 1, "added and applied as one undo step");

    // Alt-click adds the style's appearance on top, unlinked.
    let fills = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(rect)).unwrap().appearance.items.len();
    let before = fills(&app);
    click(&mut app, &ctx, "Ember", Modifiers::ALT, 2.0);
    assert!(app.session.doc().unwrap().doc.graphic_style("Ember").is_some());
    assert_eq!(fills(&app), before + 1);
    assert!(app.session.selection_graphic_style().is_none_or(|(_, linked)| !linked));
    // Modifier clicks only select; Add to Graphic Styles adds the selection.
    click(&mut app, &ctx, "Feathered", Modifiers::COMMAND, 4.0);
    assert!(app.session.doc().unwrap().doc.graphic_style("Feathered").is_none());
    GraphicStyleLibraries::add(&mut app, "shadows-glows", vec!["Feathered".into(), "Haze".into()]);
    let d = &app.session.doc().unwrap().doc;
    assert!(d.graphic_style("Feathered").is_some() && d.graphic_style("Haze").is_some());
    // Find filters by name; list rows describe the styles; looks are computed once per library.
    let lib = GraphicStyleLibraries::get(&app, "shadows-glows").unwrap().1;
    let rows = GraphicStyleLibraries::rows(&lib, "shadows-glows");
    let (ember, _) = rows.iter().find(|r| r.name == "Ember").and_then(|r| r.item).unwrap();
    assert_eq!(GraphicStyleLibraries::describe(ember), "1 fill, Inner Glow, Outer Glow");
    assert!(std::sync::Arc::ptr_eq(&lib, &GraphicStyleLibraries::get(&app, "shadows-glows").unwrap().1));
    assert!(app.run("window.graphicStyleLibrary", json!({"library": "nope"})).is_err());
    app.run("window.graphicStyleLibrary", json!({"library": null})).unwrap();
    assert!(last_open(&app.ui).is_none());
}

/// A `.vcstyles` file opened with Other Library…: with nothing selected, a click adds the style and
/// sets it for the next object drawn; a click with an object selected applies it; the footer's Add to
/// Graphic Styles adds the selected style and leaves new art as it is.
#[test]
fn a_loaded_library_adds_its_styles_by_click_and_footer_button() {
    let mut app = app();
    let ctx = context();
    let dir = vectorcraft_testkit::TempDir::new("loaded-style-library");
    let path = dir.join("Mine.vcstyles").to_string_lossy().to_string();
    let mut source = Session::new();
    source.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    for (name, color) in [("First Look", "#cc3300"), ("Second Look", "#0033cc"), ("Third Look", "#33cc00")] {
        source.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        source.execute("paint.setFill", &json!({ "color": color })).unwrap();
        source.execute("graphicStyle.new", &json!({ "name": name })).unwrap();
    }
    source.execute("graphicStyle.saveLibrary", &json!({"path": path, "names": ["First Look", "Second Look", "Third Look"]})).unwrap();
    app.run("window.graphicStyleLibrary.other", json!({ "path": path })).unwrap();
    let rectangle = |app: &mut VectorcraftApp| app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap();
    let selected = |app: &VectorcraftApp| app.session.selection_graphic_style().map(|(g, linked)| (g.name.clone(), linked));
    let has = |app: &VectorcraftApp, name: &str| app.session.doc().unwrap().doc.graphic_style(name).is_some();

    let undo = undo_len(&app);
    click(&mut app, &ctx, "First Look", Modifiers::NONE, 0.0);
    assert!(has(&app, "First Look"));
    assert_eq!(undo_len(&app), undo + 1);
    rectangle(&mut app);
    assert_eq!(selected(&app), Some(("First Look".to_string(), true)), "the next object drawn takes the style");

    click(&mut app, &ctx, "Second Look", Modifiers::NONE, 0.0);
    assert_eq!(selected(&app), Some(("Second Look".to_string(), true)), "the selected object takes the style");

    app.run("select.none", json!({})).unwrap();
    click(&mut app, &ctx, "Third Look", Modifiers::COMMAND, 0.0);
    assert!(!has(&app, "Third Look"), "a modifier click only selects");
    let new_art = app.run("appearance.newArt", json!({})).unwrap();
    click(&mut app, &ctx, GraphicStyleLibraries::ADD, Modifiers::NONE, 0.0);
    assert!(has(&app, "Third Look"));
    assert_eq!(app.run("appearance.newArt", json!({})).unwrap(), new_art);
}

/// A click on a library style whose brush is in neither the library nor the document adds the
/// style and names the brush in the status bar.
#[test]
fn adding_a_style_without_its_brush_names_the_brush_in_the_status_bar() {
    let mut app = app();
    let ctx = context();
    let mut source = Session::new();
    source.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    source.execute("brush.new", &json!({"type": "calligraphic", "name": "Wide Nib", "params": {"size": 28}})).unwrap();
    let id = source.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
    source.execute("brush.apply", &json!({"ids": [id], "name": "Wide Nib"})).unwrap();
    source.execute("graphicStyle.new", &json!({"name": "Inked", "id": id})).unwrap();
    let data = source.execute("graphicStyle.saveLibrary", &json!({"names": ["Inked"]})).unwrap()["data"].clone();
    let mut old: serde_json::Value = serde_json::from_str(data.as_str().unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("brushes");
    for (file, data, missing) in [("old.vcstyles", old.to_string(), true), ("new.vcstyles", data.as_str().unwrap().to_string(), false)] {
        let r = app.run("graphicStyle.loadLibrary", json!({"data": data, "name": file})).unwrap();
        app.run("window.graphicStyleLibrary", json!({"library": r["library"]})).unwrap();
        app.status("");
        click(&mut app, &ctx, "Inked", Modifiers::NONE, 0.0);
        assert!(app.session.doc().unwrap().doc.graphic_style("Inked").is_some());
        assert_eq!(app.ui.status.contains("The brush `Wide Nib` is missing"), missing, "{file}: {}", app.ui.status);
    }
}

#[test]
fn a_library_thumbnail_with_no_brushes_does_not_draw_with_a_default_brush() {
    use craft::ui::primitives::ThumbRender;

    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#ffffff", "ids": [id]})).unwrap();
    app.run("brush.apply", json!({"ids": [id], "name": "3 pt. Round"})).unwrap();
    app.run("stroke.set", json!({"ids": [id], "weight": 1})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Inked", "id": id})).unwrap();
    let saved = app.run("graphicStyle.saveLibrary", json!({"names": ["Inked"]})).unwrap();
    let data = saved["data"].as_str().unwrap();
    let mut legacy: Value = serde_json::from_str(data).unwrap();
    legacy.as_object_mut().unwrap().remove("brushes");

    let ink = |app: &mut VectorcraftApp, name: &str, data: &str| {
        let loaded = app.run("graphicStyle.loadLibrary", json!({"name": name, "data": data})).unwrap();
        let (_, library) = GraphicStyleLibraries::get(app, loaded["library"].as_str().unwrap()).unwrap();
        let ThumbRender::Ready(image) = library_thumbnail(app, &library[0]) else { panic!("expected a thumbnail") };
        image.pixels.iter().filter(|pixel| pixel.r() < 128).count()
    };
    let with_brush = ink(&mut app, "with-brush.vcstyles", data);
    let without_brush = ink(&mut app, "legacy.vcstyles", &legacy.to_string());
    assert!(without_brush > 0, "the ordinary stroke still draws");
    assert!(without_brush < with_brush, "only the library with the round brush draws the wider stroke");
}

#[test]
fn paper_cutouts_opens_from_the_window_menu_and_applies_a_layered_style() {
    let mut app = app();
    let entry = crate::menus::menu_entries(&app)
        .into_iter()
        .find(|e| e.path == ["Window", "Artwork Libraries", "Graphic Style Libraries"] && e.label == "Paper Cutouts")
        .expect("a Window menu item");
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run(entry.command.as_deref().unwrap(), entry.params.clone()).unwrap();
    assert_eq!(last_open(&app.ui).map(|p| p.id.as_str()), Some("paper-cutouts"));
    let undo = undo_len(&app);
    click(&mut app, &context(), "Coral Layers", Modifiers::NONE, 0.0);
    assert_eq!(undo_len(&app), undo + 1);
    let appearance = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(rect)).unwrap().appearance;
    assert_eq!(appearance.items.len(), 3);
    assert_eq!(appearance.effects[0].id, "stylize.dropShadow");
}

/// A built-in library's list rows and Find field use the UI language; a user library's styles keep
/// their names, and clicks still name the stored style.
#[test]
fn built_in_style_names_show_in_the_ui_language() {
    let mut app = app();
    let ctx = context();
    app.run("window.graphicStyleLibrary", json!({"library": "paper-cutouts"})).unwrap();
    app.run("ui.libraryPanel", json!({"panel": "library:graphicStyles:paper-cutouts", "view": "largeList"})).unwrap();
    crate::i18n::set_current(crate::i18n::Lang::from_code("fr").unwrap());
    let mut texts = vec![];
    for t in [0.0, 0.25] {
        texts = frame(&ctx, vec![], Modifiers::NONE, t, |ui| library_panel::show_window(&mut app, ui.ctx()));
    }
    let user = GraphicStyleLibraries::label("user/Mine", "Coral Layers").to_string();
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert!(texts.iter().any(|t| t == "Couches corail"), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Coral Layers"), "{texts:?}");

    assert_eq!(user, "Coral Layers");
}

#[test]
fn the_window_menu_and_the_panel_open_every_library() {
    let mut app = app();
    let entries = crate::menus::menu_entries(&app);
    let opened: Vec<Value> = entries
        .iter()
        .filter(|e| {
            e.path == ["Window", "Artwork Libraries", "Graphic Style Libraries"] && e.command.as_deref() == Some("window.graphicStyleLibrary")
        })
        .map(|e| e.params["library"].clone())
        .collect();
    assert_eq!(opened, STYLE_LIBRARIES.iter().map(|b| json!(b.id)).collect::<Vec<_>>());
    let has = |cmd: &str| {
        entries.iter().any(|e| e.path == ["Window", "Artwork Libraries", "Graphic Style Libraries"] && e.command.as_deref() == Some(cmd) && e.enabled)
    };
    assert!(has("window.graphicStyleLibrary.other") && has("ui.saveGraphicStyleLibrary"));
    assert!(!entries.iter().any(|e| e.path == ["Window", "Artwork Libraries", "Graphic Style Libraries", "User Defined"]), "empty slots are hidden");
    // The Graphic Styles panel's library menus list the same libraries, and each Window row opens its panel.
    let ids: Vec<String> = GraphicStyleLibraries::list(&app).into_iter().map(|l| l.id).collect();
    assert_eq!(ids, STYLE_LIBRARIES.iter().map(|b| b.id).collect::<Vec<_>>());
    assert_eq!(menu_library_ids::<GraphicStyleLibraries>(&app), ids);
    for id in &ids {
        app.run("window.graphicStyleLibrary", json!({"library": id})).unwrap();
        assert_eq!(last_open(&app.ui).map(|p| p.id.as_str()), Some(id.as_str()));
    }
}

#[test]
fn save_dialog_writes_user_libraries_that_the_window_menu_lists() {
    let dir = std::env::temp_dir().join(format!("vc-style-libraries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = crate::testing::windowed(app());
    app.session.style_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let user_items = |app: &VectorcraftApp| -> Vec<(String, String)> {
        crate::menus::menu_entries(app)
            .into_iter()
            .filter(|e| e.path == ["Window", "Artwork Libraries", "Graphic Style Libraries", "User Defined"])
            .map(|e| (e.label, e.command.unwrap_or_default()))
            .collect()
    };
    app.run("ui.saveGraphicStyleLibrary", json!({"names": ["Sunshine"]})).unwrap();
    confirm_save(&mut app, &[("name", json!("Warm")), ("selectedOnly", json!(true))]);
    assert_eq!(user_items(&app), [("Warm".to_string(), "window.userGraphicStyleLibrary1".to_string())]);
    app.run("window.userGraphicStyleLibrary1", json!({})).unwrap();
    assert_eq!(last_open(&app.ui).map(|p| p.id.as_str()), Some("user/Warm.vcstyles"));
    let (name, lib) = GraphicStyleLibraries::get(&app, "user/Warm.vcstyles").unwrap();
    assert_eq!((name.as_str(), lib.len()), ("Warm", 1), "only the selected style");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saving_to_a_file_and_opening_a_vcstyles_file() {
    let written = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let w = written.clone();
    let services = crate::Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = app_with(services);
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("ui.saveGraphicStyleLibrary", json!({})).unwrap();
    confirm_save(&mut app, &[]);
    save_to_tmp(&mut app, &picker);
    let (path, bytes) = written.borrow()[0].clone();
    assert!(path.ends_with(".vcstyles"), "{path}");
    // Opening it opens it in the library panel, not as a document.
    crate::io::open_bytes(&mut app, "Saved.vcstyles", &bytes, None).unwrap();
    let open = last_open(&app.ui).cloned().unwrap();
    assert_eq!(open.kind, GraphicStyleLibraries::KIND);
    assert_eq!(app.session.documents().len(), 1);
    let other = GraphicStyleLibraries::list(&app).into_iter().find(|l| l.id == open.id).unwrap();
    assert_eq!(other.submenu, Some("Other Libraries"));
    assert_eq!(GraphicStyleLibraries::get(&app, &open.id).unwrap().1.len(), app.session.doc().unwrap().doc.graphic_styles.len());
}
