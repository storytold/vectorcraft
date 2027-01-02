use egui::{Event, Modifiers, PointerButton, Pos2, vec2};
use serde_json::Value;
use vectorcraft_color::Paint;
use vectorcraft_engine::Session;

use super::*;
use crate::i18n::LangExt as _;
use crate::panels::swatches::SwatchLibraries;
use crate::tests::picks::{Picker, answer_dialog, open_dialogs, scripted, scripted_browser};

include!("../../tests/support/panels/library_panel/tests.rs");

/// A context whose frames report their accessibility tree, so rows are found by their names.
pub(crate) fn context() -> egui::Context {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    ctx
}

/// The panel opened last.
fn shown(app: &VectorcraftApp) -> String {
    last_open(&app.ui).expect("a library panel is open").panel()
}

/// The names of the items and folders selected in panel `panel`.
fn selected_names(app: &VectorcraftApp, panel: &str) -> Vec<String> {
    app.ui.library_selection.get(panel).map(|s| s.items.iter().map(|k| k.name.clone()).collect()).unwrap_or_default()
}

/// Click the control of the panel opened last that screen readers name `name` (a row or a footer
// PLAN: assumed to be replaced by the framework pointer driver (`Fixture`) once the harness lands here.
/// action) with `modifiers` held; `_time` is kept for the callers' spacing of clicks.
pub(crate) fn click(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str, modifiers: Modifiers, _time: f64) {
    let panel = shown(app);
    let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &panel);
    let (_, at) = control(app, ctx, &draw, name);
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
    draw_frame(app, ctx, &draw, vec![Event::ModifiersChanged(modifiers), Event::PointerMoved(at)]);
    // The release comes a frame after the press, as a hand's does.
    draw_frame(app, ctx, &draw, vec![button(true)]);
    draw_frame(app, ctx, &draw, vec![button(false)]);
    draw_frame(app, ctx, &draw, vec![Event::ModifiersChanged(Modifiers::NONE)]);
}

/// The libraries the "Open … Library" rows of a `K` panel menu open, in menu order.
pub(crate) fn menu_library_ids<K: LibraryKind>(app: &VectorcraftApp) -> Vec<String> {
    fn ids(rows: &[PanelRow], out: &mut Vec<String>) {
        for row in rows {
            match row {
                PanelRow::Command(c) => out.extend(c.params["library"].as_str().map(str::to_string)),
                PanelRow::Submenu(_, rows) => ids(rows, out),
                _ => {}
            }
        }
    }
    let mut out = vec![];
    ids(&library_rows::<K>(app), &mut out);
    out
}

/// A view picked in the browser saves as the view it is: the thresholds of `saved_view` lie between the zooms
/// `View::preset` gives, so retuning one without the other would save another view.
#[test]
fn every_view_saves_as_itself() {
    for (view, _) in View::ALL {
        let (shown, zoom) = view.preset();
        assert_eq!(saved_view(shown, zoom), view);
    }
}

#[test]
fn library_menu_views_survive_redraw_and_reopening() {
    let mut app = app();
    let ctx = context();
    let panel = panel_of(app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap());
    let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &panel);
    for (view, label) in View::ALL.into_iter().rev() {
        let command = menu_entries(&app, &panel)
            .into_iter()
            .find_map(|row| match row {
                MenuEntry::Row { command, label: name, .. } if name == label => Some(command),
                _ => None,
            })
            .expect("library view menu row");
        app.run(&command.id, command.params).unwrap();
        draw_frame(&mut app, &ctx, &draw, vec![]);
        draw_frame(&mut app, &ctx, &draw, vec![]);
        assert_eq!(settings(&app.ui, "swatches", "pastels").unwrap().view, Some(view), "{label}");
        if matches!(view, View::SmallThumb | View::MediumThumb) {
            app.run("window.panel.close", json!({"panel": panel})).unwrap();
            assert!(!is_open(&app.ui, &panel));
            let reopened = panel_of(app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap());
            assert_eq!(reopened, panel);
            // A fresh context excludes browser state cached before the close.
            let reopened_ctx = context();
            draw_frame(&mut app, &reopened_ctx, &draw, vec![]);
            assert_eq!(settings(&app.ui, "swatches", "pastels").unwrap().view, Some(view), "{label} after reopening");
            let state_id = egui::Id::unique(("library-panel-state", &panel));
            let browser = reopened_ctx.data(|d| d.get_temp::<PresetState<LibraryKey>>(state_id)).expect("the reopened Pastels browser drew");
            assert_eq!(saved_view(browser.view, browser.zoom), view, "{label} in the reopened browser");
        }
    }
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

#[test]
fn clicking_a_library_swatch_adds_and_applies_it_in_one_step() {
    let mut app = app();
    let ctx = context();
    let r = app.run("window.swatchLibrary", json!({"library": "Pastels"})).unwrap();
    assert_eq!((r["open"].as_str(), r["count"].as_u64(), r["panel"].as_str()), (Some("pastels"), Some(24), Some("library:swatches:pastels")));
    assert_eq!(last_open(&app.ui).map(|p| (p.kind.as_str(), p.id.as_str())), Some(("swatches", "pastels")));
    let undo = undo_len(&app);
    click(&mut app, &ctx, "Pastel Teal", Modifiers::NONE, 0.0);
    let d = &app.session.doc().unwrap().doc;
    let added = d.swatch("Pastel Teal").expect("added to the document");
    assert_eq!(app.session.paint.fill, Paint::solid(added.paint.color().unwrap()), "applied to the fill");
    assert_eq!(undo_len(&app), undo + 1);
    // Alt-click paints the stroke (the inactive proxy).
    click(&mut app, &ctx, "Soft Blue", Modifiers::ALT, 2.0);
    let blue = app.session.doc().unwrap().doc.swatch("Soft Blue").and_then(|w| w.paint.color()).unwrap();
    assert_eq!(app.session.paint.stroke.color(), Some(blue));
    assert!(app.session.fill_active, "Alt keeps the active proxy");
    // A library that doesn't exist is an error; null closes the panel.
    assert!(app.run("window.swatchLibrary", json!({"library": "nope"})).is_err());
    app.run("window.swatchLibrary", json!({"library": null})).unwrap();
    assert!(last_open(&app.ui).is_none());
}

#[test]
fn clicking_a_library_pattern_adds_the_pattern_and_applies_it_to_the_active_proxy() {
    let mut app = app();
    let ctx = context();
    let r = app.run("window.swatchLibrary", json!({"library": "Geometric Patterns"})).unwrap();
    assert_eq!(r["panel"].as_str(), Some("library:swatches:geometric-patterns"));
    let undo = undo_len(&app);
    click(&mut app, &ctx, "Checkerboard", Modifiers::NONE, 0.0);
    let d = &app.session.doc().unwrap().doc;
    assert!(d.pattern("Checkerboard").is_some() && d.swatch("Checkerboard").is_some(), "added with its pattern");
    assert!(matches!(&app.session.paint.fill, Paint::Pattern { pattern, .. } if pattern == "Checkerboard"), "applied to the fill");
    assert_eq!(undo_len(&app), undo + 1);
    // Alt-click paints the stroke; the pattern is added once.
    let patterns = app.session.doc().unwrap().doc.patterns.len();
    click(&mut app, &ctx, "Checkerboard", Modifiers::ALT, 2.0);
    assert!(matches!(&app.session.paint.stroke, Paint::Pattern { pattern, .. } if pattern == "Checkerboard"));
    assert_eq!(app.session.doc().unwrap().doc.patterns.len(), patterns);
}

