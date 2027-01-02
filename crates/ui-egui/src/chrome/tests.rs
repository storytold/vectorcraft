use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use craft::behavior::Mixed;
use craft::ui::runtime::access::Role;
use craft::ui::testing::{Fixture, Target};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::i18n::LangExt;

include!("../tests/support/chrome/tests.rs");

impl Shown {
    /// The menu row named `label` in the latest frame. A title bar button can have the same name.
    fn menu_item(&self, label: &str) -> Option<Target> {
        let tree = self.fixture.tree();
        self.fixture.by_role(Role::MENU_ITEM).into_iter().find(|row| tree.name_of(row.node) == Some(label))
    }
}

/// The first time the Control bar floats, its corner is at 60, 80 of the window, wherever the window's body starts. A drag
/// that docks the bar from there gives it no position of its own.
#[test]
fn a_control_bar_that_was_never_moved_floats_at_the_first_place() {
    use craft::ui::shell::OptionsBarPlace;

    for (start, corner) in [(egui::Vec2::ZERO, [60.0, 80.0]), (egui::vec2(0.0, 32.0), [60.0, 48.0]), (egui::vec2(10.0, 38.0), [50.0, 42.0])] {
        let mut ui = crate::state::UiState { control_bar_floating: true, ..Default::default() };
        let drawn = super::control_bar_place(&ui, start);
        assert_eq!(drawn, OptionsBarPlace::new(false, true, Some(corner)), "the body starts at {start:?}");
        let docked = OptionsBarPlace::new(true, false, drawn.at);
        super::keep_control_bar_place(&mut ui, &egui::Context::default(), start, drawn, docked);
        assert_eq!((ui.control_bar_bottom, ui.control_bar_floating, ui.control_bar_float_pos), (true, false, None));
        assert_eq!(super::control_bar_place(&ui, start), OptionsBarPlace::new(true, false, None), "docked, it has no corner");
    }
}

/// After a pass, a place the shell moved the Control bar to is kept, a place that a command set during the pass stays, and
/// either one asks for the frame that shows it. A bar that did not move asks for none, unless it was never moved and the
/// window's body starts elsewhere now. A floating corner that is not finite counts as unset.
#[test]
fn the_control_bar_keeps_the_place_set_during_a_pass() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use craft::ui::shell::OptionsBarPlace;

    let top = OptionsBarPlace::new(false, false, Some([40.0, 30.0]));
    let bottom = OptionsBarPlace::new(true, false, Some([40.0, 30.0]));
    let float = OptionsBarPlace::new(false, true, Some([240.0, 160.0]));
    let broken = OptionsBarPlace::new(false, true, Some([f32::NAN, 160.0]));
    let first = OptionsBarPlace::new(false, true, Some([60.0, 80.0]));
    let first_below_a_bar = OptionsBarPlace::new(false, true, Some([60.0, 48.0]));
    let unmoved = OptionsBarPlace::new(false, true, None);
    for (case, set, drawn, shell, kept, repaints) in [
        ("nothing moved", top, top, top, top, false),
        ("a command docked it to the bottom", bottom, top, top, bottom, true),
        ("a drag floated it", top, top, float, float, true),
        ("a drag without a finite corner", top, top, broken, first, true),
        ("a bar that was never moved", unmoved, first, first, first, false),
        ("the body started below the app bar", unmoved, first_below_a_bar, first_below_a_bar, first, true),
    ] {
        let ctx = egui::Context::default();
        let asked = Arc::new(AtomicBool::new(false));
        let flag = asked.clone();
        ctx.set_request_repaint_callback(move |_| flag.store(true, Ordering::Relaxed));
        let mut ui = crate::state::UiState {
            control_bar_bottom: set.bottom,
            control_bar_floating: set.floating,
            control_bar_float_pos: set.at,
            ..Default::default()
        };
        super::keep_control_bar_place(&mut ui, &ctx, egui::Vec2::ZERO, drawn, shell);
        assert_eq!(super::control_bar_place(&ui, egui::Vec2::ZERO), kept, "{case}");
        assert_eq!(asked.load(Ordering::Relaxed), repaints, "{case}: asks for a frame");
    }
}

/// A tab dropped on the strip lands at an index among all the open documents: the documents without a tab (the
/// floating ones) keep their places in the documents' order, and a document with two views moves as one (#5663).
#[test]
fn a_drop_counts_the_documents_the_strip_does_not_show() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    for _ in 0..6 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    }
    for index in [1, 3, 4] {
        app.run("window.arrange.floatInWindow", json!({ "index": index })).unwrap();
    }
    let docked = |app: &crate::VectorcraftApp| crate::doc_windows::docked_windows(app);
    assert_eq!(docked(&app).iter().map(|w| w.0).collect::<Vec<_>>(), [0, 2, 5], "documents 1, 3 and 4 float");
    let dropped = |from: usize, before: Option<usize>| {
        let before = before.map(|d| docked(&app).into_iter().find(|w| w.0 == d).unwrap_or_else(|| panic!("document {d} has a tab")));
        super::tabs::reorder_target(&app, from, before)
    };
    assert_eq!(dropped(0, None), 5, "after the last tab: last, as 0 leaves its place");
    assert_eq!(dropped(0, Some(5)), 4, "before document 5: just before it once 0 has left its place");
    assert_eq!(dropped(5, Some(0)), 0, "before document 0: first");
    assert_eq!(dropped(5, Some(2)), 2, "before document 2: the floating document 1 stays before it");
    assert_eq!(dropped(2, None), 5, "after the last tab");
    // Document 1 has two views, side by side on the strip.
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    for _ in 0..3 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    }
    crate::doc_windows::show_window(&mut app, (1, 1));
    app.run("window.newWindow", json!({})).unwrap();
    let views: Vec<_> = docked(&app).into_iter().filter(|w| w.0 == 1).collect();
    assert_eq!(views.len(), 2, "document 1 has two tabs");
    let first = docked(&app).into_iter().find(|w| w.0 == 0);
    assert_eq!(super::tabs::reorder_target(&app, 1, first), 0, "both views' document goes first");
    for view in views {
        assert_eq!(super::tabs::reorder_target(&app, 2, Some(view)), 1, "before either of document 1's tabs: before the document");
    }
    let last = docked(&app).into_iter().find(|w| w.0 == 2);
    assert_eq!(super::tabs::reorder_target(&app, 0, last), 1, "past both of document 1's tabs: after the document");
}

#[test]
fn hints_name_keys_as_the_menus_do() {
    // A drawn frame gives the window its keymap, which the Search Commands shortcut is read from.
    let mut app = crate::VectorcraftApp::new(Session::new(), crate::Services::default());
    crate::tests_synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
    let text = |tool: &str| super::hint_segments(&app, tool).into_iter().map(|(s, _)| s).collect::<String>();
    for tool in vectorcraft_tools::catalog::all_tools().map(|t| t.id) {
        let hint = text(tool);
        assert!(!hint.contains("Option"), "{tool}: {hint}");
        assert!(cfg!(target_os = "macos") || !hint.contains("Cmd"), "{tool}: {hint}");
    }
    let pretty = crate::keymap::chord_text;
    assert!(text("selection").contains(&pretty("Alt+Drag")));
    assert!(text("rectangle").contains(&pretty("Alt+Drag")));
    assert!(text("zoom").contains(&pretty("Alt+Click")));
    assert!(text("rotate").contains(&pretty("Alt+Click")));
    assert!(text("eyedropper").contains(&pretty("Alt+Click")));
    let delete = if cfg!(target_os = "macos") { "Cmd+Click to delete one" } else { "Ctrl+Click to delete one" };
    assert!(text("sharedPoints").contains("Alt+Click to add a point") && text("sharedPoints").contains(delete));
    assert!(text("perspectiveSelection").contains(&pretty("Alt+Drag")) && text("perspectiveSelection").contains("perpendicular"));
    // The place cursor is no tool of the catalog, so it has no hint of its own.
    assert!(text("place").contains(&pretty("Cmd+Shift+/")), "the Search Commands shortcut");
    if !cfg!(target_os = "macos") {
        assert!(text("zoom").contains("Alt+Click") && text("place").contains("Ctrl+Shift+/"));
    }
    // A modifier on its own is named as it is in a chord.
    let (alone, chord) = if cfg!(target_os = "macos") { ("⌘ while", "⌘A") } else { ("Ctrl while", "Ctrl+A") };
    assert_eq!(pretty("Cmd+A"), chord);
    assert!(text("freeTransform").contains(alone), "{}", text("freeTransform"));
    let (alone, chord) = if cfg!(target_os = "macos") { ("⌥ pressed", "⌥A") } else { ("Alt pressed", "Alt+A") };
    assert_eq!(pretty("Alt+A"), chord);
    assert!(text(vectorcraft_tools::quickpen::ID).contains(alone), "{}", text(vectorcraft_tools::quickpen::ID));
}

/// A tool of the catalog cannot ship without a hint: the help bar would show the generic Search Commands line for it.
#[test]
fn every_catalog_tool_has_a_hint_of_its_own() {
    let without: Vec<&str> = vectorcraft_tools::catalog::all_tools().map(|t| t.id).filter(|id| super::tool_hint(id, false).is_none()).collect();
    assert!(without.is_empty(), "tools without a hint in chrome/hints.rs: {without:?}");
    assert!(super::tool_hint("place", false).is_none(), "a tool outside the catalog has none");
}

/// The Rotate View tool's hint names its drag, Shift's step and both ways to reset the rotation, which
/// `tests::rotateview` and `toolbar::tests` run.
#[test]
fn the_rotate_view_hint_says_how_to_reset_the_rotation() {
    let hint: String = super::tool_hint("rotateView", false).unwrap().into_iter().map(|(s, _)| s).collect();
    assert!(hint.starts_with("Drag to turn the view") && hint.contains("in 15° steps"), "{hint}");
    assert!(hint.contains("Double-click the canvas or the tool to reset the rotation"), "{hint}");
}

