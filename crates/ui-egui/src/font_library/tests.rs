use std::time::Duration;

use craft::font_catalog::{Catalog, FontEnv, Limits, Os, Source};
use craft::font_marks::{FaceId, FaceIndex};
use tempfile::TempDir;

use super::*;

/// Inter, Source Serif 4 and JetBrains Mono, and no font of the computer.
fn catalog() -> Arc<Catalog> {
    let catalog = Arc::new(Catalog::new(FontEnv { os: Os::None, ..FontEnv::default() }).with_font_service(false));
    let fonts = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    for file in ["Inter-Regular.ttf", "SourceSerif4-Regular.ttf", "JetBrainsMono-Regular.ttf"] {
        catalog.add_bytes(std::fs::read(fonts.join(file)).unwrap(), Source::Bundled, &Limits::default()).unwrap();
    }
    catalog.rescan();
    catalog
}

/// The library's name for the face of `family` in `catalog`.
fn face(catalog: &Catalog, family: &str) -> FaceId {
    let mut index = FaceIndex::new();
    index.update(catalog);
    index.faces().find(|(_, face)| face.family == family).map(|(id, _)| id).unwrap()
}

/// A face no font has.
const MISSING: FaceId = FaceId(7);

/// The library's name for the mark `n`.
fn mark_id(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

/// A library file: its `favorites`, then its marks, each a table name, an id, a name, a color and its faces.
fn library(favorites: &[FaceId], marks: &[(&str, usize, &str, u8, &[FaceId])]) -> String {
    let favorites: Vec<String> = favorites.iter().map(|face| format!("\"{face}\"")).collect();
    let members: Vec<String> =
        marks.iter().flat_map(|(_, id, _, _, faces)| faces.iter().map(move |face| format!("\"{}/{face}\"", mark_id(*id)))).collect();
    let mut text = format!("schema_version = 1\nfavourites = [{}]\nmembers = [{}]\n", favorites.join(", "), members.join(", "));
    for (table, id, name, color, _) in marks {
        text += &format!("\n[[{table}]]\nid = \"{}\"\nname = {name:?}\ncolour = {color}\n", mark_id(*id));
    }
    text
}

/// A library folder and the reading of it, with the app's clock.
struct Rig {
    folder: TempDir,
    catalog: Arc<Catalog>,
    ctx: egui::Context,
    runtime: Runtime,
    now: f64,
}

impl Rig {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let mut runtime = Runtime::default();
        runtime.read_folder(folder.path());
        Rig { folder, catalog: catalog(), ctx: crate::testing::ui_context(), runtime, now: 0.0 }
    }

    fn write(&self, text: &str) {
        std::fs::write(self.folder.path().join("config.toml"), text).unwrap();
    }

    /// A frame `seconds` later, in which the window is the active one when `focused`; a look it starts ends.
    fn frame(&mut self, seconds: f64, focused: bool) {
        self.now += seconds;
        self.runtime.advance(&self.ctx, self.now, focused, &self.catalog);
        self.runtime.finish();
    }

    /// The names of the collections.
    fn collections(&self) -> Vec<String> {
        self.runtime.current().collections.iter().map(|mark| mark.name.to_string()).collect()
    }
}

/// Every member that is installed gives its family, and the others are left out. A mark without an installed member
/// stays, with no family.
#[test]
fn the_filters_hold_the_installed_families_of_the_librarys_marks() {
    let mut rig = Rig::new();
    let [inter, serif] = ["Inter", "Source Serif 4"].map(|family| face(&rig.catalog, family));
    rig.write(&library(
        &[inter, MISSING],
        &[
            ("collections", 1, "Headings\n and  covers", 4, &[serif, MISSING]),
            ("collections", 2, "Lost", 1, &[MISSING]),
            ("collections", 1, "Repeats the first id", 5, &[]),
            ("tags", 3, "Client", 9, &[inter, serif]),
        ],
    ));
    rig.frame(0.0, false);
    let mark = |key: &str, name: &str, color, families: &[&str]| Mark {
        key: format!("library-{key}"),
        name: name.into(),
        color,
        empty: false,
        families: families.iter().map(|family| (*family).to_owned()).collect(),
    };
    let fonts = rig.runtime.current();
    assert_eq!(fonts.favorites.as_deref(), Some(&["Inter".to_owned()][..]));
    let headings = mark(&format!("collection:{}", mark_id(1)), "Headings and covers", 4, &["Source Serif 4"]);
    assert_eq!(fonts.collections, [headings, mark(&format!("collection:{}", mark_id(2)), "Lost", 1, &[])]);
    let mut tags = fonts.tags.clone();
    tags.iter_mut().for_each(|tag| tag.families.sort());
    assert_eq!(tags, [mark(&format!("tag:{}", mark_id(3)), "Client", 9, &["Inter", "Source Serif 4"])]);
    assert_eq!(fonts.family_sets().count(), 4, "the favorites, two collections and a tag");
}