/// A color clicked in a swatch library becomes the Color Guide's base color (#3137).
#[test]
fn a_clicked_library_color_becomes_the_color_guides_base() {
    let mut app = app();
    let ctx = context();
    app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    app.ui.color_guide_base = Some(vectorcraft_color::Color::WHITE);
    click(&mut app, &ctx, "Pastel Teal", Modifiers::NONE, 0.0);
    let teal = app.session.doc().unwrap().doc.swatch("Pastel Teal").and_then(|w| w.paint.color()).unwrap();
    assert_eq!(crate::panels::color_guide::base_color(&app), teal);
}

/// A swatch library color clicked with no document open is added nowhere: it does not become the Color Guide's base,
/// and the error shows in the status line.
#[test]
fn a_library_color_clicked_with_no_document_leaves_the_color_guides_base() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = context();
    app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    let white = Some(vectorcraft_color::Color::WHITE);
    app.ui.color_guide_base = white;
    click(&mut app, &ctx, "Pastel Teal", Modifiers::NONE, 0.0);
    assert!(app.ui.status.ends_with("no document open"), "{}", app.ui.status);
    assert_eq!(app.ui.color_guide_base, white);
}

#[test]
fn modifier_clicks_select_and_add_to_swatches_adds_the_selection() {
    let mut app = app();
    let ctx = context();
    app.run("window.swatchLibrary", json!({"library": "earth-tones"})).unwrap();
    let panel = "library:swatches:earth-tones";
    click(&mut app, &ctx, "Clay 1", Modifiers::COMMAND, 0.0);
    click(&mut app, &ctx, "Ochre", Modifiers::NONE, 2.0);
    assert_eq!(selected_names(&app, panel), ["Ochre"], "a folder click selects its group");
    click(&mut app, &ctx, "Clay 3", Modifiers::COMMAND, 4.0);
    assert!(app.session.doc().unwrap().doc.swatch("Clay 3").is_none(), "modifier clicks only select");
    assert_eq!(selected_names(&app, panel), ["Ochre", "Clay 3"]);
    // Add to Swatches adds what the browser selected.
    click(&mut app, &ctx, "Add to Swatches", Modifiers::NONE, 6.0);
    let d = &app.session.doc().unwrap().doc;
    assert_eq!(d.swatch_groups.iter().find(|g| g.name == "Ochre").map(|g| g.swatches.len()), Some(6));
    assert!(d.swatches.iter().any(|w| w.name == "Clay 3"));
    // The selection belongs to its library's panel.
    app.run("window.swatchLibrary", json!({"library": "brights"})).unwrap();
    assert!(selected_names(&app, "library:swatches:brights").is_empty());
}

/// A library's items are not renamed in its panel, so F2 opens no field on them in any view.
#[test]
fn f2_opens_no_rename_field_on_a_library_item() {
    use craft::ui::contract::Role;
    use egui::Key;

    for view in ["smallList", "smallThumb"] {
        let mut app = app();
        app.run("window.swatchLibrary", json!({"library": "earth-tones"})).unwrap();
        let id = shown(&app);
        app.run("ui.libraryPanel", json!({"panel": id, "view": view})).unwrap();
        let drawn = id.clone();
        let mut panel = crate::tests::panel_harness::Panel::showing(app, move |app, ui| show(app, ui, &drawn));
        panel.click("Clay 1");
        assert_eq!(selected_names(&panel.app(), &id), ["Clay 1"], "{view}: the click selects the item");
        panel.key(Key::F2, Modifiers::NONE);
        assert!(!panel.shows_value("Clay 1") && !panel.shows_role("Clay 1", Role::TEXT_INPUT), "{view}: no field opens");
    }
}

#[test]
fn library_item_menu_adds_the_target_or_its_selection_without_applying_paint() {
    for view in ["smallList", "smallThumb"] {
        for target in ["Clay 1", "Clay 3"] {
            let mut app = app();
            let ctx = context();
            app.run("window.swatchLibrary", json!({"library": "earth-tones"})).unwrap();
            let panel = shown(&app);
            app.run("ui.libraryPanel", json!({"panel": panel, "view": view})).unwrap();
            click(&mut app, &ctx, "Clay 1", Modifiers::COMMAND, 0.0);
            click(&mut app, &ctx, "Clay 2", Modifiers::COMMAND, 1.0);
            let paint = app.session.paint.fill.clone();
            let undo = undo_len(&app);
            let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &panel);
            let (_, at) = control(&mut app, &ctx, &draw, target);
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            draw_frame(&mut app, &ctx, &draw, vec![Event::PointerMoved(at)]);
            draw_frame(&mut app, &ctx, &draw, vec![button(true)]);
            draw_frame(&mut app, &ctx, &draw, vec![button(false)]);
            draw_frame(&mut app, &ctx, &draw, vec![]);
            let out = draw_frame(&mut app, &ctx, &draw, vec![]);
            let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
            let (_, row) = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::MenuItem && n.label() == Some("Add to Swatches")).unwrap();
            let bounds = row.bounds().unwrap();
            assert_eq!(undo_len(&app), undo, "opening the item menu must not edit the drawing");
            let expected = if target == "Clay 1" { vec!["Clay 1", "Clay 2"] } else { vec!["Clay 3"] };
            assert_eq!(selected_names(&app, &panel), expected);
            click_at(&mut app, &ctx, &draw, Pos2::new((bounds.x0 + bounds.x1) as f32 * 0.5, (bounds.y0 + bounds.y1) as f32 * 0.5));
            for name in ["Clay 1", "Clay 2", "Clay 3"] {
                assert_eq!(app.session.doc().unwrap().doc.swatch(name).is_some(), expected.contains(&name), "{view}: {target}: {name}");
            }
            assert_eq!(app.session.paint.fill, paint);
        }
    }
}

#[test]
fn adding_selected_library_items_requires_an_open_drawing() {
    let mut app = app();
    let ctx = context();
    app.run("window.swatchLibrary", json!({"library": "earth-tones"})).unwrap();
    let panel = "library:swatches:earth-tones";
    click(&mut app, &ctx, "Clay 3", Modifiers::COMMAND, 0.0);
    assert_eq!(selected_names(&app, panel), ["Clay 3"]);
    let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, panel);
    let command = CommandRef::with_params("ui.libraryPanel.add", json!({"panel": panel}));
    let menu_enabled = |app: &VectorcraftApp| {
        let mut states = CommandStates::new();
        menu_states(app, panel, &mut states);
        states.get(&command).is_some_and(CommandState::is_enabled)
    };
    assert!(control(&mut app, &ctx, &draw, "Add to Swatches").0);
    assert!(menu_enabled(&app));

    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(!control(&mut app, &ctx, &draw, "Add to Swatches").0);
    assert!(!menu_enabled(&app));
    assert_eq!(selected_names(&app, panel), ["Clay 3"], "the library remains browsable");
    assert!(app.run("ui.libraryPanel.add", json!({"panel": panel})).is_err());

    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    assert!(control(&mut app, &ctx, &draw, "Add to Swatches").0);
    assert!(menu_enabled(&app));
    app.run("ui.libraryPanel.add", json!({"panel": panel})).unwrap();
    assert!(app.session.active().unwrap().doc.swatch("Clay 3").is_some());
}

const SWATCH_IDS: [&str; 9] = [
    "web-safe-216",
    "grays-neutrals",
    "earth-tones",
    "skin-tone-ramps",
    "pastels",
    "brights",
    "metallic-gradients",
    "perceptual-scales",
    "harmony-sets",
];