#[test]
fn home_keeps_discord_and_leaves_secondary_community_links_to_help_and_about() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.ui.recent_files.push("/art/Recent sample.vectorcraft".to_owned());
    // Draw Home through the canvas in a room tall enough to show both Recent and Learn.
    let mut window = Shown::new(app, egui::vec2(1000.0, 2400.0), crate::canvas::show);
    window.fixture.os(craft::window::policy::Os::Windows);
    window.settle();
    for name in ["Welcome to VectorCraft", "New file", "Open", "Recent sample.vectorcraft", "Quick skill guide", "Join our Discord"] {
        assert!(window.shows(name), "Home keeps {name:?}");
    }
    for name in ["ArtCraft website", "VectorCraft on getartcraft.com", "Source code on GitHub"] {
        assert!(!window.shows(name), "Home no longer lists {name:?}");
    }

    // Mount the production title slot so its fitted bar can make the menu narrower than
    // its natural width. The same shell shows the About dialog after the menu fires.
    window
        .draw(|app, ui| {
            use craft::ui::{runtime::env::WindowKey, shell::AppShell};
            AppShell::new(WindowKey::main()).title_bar_if(true, |_| None, super::app_bar).show(ui, app);
        })
        .room(egui::vec2(1600.0, 1000.0))
        .settle();
    assert!(crate::menus::home_showing(&window.app()));
    let links = ["Join Our Discord", "ArtCraft Website", "VectorCraft on getartcraft.com", "VectorCraft on GitHub"];
    let help = window.app_bar_control("Help").expect("Help is visible in the wide Home bar");
    window.click_on(&help).settle();
    for name in links {
        assert!(window.find(name).is_some(), "wide Help exposes {name:?}");
    }
    assert!(window.menu_item("About VectorCraft").is_some());
    window.key(egui::Key::Escape).settle();

    // Keep the supported 800-point desktop window, and vary UI Scaling as the host does.
    let overflow = [1.0_f32, 1.25, 1.5, 1.75, 2.0]
        .into_iter()
        .find_map(|scale| {
            window.app().session.prefs.ui_scaling = f64::from(scale);
            window.fixture.ctx().set_zoom_factor(scale);
            let room = egui::vec2(800.0, 1000.0) / scale;
            window.fixture.window(room);
            window.settle();
            assert!((window.fixture.ctx().content_rect().width() - room.x).abs() < 0.5);
            if window.app_bar_control("Help").is_some() {
                return None;
            }
            window.app_bar_control("…").or_else(|| window.app_bar_control("Menu"))
        })
        .expect("Help moves into the overflow menu as Home narrows");
    window.click_on(&overflow).settle();
    let help = window.named("Help");
    window.frame(vec![egui::Event::PointerMoved(help.center())]).settle();
    for name in links {
        assert!(window.find(name).is_some(), "overflow Help exposes {name:?}");
    }
    let about = window.menu_item("About VectorCraft").expect("overflow Help lists About VectorCraft");
    window.click_on(&about);
    window.app().session.prefs.ui_scaling = 1.0;
    window.fixture.ctx().set_zoom_factor(1.0);
    window.room(egui::vec2(1600.0, 1000.0)).settle();
    for name in ["ArtCraft website", "VectorCraft on getartcraft.com", "Source code on GitHub"] {
        assert!(window.find(name).is_some(), "About exposes {name:?}");
    }

    let about = crate::credits::about_info(&mut window.app());
    assert_eq!(about.community.as_ref().map(|link| link.url.as_str()), Some("https://discord.gg/artcraft"));
    assert_eq!(
        about.links.iter().map(|link| link.url.as_str()).collect::<Vec<_>>(),
        ["https://getartcraft.com", "https://getartcraft.com/apps/vectorcraft", "https://github.com/storytold/vectorcraft"]
    );
}

/// The displayed numbers and samples follow the region independently of the English interface and document units.
#[test]
fn status_readouts_use_regional_numbers_without_changing_document_values() {
    let mut bar = status_readout_app();
    {
        let mut app = bar.app();
        super::status_bar::test_readout_region(&mut app, "de-DE");
        app.hover_doc = Some(craft_geom::Point::new(7.25, -0.001));
        app.perf = crate::Perf { render_ms: 1.5, frame_ms: 4.3, fps: 60.4, ..Default::default() };
    }
    let readout_pos = |texts: &[StatusText]| ["X:", "Y:", "render", "ui "].map(|prefix| status_text(texts, prefix).at.x);
    let german = status_readout_frame(&mut bar);
    assert_eq!(status_text(&german, "X:").text, "X: 7,25 pt");
    assert_eq!(status_text(&german, "Y:").text, "Y: 0,00 pt", "no negative zero");
    assert_eq!(status_text(&german, "render").text, "render 1,5 ms");
    assert_eq!(status_text(&german, "ui ").text, "ui 4,3 ms");
    assert!(german.iter().any(|t| t.text == "60 fps"));
    bar.app().hover_doc = Some(craft_geom::Point::new(78.5, -12.5));
    let moved = status_readout_frame(&mut bar);
    assert_eq!(readout_pos(&german), readout_pos(&moved), "regional samples keep the readout positions fixed");
    let pointer = bar.app().hover_doc;
    let unit = bar.app().session.general_unit();
    super::status_bar::test_readout_region(&mut bar.app(), "ar-EG");
    let arabic = status_readout_frame(&mut bar);
    assert!(status_text(&arabic, "X:").text.contains("٧٨٫٥٠"));
    assert!(status_text(&arabic, "render").text.contains("١٫٥"));
    assert!(arabic.iter().any(|t| t.text == "٦٠ fps"));
    assert_eq!(bar.app().hover_doc, pointer);
    assert_eq!(bar.app().session.general_unit(), unit);
    let reserved_x = bar.find(&status_text(&arabic, "X:").text).expect("X readout exposes its reserved room").rect.width();
    bar.app().run("view.statusBarShow", json!({"show": "undos"})).unwrap();
    let format = craft::i18n::Format::from_tag("ar-EG");
    assert_eq!(bar.app().host.language_code(), "en");
    let sample = super::status_bar::pointer_sample(&format);
    assert!(sample.contains("٨٨٨٨٫٨٨"), "the reservation sample uses Arabic digits and decimal separator: {sample:?}");
    let german_sample = super::status_bar::pointer_sample(&craft::i18n::Format::from_tag("de-DE"));
    assert!(german_sample.contains("8888,88"), "the reservation sample uses the German decimal separator: {german_sample:?}");
    let expected = {
        let app = bar.app();
        let history = &app.session.active().unwrap().history;
        format!("Undos: {}  Redos: {}", format.integer(history.undo.len() as u64), format.integer(history.redo.len() as u64))
    };
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == expected));

    // Measure the localized sample as a real Text in the same fixture and type role.
    let reference = format!("X: {sample} {}", unit.suffix());
    let shown = reference.clone();
    bar.draw(move |_, ui| {
        use craft::ui::contract::{Show as _, ShowContainer as _};
        use craft::ui::display::{Shade, Text};
        use craft::ui::layout_components::Row;
        use craft::ui::style::TypeRole;
        Row::new().show(ui, |ui, _| {
            Text::new(shown.clone()).role(TypeRole::Mono).shade(Shade::Muted).sample(shown.clone()).show(ui);
        });
    });
    bar.settle();
    let reference_width = bar.find(&reference).expect("localized sample is visible").rect.width();
    assert!((reserved_x - reference_width).abs() <= 1.0, "Arabic X reserves {reserved_x} pt, its localized sample measures {reference_width} pt");
}

/// The notes the status message lists: in its screen-reader description, and in the tooltip that shows once the
/// pointer has rested on the message past the tooltip delay. The message is the text that starts with `prefix`.
fn listed_on_hover(bar: &mut Shown, prefix: &str) -> (Option<String>, Vec<String>) {
    let texts = status_readout_frame(bar);
    let message = status_text(&texts, prefix);
    let (text, at) = (message.text.clone(), message.bounds.center());
    let described = bar.find(&text).and_then(|t| bar.tree().description_of(t.node).map(str::to_owned));
    bar.frame(vec![egui::Event::PointerMoved(at)]);
    bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
    let shown = bar.texts().into_iter().filter(|t| t.text.contains("• ")).map(|t| t.text).collect();
    bar.frame(vec![egui::Event::PointerGone]).frame(Vec::new());
    (described, shown)
}

/// The status message of an open with several notes lists them on hover, and screen readers receive them after the
/// message, while the status bar shows that message. A later message leaves the list out, and so does an open with
/// one note.
#[test]
fn the_message_of_an_open_with_several_notes_lists_them_on_hover() {
    let mut bar = status_readout_app();
    let notes = vec!["the file's layers weren't read".to_string(), "a brush wasn't read".to_string()];
    {
        let mut app = bar.app();
        app.ui.status = crate::io::opened_with_notes(2, &notes[0]);
        let status = app.ui.status.clone();
        app.ui.status_notes = Some((status, notes));
    }
    let listed = "• the file's layers weren't read\n• a brush wasn't read";
    let (described, shown) = listed_on_hover(&mut bar, "Opened");
    assert!(described.as_deref().is_some_and(|d| d.contains(listed)), "screen readers receive the notes: {described:?}");
    assert!(shown.iter().any(|t| t.contains(listed)), "the tooltip lists the notes: {shown:?}");

    bar.app().ui.status = "Saved recovery data for Untitled-1".to_owned();
    let (described, shown) = listed_on_hover(&mut bar, "Saved");
    assert!(!described.as_deref().is_some_and(|d| d.contains("• ")) && shown.is_empty(), "a later message lists nothing: {described:?} {shown:?}");

    // One note is the message itself: no list.
    {
        let mut app = bar.app();
        app.ui.status = crate::io::opened_with_notes(1, "a brush wasn't read");
        let status = app.ui.status.clone();
        app.ui.status_notes = Some((status, vec!["a brush wasn't read".to_string()]));
    }
    let (described, shown) = listed_on_hover(&mut bar, "Opened");
    assert!(!described.as_deref().is_some_and(|d| d.contains("• ")) && shown.is_empty(), "one note lists nothing: {described:?} {shown:?}");
}