/// The font list leaves out private families, whose names begin with a period, so a mark does not count them either.
#[test]
fn a_family_the_font_list_leaves_out_is_no_member() {
    let mut rig = Rig::new();
    let utf16 = |text: &str| text.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    let (name, private) = (utf16("JetBrains"), utf16(".etBrains"));
    let mut font =
        std::fs::read(vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/JetBrainsMono-Regular.ttf")).unwrap();
    while let Some(at) = font.windows(name.len()).position(|bytes| bytes == name) {
        font[at..at + name.len()].copy_from_slice(&private);
    }
    rig.catalog.add_bytes(font, Source::Bundled, &Limits::default()).unwrap();
    let hidden = face(&rig.catalog, ".etBrains Mono");
    rig.write(&library(&[hidden], &[("collections", 1, "Private", 0, &[hidden])]));
    rig.frame(0.0, false);
    let fonts = rig.runtime.current();
    assert_eq!(fonts.favorites, Some(Vec::new()));
    assert_eq!(fonts.collections[0].families, Vec::<String>::new());
}

/// A collection the library holds no font in is told apart from one whose fonts are not installed and from one whose
/// fonts could not be read.
#[test]
fn a_collection_without_fonts_is_not_one_with_missing_fonts() {
    let mut rig = Rig::new();
    let empty = |rig: &Rig| rig.runtime.current().collections.iter().map(|mark| mark.empty).collect::<Vec<_>>();
    let text = library(&[], &[("collections", 1, "New", 0, &[]), ("collections", 2, "Lost", 0, &[MISSING])]);
    rig.write(&text);
    rig.frame(0.0, false);
    assert_eq!(empty(&rig), [true, false]);
    rig.write(&text.replace("members = [", "members = [\"damaged\", "));
    rig.frame(CHECK_EVERY, false);
    assert_eq!(empty(&rig), [false, false], "the members could not be read");
}

/// While the library's file can't be opened, the filters stay as last read. A file that is gone takes them away.
#[test]
fn a_library_that_cannot_be_opened_keeps_the_filters() {
    let mut rig = Rig::new();
    rig.write(&library(&[], &[("collections", 1, "Headings", 0, &[MISSING])]));
    rig.frame(0.0, false);
    assert_eq!(rig.collections(), ["Headings"]);
    let file = rig.folder.path().join("config.toml");
    std::fs::remove_file(&file).unwrap();
    // A folder in its place can't be read as a file.
    std::fs::create_dir(&file).unwrap();
    rig.frame(CHECK_EVERY, false);
    assert_eq!(rig.collections(), ["Headings"], "kept");
    std::fs::remove_dir(&file).unwrap();
    rig.frame(CHECK_EVERY, false);
    assert_eq!(rig.collections(), Vec::<String>::new(), "the library is gone");
}

/// Only a library read in full turns off the filters it lacks: a damaged or missing one can be back at the next look.
#[test]
fn a_damaged_or_missing_library_keeps_the_chosen_filters() {
    let mut rig = Rig::new();
    let chosen = [format!("library-collection:{}", mark_id(1))];
    let kept = |rig: &Rig| {
        let mut keys = chosen.to_vec();
        rig.runtime.current().keep_known_sets(&mut keys);
        keys == chosen
    };
    rig.write(&library(&[], &[("collections", 1, "Headings", 0, &[MISSING])]));
    rig.frame(0.0, false);
    assert!(kept(&rig), "the library has it");
    rig.write("not [valid");
    rig.frame(CHECK_EVERY, false);
    assert!(kept(&rig), "damaged");
    std::fs::remove_file(rig.folder.path().join("config.toml")).unwrap();
    rig.frame(CHECK_EVERY, false);
    assert!(kept(&rig), "missing");
    rig.write("");
    rig.frame(CHECK_EVERY, false);
    assert!(kept(&rig), "blank");
    rig.write(&library(&[], &[("collections", 2, "Another", 0, &[MISSING])]));
    rig.frame(CHECK_EVERY, false);
    assert!(!kept(&rig), "removed from the library");
}

/// A filter of the library that it no longer has is turned off when a font picker is shown, and the other filters stay.
#[test]
fn the_filter_of_a_deleted_collection_is_turned_off() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let shown = |app: &mut VectorcraftApp, fonts: LibraryFonts| {
        app.font_library.set_fonts(fonts);
        crate::font_menu::hold(app).filters.sets
    };
    let on = ["document", FAVORITES_SET, "library-collection:0"].map(str::to_owned);
    app.ui.font_filters.sets = on.to_vec();
    assert_eq!(shown(&mut app, library_of(Some(&["Inter"]), &[("Headings", &["Inter"])], &[])), on);
    assert_eq!(shown(&mut app, library_of(Some(&["Inter"]), &[], &[("Client", &["Inter"])])), on[..2]);
    assert_eq!(shown(&mut app, library_of(None, &[], &[])), on[..1]);
    assert_eq!(app.ui.font_filters.sets, on[..1], "off for every font picker");
}