#[test]
fn save_dialog_writes_user_libraries_that_the_window_menu_lists() {
    let dir = std::env::temp_dir().join(format!("vc-library-panel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = crate::testing::windowed(app());
    app.session.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let user_items = |app: &VectorcraftApp| -> Vec<(String, String)> {
        crate::menus::menu_entries(app)
            .into_iter()
            .filter(|e| e.path == ["Window", "Artwork Libraries", "Swatch Libraries", "User Defined"])
            .map(|e| (e.label, e.command.unwrap_or_default()))
            .collect()
    };
    assert!(user_items(&app).is_empty(), "empty slots are hidden");
    app.run("ui.saveSwatchLibrary", json!({"names": ["Brights"]})).unwrap();
    confirm_save(&mut app, &[("name", json!("Loud")), ("selectedOnly", json!(true))]);
    assert_eq!(user_items(&app), [("Loud".to_string(), "window.userSwatchLibrary1".to_string())]);
    app.run("window.userSwatchLibrary1", json!({})).unwrap();
    assert_eq!(last_open(&app.ui).map(|p| p.id.as_str()), Some("user/Loud.vcswatches"));
    let (_, lib) = SwatchLibraries::get(&app, "user/Loud.vcswatches").unwrap();
    assert_eq!((lib.groups.len(), lib.len()), (1, 5), "only the selected group");
    let _ = std::fs::remove_dir_all(dir);
}

/// A CSS library of a gradient with more stops than CSS gets shows the command's warning in the
/// status bar: saved with the dialog as a User Defined library or to a file, and with the command.
#[test]
fn a_css_library_without_some_stops_shows_the_warning() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Swatch};
    let dir = vectorcraft_testkit::temp_dir("library-panel-css-stops");
    let services = crate::Services { write: Some(Box::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let picker = scripted(&mut app);
    app.session.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.session
        .edit("Swatch", |d, _| {
            let stops = (0..4000_u16).map(|i| {
                let color = if i.is_multiple_of(2) { Color::rgb8(255, 0, 0) } else { Color::rgb8(0, 255, 255) };
                GradientStop::new(f32::from(i) / 3999.0, color)
            });
            let gradient = Gradient { method: GradientMethod::HueClockwise, ..Gradient::new(GradientKind::Linear, stops.collect()) };
            let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            d.swatches.push(Swatch { name: "Wheel".into(), paint, global: false, spot: false });
            Ok(())
        })
        .unwrap();
    let reply = app.run("swatch.library.save", json!({"format": "css"})).unwrap();
    let warning = crate::io::notes_of(&reply).pop().expect("the gradient needs more stops than CSS gets");
    assert!(warning.contains("Wheel"), "{warning}");
    assert_eq!(app.ui.status, warning);

    let fields = |to: &str| [("format", json!("css")), ("name", json!("Kit")), ("saveTo", json!(to))];
    app.run("ui.saveSwatchLibrary", json!({})).unwrap();
    confirm_save(&mut app, &fields("user"));
    assert_eq!(app.ui.status, format!("Saved to User Defined: Kit; {warning}"));
    app.run("ui.saveSwatchLibrary", json!({})).unwrap();
    confirm_save(&mut app, &fields("file"));
    save_to_tmp(&mut app, &picker);
    assert_eq!(app.ui.status, format!("Saved /tmp/Kit.css with 1 note: {warning}"));

    app.services.write = Some(Box::new(|_, _| Err("disk full".into())));
    app.run("ui.saveSwatchLibrary", json!({})).unwrap();
    confirm_save(&mut app, &fields("file"));
    save_to_tmp(&mut app, &picker);
    assert!(app.told.0.iter().any(|(message, detail)| message.starts_with("Can't save") && detail.contains("disk full")), "{:?}", app.told.0);
    assert!(app.ui.status.ends_with("disk full"), "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saving_to_a_file_and_opening_a_palette_file() {
    let written = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let w = written.clone();
    let services = crate::Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let picker = scripted(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("ui.saveSwatchLibrary", json!({})).unwrap();
    confirm_save(&mut app, &[("format", json!("gpl"))]);
    save_to_tmp(&mut app, &picker);
    let (path, bytes) = written.borrow()[0].clone();
    assert!(path.ends_with(".gpl"), "{path}");
    let text = String::from_utf8(bytes).unwrap();
    assert!(
        text.starts_with(
            "GIMP Palette
"
        ) && text.contains(
            "	Red
"
        ),
        "{text}"
    );
    // Opening a palette file opens it in the library panel.
    crate::io::open_bytes(&mut app, "Saved.gpl", text.as_bytes(), None).unwrap();
    let open = last_open(&app.ui).cloned().unwrap();
    assert!(open.id.starts_with("loaded/"), "{open:?}");
    assert_eq!(app.session.documents().len(), 1, "not opened as a document");
    let other = SwatchLibraries::list(&app).into_iter().find(|l| l.id == open.id).unwrap();
    assert_eq!(other.submenu, Some("Other Libraries"));
    // Built-in libraries' names are interface labels; a file's is shown as it is.
    for l in SwatchLibraries::list(&app) {
        assert_eq!(builtin_library(&l.id), !matches!(l.submenu, Some("User Defined" | "Other Libraries")), "{}", l.id);
    }
    assert!(!builtin_library(&open.id) && builtin_library(vectorcraft_engine::cmd::swatchlib::DOCUMENT_SWATCHES));
}

fn browser_library<K: LibraryKind>(filename: &str, bytes: &[u8], entry: &str) -> Option<String> {
    let mut app = app();
    app.services.download = Some(Box::new(|_, _| Ok(())));
    let picker = scripted(&mut app);
    let undo = undo_len(&app);
    crate::tests::picks::asks(&mut app, &format!("{}.other", K::OPEN));
    picker.answer_contents(&[(filename, bytes)]);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::poll(&mut app, &ctx);
    assert_eq!((app.session.documents().len(), undo_len(&app)), (1, undo), "loading a library does not change the drawing");
    let open = last_open(&app.ui)?;
    assert_eq!(open.kind, K::KIND);
    assert!(is_open(&app.ui, &open.panel()));
    let (name, library) = K::get(&app, &open.id)?;
    assert!(K::rows(&library, &open.id).iter().any(|row| row.name == entry && row.item.is_some()), "{entry} is in the {name} library");
    Some(name)
}

#[test]
fn other_library_opens_browser_pick_contents_for_each_panel_kind() {
    use crate::panels::{brushes::BrushLibraries, graphic_styles::GraphicStyleLibraries, symbols::SymbolLibraries};

    let mut source = app();
    source.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    source.run("graphicStyle.new", json!({"name": "Studio Style"})).unwrap();
    source.run("symbol.new", json!({"name": "Studio Symbol"})).unwrap();
    source.run("brush.new", json!({"type": "bristle", "name": "Studio Brush"})).unwrap();
    let encoded = source.run("document.serialize", json!({})).unwrap();
    let document = vectorcraft_format::base64_decode(encoded["dataBase64"].as_str().unwrap()).unwrap();
    let palette = b"GIMP Palette\nName: Browser Palette\n#\n255   0   0\tBrowser Red\n";
    let loaded = [
        browser_library::<SwatchLibraries>("Browser Palette.gpl", palette, "Browser Red"),
        browser_library::<BrushLibraries>("Browser Studio.vectorcraft", &document, "Studio Brush"),
        browser_library::<SymbolLibraries>("Browser Studio.vectorcraft", &document, "Studio Symbol"),
        browser_library::<GraphicStyleLibraries>("Browser Studio.vectorcraft", &document, "Studio Style"),
    ];
    assert_eq!(loaded.map(|name| name.unwrap_or_default()), ["Browser Palette", "Browser Studio", "Browser Studio", "Browser Studio"]);
}

/// An SVG whose HTML content the import leaves out, with a note.
const NOTED_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="10" height="10"/><foreignObject width="50" height="50"><p xmlns="http://www.w3.org/1999/xhtml">Hi</p></foreignObject></svg>"##;

/// The status bar's line for [`NOTED_SVG`].
fn noted_status() -> String {
    crate::io::opened_with_notes(1, "1 object with HTML content (foreignObject) was left out")
}

/// Loads the noted SVG with Other Library… of `K` → the app and the panel it opened.
fn noted_library<K: LibraryKind>(path: &std::path::Path) -> (VectorcraftApp, String) {
    std::fs::write(path, NOTED_SVG).unwrap();
    let mut app = app();
    let panel = panel_of(app.run(&format!("{}.other", K::OPEN), json!({ "path": path })).unwrap());
    (app, panel)
}

/// The notes show when the file is loaded, and not again when the app starts with the persistent panel.
fn shows_load_notes_once<K: LibraryKind>(path: &std::path::Path) {
    let (mut app, panel) = noted_library::<K>(path);
    assert_eq!(app.ui.status, noted_status(), "{}", K::KIND);
    app.run("ui.libraryPanel", json!({"panel": panel, "persistent": true})).unwrap();
    let next = restarted(&app);
    let (_, id) = parse(&panel).unwrap();
    assert!(K::get(&next, id).is_some(), "{}: the file is read again", K::KIND);
    assert_eq!(next.ui.status, "", "{}", K::KIND);
}

#[test]
fn other_library_shows_a_documents_import_notes_once() {
    use crate::panels::{brushes::BrushLibraries, graphic_styles::GraphicStyleLibraries, symbols::SymbolLibraries};

    let path = std::env::temp_dir().join(format!("vc-library-notes-{}.svg", std::process::id()));
    shows_load_notes_once::<SwatchLibraries>(&path);
    shows_load_notes_once::<BrushLibraries>(&path);
    shows_load_notes_once::<SymbolLibraries>(&path);
    shows_load_notes_once::<GraphicStyleLibraries>(&path);
    let _ = std::fs::remove_file(path);
}

#[test]
fn locate_library_shows_the_import_notes_of_the_document_it_loads() {
    let path = std::env::temp_dir().join(format!("vc-located-notes-{}.svg", std::process::id()));
    let (mut app, panel) = noted_library::<SwatchLibraries>(&path);
    app.run("ui.libraryPanel", json!({"panel": panel, "persistent": true})).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut next = restarted(&app);
    assert!(next.ui.status.contains("not found"), "{}", next.ui.status);
    std::fs::write(&path, NOTED_SVG).unwrap();
    next.run("ui.libraryPanel.locate", json!({"panel": panel, "path": path})).unwrap();
    assert_eq!(next.ui.status, noted_status());
    let _ = std::fs::remove_file(path);
}

#[test]
fn swatch_exchange_files_without_a_path_open_in_the_library_panel() {
    // A file opened on the web has no path; open_bytes passes its bytes as dataBase64.
    let mut app = app();
    crate::io::open_bytes(&mut app, "Brand.ase", &vectorcraft_testkit::ase::sample(), None).unwrap();
    let open = last_open(&app.ui).cloned().unwrap();
    assert_eq!(open.id, "loaded/Brand.ase");
    let (_, lib) = SwatchLibraries::get(&app, &open.id).unwrap();
    assert_eq!((lib.len(), lib.groups.len()), (4, 1));
    assert_eq!(app.session.documents().len(), 1, "not opened as a document");
}

fn docking(app: &VectorcraftApp) -> &craft::behavior::dock::Layout<String> {
    app.ui.dock_workspace.layout()
}

fn panel_of(reply: Value) -> String {
    reply["panel"].as_str().expect("the reply names the panel").to_string()
}

fn groups(app: &VectorcraftApp) -> Vec<Vec<String>> {
    docking(app).floating.iter().map(crate::panel_docking::window_panels).collect()
}

#[test]
fn each_library_opens_in_a_panel_of_its_own() {
    let mut app = app();
    // Without the shared layout yet, `window.panel` floats a library panel too.
    app.run("window.panel", json!({"panel": "library:swatches:earth-tones"})).unwrap();
    assert!(is_open(&app.ui, "library:swatches:earth-tones"));
    app.run("window.panel.close", json!({"panel": "library:swatches:earth-tones"})).unwrap();
    let pastels = panel_of(app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap());
    let brights = panel_of(app.run("window.swatchLibrary", json!({"library": "Brights"})).unwrap());
    let styles = panel_of(app.run("window.graphicStyleLibrary", json!({"library": "hand-drawn"})).unwrap());
    assert_eq!([&pastels, &brights, &styles], ["library:swatches:pastels", "library:swatches:brights", "library:graphicStyles:hand-drawn"]);
    assert_eq!(groups(&app), [vec![pastels.clone()], vec![brights.clone()], vec![styles.clone()]], "each floats on its own");
    assert_ne!(docking(&app).floating[0].rect, docking(&app).floating[1].rect, "one beside another");
    assert_eq!(tab_label(&app, &brights).as_deref(), Some("Brights"));
    // Opening an open library brings its panel forward.
    app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    assert_eq!(groups(&app).len(), 3);
    assert_eq!(last_open(&app.ui).map(LibraryPanel::panel), Some(pastels.clone()));
    // They group, dock and close as any panel, and `window.panel` shows one again.
    app.run("window.panel.move", json!({"panel": brights, "anchor": pastels})).unwrap();
    assert!(groups(&app).contains(&vec![pastels.clone(), brights.clone()]), "{:?}", groups(&app));
    app.run("window.panel.dock", json!({"panel": styles})).unwrap();
    assert!(docking(&app).contains(&styles) && !docking(&app).floating.iter().any(|g| g.contains(&styles)), "docked");
    app.run("window.panel.close", json!({"panel": brights})).unwrap();
    assert!(!is_open(&app.ui, &brights) && is_open(&app.ui, &pastels));
    app.run("window.panel", json!({"panel": brights})).unwrap();
    assert!(is_open(&app.ui, &brights));
    assert!(app.ui.dock_workspace.validate().is_ok());
    // `library: null` closes the panels of its kind.
    app.run("window.swatchLibrary", json!({"library": null})).unwrap();
    assert!(!any_open::<SwatchLibraries>(&app.ui) && is_open(&app.ui, &styles));
    // What isn't a library panel's id.
    for bad in ["library:nope:x", "library:swatches:", "library:swatches", "Library:swatches:pastels"] {
        assert!(crate::menus::normalize_panel(bad).is_none(), "{bad}");
    }
    assert!(app.run("ui.libraryPanel", json!({"panel": "layers"})).is_err());
    assert!(app.run("ui.libraryPanel", json!({"panel": pastels, "persistent": true})).is_err(), "closed and not persistent");
    assert!(app.run("ui.libraryPanel", json!({"panel": styles, "view": "huge"})).is_err());
}

/// One frame of `draw` with `events`, after the frames `ctx` ran.
fn draw_frame(app: &mut VectorcraftApp, ctx: &egui::Context, draw: &dyn Fn(&mut VectorcraftApp, &mut Ui), events: Vec<Event>) -> egui::FullOutput {
    let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
    let time = Some(ctx.input(|i| i.time) + 0.1);
    let mut out = ctx.run_ui(egui::RawInput { events, time, screen_rect, ..Default::default() }, |ui| draw(app, ui));
    out.textures_delta.clear();
    out
}

/// Whether the control `draw` shows that screen readers name `label` is enabled, and its center.
fn control(app: &mut VectorcraftApp, ctx: &egui::Context, draw: &dyn Fn(&mut VectorcraftApp, &mut Ui), label: &str) -> (bool, Pos2) {
    draw_frame(app, ctx, draw, vec![]);
    let out = draw_frame(app, ctx, draw, vec![]);
    let nodes = &out.platform_output.accesskit_update.as_ref().expect("an accessibility tree").nodes;
    let (_, node) = nodes.iter().find(|(_, n)| n.label().map(str::trim) == Some(label)).unwrap_or_else(|| panic!("no control named {label:?}"));
    let b = node.bounds().expect("bounds");
    (!node.is_disabled(), Pos2::new((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5))
}

/// A click at `at` in a frame of `draw`.
fn click_at(app: &mut VectorcraftApp, ctx: &egui::Context, draw: &dyn Fn(&mut VectorcraftApp, &mut Ui), at: Pos2) {
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    draw_frame(app, ctx, draw, vec![Event::PointerMoved(at)]);
    draw_frame(app, ctx, draw, vec![button(true)]);
    draw_frame(app, ctx, draw, vec![button(false)]);
}

/// The app restarted with the preferences `app` saves.
fn restarted(app: &VectorcraftApp) -> VectorcraftApp {
    let saved: crate::UiState = serde_json::from_slice(&serde_json::to_vec(&app.ui).unwrap()).unwrap();
    let mut next = VectorcraftApp::new(Session::new(), Default::default());
    next.ui = saved.sanitized();
    restore(&mut next);
    next
}

#[test]
fn persistent_panels_reopen_at_startup_with_their_settings() {
    let dir = std::env::temp_dir().join(format!("vc-persistent-libraries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let gpl = dir.join("Brand.gpl");
    std::fs::write(&gpl, "GIMP Palette\nName: Brand\n#\n255   0   0\tRed\n").unwrap();
    let mut app = app();
    let pastels = panel_of(app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap());
    let brights = panel_of(app.run("window.swatchLibrary", json!({"library": "brights"})).unwrap());
    let brand = panel_of(app.run("window.swatchLibrary.other", json!({"path": gpl.to_string_lossy()})).unwrap());
    let r = app.run("ui.libraryPanel", json!({"panel": pastels, "persistent": true, "view": "largeList", "showFind": false})).unwrap();
    assert_eq!((r["persistent"].as_bool(), r["view"].as_str(), r["showFind"].as_bool()), (Some(true), Some("largeList"), Some(false)));
    app.run("ui.libraryPanel", json!({"panel": brand, "persistent": true})).unwrap();
    app.run("window.panel.float", json!({"panel": pastels, "x": 40, "y": 90})).unwrap();
    let saved = docking(&app).floating.iter().find(|g| g.contains(&pastels)).unwrap().rect;
    // A persistent panel reopens even when it was closed.
    app.run("window.panel.close", json!({"panel": brand})).unwrap();
    let next = restarted(&app);
    assert!(is_open(&next.ui, &pastels) && is_open(&next.ui, &brand), "{}", next.ui.status);
    assert!(!is_open(&next.ui, &brights), "a panel that isn't persistent closed with the app");
    let group = docking(&next).floating.iter().find(|g| g.contains(&pastels)).unwrap();
    assert_eq!(group.rect.min, saved.min, "where it was");
    let s = settings(&next.ui, "swatches", "pastels").unwrap();
    assert_eq!((s.view, s.hide_find, s.persistent), (Some(View::LargeList), true, true));
    let (_, id) = parse(&brand).unwrap();
    assert!(SwatchLibraries::get(&next, id).is_some_and(|(_, lib)| lib.swatch("Red").is_some()), "read again from its file");
    assert!(next.ui.status.is_empty(), "{}", next.ui.status);
    // Unchecked, a panel no longer reopens; one whose file is gone reopens as missing, with a note.
    let mut next = next;
    next.run("ui.libraryPanel", json!({"panel": pastels, "persistent": false})).unwrap();
    std::fs::remove_file(&gpl).unwrap();
    let last = restarted(&next);
    assert!(!is_open(&last.ui, &pastels) && is_open(&last.ui, &brand));
    assert!(last.ui.status.contains("Brand.gpl"), "{}", last.ui.status);
    assert_eq!(last.ui.library_panels.iter().map(LibraryPanel::panel).collect::<Vec<_>>(), [brand]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_persistent_panel_whose_file_is_gone_is_listed_as_missing_until_located() {
    let dir = std::env::temp_dir().join(format!("vc-missing-library-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("moved")).unwrap();
    let palette = "GIMP Palette\nName: Brand\n#\n255   0   0\tRed\n";
    let gpl = dir.join("Brand.gpl");
    std::fs::write(&gpl, palette).unwrap();
    let mut app = app();
    let brand = panel_of(app.run("window.swatchLibrary.other", json!({"path": gpl.to_string_lossy()})).unwrap());
    app.run("ui.libraryPanel", json!({"panel": brand, "persistent": true, "view": "smallList"})).unwrap();
    std::fs::remove_file(&gpl).unwrap();
    // The panel reopens showing its library as missing, and the preferences keep it.
    let mut next = restarted(&app);
    tidy(&mut next);
    assert!(is_open(&next.ui, &brand), "{}", next.ui.status);
    assert!(next.ui.status.contains("Brand.gpl"), "{}", next.ui.status);
    let (_, gone) = parse(&brand).unwrap();
    let s = settings(&next.ui, "swatches", gone).cloned().unwrap();
    assert_eq!((s.path, s.persistent, s.view), (Some(gpl.to_string_lossy().into_owned()), true, Some(View::SmallList)));
    assert_eq!(tab_label(&next, &brand).as_deref(), Some("Brand"));
    // Closed, it opens again by its library's id.
    next.run("window.panel.close", json!({"panel": brand})).unwrap();
    let r = next.run("window.swatchLibrary", json!({"library": gone})).unwrap();
    assert_eq!((r["panel"].as_str(), r["name"].as_str(), r["count"].as_u64()), (Some(brand.as_str()), Some("Brand"), Some(0)));
    assert!(is_open(&next.ui, &brand));
    let text = crate::tests_labels::painted_text(&mut next, |app, ui| show(app, ui, &brand));
    let shown = format!("Missing: {}", gpl.to_string_lossy());
    assert!(text.contains(&shown), "{text}");
    let ctx = context();
    let body = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &brand);
    // Without a picker, Locate Library… is dimmed, a click on it does nothing and the panel stays missing.
    next.ui.status.clear();
    let (enabled, at) = control(&mut next, &ctx, &body, "Locate Library…");
    assert!(!enabled, "Locate Library… is dimmed without a picker");
    click_at(&mut next, &ctx, &body, at);
    draw_frame(&mut next, &ctx, &body, vec![]);
    assert!(next.ui.status.is_empty() && is_open(&next.ui, &brand), "{}", next.ui.status);
    assert!(neighbour::<SwatchLibraries>(&next, gone, 1).is_none(), "no library to step from");
    let mut next = restarted(&next);
    assert!(is_open(&next.ui, &brand), "still listed after another restart");
    // Locate Library… reads the file where it is now and shows it in the same panel.
    assert!(next.run("ui.libraryPanel.locate", json!({"panel": "layers"})).is_err());
    let moved = dir.join("moved").join("Brand.gpl");
    std::fs::write(&moved, palette).unwrap();
    let picked = moved.to_string_lossy().into_owned();
    let picker = scripted(&mut next);
    let (enabled, at) = control(&mut next, &ctx, &body, "Locate Library…");
    assert!(enabled, "Locate Library… is available with a picker");
    click_at(&mut next, &ctx, &body, at);
    assert_eq!(picker.requests().len(), 1, "the click opens the picker");
    // The picker's answer arrives on a later pass.
    picker.answer(&[&picked]);
    let window = next.ui_ctx.clone().expect("a window context");
    crate::tests::picks::poll(&mut next, &window);
    let located = panel_id("swatches", &format!("loaded/{}", moved.to_string_lossy()));
    assert!(!is_open(&next.ui, &brand) && is_open(&next.ui, &located), "{}", next.ui.status);
    let (_, id) = parse(&located).unwrap();
    assert!(SwatchLibraries::get(&next, id).is_some_and(|(_, lib)| lib.swatch("Red").is_some()));
    let s = settings(&next.ui, "swatches", id).cloned().unwrap();
    assert_eq!((s.path, s.persistent, s.view), (Some(moved.to_string_lossy().into_owned()), true, Some(View::SmallList)));
    assert!(settings(&next.ui, "swatches", gone).is_none());
    assert!(neighbour::<SwatchLibraries>(&next, id, 1).is_some(), "a library to step from");
    let last = restarted(&next);
    assert!(is_open(&last.ui, &located) && last.ui.status.is_empty(), "{}", last.ui.status);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn locate_library_loads_browser_contents_into_the_missing_panel() {
    let path = std::env::temp_dir().join(format!("vc-browser-locate-{}.gpl", std::process::id()));
    let palette = b"GIMP Palette\nName: Replacement\n#\n255   0   0\tNew Red\n";
    std::fs::write(&path, palette).unwrap();
    let mut app = app();
    let missing = panel_of(app.run("window.swatchLibrary.other", json!({"path": path})).unwrap());
    app.run("ui.libraryPanel", json!({"panel": missing, "persistent": true, "view": "smallList"})).unwrap();
    std::fs::remove_file(&path).unwrap();

    let mut app = restarted(&app);
    tidy(&mut app);
    app.services.download = Some(Box::new(|_, _| Ok(())));
    let picker = scripted_browser(&mut app);
    let body = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &missing);
    let (enabled, _) = control(&mut app, &context(), &body, "Locate Library…");
    assert!(enabled, "a browser picker reads the library's contents");
    assert_eq!(app.run("ui.libraryPanel.locate", json!({"panel": missing})), Ok(json!({"pending": "fileDialog"})));
    picker.answer_contents(&[("Replacement.gpl", palette)]);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::poll(&mut app, &ctx);

    assert!(!is_open(&app.ui, &missing), "the missing panel has been recovered");
    let panel = last_open(&app.ui).unwrap();
    assert!(is_open(&app.ui, &panel.panel()));
    assert_eq!((panel.persistent, panel.view), (true, Some(View::SmallList)));
    assert!(SwatchLibraries::get(&app, &panel.id).is_some_and(|(_, lib)| lib.swatch("New Red").is_some()));
}

/// The node screen readers name `label` in the frame `out`, and whether that frame focused it.
fn focused(out: &egui::FullOutput, label: &str) -> (bool, bool) {
    let update = out.platform_output.accesskit_update.as_ref().expect("an accessibility tree");
    let node = update.nodes.iter().find(|(_, n)| n.label().map(str::trim) == Some(label));
    (node.is_some(), node.is_some_and(|(id, _)| *id == update.focus))
}

#[test]
fn locate_library_follows_the_web_shells_browser_picker_for_every_missing_library() {
    let dir = std::env::temp_dir().join(format!("vc-web-locate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = app();
    let mut panels = Vec::new();
    for name in ["Brand", "Spring"] {
        let gpl = dir.join(format!("{name}.gpl"));
        std::fs::write(&gpl, format!("GIMP Palette\nName: {name}\n#\n255   0   0\tRed\n")).unwrap();
        let panel = panel_of(app.run("window.swatchLibrary.other", json!({"path": gpl.to_string_lossy()})).unwrap());
        app.run("ui.libraryPanel", json!({"panel": panel, "persistent": true})).unwrap();
        panels.push(panel);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    let mut app = restarted(&app);
    tidy(&mut app);
    assert!(panels.iter().all(|p| is_open(&app.ui, p)), "{}", app.ui.status);
    let tab = Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    for panel in &panels {
        let body = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, panel);
        let ctx = context();
        assert!(!control(&mut app, &ctx, &body, "Locate Library…").0, "{panel}: dimmed without a picker");
        for _ in 0..4 {
            let out = draw_frame(&mut app, &ctx, &body, vec![tab.clone()]);
            assert_eq!(focused(&out, "Locate Library…"), (true, false), "{panel}: Tab does not focus the dimmed button");
        }
    }
    // The web shell installs its browser file service in the window's context only.
    app.services.download = Some(Box::new(|_, _| Ok(())));
    let picker = crate::tests::picks::scripted_web(&mut app);
    for panel in &panels {
        let body = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, panel);
        let ctx = context();
        let (enabled, at) = control(&mut app, &ctx, &body, "Locate Library…");
        assert!(enabled, "{panel}: the window's browser picker reads the library's contents");
        let mut reached = false;
        for _ in 0..4 {
            reached |= focused(&draw_frame(&mut app, &ctx, &body, vec![tab.clone()]), "Locate Library…").1;
        }
        assert!(reached, "{panel}: Tab reaches the available button");
        click_at(&mut app, &ctx, &body, at);
        let kind = picker.requests().last().map(|r| r.kind);
        assert!(matches!(kind, Some(craft::host::PickKind::Open)), "{panel}: the click opens the picker");
        picker.cancel();
        let window = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &window);
    }
    assert_eq!(picker.requests().len(), panels.len(), "one pick for each missing library");
}

#[test]
fn locating_a_library_open_in_its_own_panel_brings_that_panel_forward() {
    let dir = std::env::temp_dir().join(format!("vc-locate-open-library-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let palette = "GIMP Palette\nName: Brand\n#\n255   0   0\tRed\n";
    let gpl = dir.join("Brand.gpl");
    std::fs::write(&gpl, palette).unwrap();
    let mut app = app();
    let brand = panel_of(app.run("window.swatchLibrary.other", json!({"path": gpl.to_string_lossy()})).unwrap());
    app.run("ui.libraryPanel", json!({"panel": brand, "persistent": true})).unwrap();
    std::fs::remove_file(&gpl).unwrap();
    let mut next = restarted(&app);
    let copy = dir.join("Copy.gpl");
    std::fs::write(&copy, palette).unwrap();
    let other = panel_of(next.run("window.swatchLibrary.other", json!({"path": copy.to_string_lossy()})).unwrap());
    next.run("window.panel.close", json!({"panel": brand})).unwrap();
    assert!(next.run("ui.libraryPanel.locate", json!({"panel": brand, "path": copy.to_string_lossy()})).is_err(), "a closed panel");
    next.run("window.panel", json!({"panel": brand})).unwrap();
    let r = next.run("ui.libraryPanel.locate", json!({"panel": brand, "path": copy.to_string_lossy()})).unwrap();
    assert_eq!((r["panel"].as_str(), r["persistent"].as_bool()), (Some(other.as_str()), Some(true)));
    assert!(!is_open(&next.ui, &brand) && is_open(&next.ui, &other));
    assert!(next.ui.library_panels.iter().all(|p| p.panel() != brand), "the missing panel is forgotten");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn locate_library_leaves_a_panel_whose_library_is_there_alone() {
    let dir = std::env::temp_dir().join(format!("vc-locate-found-library-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let gpl = dir.join("Brand.gpl");
    std::fs::write(&gpl, "GIMP Palette\nName: Brand\n#\n255   0   0\tRed\n").unwrap();
    let mut app = app();
    let pastels = panel_of(app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap());
    for persistent in [false, true] {
        app.run("ui.libraryPanel", json!({"panel": pastels, "persistent": persistent})).unwrap();
        let e = app.run("ui.libraryPanel.locate", json!({"panel": pastels, "path": gpl.to_string_lossy()})).unwrap_err();
        assert!(e.contains("isn't missing its library"), "{e}");
        assert!(is_open(&app.ui, &pastels), "persistent: {persistent}");
        assert_eq!(settings(&app.ui, "swatches", "pastels").map(|s| s.persistent), Some(persistent));
    }
    assert!(SwatchLibraries::get(&app, &format!("loaded/{}", gpl.to_string_lossy())).is_none(), "the file isn't loaded");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn locate_library_reads_a_missing_library_whose_panel_is_no_longer_persistent() {
    let dir = std::env::temp_dir().join(format!("vc-locate-not-persistent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("moved")).unwrap();
    let palette = "GIMP Palette\nName: Brand\n#\n255   0   0\tRed\n";
    let gpl = dir.join("Brand.gpl");
    std::fs::write(&gpl, palette).unwrap();
    let mut app = app();
    let brand = panel_of(app.run("window.swatchLibrary.other", json!({"path": gpl.to_string_lossy()})).unwrap());
    app.run("ui.libraryPanel", json!({"panel": brand, "persistent": true})).unwrap();
    std::fs::remove_file(&gpl).unwrap();
    let mut next = restarted(&app);
    // After a command turns Persistent off, the panel stays open on its missing library until the next frame's tidy.
    next.run("ui.libraryPanel", json!({"panel": brand, "persistent": false})).unwrap();
    assert!(is_open(&next.ui, &brand));
    let moved = dir.join("moved").join("Brand.gpl");
    std::fs::write(&moved, palette).unwrap();
    let r = next.run("ui.libraryPanel.locate", json!({"panel": brand, "path": moved.to_string_lossy()})).unwrap();
    let located = panel_id("swatches", &format!("loaded/{}", moved.to_string_lossy()));
    assert_eq!((r["panel"].as_str(), r["persistent"].as_bool()), (Some(located.as_str()), Some(false)));
    assert!(!is_open(&next.ui, &brand) && is_open(&next.ui, &located), "{}", next.ui.status);
    let (_, id) = parse(&located).unwrap();
    assert!(SwatchLibraries::get(&next, id).is_some_and(|(_, lib)| lib.swatch("Red").is_some()));
    tidy(&mut next);
    assert!(is_open(&next.ui, &located), "its library is there now");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_open_panel_whose_library_is_missing_is_brought_forward_by_its_id_when_not_persistent() {
    let dir = std::env::temp_dir().join(format!("vc-open-not-persistent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let gpl = dir.join("Brand.gpl");
    std::fs::write(&gpl, "GIMP Palette\nName: Brand\n#\n255   0   0\tRed\n").unwrap();
    let mut app = app();
    let brand = panel_of(app.run("window.swatchLibrary.other", json!({"path": gpl.to_string_lossy()})).unwrap());
    app.run("ui.libraryPanel", json!({"panel": brand, "persistent": true})).unwrap();
    std::fs::remove_file(&gpl).unwrap();
    let mut next = restarted(&app);
    // After a command turns Persistent off, the panel stays open on its missing library until the next frame's tidy.
    next.run("ui.libraryPanel", json!({"panel": brand, "persistent": false})).unwrap();
    let (_, gone) = parse(&brand).unwrap();
    let r = next.run("window.swatchLibrary", json!({"library": gone})).unwrap();
    assert_eq!((r["panel"].as_str(), r["name"].as_str(), r["count"].as_u64()), (Some(brand.as_str()), Some("Brand"), Some(0)));
    assert!(is_open(&next.ui, &brand));
    tidy(&mut next);
    assert!(!is_open(&next.ui, &brand), "a panel that isn't persistent still closes");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn previous_and_next_show_the_neighbouring_library_in_the_same_panel() {
    let mut app = app();
    let first_id = SWATCH_IDS[0];
    let last = SwatchLibraries::list(&app).pop().unwrap().id;
    assert_eq!(last, "optical-effects", "gradient and then pattern libraries come after the swatch libraries");
    assert_eq!(neighbour::<SwatchLibraries>(&app, "radial-glows", 1).as_deref(), Some("geometric-patterns"));
    assert_eq!(neighbour::<SwatchLibraries>(&app, "geometric-patterns", 1).as_deref(), Some("grit-textures"));
    assert_eq!(neighbour::<SwatchLibraries>(&app, "grit-textures", 1).as_deref(), Some("optical-effects"));
    assert_eq!(neighbour::<SwatchLibraries>(&app, first_id, -1), Some(last), "wraps around");
    assert_eq!(neighbour::<SwatchLibraries>(&app, "web-safe-216", 1).as_deref(), Some(SWATCH_IDS[1]));
    let first = panel_of(app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap());
    app.run("window.panel.float", json!({"panel": first, "x": 50, "y": 60})).unwrap();
    app.run("ui.libraryPanel", json!({"panel": first, "persistent": true, "view": "smallList"})).unwrap();
    let saved = docking(&app).floating.iter().find(|g| g.contains(&first)).unwrap().rect;
    step::<SwatchLibraries>(&mut app, "pastels", 1);
    let next = panel_id("swatches", SWATCH_IDS[5]);
    assert!(!is_open(&app.ui, &first) && is_open(&app.ui, &next), "{}", app.ui.status);
    let group = docking(&app).floating.iter().find(|g| g.contains(&next)).unwrap();
    assert_eq!((group.panels().count(), group.rect.min), (1, saved.min), "in its place");
    let s = settings(&app.ui, "swatches", SWATCH_IDS[5]).unwrap();
    assert_eq!((s.view, s.persistent), (Some(View::SmallList), true), "the panel keeps its settings");
    assert!(settings(&app.ui, "swatches", "pastels").is_none());
    assert!(app.ui.dock_workspace.validate().is_ok());
    // A library open in a panel of its own is brought forward instead.
    app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    let r = app.run("ui.libraryPanel", json!({"panel": next, "library": "Pastels"})).unwrap();
    assert_eq!(r["panel"], json!(first));
    assert!(is_open(&app.ui, &next) && is_open(&app.ui, &first));
}

#[test]
fn a_panel_closes_when_its_library_is_gone() {
    let dir = std::env::temp_dir().join(format!("vc-gone-library-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Gone.gpl"), "GIMP Palette\nName: Gone\n#\n0 0 0\tInk\n").unwrap();
    std::fs::write(dir.join("Kept.gpl"), "GIMP Palette\nName: Kept\n#\n0 0 0\tInk\n").unwrap();
    let mut app = app();
    app.session.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let panel = panel_of(app.run("window.swatchLibrary", json!({"library": "user/Gone.gpl"})).unwrap());
    let kept = panel_of(app.run("window.swatchLibrary", json!({"library": "user/Kept.gpl"})).unwrap());
    app.run("ui.libraryPanel", json!({"panel": kept, "persistent": true})).unwrap();
    tidy(&mut app);
    assert!(is_open(&app.ui, &panel));
    std::fs::remove_file(dir.join("Gone.gpl")).unwrap();
    std::fs::remove_file(dir.join("Kept.gpl")).unwrap();
    app.session.swatch_libraries.rescan();
    tidy(&mut app);
    assert!(!is_open(&app.ui, &panel));
    // A persistent panel stays open and shows its library as missing.
    assert!(is_open(&app.ui, &kept));
    assert_eq!(tab_label(&app, &kept).as_deref(), Some("Kept"));
    let text = crate::tests_labels::painted_text(&mut app, |app, ui| show(app, ui, &kept));
    assert!(text.contains("Missing: user/Kept.gpl"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A built-in swatch library lists its swatches and color groups in the UI language, a numbered
/// swatch with its number as it is, and Find matches the name shown and the swatch's own name. A
/// click adds the swatch under its own name. A color value, and a User Defined or loaded
/// library's names, are shown as they are.
#[test]
fn built_in_library_swatches_are_listed_in_the_ui_language() {
    let mut app = app();
    let ctx = context();
    crate::i18n::set_current(crate::i18n::Lang::from_code("fr").expect("fr registered"));
    app.run("window.swatchLibrary", json!({"library": "earth-tones"})).unwrap();
    let panel = shown(&app);
    app.run("ui.libraryPanel", json!({"panel": panel, "view": "smallList"})).unwrap();
    let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &panel);
    draw_frame(&mut app, &ctx, &draw, vec![]);
    let out = draw_frame(&mut app, &ctx, &draw, vec![]);
    let painted = crate::tests_labels::shapes_text(&out);
    let texts: Vec<_> = painted.lines().collect();
    assert!(texts.contains(&"Argile") && texts.contains(&"Argile 1"), "{texts:?}");
    assert!(!texts.contains(&"Clay") && !texts.contains(&"Clay 1"), "{texts:?}");
    let lib = SwatchLibraries::get(&app, "earth-tones").unwrap().1;
    // The browser's Find matches the shown name and the stored one.
    let rows = SwatchLibraries::rows(&lib, "earth-tones");
    let shown_rows = browser_rows::<SwatchLibraries>(&panel, "earth-tones", &rows);
    let clay = shown_rows.iter().find(|r| r.key.name == "Clay 2").expect("Clay 2 is listed");
    assert_eq!(clay.search_name.as_deref(), Some("Clay 2"));
    assert_eq!(SwatchLibraries::label("loaded/1", "Clay"), "Clay", "another library's swatch shows its own name only");
    assert_eq!(SwatchLibraries::label("grays-neutrals", "K=35"), "K=35");
    assert_eq!(SwatchLibraries::label("user/1", "Clay 3"), "Clay 3");
    click(&mut app, &ctx, "Argile 1", Modifiers::NONE, 1.0);
    assert!(app.session.doc().unwrap().doc.swatch("Clay 1").is_some(), "added under its own name");
    crate::i18n::set_current(crate::i18n::Lang::EN);
}

/// How many pictures `out` paints in the row or tile that screen readers name `label`. Text is no picture.
fn pictures_in(out: &egui::FullOutput, label: &str) -> usize {
    let nodes = &out.platform_output.accesskit_update.as_ref().expect("an accessibility tree").nodes;
    let named = nodes.iter().filter(|(_, n)| n.label().map(str::trim) == Some(label)).filter_map(|(_, n)| n.bounds());
    let area =
        named.fold(Rect::NOTHING, |area, b| area.union(Rect::from_min_max(Pos2::new(b.x0 as f32, b.y0 as f32), Pos2::new(b.x1 as f32, b.y1 as f32))));
    assert!(area.is_positive(), "nothing is named {label:?}");
    let shapes = crate::tests_labels::flat_painted_shapes(&out.shapes);
    let pictures = shapes.iter().filter(|shape| shape.texture_id() != egui::TextureId::default());
    pictures.filter(|shape| area.contains(shape.visual_bounding_rect().center())).count()
}

/// The color groups of a swatch library show a folder, in a list and as tiles.
#[test]
fn the_color_groups_of_a_swatch_library_show_a_folder() {
    use vectorcraft_color::{Color, Swatch, SwatchGroup};

    let moss = Swatch { name: "Moss".into(), paint: Paint::solid(Color::BLACK), global: false, spot: false };
    let groups = [SwatchGroup { name: "Woods".into(), swatches: vec![moss] }];
    let data = json!({"format": "vcswatches", "version": 1, "name": "Forest", "groups": groups}).to_string();
    let mut app = app();
    let ctx = context();
    let loaded = app.run("swatch.library.load", json!({"name": "Forest.vcswatches", "data": data})).unwrap();
    app.run("window.swatchLibrary", json!({"library": loaded["library"]})).unwrap();
    let panel = shown(&app);
    let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &panel);
    for view in ["smallList", "largeThumb"] {
        app.run("ui.libraryPanel", json!({"panel": panel, "view": view})).unwrap();
        draw_frame(&mut app, &ctx, &draw, vec![]);
        let out = draw_frame(&mut app, &ctx, &draw, vec![]);
        assert!(pictures_in(&out, "Woods") > 0, "{view}: a folder");
    }
}

/// A library panel builds its browser rows once for the library it shows, not on every frame, and builds them again
/// when the UI language changes the names it lists.
#[test]
fn library_panel_builds_its_rows_once_per_library_and_language() {
    let mut app = app();
    let ctx = context();
    app.run("window.swatchLibrary", json!({"library": "earth-tones"})).unwrap();
    let panel = shown(&app);
    app.run("ui.libraryPanel", json!({"panel": panel, "view": "smallList"})).unwrap();
    let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &panel);
    let before = row_builds();
    for _ in 0..4 {
        draw_frame(&mut app, &ctx, &draw, vec![]);
    }
    assert_eq!(row_builds() - before, 1, "four frames of an unchanged library build its rows once");
    crate::i18n::set_current(crate::i18n::Lang::from_code("fr").expect("fr registered"));
    draw_frame(&mut app, &ctx, &draw, vec![]);
    let out = draw_frame(&mut app, &ctx, &draw, vec![]);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(row_builds() - before, 2, "a new UI language builds the rows again, once");
    let painted = crate::tests_labels::shapes_text(&out);
    assert!(painted.lines().any(|l| l == "Argile 1"), "the rebuilt rows are in the new language: {painted}");
}

#[test]
fn a_stable_symbol_library_reuses_its_item_wrapper() {
    use crate::panels::symbols::SymbolLibraries;
    use vectorcraft_engine::cmd::symbollib;

    let app = app();
    let id = symbollib::BUILTIN[0].id;
    let panel = panel_id(SymbolLibraries::KIND, id);
    let (_, first) = SymbolLibraries::get(&app, id).expect("built-in library");
    assert!(!first.is_empty());
    let _ = built_rows::<SymbolLibraries>(&app.ui, &panel, id, &first);
    let (_, second) = SymbolLibraries::get(&app, id).expect("same library");
    assert!(std::sync::Arc::ptr_eq(&first, &second));
}

#[test]
fn a_stable_swatch_library_does_not_prepare_flat_rows_again() {
    use vectorcraft_color::{Color, Swatch, SwatchGroup};

    let groups: Vec<_> = (0..20)
        .map(|group| SwatchGroup {
            name: format!("Group {group}"),
            swatches: (0..500)
                .map(|index| Swatch { name: format!("Swatch {group}-{index}"), paint: Paint::solid(Color::BLACK), global: false, spot: false })
                .collect(),
        })
        .collect();
    let data = json!({"format": "vcswatches", "version": 1, "name": "Many swatches", "groups": groups}).to_string();
    let mut app = app();
    let loaded = app.run("swatch.library.load", json!({"name": "Many swatches.vcswatches", "data": data})).unwrap();
    assert_eq!(loaded["count"], 10_000);
    app.run("window.swatchLibrary", json!({"library": loaded["library"]})).unwrap();
    let panel = shown(&app);
    app.run("ui.libraryPanel", json!({"panel": panel, "view": "smallList"})).unwrap();
    let ctx = context();
    let draw = |app: &mut VectorcraftApp, ui: &mut Ui| show(app, ui, &panel);
    draw_frame(&mut app, &ctx, &draw, vec![]);
    let prepared = SwatchLibraries::prepared_rows();
    assert!(prepared >= 10_020);

    for _ in 0..3 {
        draw_frame(&mut app, &ctx, &draw, vec![]);
    }

    assert_eq!(SwatchLibraries::prepared_rows() - prepared, 0);
}