#[test]
fn crowded_open_notes_keep_the_skipped_compensation_warning_visible() {
    let mut bar = status_readout_app();
    bar.room(egui::vec2(1400.0, 850.0));
    let warning = vectorcraft_engine::cmd::colormgmt::CMYK_BPC_WARNING;
    let mut notes = vec!["the file's layers weren't read".to_string()];
    notes.extend((1..32).map(|i| format!("Import diagnostic {i}")));
    notes.push(warning.to_string());
    crate::io::show_opened(&mut bar.app(), None, notes);

    let summary = "Opened with 33 notes: the file's layers weren't read";
    let (described, shown) = listed_on_hover(&mut bar, summary);
    let described = described.expect("open notes are available to assistive technology");
    assert!(described.contains(warning), "{described}");
    let hover = shown.join("\n");
    assert!(hover.contains(warning), "{hover}");
    assert_eq!(hover.lines().filter(|line| line.starts_with("• ")).count(), 30, "{hover}");
    assert!(hover.contains("… (+3)"), "{hover}");
}

#[test]
fn document_command_status_translates_each_import_warning() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.services.read = Some(Box::new(|path: &str| std::fs::read(path).map_err(|e| e.to_string())));
    let folder = vectorcraft_testkit::TempDir::new("localized-import-warnings");
    let path = folder.join("damaged.pdf");
    let pdf = vectorcraft_testkit::ai::pdf(b"%AI12_CompressedData not zlib", "0 g 150 20 100 60 re f");
    std::fs::write(&path, &pdf).unwrap();
    let bytes = json!({"name": "damaged.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)});
    let de = crate::i18n::Lang::from_code("de").unwrap();
    for (command, params) in [("document.open", bytes.clone()), ("file.newFromTemplate", bytes), ("file.revert", json!({"confirmed": true}))] {
        if command == "file.revert" {
            crate::io::open_path(&mut app, path.to_str().unwrap()).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        }
        let reply = app.run(command, params).unwrap();
        let notes = crate::io::notes_of(&reply);
        assert_eq!(notes.len(), 2, "{command}: {reply}");
        let english = notes.join("; ");
        let german = notes.iter().map(|note| crate::i18n::message(de, note)).collect::<Vec<_>>().join("; ");
        assert_ne!(german, english, "fixture must have a translated warning");
        crate::i18n::set_current(de);
        assert_eq!(super::status_bar::status_message(&app), german, "{command}");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(super::status_bar::status_message(&app), english, "{command}");
    }
    // Another producer can use the same text as an ordinary message.
    let summary = app.ui.status.clone();
    app.status(&summary);
    crate::i18n::set_current(de);
    assert_eq!(super::status_bar::status_message(&app), crate::i18n::message(de, &summary));
}

/// A notice added to the message in the status bar goes before it, and each of them is translated by itself. The first
/// notice in an empty status bar is the whole message.
#[test]
fn an_added_notice_goes_before_the_message_and_is_translated_by_itself() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let de = crate::i18n::Lang::from_code("de").unwrap();
    let notices = ["fonts not copied: Example Sans", "Sent to Office", "fonts not copied: Example Serif"];
    app.status("");
    for (i, notice) in notices.iter().enumerate().rev() {
        app.status_first(*notice);
        assert_eq!(app.ui.status, notices[i..].join("; "));
    }
    let german = notices.map(|notice| crate::i18n::message(de, notice));
    assert_ne!(german[0], notices[0], "the fixture has a translated notice");
    crate::i18n::set_current(de);
    let shown = super::status_bar::status_message(&app);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(shown, german.join("; "));
    // A later message replaces them all, and a notice added to it joins only that one.
    app.status(notices[1]);
    app.status_first(notices[0]);
    assert_eq!(app.ui.status, notices[..2].join("; "));
    // Also when that message was written to the state itself.
    app.ui.status = notices[2].into();
    app.status_first(notices[0]);
    assert_eq!(app.ui.status, [notices[0], notices[2]].join("; "));
}

/// A print receipt and the warnings after it are translated one by one: the receipt's own
/// placeholder does not take in the warnings.
#[test]
fn print_receipt_status_translates_the_receipt_apart_from_its_warnings() {
    use vectorcraft_render::effects::stroke::STROKE_OUTLINE_LOBES;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let de = crate::i18n::Lang::from_code("de").unwrap();
    let receipt = "Sent to Office";
    let fonts = "fonts not copied: Example Sans";
    let linked = "1 linked image output as its preview: its source is missing, unreadable, or has changed (relink or update it)";
    assert_eq!(crate::i18n::message(de, receipt), "An Office gesendet");
    assert_ne!(crate::i18n::message(de, fonts), fonts, "fixture must have a translated warning");
    // The warnings each status shows after the receipt, in order.
    let cases = [
        (vec![fonts], vec![fonts]),
        (vec![linked, STROKE_OUTLINE_LOBES], vec![linked, STROKE_OUTLINE_LOBES]),
        (vec![STROKE_OUTLINE_LOBES, fonts], vec![STROKE_OUTLINE_LOBES]),
        (vec![fonts, STROKE_OUTLINE_LOBES], vec![fonts, STROKE_OUTLINE_LOBES]),
    ];
    for (warnings, shown) in cases {
        let german = std::iter::once(receipt).chain(shown).map(|part| crate::i18n::message(de, part)).collect::<Vec<_>>().join(" — ");
        crate::print::show_printed(&mut app, receipt.into(), warnings.iter().map(|w| (*w).to_string()).collect());
        let english = app.ui.status.clone();
        crate::i18n::set_current(de);
        assert_eq!(super::status_bar::status_message(&app), german, "{warnings:?}");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(super::status_bar::status_message(&app), english, "{warnings:?}");
    }
    // Another message with the same text is translated whole.
    let english = app.ui.status.clone();
    app.status(&english);
    crate::i18n::set_current(de);
    assert_eq!(super::status_bar::status_message(&app), crate::i18n::message(de, &english));
    crate::i18n::set_current(crate::i18n::Lang::EN);
}

/// The status message of a failed script run shows text the script threw as it is, even when it
/// reads like one of the app's own errors, and translates the words around it; the app's own error
/// is translated. Both a run that ends in one call and a run the frames take to its end show it.
#[test]
fn german_script_status_preserves_authored_error_and_translates_native_error() {
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let failed = |app: &mut crate::VectorcraftApp, source: &str, frames: bool| {
        app.session.script_frames = frames;
        let r = app.run("script.run", json!({"source": source, "name": "t.js"}));
        if frames {
            assert_eq!(r.map(|v| v["running"].clone()), Ok(json!(true)), "{source}");
            for _ in 0..1_000 {
                if !app.session.script_running() {
                    break;
                }
                crate::script_runs::poll(app);
            }
        } else {
            assert!(r.is_err(), "{source}");
        }
        assert!(!app.session.script_running());
        super::status_bar::status_message(app)
    };
    let long = "invalid array length ".repeat(120);
    for frames in [false, true] {
        let shown = failed(&mut app, "throw new Error('invalid array length')", frames);
        assert_eq!(shown, "t.js: Zeile 1, Spalte 1: Error: invalid array length (ausgelöst)");
        let shown = failed(&mut app, "throw 'invalid array length'", frames);
        assert_eq!(shown, "t.js: Zeile 1, Spalte 1: invalid array length (ausgelöst)");
        let shown = failed(&mut app, "new Array(-1)", frames);
        assert!(shown.starts_with("t.js: Zeile 1, Spalte 1: ") && shown.contains("ungültige Array-Länge"), "{shown}");
        for text in ["", "invalid array length\nsecond line", "{name}: {e}", "t.js: line 1, column 1: invalid array length (thrown)", long.as_str()] {
            let source = format!("throw {}", serde_json::to_string(text).unwrap());
            assert_eq!(failed(&mut app, &source, frames), format!("t.js: Zeile 1, Spalte 1: {text} (ausgelöst)"), "{text}");
        }
    }
    // Another message, even one spelled like the script's text, is translated as before.
    failed(&mut app, "throw 'invalid array length'", false);
    app.ui.status = "invalid array length".to_string();
    assert_eq!(super::status_bar::status_message(&app), "ungültige Array-Länge");
    // A change of language while the message stays keeps the script's text.
    failed(&mut app, "throw new Error('invalid array length')", false);
    crate::i18n::set_current(crate::i18n::Lang::from_code("fr").expect("fr registered"));
    assert_eq!(super::status_bar::status_message(&app), "t.js\u{a0}: ligne 1, colonne 1\u{a0}: Error: invalid array length (levée)");
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(super::status_bar::status_message(&app), app.ui.status);
    // After a run that completes, the message is an ordinary one.
    app.session.script_frames = false;
    app.run("script.run", json!({"source": "1", "name": "t.js"})).unwrap();
    assert_eq!(app.session.script_authored_failure(), None);
}

#[test]
fn an_export_status_keeps_the_folder_and_translates_the_reveal_error() {
    let mut app = crate::testing::windowed(crate::VectorcraftApp::new(Session::new(), Default::default()));
    let dir = vectorcraft_testkit::TempDir::new("status-reveal-error");
    let folder = dir.join("out is not available");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.to_string_lossy().replace('\\', "/");
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    app.run("file.exportForScreens", json!({"folder": folder, "formats": [{"format": "png", "scale": "1x", "suffix": ""}], "openLocation": true}))
        .unwrap();
    assert!(app.ui.status.contains("no file manager here"), "{}", app.ui.status);
    let previous = crate::i18n::current();
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    let expected_error = crate::i18n::message(swedish, "no file manager here");
    assert_ne!(expected_error, "no file manager here");
    crate::i18n::set_current(swedish);
    let shown = super::status_bar::status_message(&app);
    let notes = [app.ui.status.clone(), "Saved".to_string()];
    let hover = super::status_bar::listed_notes(&app.ui, &notes, 5);
    crate::i18n::set_current(previous);
    assert!(shown.contains(&folder) && shown.ends_with(&format!("({expected_error})")), "{shown}");
    assert!(hover.contains(&format!("• {shown}")), "{hover}");
    app.status("Saved");
    assert!(app.ui.status_reveal_error.is_none());
}