/// Without a library, with an empty one and with a damaged one, the menu has no filters of it.
#[test]
fn a_missing_empty_or_damaged_library_gives_no_filters() {
    let mut rig = Rig::new();
    let inter = face(&rig.catalog, "Inter");
    rig.frame(0.0, false);
    assert_eq!(rig.runtime.current().family_sets().count(), 0, "no file");
    rig.write(&library(&[], &[]));
    rig.frame(CHECK_EVERY, false);
    assert_eq!(rig.runtime.current().family_sets().count(), 0, "an empty library");
    rig.write(&library(&[inter], &[]));
    rig.frame(CHECK_EVERY, false);
    assert_eq!(rig.runtime.current().family_sets().count(), 1, "the favorites");
    rig.write("not [valid");
    rig.frame(CHECK_EVERY, false);
    assert_eq!(rig.runtime.current().family_sets().count(), 0, "a damaged library");
}

/// A saved change shows at the next look: one is due after [`CHECK_EVERY`] seconds and when the window becomes the
/// active one.
#[test]
fn a_change_to_the_library_shows_without_a_restart() {
    let mut rig = Rig::new();
    rig.write(&library(&[], &[("collections", 1, "First", 0, &[])]));
    rig.frame(0.0, false);
    assert_eq!(rig.collections(), ["First"]);

    rig.write(&library(&[], &[("collections", 1, "Renamed", 0, &[])]));
    rig.frame(CHECK_EVERY / 4.0, false);
    assert_eq!(rig.collections(), ["First"], "no look is due yet");
    rig.frame(CHECK_EVERY, false);
    assert_eq!(rig.collections(), ["Renamed"]);

    rig.write(&library(&[], &[("collections", 1, "Renamed again", 0, &[])]));
    rig.frame(CHECK_EVERY / 4.0, true);
    assert_eq!(rig.collections(), ["Renamed again"], "the window became the active one");

    rig.write(&library(&[], &[("collections", 1, "Last", 0, &[])]));
    rig.frame(CHECK_EVERY / 4.0, true);
    assert_eq!(rig.collections(), ["Renamed again"], "the window was the active one already");
}

/// An unchanged library of hundreds of collections is read once and stays the same one, so what follows it does not
/// draw again.
#[test]
fn an_unchanged_library_is_read_once_and_kept() {
    let mut rig = Rig::new();
    let inter = [face(&rig.catalog, "Inter")];
    let names: Vec<String> = (1..=400).map(|n| format!("Collection {n}")).collect();
    let marks: Vec<_> = names.iter().zip(1..).map(|(name, n)| ("collections", n, name.as_str(), 0, &inter[..])).collect();
    rig.write(&library(&[], &marks));
    rig.frame(0.0, false);
    assert_eq!(rig.collections(), names);
    let first = Arc::clone(rig.runtime.current());
    let reads = rig.runtime.finish();
    for _ in 0..3 {
        rig.frame(CHECK_EVERY, false);
    }
    assert_eq!((reads, rig.runtime.finish()), (1, 1), "the file is not read again");
    assert!(Arc::ptr_eq(rig.runtime.current(), &first), "the same library");
}