#[test]
fn svg_source_warning_free_direct_save_is_shown_in_the_current_language() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("translated-save-status");
    let path = dir.join("drawing with spaces.vectorcraft");
    let previous = crate::i18n::current();
    let french = crate::i18n::Lang::from_code("fr").expect("French is bundled");
    crate::i18n::set_current(french);
    let result = app.run("document.save", json!({"path": path, "pdfCompatible": false})).unwrap();
    let shown = super::status_bar::status_message(&app);
    crate::i18n::set_current(previous);

    assert!(crate::io::notes_of(&result).is_empty());
    assert!(app.ui.status_notes.is_none());
    assert_eq!(shown, format!("{} enregistré", path.display()));
}

#[test]
fn swedish_script_status_keeps_the_name_and_translates_a_native_error() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.script_frames = false;
    let name = "script file read refused: demo.js";
    assert!(app.run("script.run", json!({"source": "const = 1;", "name": name})).is_err());
    assert!(app.ui.status.starts_with(name), "{}", app.ui.status);

    let previous = crate::i18n::current();
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    let sample = app.ui.status.replacen(name, "proof.js", 1);
    let translated = crate::i18n::message(swedish, &sample);
    assert_ne!(sample, translated);
    assert_ne!(crate::i18n::message(swedish, &app.ui.status), translated.replacen("proof.js", name, 1));
    crate::i18n::set_current(swedish);
    let shown = super::status_bar::status_message(&app);
    crate::i18n::set_current(previous);
    assert_eq!(shown, translated.replacen("proof.js", name, 1));
}

#[test]
fn swedish_startup_status_keeps_script_names_after_the_round() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let name = "script file read refused: demo.js";
    let error = "line 1, column 1: SyntaxError (syntax)";
    crate::script_runs::reply_notes(&mut app, &json!({"failed": [{"name": name, "error": error}], "truncated": true}));
    assert!(app.ui.startup_notes.is_empty());
    assert_eq!(app.ui.status, format!("{name}: {error}"));
    crate::script_runs::reply_notes(&mut app, &json!({}));

    let previous = crate::i18n::current();
    crate::i18n::set_current(crate::i18n::Lang::from_code("sv").expect("Swedish is bundled"));
    let shown = super::status_bar::status_message(&app);
    let notes = &app.ui.status_notes.as_ref().unwrap().1;
    let hover = super::status_bar::listed_notes(&app.ui, notes, 5);
    crate::i18n::set_current(previous);
    assert!(shown.starts_with(name) && shown != app.ui.status, "{shown}");
    assert!(hover.contains(&format!("• {shown}")), "{hover}");
}

/// A paste's message and its notes stay in English whatever the interface language, for the control
/// channel and MCP, and the hover list shows the notes in the language it is drawn in. An unknown
/// feature's name stays as it is, even when it reads like a message that has a translation.
#[test]
fn dropped_features_are_stored_in_english_and_translated_where_they_are_drawn() {
    use crate::i18n::{Lang, set_current, tr};
    use vectorcraft_engine::cmd::clipboard::{Clipboard, Feature, Report};
    let language = |code: &str| Lang::from_code(code).expect("the language is bundled");
    let (german, swedish) = (language("de"), language("sv"));
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let mut report = Report::default();
    report.drop_feature(Feature::Opacity);
    let name = "No matches found";
    report.drop_feature(Feature::Other(name.into()));
    let previous = crate::i18n::current();
    set_current(german);
    app.adopt_copy(Clipboard::default(), &report);
    let notes = app.ui.status_notes.clone().expect("the notes are kept").1;
    let in_german = super::status_bar::listed_notes(&app.ui, &notes, 5);
    set_current(swedish);
    let in_swedish = super::status_bar::listed_notes(&app.ui, &notes, 5);
    set_current(previous);
    assert_eq!(app.ui.status, "Pasted without 2 features: Opacity");
    assert_eq!(notes, ["Opacity", "Unknown feature: No matches found"]);
    assert_ne!(crate::i18n::message(german, name), name, "the catalog has the message");
    for (lang, hover) in [(german, in_german), (swedish, in_swedish)] {
        let label = tr(lang, "Opacity");
        assert_ne!(label, "Opacity", "the catalog has the label");
        let unknown = crate::i18n::message_keeping(lang, "Unknown feature: ", name, "");
        assert!(unknown.contains(name), "{unknown}");
        assert_eq!(hover, format!("• {label}\n• {unknown}"));
    }
}

#[test]
fn swedish_startup_notes_keep_a_scripts_authored_error() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.script_frames = false;
    let name = "script file read refused: now.js";
    let error = "a new document has no artboard";
    let result = app.run("script.run", json!({"name": name, "source": format!("throw {error:?}")})).unwrap_err();
    crate::script_runs::ended_with_error(&mut app, true, result);
    app.run("script.run", json!({"name": "next.js", "source": "1"})).unwrap();
    crate::script_runs::stopped_between_runs(&mut app);

    let previous = crate::i18n::current();
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    assert_ne!(crate::i18n::message(swedish, error), error);
    crate::i18n::set_current(swedish);
    let notes = &app.ui.status_notes.as_ref().unwrap().1;
    let hover = super::status_bar::listed_notes(&app.ui, notes, 5);
    let failure = "Script print failed: offline".to_string();
    let (status, notes) = app.ui.status_notes.as_mut().unwrap();
    let startup_index = notes.iter().position(|note| note.contains(error)).unwrap();
    notes.swap(0, startup_index);
    app.ui.status_startup_note_text.swap(0, startup_index);
    status.clone_from(&failure);
    notes.push(failure.clone());
    app.ui.status.clone_from(&failure);
    let print_status = super::status_bar::status_message(&app);
    crate::i18n::set_current(previous);
    assert!(hover.lines().any(|line| line.contains(name) && line.contains(error) && !line.contains("(thrown)")), "{hover}");
    assert_eq!(print_status, crate::i18n::message(swedish, &failure));
}

/// A plug-in run's notice shows in the status bar after the plug-in's name once its output is
/// applied: the words around it are translated and the notice itself never is, even when it reads
/// like one of the app's own messages. A run whose output is refused shows no notice, and the next
/// status message replaces the notice.
#[test]
fn plugin_notice_shows_after_the_plug_in_s_name_and_is_never_translated() {
    use vectorcraft_plugins::wat as tpl;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let install = |app: &mut crate::VectorcraftApp, id: &str, output: &str| {
        let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), output)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module), "replace": true})).unwrap();
    };
    let id = "test.ui.notice";
    install(&mut app, id, r#"{"objects":[],"notice":"invalid array length"}"#);
    let r = app.run("plugin.run", json!({"id": id})).unwrap();
    assert_eq!(r["notice"], json!("invalid array length"));
    assert_eq!(app.ui.status, format!("Plug-in “Test {id}”: invalid array length"));
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
    assert_eq!(super::status_bar::status_message(&app), format!("Plug-in „Test {id}“: invalid array length"));
    // The same words as an ordinary message are translated.
    app.status("invalid array length");
    assert_eq!(super::status_bar::status_message(&app), "ungültige Array-Länge");
    crate::i18n::set_current(crate::i18n::Lang::EN);
    // An output refused for its notice shows no notice.
    let bad = "test.ui.notice.bad";
    install(&mut app, bad, r#"{"objects":[],"notice":"\u0007"}"#);
    app.status("");
    assert!(app.run("plugin.run", json!({"id": bad})).is_err());
    assert!(!app.ui.status.starts_with("Plug-in “"), "{}", app.ui.status);
    // A plug-in step of a batch, as an action plays it, shows its notice too.
    app.status("");
    app.replay("command.batch", json!({"commands": [{"command": "plugin.run", "params": {"id": id}}, {"command": "select.none"}]})).unwrap();
    assert_eq!(app.ui.status, format!("Plug-in “Test {id}”: invalid array length"));
    // A batch without a plug-in step leaves the status bar as it is.
    app.status("kept");
    app.run("command.batch", json!({"commands": [{"command": "select.none"}]})).unwrap();
    assert_eq!(app.ui.status, "kept");
    // The notice keeps the plug-in's name when a later step of the batch removes the plug-in.
    app.status("");
    let run_and_remove = json!({"commands": [{"command": "plugin.run", "params": {"id": id}}, {"command": "plugin.remove", "params": {"id": id}}]});
    app.run("command.batch", run_and_remove).unwrap();
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert_eq!(app.ui.status, format!("Plug-in “Test {id}”: invalid array length"));
    // A name's closing ellipsis is dropped, and a name that is only an ellipsis shows the plug-in's id.
    for (name, shown) in [("Resize…", "Resize"), (" … ", id)] {
        let r = json!({"plugin": id, "ids": [], "notice": "done", "pluginName": name});
        crate::plugin_runs::show_notice(&mut app, "plugin.run", &r);
        assert_eq!(app.ui.status, format!("Plug-in “{shown}”: done"));
    }
    app.run("plugin.remove", json!({"id": bad})).unwrap();
}

/// The message of an open that starts with a line about its linked files lists the open's notes on
/// hover and for screen readers, in a wide and in a narrow window. A later message leaves the list
/// out.
#[test]
fn combined_open_and_link_status_lists_notes_on_hover_and_for_accessibility() {
    let mut bar = status_readout_app();
    let notes = vec!["the file's layers weren't read".to_string(), "a brush wasn't read".to_string()];
    let notice = crate::dialogs::missing_links::changed_on_disk_status(2);
    let opened = crate::io::opened_with_notes(2, &notes[0]);
    crate::io::show_opened(&mut bar.app(), Some(notice.clone()), notes);
    let status = bar.app().ui.status.clone();
    assert!(status.starts_with(&notice) && status.ends_with(&opened), "{status}");
    let listed = "• the file's layers weren't read\n• a brush wasn't read";
    for width in [1400.0, 700.0] {
        bar.room(egui::vec2(width, 300.0));
        let (described, shown) = listed_on_hover(&mut bar, "2 linked");
        assert!(described.as_deref().is_some_and(|d| d.contains(listed)), "screen readers receive the notes at {width}: {described:?}");
        assert!(shown.iter().any(|t| t.contains(listed)), "the tooltip lists the notes at {width}: {shown:?}");
    }

    bar.room(egui::vec2(1400.0, 300.0));
    bar.app().ui.status = crate::dialogs::missing_links::changed_on_disk_status(1);
    let (described, shown) = listed_on_hover(&mut bar, "1 linked");
    assert!(!described.as_deref().is_some_and(|d| d.contains("• ")) && shown.is_empty(), "a later message lists nothing: {described:?} {shown:?}");
}

/// While Cmd/Ctrl is held, Current Tool names the selection tool a press would borrow: Direct
/// Selection with the Selection tool chosen, and the Selection tool again once the key is let go.
#[test]
fn current_tool_names_the_selection_tool_cmd_lends() {
    let bar = status_readout_app();
    let app = bar.app();
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(super::status_bar::info_text(&app, &cmd).0, "Direct Selection");
    assert_eq!(super::status_bar::info_text(&app, &Default::default()).0, "Selection");
}

/// The status bar's info field shows the readout `view.statusBarShow` chooses: the navigator's
/// artboard name, the tool in use, the date and time, the undo and redo counts, or the document's
/// color profile.
#[test]
fn the_status_bar_info_field_shows_the_chosen_readout() {
    // Assigning a profile to the front document changes the process's active color settings.
    if !crate::testing::in_own_process("chrome::tests::the_status_bar_info_field_shows_the_chosen_readout") {
        return;
    }
    let mut bar = status_readout_app();
    let texts = status_readout_frame(&mut bar);
    assert!(texts.iter().any(|t| t.text == "Selection"), "Current Tool by default: {texts:?}");

    let first = {
        let mut app = bar.app();
        app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 100, "name": "Back Cover"})).unwrap();
        app.run("view.statusBarShow", json!({"show": "artboardName"})).unwrap();
        app.session.active().unwrap().doc.artboards[0].name.clone()
    };
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == first), "the first artboard's name");
    bar.app().run("view.goToArtboard", json!({"index": 1})).unwrap();
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == "Back Cover"), "the navigator's artboard");

    bar.app().run("view.statusBarShow", json!({"show": "undos"})).unwrap();
    let counts = |app: &crate::VectorcraftApp| {
        let h = &app.session.active().unwrap().history;
        format!("Undos: {}  Redos: {}", h.undo.len(), h.redo.len())
    };
    let before = bar.app().session.active().unwrap().history.undo.len();
    bar.app().session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert_eq!(counts(&bar.app()), format!("Undos: {}  Redos: 0", before + 1));
    let shown = counts(&bar.app());
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == shown));
    bar.app().run("edit.undo", json!({})).unwrap();
    let shown = counts(&bar.app());
    assert_eq!(shown, format!("Undos: {before}  Redos: 1"));
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == shown), "the redo step counts");
    // The labels take the UI language's colon (#7991).
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    crate::i18n::set_current(fr);
    let (french, _) = super::status_bar::info_text(&bar.app(), &Default::default());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(french, format!("{}\u{a0}: {before}  {}\u{a0}: 1", crate::i18n::tr(fr, "Undos"), crate::i18n::tr(fr, "Redos")));

    bar.app().run("view.statusBarShow", json!({"show": "colorProfile"})).unwrap();
    let working = vectorcraft_color::cms::working_settings();
    let mode_working = |app: &crate::VectorcraftApp| match app.session.active().unwrap().doc.color_mode {
        vectorcraft_doc::ColorMode::Rgb => working.rgb.clone(),
        vectorcraft_doc::ColorMode::Cmyk => working.cmyk.clone(),
    };
    let untagged = vectorcraft_color::cms::canonical_name(&mode_working(&bar.app())).to_string();
    assert_eq!(super::color_profile_name(&bar.app().session.active().unwrap().doc), untagged, "untagged: the working space");
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == untagged));
    // A profile assigned for the document's color mode shows; one that is not available shows the
    // working space the document draws through.
    let (key, assigned) = match bar.app().session.active().unwrap().doc.color_mode {
        vectorcraft_doc::ColorMode::Rgb => ("rgb", vectorcraft_color::cms::PROPHOTO_RGB),
        vectorcraft_doc::ColorMode::Cmyk => ("cmyk", vectorcraft_color::cms::DEVICE_CMYK),
    };
    bar.app().run("edit.assignProfile", json!({ key: assigned })).unwrap();
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == assigned), "the assigned profile");
    {
        let mut app = bar.app();
        let st = app.session.active_mut().unwrap();
        std::sync::Arc::make_mut(&mut st.doc).color_profiles =
            vectorcraft_doc::ColorProfiles { rgb: Some("Not Installed".into()), cmyk: Some("Not Installed".into()) };
    }
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == untagged), "an unavailable profile: the working space");

    // The date follows the host's region, independently of the English interface language.
    use craft::host::{AppInfo, Host};
    use craft::i18n::{CalendarDate, DateFormat, DateStyle, DateTime, I18n, Region, TimeZone};
    use std::sync::Arc;
    let dates = DateFormat::new(&Region::from_tag("de-DE"));
    let english_dates = DateFormat::new(&Region::from_tag("en-US"));
    // English is a built-in source language, so this host needs no external language catalogs.
    let (i18n, problems) = I18n::from_owned([], &[]);
    assert!(problems.is_empty(), "{problems:?}");
    i18n.set_dates(dates.clone());
    bar.app().host =
        Arc::new(Host::builder(AppInfo { id: "test", name: "Test", version: "0" }).i18n(Arc::new(i18n)).lang(craft::i18n::Lang::EN).build());
    assert_eq!(bar.app().host.language_code(), "en");
    bar.app().run("view.statusBarShow", json!({"show": "dateTime"})).unwrap();
    let now = || DateTime::from_system(std::time::SystemTime::now(), TimeZone::Local);
    let before = dates.format(now(), DateStyle::DATE_TIME);
    let texts = status_readout_frame(&mut bar);
    let after = dates.format(now(), DateStyle::DATE_TIME);
    assert!(texts.iter().any(|t| t.text == before || t.text == after), "a regional date and time: {texts:?}");
    let sample = DateTime { date: CalendarDate::new(2026, 3, 7).unwrap(), hour: 9, minute: 5, second: 59 };
    assert_eq!(super::date_time_label(&dates, sample), dates.format(sample, DateStyle::DATE_TIME));
    assert_ne!(super::date_time_label(&dates, sample), super::date_time_label(&english_dates, sample), "date order and clock follow the region");

    // Without a document the field shows a dash, which can still be clicked.
    {
        let mut app = bar.app();
        app.run("view.statusBarShow", json!({"show": "undos"})).unwrap();
        while app.session.active().is_some() {
            app.session.execute("file.close", &json!({})).unwrap();
        }
    }
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == "–"));
}

/// Artboard navigation updates the active artboard and fitted view together.
#[test]
fn the_artboard_navigator_goes_to_artboards_and_fitting_shows_the_current_one() {
    use craft_geom::Point;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    // Three 200 × 100 artboards in a row, centred at x = 100, 320 and 540.
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(460.0, 260.0));
    let mut bar = status_shown(app);
    // Where the view is once the canvas has drawn.
    let at = |bar: &mut Shown| {
        bar.canvas_pass();
        let app = bar.app();
        let view = app.view().unwrap();
        (view.artboard, view.center)
    };
    bar.click("Next Artboard");
    assert_eq!(at(&mut bar), (1, Point::new(320.0, 50.0)), "next");
    bar.click("Last Artboard");
    assert_eq!(at(&mut bar), (2, Point::new(540.0, 50.0)), "last");
    bar.click("Previous Artboard");
    assert_eq!(at(&mut bar), (1, Point::new(320.0, 50.0)), "previous");
    // Fit Artboard in Window and Actual Size show the navigator's artboard.
    bar.app().run("view.setZoom", json!({"zoom": 300, "center": [0, 0]})).unwrap();
    bar.app().run("view.fitArtboard", json!({})).unwrap();
    assert_eq!(at(&mut bar), (1, Point::new(320.0, 50.0)));
    bar.app().run("view.actualSize", json!({})).unwrap();
    let center = at(&mut bar).1;
    let baseline = crate::state::zoom_baseline(bar.app().print_ppi());
    assert_eq!((center, bar.app().view().unwrap().zoom), (Point::new(320.0, 50.0), baseline));
    bar.click("First Artboard");
    assert_eq!(at(&mut bar), (0, Point::new(100.0, 50.0)), "first");
    // The command also takes an index, clamped to the last artboard.
    let mut app = bar.app();
    assert_eq!(app.run("view.goToArtboard", json!({"index": 9})), Ok(json!({"index": 2})));
    assert!(app.run("view.goToArtboard", json!({"index": "sideways"})).is_err());
}

#[test]
fn the_tab_title_names_the_opacity_mask_while_it_is_edited() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    let title = |s: &Session| super::tab_title(s.active().unwrap(), 1.0, false, None);
    assert!(title(&s).ends_with("(RGB/Preview)"), "{}", title(&s));
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    assert!(title(&s).ends_with("(<Opacity Mask>/Opacity Mask)"), "{}", title(&s));
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert!(title(&s).ends_with("(RGB/Preview)"));
}

/// #3797: each document's tab names its own Outline or Preview.
#[test]
fn only_the_outlined_documents_tab_reads_outline() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.run("view.outline", json!({})).unwrap();
    let titles: Vec<String> = (0..app.session.documents().len()).filter_map(|i| super::document_window_title(&app, (i, 1))).collect();
    assert!(titles[0].ends_with("(RGB/Preview)"), "{titles:?}");
    assert!(titles[1].ends_with("(RGB/Outline)"), "{titles:?}");
}