/// The next look is due `CHECK_EVERY` seconds after the last one, and at once when the clock went back.
#[test]
fn an_open_menu_waits_for_the_time_the_next_look_is_due() {
    let mut rig = Rig::new();
    assert_eq!(rig.runtime.reading.wait(10.0), None, "before the first look");
    rig.frame(10.0, false);
    assert_eq!(rig.runtime.reading.wait(10.0 + CHECK_EVERY / 4.0), Some(Duration::from_secs_f64(CHECK_EVERY * 0.75)));
    assert_eq!(rig.runtime.reading.wait(10.0 + CHECK_EVERY), None);
    assert_eq!(rig.runtime.reading.wait(9.0), None, "the clock went back");
}

/// The library is looked at only once a font picker asked for it, and an app that was not told to use one has none.
#[test]
fn nothing_is_read_before_a_font_picker_asks() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    assert!(!app.font_library.reading.ask(), "no library to read");
    let folder = TempDir::new().unwrap();
    app.font_library.read_folder(folder.path());
    poll(&mut app, &ctx, 10.0);
    assert_eq!(app.font_library.reading.wait(10.0), None, "no look without a picker");
    crate::font_menu::hold(&mut app);
    poll(&mut app, &ctx, 10.0);
    assert!(app.font_library.reading.wait(10.0).is_some(), "the picker's hold starts the reading");
    app.font_library.finish();
}

/// The app is the active one with any of its windows: the main one or a floating panel's.
#[test]
fn a_floating_window_makes_the_app_the_active_one() {
    let focused = |main: bool, floating: bool| {
        let ctx = crate::testing::ui_context();
        let mut input = egui::RawInput { focused: main, ..Default::default() };
        let window = egui::ViewportInfo { focused: Some(floating), ..Default::default() };
        input.viewports.insert(egui::ViewportId::from_hash_of("floating panel"), window);
        let mut focused = false;
        ctx.run_ui(input, |ui| focused = reading::app_focused(ui.ctx())).drop_without_applying_deltas();
        focused
    };
    assert_eq!([focused(false, false), focused(true, false), focused(false, true)], [false, true, true]);
}

/// While a panel's menu is open, a frame of the main window is asked for within the time to the next look; with the
/// menu closed, none is.
#[test]
fn an_open_menu_of_a_panel_asks_the_main_window_for_the_next_look() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let folder = TempDir::new().unwrap();
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.font_library.read_folder(folder.path());
    let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
        crate::tests::font_menu::pick_only(app, ui);
        follow_menu(app, ui.ctx());
    });
    let asked = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&asked);
    panel.ctx().set_repaint_observer(move |request| {
        if request.viewport_id == egui::ViewportId::ROOT && request.delay == Duration::from_secs_f64(CHECK_EVERY) {
            seen.store(true, Ordering::Relaxed);
        }
    });
    panel.frame();
    assert!(!asked.load(Ordering::Relaxed), "no menu is open");
    panel.click("Font");
    panel.frame();
    assert!(asked.load(Ordering::Relaxed), "the open menu waits for the next look");
}

/// The Character and Properties panels replay their body while its inputs stay the same: a changed library is one.
#[test]
fn a_changed_library_draws_the_panels_with_a_font_picker_again() {
    // The version holds the installed fonts and the plug-ins too: the scan the app starts ends before it is read.
    let fonts = vectorcraft_text::FontDb::global();
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", serde_json::json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    for panel in ["character", "properties"] {
        app.font_library.set_fonts(LibraryFonts::default());
        let before = crate::dock::body_version(&app, &ctx, panel);
        assert_eq!(crate::dock::body_version(&app, &ctx, panel), before, "{panel}: nothing changed");
        app.font_library.set_fonts(library_of(None, &[("Headings", &["Inter"])], &[]));
        assert_ne!(crate::dock::body_version(&app, &ctx, panel), before, "{panel}");
    }
}