/// The Selection tool's hint names the Shift drag of the spacing handle while a selected Repeater shows its handles,
/// and only then.
#[test]
fn the_selection_hint_names_the_spacing_handle_while_a_repeater_shows_it() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.select_tool("selection");
    let mut bar = Shown::new(app, egui::vec2(1600.0, 300.0), super::hint_bar);
    let gesture = format!("{} the spacing handle to change ", crate::keymap::chord_text("Shift+Drag"));
    let named = |bar: &mut Shown| {
        let hint = bar.settle().texts().into_iter().map(|t| t.text).collect::<String>();
        hint.contains(&gesture)
    };
    assert!(!named(&mut bar), "two paths");
    bar.app().run("object.repeater.make", json!({})).unwrap();
    assert!(named(&mut bar), "a selected Repeater");
    bar.app().ui.view.bounding_box = false;
    assert!(!named(&mut bar), "the bounding box hidden");
    bar.app().ui.view.bounding_box = true;
    bar.app().ui.view.edges = false;
    assert!(!named(&mut bar), "the edges hidden");
    bar.app().ui.view.edges = true;
    let home = crate::menus::home_key(&bar.app());
    bar.app().ui.home = Some(home);
    assert!(!named(&mut bar), "the Home screen");
    bar.app().ui.home = None;
    assert!(named(&mut bar), "back at the drawing");
    bar.app().select_tool("directSelection");
    assert!(!named(&mut bar), "a tool that does not show the handles");
    bar.fixture.hold(egui::Modifiers::COMMAND);
    bar.settle();
    let held = crate::canvas::held_mods(bar.fixture.ctx());
    assert_eq!(bar.app().session.shown_tool_id(&held), "selection", "Cmd lends the Selection tool");
    assert!(!named(&mut bar), "the handles take no press with Cmd held");
    bar.fixture.hold(egui::Modifiers::NONE);
    bar.app().select_tool("selection");
    bar.fixture.hold(egui::Modifiers::ALT);
    assert!(!named(&mut bar), "the handles take no press with Alt held");
    bar.fixture.hold(egui::Modifiers::SHIFT);
    assert!(named(&mut bar), "Shift is the gesture's own key");
    bar.fixture.hold(egui::Modifiers::NONE);
    bar.app().run("object.repeater.options", json!({"fixedTileCount": true})).unwrap();
    assert!(!named(&mut bar), "Fixed Tile Count on");
}

/// A nightly's window carries the nightly name, with and without a document, so the stable app's
/// window and taskbar entry never read the same.
#[test]
fn a_nightly_window_title_carries_the_nightly_name() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let nightly = crate::os_window::name_for(crate::os_window::LaunchIdentity::NightlyV1);
    assert_eq!(super::window_title_named(&app, nightly), "VectorCraft Nightly");
    app.run("file.new", json!({"width": 100, "height": 100, "name": "foo.svg"})).unwrap();
    let titled = super::window_title_named(&app, nightly);
    assert!(titled.contains("foo.svg") && titled.ends_with("\u{2014} VectorCraft Nightly"), "{titled}");
}

/// The app bar's Home turns off with a second click, which returns to the active document. With no document open the
/// Home screen stays.
#[test]
fn a_second_click_on_home_returns_to_the_document() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut bar = Shown::new(app, egui::vec2(1600.0, 600.0), |app, ui| app.ui(ui));
    bar.frame(Vec::new()).frame(Vec::new());
    let home = |bar: &mut Shown| {
        let target = bar.app_bar_control("Home").unwrap_or_else(|| panic!("Home shows in {:?}", bar.names()));
        bar.click_on(&target).frame(Vec::new());
        crate::menus::home_showing(&bar.app())
    };
    assert!(home(&mut bar), "the first click shows the Home screen");
    assert!(!home(&mut bar), "the second click returns to the document");
    assert!(bar.app().ui.home.is_none());
    assert!(home(&mut bar), "a third click shows the Home screen again");
    bar.app().run("file.close", json!({})).unwrap();
    bar.frame(Vec::new());
    assert!(crate::menus::home_showing(&bar.app()), "with no document open the Home screen shows");
    assert!(home(&mut bar), "a click with no document open leaves the Home screen up");
}

/// The Selection tool's hint, with and without a Repeater's handles, names the key that switches the selection box's
/// rule during a drag. It comes after the hint to duplicate, which a narrow Help Bar would cut off otherwise.
#[test]
fn the_selection_hints_name_the_key_that_switches_the_selection_box() {
    for tool in ["selection", "selection.repeater"] {
        let hint = super::tool_hint(tool, false).unwrap();
        let key = hint.iter().position(|(text, bold)| *bold && text == "E").unwrap_or_else(|| panic!("{tool}: {hint:?}"));
        assert!(hint.get(key + 1).is_some_and(|(text, _)| text.contains("selection box")), "{tool}: {hint:?}");
        let duplicate = hint.iter().position(|(text, _)| text.contains("to duplicate"));
        assert!(duplicate.is_some_and(|at| at < key), "{tool}: {hint:?}");
    }
}

/// The labels of the Control bar panel menu's groups of options, in the menu's order.
const CONTROL_BAR_GROUP_LABELS: &[&str] = &[
    "Snapping",
    "Anchor Points",
    "Tool Options",
    "Object Options",
    "Image Options",
    "Fill and Stroke",
    "Opacity",
    "Graphic Style",
    "Character",
    "Paragraph",
    "Vertical Text Alignment",
    "Align and Distribute",
    "Transform",
    "Artboard Options",
    "Document Options",
];

/// Opens the Control bar's panel menu with its button unless it is open.
fn open_control_bar_menu(bar: &mut Shown) {
    bar.settle();
    if bar.find("Dock to Bottom").is_none() {
        bar.click("Panel menu").settle();
    }
    assert!(bar.find("Dock to Bottom").is_some(), "the panel menu opens: {:?}", bar.names());
}

/// With every group of options off, the Control bar keeps its gripper, the selection's label and
/// its panel menu, which lists every group off; nothing selected shows no Document Setup either.
#[test]
fn the_control_bar_keeps_its_label_and_menu_with_every_group_off() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    for group in crate::chrome::CONTROL_BAR_GROUPS {
        app.run("window.control.options", json!({ "group": group, "visible": false })).unwrap();
    }
    let label = crate::panels::appearance::object_label(&app).to_owned();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1400.0, 900.0)).settle();
    assert!(bar.shows(&label), "the label stays: {:?}", bar.names());
    for s in ["Snapping", "Stroke:", "Opacity:", "Style:", "Transform", BAR_FIELDS[0]] {
        assert!(!bar.shows(s), "{s} is off");
    }
    open_control_bar_menu(&mut bar);
    for &label in CONTROL_BAR_GROUP_LABELS {
        let item = bar.find(label).unwrap_or_else(|| panic!("{label} is listed: {:?}", bar.names()));
        assert!(!bar.checked(&item), "{label} is listed, off");
    }
    bar.key(egui::Key::Escape);
    bar.app().run("select.set", json!({ "ids": [] })).unwrap();
    bar.settle();
    assert!(!bar.shows("Document Setup") && !bar.shows("Preferences"), "{:?}", bar.names());
}

/// The Control bar's selection label follows a selection whose middle object changes while its
/// length, first and last object stay the same, and a target circle with the selection unchanged.
#[test]
fn the_control_bar_label_follows_every_selected_object() {
    use crate::tests_removeanchors::{control_frame, has};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = |v: serde_json::Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let r: Vec<_> = (0..3).map(|i| id(app.run("shape.rectangle", json!({"x": i * 30, "y": 10, "width": 20, "height": 20})).unwrap())).collect();
    let t = id(app.run("text.create", json!({"x": 10, "y": 100, "text": "Hi"})).unwrap());
    app.run("select.set", json!({ "ids": r })).unwrap();
    let ctx = crate::testing::ui_context();
    let alike = crate::panels::appearance::object_label(&app);
    assert!(has(&control_frame(&mut app, &ctx, vec![]), alike), "{alike}");
    app.session.active_mut().unwrap().selection.objects[1] = t;
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Mixed Objects"), "{bar:?}");
    let layer = app.session.active().unwrap().doc.default_layer().unwrap();
    app.session.active_mut().unwrap().selection.target = Some(layer);
    assert!(has(&control_frame(&mut app, &ctx, vec![]), "Layer"), "the targeted layer");
}

/// The Control bar's labels that open a panel: a click on the Linked File or Embedded label shows the Links panel
/// in its dock, expanded or collapsed to icons, and a rectangle's label opens nothing. A click on the X, Y, W or H
/// caption opens the Transform panel under it and a second click closes it, leaving the selection and its bounds as
/// they were and no field with the keyboard.
#[test]
fn label_links_open_their_panels() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let path = half_png("control-bar-image-label");
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    let linked = app.run("file.place", json!({"path": path, "link": true})).unwrap()["ids"].clone();
    let embedded = app.run("file.place", json!({"path": path, "link": false})).unwrap()["ids"].clone();
    let links = crate::panels::links::ID;
    // The default layout floats Links: dock it beside Layers so that both passes reach a docked panel.
    app.run("window.panel", json!({"panel": links})).unwrap();
    app.run("window.panel.dock", json!({"panel": links, "onto": "layers"})).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 600.0));
    // Closes the Links panel, clicks `name` on the bar and answers whether the panel shows.
    let click = |bar: &mut Shown, name: &str| {
        // Closing a panel that is already closed is an error that changes nothing.
        bar.app().run("window.panel.close", json!({"panel": links})).ok();
        assert!(!crate::panel_docking::visible(&bar.app(), links), "{name}: the panel is closed first");
        bar.click(name);
        crate::panel_docking::visible(&bar.app(), links)
    };
    // Whether Links floats, and whether it opens in its collapsed column's flyout.
    let placed = |bar: &Shown| {
        let app = bar.app();
        let layout = crate::panel_docking::layout_of(&app.ui);
        (layout.floating.iter().any(|w| w.panels().any(|p| p == links)), layout.opens_in_flyout(&links.to_owned()))
    };
    for collapsed in [false, true] {
        bar.app().run("window.collapseDock", json!({ "collapsed": collapsed })).unwrap();
        bar.app().run("select.set", json!({ "ids": linked })).unwrap();
        assert!(click(&mut bar, "Linked File"), "collapsed {collapsed}, status: {}", bar.app().ui.status);
        assert_eq!(placed(&bar), (false, collapsed), "Links opened in its dock, collapsed {collapsed}");
        bar.app().run("select.set", json!({ "ids": embedded })).unwrap();
        assert!(click(&mut bar, "Embedded"), "collapsed {collapsed}, status: {}", bar.app().ui.status);
        assert_eq!(placed(&bar), (false, collapsed), "Links opened in its dock, collapsed {collapsed}");
        bar.app().run("select.set", json!({ "ids": [id] })).unwrap();
        let name = crate::panels::appearance::object_label(&bar.app()).to_owned();
        assert!(!click(&mut bar, &name), "collapsed {collapsed}: a rectangle's label opens nothing");
    }

    let state = |bar: &Shown| {
        let app = bar.app();
        let st = app.session.active().unwrap();
        let b = st.doc.bounds_of(&st.selection.objects, false).unwrap();
        (st.selection.objects.len(), [b.x0, b.y0, b.x1, b.y1])
    };
    // The Transform panel's Rotate field is not on the bar itself.
    let open = |bar: &Shown| bar.find("Rotate").is_some();
    let before = state(&bar);
    for name in BAR_FIELDS {
        bar.settle();
        assert!(!open(&bar), "{name}: the Transform panel is closed at first");
        let at = caption(&bar, name).unwrap_or_else(|| panic!("no {name} caption: {:?}", bar.names()));
        bar.click_on(&at).settle();
        assert!(open(&bar), "{name}: a click on the caption opens the Transform panel");
        assert!(bar.fixture.ime().is_none(), "{name}: no field took the keyboard");
        assert_eq!(state(&bar), before, "{name}: the selection and its bounds stay");
        bar.click_on(&at).settle();
        assert!(!open(&bar), "{name}: a second click closes it");
    }
}

/// Toggling `showSelectionCountInControlBar` without changing the selection invalidates the
/// retained Control slot (`control_version`) so a single selected path's hover tooltip updates
/// immediately even when the Graphic Style group is hidden (#15449).
#[test]
fn toggling_selection_count_pref_updates_retained_control_bar_tooltip() {
    use craft::ui::runtime::env::WindowKey;
    use craft::ui::shell::AppShell;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let r1 =
        vectorcraft_doc::NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({ "ids": [r1] })).unwrap();
    app.run("window.control.options", json!({ "group": "graphicStyle", "visible": false })).unwrap();

    let mut bar = Shown::new(app, egui::vec2(1600.0, 300.0), |app, ui| {
        let ctx = ui.ctx().clone();
        AppShell::new(WindowKey::main())
            .options_bar(true, |app| crate::chrome::control_version(app, &ctx), |ui, _, app| crate::chrome::control_bar(app, ui))
            .body(|_, _, _| {})
            .show(ui, app);
    });

    let hover_tip = |bar: &mut Shown| -> (Option<String>, Vec<String>) {
        bar.settle();
        let at = bar.find("Rectangle").unwrap_or_else(|| panic!("missing `Rectangle` in {:?}", bar.names())).rect.center();
        let described = bar.find("Rectangle").and_then(|t| bar.tree().description_of(t.node).map(str::to_owned));
        bar.frame(vec![egui::Event::PointerMoved(at)]);
        bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
        let shown: Vec<String> = bar
            .texts()
            .into_iter()
            .filter(|t| t.text.contains("Anchor Points:") || t.text.contains("Closed Paths:") || t.text.contains("Open Paths:"))
            .map(|t| t.text)
            .collect();
        bar.frame(vec![egui::Event::PointerGone]).frame(Vec::new());
        (described, shown)
    };

    bar.settle();
    let v_off = crate::chrome::control_version(&bar.app(), bar.fixture.ctx());
    assert!(v_off.is_some(), "single selected path with Graphic Style hidden uses the retained Control slot");
    let (described, shown) = hover_tip(&mut bar);
    assert!(described.is_none() && shown.is_empty(), "pref off: described={described:?}, shown={shown:?}");

    // Enable the preference without changing the selection.
    bar.app().run("prefs.set", json!({"key": "showSelectionCountInControlBar", "value": true})).unwrap();
    let v_on = crate::chrome::control_version(&bar.app(), bar.fixture.ctx());
    assert!(v_on.is_some() && v_on != v_off, "enabling pref must change control_version ({v_off:?} -> {v_on:?})");
    let (described, shown) = hover_tip(&mut bar);
    let expected = "Anchor Points: 4\nClosed Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    // Disable the preference without changing the selection.
    bar.app().run("prefs.set", json!({"key": "showSelectionCountInControlBar", "value": false})).unwrap();
    let v_off2 = crate::chrome::control_version(&bar.app(), bar.fixture.ctx());
    assert!(v_off2.is_some() && v_off2 != v_on, "disabling pref must change control_version ({v_on:?} -> {v_off2:?})");
    let (described, shown) = hover_tip(&mut bar);
    assert!(described.is_none() && shown.is_empty(), "pref off again: described={described:?}, shown={shown:?}");
}

/// #8687: the framework buttons and the shared menu run the existing commands, retain their live accessible
/// state, and leave the document, selection, history, tool, view and unconfirmed pixel options untouched.
#[test]
fn review_8687_status_snapping_uses_existing_commands_and_accessible_state() {
    let mut bar = status_readout_app();
    bar.room(egui::vec2(2200.0, 300.0));
    let (document, selection, history, tool, camera) = {
        let mut app = bar.app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 30})).unwrap();
        app.ui.view.smart_guides = false;
        app.ui.view.snap_to_point = false;
        app.ui.view.snap_to_grid = false;
        app.ui.view.snap_to_pixel = false;
        app.ui.view.snap_to_glyph = false;
        app.run("prefs.set", json!({"key": "alignmentGuides", "value": true})).unwrap();
        let st = app.session.active().unwrap();
        (
            json!(st.doc.as_ref()),
            st.selection.clone(),
            (st.history.undo.len(), st.history.redo.len()),
            app.session.tool_id().to_owned(),
            app.view().map(|v| (v.zoom, v.rotation)),
        )
    };
    for (name, command) in [("Smart Guides", "view.smartGuides"), ("Snap to Point", "view.snapToPoint"), ("Snap to Grid", "view.snapToGrid")] {
        let button = bar.settle().named(name);
        assert_eq!(bar.tree().role_of(button.node), Some(Role::BUTTON));
        // Native IconButton exposes its active state as pressed/toggled through its BUTTON role.
        assert_eq!(bar.tree().toggled_of(button.node), Some(Mixed::Same(false)));
        let before = bar.app().run_count;
        bar.click_on(&button).settle();
        assert_eq!(bar.app().run_count, before + 1, "direct {name} uses the existing command entry");
        assert_eq!(crate::menus::checked(&bar.app(), command, &json!({})), Some(true));
        let button = bar.named(name);
        assert_eq!(bar.tree().toggled_of(button.node), Some(Mixed::Same(true)));
        crate::menus::invoke(&mut bar.app(), command, json!({}));
        let button = bar.settle().named(name);
        assert_eq!(bar.tree().toggled_of(button.node), Some(Mixed::Same(false)), "reverse commands refresh the live button");
    }
    for (menu, name, command) in [
        ("Smart Guides Options", "Smart Guides", "view.smartGuides"),
        ("Snapping", "Snap to Point", "view.snapToPoint"),
        ("Snapping", "Snap to Grid", "view.snapToGrid"),
        ("Snapping", "Snap to Pixel", "view.snapToPixel"),
        ("Snapping", "Snap to Glyph", "view.snapToGlyph"),
    ] {
        bar.click(menu).settle();
        // The menu follows the direct buttons in the tree; select the checked menu row by role.
        let row = review_8687_menu_row(&bar, name);
        assert!(!bar.checked(&row));
        let before = bar.app().run_count;
        bar.click_on(&row).settle();
        assert_eq!(bar.app().run_count, before + 1, "menu {name} uses the existing command entry");
        assert_eq!(crate::menus::checked(&bar.app(), command, &json!({})), Some(true));
        bar.key(egui::Key::Escape);
        crate::menus::invoke(&mut bar.app(), command, json!({}));
        bar.settle().click(menu).settle();
        assert!(!bar.checked(&review_8687_menu_row(&bar, name)), "menu rereads external command state");
        bar.key(egui::Key::Escape);
    }
    bar.click("Snapping").settle();
    let preferences = {
        let app = bar.app();
        [("Snap to Tangent", app.session.prefs.snap_tangent), ("Snap to Perpendicular", app.session.prefs.snap_perpendicular)]
    };
    for (name, on) in preferences {
        assert_eq!(bar.checked(&review_8687_menu_row(&bar, name)), on);
    }
    bar.key(egui::Key::Escape).click("Smart Guides Options").settle();
    let row = review_8687_menu_row(&bar, "Alignment Guides");
    assert!(bar.checked(&row));
    bar.click_on(&row).settle();
    assert!(!bar.app().session.prefs.alignment_guides);
    bar.key(egui::Key::Escape).click("Snapping").settle();
    let pixel = bar.app().session.prefs.pixel_snap;
    bar.click(tl!("Pixel Snapping Options…")).settle();
    {
        let app = bar.app();
        let dialogs = app.dialogs().expect("the native dialog host");
        let id = craft::ui::dialog::dialog_id(crate::dialogs::pixel_snap_options::KIND);
        dialogs.with(|host| {
            let dialog = host.open_dialogs().into_iter().find(|dialog| dialog.id == id).expect("the existing Pixel Snapping Options dialog");
            assert_eq!(dialog.key.as_deref(), Some(crate::dialogs::pixel_snap_options::KIND));
            assert_eq!(dialog.fields, Some(json!({"drawing": pixel.drawing, "moving": pixel.moving, "scaling": pixel.scaling})));
            assert!(host.cancel_by_id(bar.fixture.ctx(), id));
            assert!(!host.open_dialogs().iter().any(|dialog| dialog.id == id));
        });
        assert_eq!(app.session.prefs.pixel_snap, pixel, "closing without OK changes no option");
        let st = app.session.active().unwrap();
        assert_eq!(json!(st.doc.as_ref()), document);
        assert_eq!(st.selection, selection);
        assert_eq!((st.history.undo.len(), st.history.redo.len()), history);
        assert_eq!(app.session.tool_id(), tool);
        assert_eq!(app.view().map(|v| (v.zoom, v.rotation)), camera);
    }
    bar.settle().click("Snapping").settle();
    bar.click(tl!("Snap to Glyph Options…")).settle();
    let app = bar.app();
    let glyph = app
        .dialogs()
        .expect("the native dialog host")
        .with(|host| host.open_dialogs().into_iter().find(|dialog| dialog.key.as_deref() == Some(crate::dialogs::glyph_snap_options::KIND)));
    assert_eq!(glyph.expect("the Snap to Glyph Options dialog").fields, Some(json!(app.session.prefs.glyph_snap)));
}

/// The Control slot, which replays while its inputs stay the same, follows the interpolation preference its switch shows.
#[test]
fn the_control_slot_follows_the_interpolate_preference() {
    let _steady = crate::testing::steady_inputs();
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    let before = super::control_version(&app, &ctx).expect("the slot has a version");
    assert_eq!(super::control_version(&app, &ctx), Some(before));
    app.run("prefs.set", json!({"key": "interpolateControlPoints", "value": true})).unwrap();
    assert_ne!(super::control_version(&app, &ctx), Some(before));
}

/// The Control slot, which replays while its inputs stay the same, follows the preferences of the Point Options menu and
/// the Tool Icons style of its button.
#[test]
fn the_control_slot_follows_the_point_options() {
    let _steady = crate::testing::steady_inputs();
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    for (key, value) in [
        ("showHandlesMultipleAnchors", json!(true)),
        ("deleteKeepsPathsJoined", json!(true)),
        ("doubleClickAddsAnchorPoints", json!(true)),
        ("reshapeKeepsHandleAngles", json!(true)),
        ("uiToolIcons", json!("current")),
    ] {
        let before = super::control_version(&app, &ctx).expect("the slot has a version");
        assert_eq!(super::control_version(&app, &ctx), Some(before), "nothing changed before {key}");
        app.run("prefs.set", json!({"key": key, "value": value})).unwrap();
        assert_ne!(super::control_version(&app, &ctx), Some(before), "{key}");
    }
}

/// The rows of the Control bar's Smart Guides and Snapping menus show the shortcut their command has now: a new one
/// after a change, and none once it is removed.
#[test]
fn the_control_bar_s_snapping_menus_show_the_current_shortcuts() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1600.0, 900.0)).settle();
    let shown = |bar: &mut Shown, menu: &str, row: &str| {
        bar.click(menu).settle();
        let node = review_8687_menu_row(bar, row).node;
        let shortcut = bar.tree().shortcut_of(node).map(str::to_owned);
        bar.key(egui::Key::Escape).settle();
        shortcut
    };
    let chord = |text: &str| Some(crate::keymap::chord_text(text));
    assert_eq!(shown(&mut bar, "Smart Guides Options", "Smart Guides"), chord("Cmd+U"));
    assert_eq!(shown(&mut bar, "Smart Guides Options", "Object Highlighting"), None, "a command with no shortcut");
    assert_eq!(shown(&mut bar, "Snapping", "Snap to Tangent"), None, "a row that sets a preference");

    for (menu, row, id) in [
        ("Smart Guides Options", "Smart Guides", "view.smartGuides"),
        ("Smart Guides Options", "Object Highlighting", "view.smartGuides.objectHighlighting"),
        ("Snapping", "Snap to Glyph", "view.snapToGlyph"),
    ] {
        bar.app().run("shortcuts.set", json!({"id": id, "shortcut": "Shift+F11", "force": true})).unwrap();
        bar.settle();
        assert_eq!(shown(&mut bar, menu, row), chord("Shift+F11"), "{row} after a change");
        bar.app().run("shortcuts.set", json!({"id": id, "shortcut": ""})).unwrap();
        bar.settle();
        assert_eq!(shown(&mut bar, menu, row), None, "{row} once its shortcut is removed");
    }

    // A set of angles is a choice of one command, and each has a shortcut of its own.
    let id = craft::keymap::CommandRef::with_params("view.smartGuides.constructionAngles", json!({"angles": "30° Angles"})).key();
    bar.app().run("shortcuts.set", json!({"id": id, "shortcut": "Shift+F11", "force": true})).unwrap();
    bar.settle().click("Smart Guides Options").settle().click("Construction Guide Angles").settle();
    for (row, wanted) in [("30° Angles", chord("Shift+F11")), ("45° Angles", None)] {
        let node = review_8687_menu_row(&bar, row).node;
        assert_eq!(bar.tree().shortcut_of(node), wanted.as_deref(), "{row}");
    }
}

#[test]
fn pen_options_rows_show_their_command_shortcuts() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("pen");
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1600.0, 900.0)).settle();
    let rows = [("Rubber Band", "penOptions.rubberBand", "Shift+F11"), ("Auto Add/Delete", "penOptions.autoAddDelete", "Shift+F12")];
    for (_, id, shortcut) in rows {
        bar.app().run("shortcuts.set", json!({"id": id, "shortcut": shortcut, "force": true})).unwrap();
    }
    bar.settle().click("Pen Options").settle();
    for (label, _, shortcut) in rows {
        let node = review_8687_menu_row(&bar, label).node;
        assert_eq!(bar.tree().shortcut_of(node), Some(crate::keymap::chord_text(shortcut).as_str()), "{label}");
    }
}

/// The switches of the Control bar that turn a preference on and off name the shortcut of their command, or of the
/// preference's row in Keyboard Shortcuts, in their hover text, above what the switch does. One without a shortcut
/// names none.
#[test]
fn the_control_bar_s_switches_name_their_shortcut_in_the_hover_text() {
    use crate::menus::smart_guides::{ANGLE_TICKS, LEVEL_GUIDES};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let toggle = |key: &str| crate::shortcuts::switches::toggle_command(key).key();
    let interpolate = "Interpolate Control Points When Moving Anchors";
    for (tool, name, id) in [
        ("rotate", "Angle Ticks", ANGLE_TICKS.id.to_owned()),
        ("rotate", "Level Guides", LEVEL_GUIDES.id.to_owned()),
        ("curvature", "Rubber Band", "curvatureOptions.rubberBand".to_owned()),
        ("scissors", "Show Nearest Cut Point", "scissorsOptions.nearestCutPoint".to_owned()),
        ("width", "Start Arrow", toggle("widthToolStartArrow")),
        ("directSelection", interpolate, toggle("interpolateControlPoints")),
    ] {
        let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
        let path = app.run("path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 90, "y": 10}, {"x": 90, "y": 90}]})).unwrap()["id"].clone();
        app.select_tool(tool);
        if name == interpolate {
            app.run("select.anchors", json!({"id": path, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        }
        let mut bar = control_shown(app);
        let hover_texts = |bar: &mut Shown| -> Vec<String> {
            bar.settle();
            let at = bar.named(name).rect.center();
            bar.frame(vec![egui::Event::PointerMoved(at)]);
            bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
            let texts = bar.texts().into_iter().map(|t| t.text).collect();
            bar.frame(vec![egui::Event::PointerGone]).frame(Vec::new());
            texts
        };
        let keys = craft::keymap::Chord::parse("Cmd+Alt+Shift+F11").unwrap();
        // The Rotate tool's buttons have a shorter label than the menu rows that the hover text names.
        let title = [ANGLE_TICKS, LEVEL_GUIDES].into_iter().find(|option| option.id == id).map_or(name, |option| option.label);
        let named = crate::keymap::with_keys(title, &[keys]);
        let before = hover_texts(&mut bar);
        assert!(before.iter().all(|text| !text.starts_with(&named)), "{name} without a shortcut: {before:?}");
        bar.app().run("shortcuts.set", json!({"id": id, "shortcut": "Cmd+Alt+Shift+F11", "force": true})).unwrap();
        let after = hover_texts(&mut bar);
        // The help that the button's hover text had before stays, on the lines after the name.
        let help = after.iter().find_map(|text| text.strip_prefix(&named)).unwrap_or_else(|| panic!("{named} in {after:?}"));
        if name == interpolate {
            assert_eq!(help, "", "this button has no help text");
        } else {
            let help = help.strip_prefix('\n').unwrap_or_else(|| panic!("{name}: help on its own line in {after:?}"));
            assert!(before.iter().any(|text| text.ends_with(help)), "{name}: {help} in {before:?}");
        }
    }
}

#[test]
fn the_safe_mode_button_names_its_shortcut_in_the_hover_text() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let mut bar = Shown::new(app, egui::vec2(400.0, 200.0), |app, ui| super::Trailing::Safe.show(app, ui));
    bar.settle();
    bar.app().run("shortcuts.set", json!({"id": "help.safeMode", "shortcut": "Shift+F11", "force": true})).unwrap();
    let at = bar.named("Safe Mode").rect.center();
    bar.frame(vec![egui::Event::PointerMoved(at)]).advance(2.0).frame(vec![]).frame(vec![]);
    let named = crate::keymap::with_keys("Safe Mode…", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
    let shown = bar.texts();
    assert!(shown.iter().any(|text| text.text == named), "{named} in {shown:?}");
}

fn review_8687_menu_row(bar: &Shown, name: &str) -> Target {
    let tree = bar.tree();
    let rows: Vec<_> = tree
        .keys()
        .into_iter()
        .filter(|key| tree.role_of(*key) == Some(Role::MENU_ITEM_CHECK_BOX))
        .filter(|key| tree.name_of(*key) == Some(name) && tree.toggled_of(*key).is_some())
        .collect();
    assert_eq!(rows.len(), 1, "one live checked menu row named {name}");
    bar.fixture.target(rows[0]).unwrap()
}
