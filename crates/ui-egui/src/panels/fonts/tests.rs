//! The Fonts panel over a stand-in for the font store: nothing here makes a request.

use std::collections::HashMap;

use craft::font_manager::store::{Call, FakeStore};
use craft::host::{AppInfo, Host, InlineJobs, Jobs, ManualJobs};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_text::FontDb;

use super::*;
use crate::Services;
use crate::panel_docking::PANEL_MIN_WIDTH;
use crate::tests::folder::Folder;
use crate::tests::panel_harness::{Panel, Place, floated};

/// As long as "Source Sans 3", so [`vectorcraft_testkit::fonts::renamed`] can make its font.
const FETCHED: &str = "Fetching Sans";
const FETCHED_FILE: &str = "ofl/fetching/Fetching-Regular.ttf";
const OTHER: &str = "Zz Plain";

fn list() -> Index {
    let commit = "45e3d5269e4a17d823f6d84470bc084dc5ae46f6";
    let family = |name: &str, path: &str| {
        json!({ "family": name, "license": "OFL", "license_path": null, "files": [{
            "path": path, "size": 1000, "sha256": "0a".repeat(32), "style": "normal", "weight": 400, "axes": [], "postscript": []
        }] })
    };
    let list = json!({
        "schema": 1, "version": "1.0", "source": "google/fonts", "commit": commit,
        "base_url": format!("https://cdn.jsdelivr.net/gh/google/fonts@{commit}/"),
        "fallback_base_url": format!("https://raw.githubusercontent.com/google/fonts/{commit}/"),
        "languages": [], "scripts": [],
        "families": [family(FETCHED, FETCHED_FILE), family(OTHER, "ofl/zzplain/ZzPlain-Regular.ttf")],
    });
    Index::from_json(list.to_string().as_bytes()).expect("the test list reads")
}

/// A store that writes to `folder` and has the bytes of [`FETCHED`] to "download".
fn store(folder: &Folder) -> Arc<FakeStore> {
    let files = HashMap::from([(FETCHED_FILE.to_owned(), vectorcraft_testkit::fonts::renamed(FETCHED))]);
    Arc::new(FakeStore::new(folder.to_path_buf(), files).with_index(list()))
}

/// An app with a new document, over `store`, whose background work goes to `jobs`: the app's own through the host of the
/// window's context, and the panel's installs through the host each frame gets.
fn app(store: Arc<FakeStore>, jobs: Arc<dyn Jobs>) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let ctx = crate::testing::ui_context();
    let host = Host::builder(AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") }).jobs(jobs).build();
    host.clone().install(&ctx);
    app.host = Arc::new(host);
    app.ui_ctx = Some(ctx);
    app.fonts_panel.store = Some(store);
    app
}

/// Opens the panel of `app` with the test list already read and a store that installs nothing, for tests of every
/// panel.
pub(crate) fn open_sample(app: &mut VectorcraftApp) {
    open_over(app, Arc::new(NoStore));
}

fn open_over(app: &mut VectorcraftApp, store: Arc<dyn Installer>) {
    app.fonts_panel.model = Model::Open(Opened::new(store, Ok(list()), &app.ui.fonts_panel));
}

fn lists(panel: &Panel, family: &str) -> bool {
    panel.texts().iter().any(|(text, _)| text == family)
}

fn create_text(app: &mut VectorcraftApp) -> NodeId {
    let made = app.run("text.create", json!({"x": 20, "y": 60, "text": "Ab", "size": 20})).unwrap();
    NodeId(made["id"].as_u64().unwrap())
}

/// The family and style of the first characters of the type `id`.
fn font_of(app: &VectorcraftApp, id: NodeId) -> (String, String) {
    let Some(NodeKind::Text(text)) = app.session.active().unwrap().doc.node(id).map(|node| &node.kind) else { panic!("type") };
    let style = text.first_style();
    (style.font_family, style.font_style)
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// A bundled face that new type does not start in.
fn bold() -> FaceInfo {
    let faces = catalog().faces();
    faces.iter().find(|face| face.family == "Source Sans 3" && face.style == "Bold").expect("the bundled bold face").clone()
}

#[test]
fn the_window_menu_opens_the_panel_and_no_workspace_shows_it_first() {
    let folder = Folder::new("fonts-panel-menu");
    let mut app = app(store(&folder), Arc::new(InlineJobs));
    assert!(!crate::panel_docking::open(&app.ui, FONTS_ID));
    let entries = crate::menus::menu_entries(&app);
    let item = entries.iter().find(|entry| entry.path == ["Window", "Type"] && entry.label == "Fonts").expect("Window > Type > Fonts");
    let (id, params) = crate::menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    crate::menus::invoke(&mut app, &id, params);
    assert!(crate::panel_docking::showing(&app.ui, FONTS_ID));
}

/// The list is read by a job, not by the frame that opens the panel, and a closed panel gives it back.
#[test]
fn the_font_list_is_read_off_the_first_frame_and_dropped_on_close() {
    let folder = Folder::new("fonts-panel-list");
    let jobs = Arc::new(ManualJobs::new());
    let mut panel = Panel::new(app(store(&folder), jobs.clone()), show);
    assert!(!lists(&panel, FETCHED), "the first frames do not wait for the list");
    assert!(panel.shows("Browse") && panel.shows("Search"), "they show the panel's tabs and search field already");
    assert!(jobs.run_all() > 0, "a job reads the list");
    panel.frame();
    panel.frame();
    assert!(lists(&panel, FETCHED) && lists(&panel, OTHER));

    tick(&mut panel.app());
    assert!(matches!(panel.app().fonts_panel.model, Model::Closed), "the panel is in no dock or window");
}

/// The job that reads the list can end without an answer.
#[test]
fn a_font_list_that_was_not_read_says_so() {
    let folder = Folder::new("fonts-panel-no-list");
    let store = store(&folder);
    let mut app = app(store.clone(), Arc::new(InlineJobs));
    let (_, list) = channel();
    app.fonts_panel.model = Model::Reading { installer: store, list };
    let mut panel = Panel::new(app, show);
    panel.frame();
    let texts = panel.texts();
    assert!(texts.iter().any(|(text, _)| text == "Can't open the font list"), "{texts:?}");
    assert!(panel.shows("Show Installed"), "the installed fonts can still be listed");
}

/// The panel menu opens Font Sources without the panel being open. The person's edits invalidate the download list.
#[test]
fn the_panel_menu_opens_font_sources_where_only_the_person_edits_sources() {
    use crate::font_downloads::tests::{ADDED_URL, Fake, added_file, one_file_family};
    let folder = Folder::new("fonts-panel-sources");
    let file = added_file(&[one_file_family("Studio Only", "studio", 40)]);
    let store = Arc::new(FakeStore::new(folder.to_path_buf(), HashMap::new()).with_index(list()).serving_index(ADDED_URL, file));
    store.allow_downloads(true).unwrap();
    let mut app = app(store.clone(), Arc::new(InlineJobs));
    app.font_downloads.set_store(Fake::new(crate::font_downloads::Access::On));
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    let rows = menu_rows(&panel.app());
    assert!(matches!(rows.as_slice(), [PanelRow::Command(command)] if command.id == sources::CMD), "{rows:?}");
    crate::menus::invoke(&mut panel.app(), sources::CMD, Value::Null);
    panel.frame();
    panel.frame();
    assert!(panel.shows("Close") && lists(&panel, "Google Fonts"), "{:?}", panel.texts());

    // Without the Enter of `type_into`, which adds the source.
    panel.click("Index address");
    panel.type_text(ADDED_URL);
    let version = panel.app().font_downloads.list_version();
    panel.click_injected("Add");
    assert!(store.user_sources().is_empty(), "an agent adds no source");
    tick(&mut panel.app());
    assert_eq!(panel.app().font_downloads.list_version(), version);
    panel.click("Add");
    assert_eq!(store.user_sources().len(), 1);
    panel.frame();
    assert!(lists(&panel, "Studio Fonts"), "{:?}", panel.texts());
    tick(&mut panel.app());
    assert_ne!(panel.app().font_downloads.list_version(), version, "font downloads read the list again");

    let version = panel.app().font_downloads.list_version();
    panel.click_injected("Remove");
    assert_eq!(store.user_sources().len(), 1);
    tick(&mut panel.app());
    assert_eq!(panel.app().font_downloads.list_version(), version);
    panel.click("Remove");
    assert!(store.user_sources().is_empty());
    tick(&mut panel.app());
    assert_ne!(panel.app().font_downloads.list_version(), version);

    // The list stays while the dialog is open, and goes with it.
    tick(&mut panel.app());
    assert!(matches!(panel.app().fonts_panel.model, Model::Open(_)));
    panel.click("Close");
    panel.frame();
    tick(&mut panel.app());
    assert!(matches!(panel.app().fonts_panel.model, Model::Closed));
}

#[test]
fn font_sources_shows_the_list_when_it_is_read_and_invalidates_it_after_an_update() {
    let folder = Folder::new("font-sources-jobs");
    let store = store(&folder);
    store.allow_downloads(true).unwrap();
    let jobs = Arc::new(ManualJobs::new());
    let mut panel = Panel::new(app(store, jobs.clone()), crate::tests::picks::dialogs);
    crate::menus::invoke(&mut panel.app(), sources::CMD, Value::Null);
    panel.frame();
    assert!(lists(&panel, "Reading the font list…"));

    assert!(jobs.run_all() > 0);
    panel.frame();
    panel.frame();
    assert!(!lists(&panel, "Reading the font list…"));
    assert!(lists(&panel, "Google Fonts"));

    let version = panel.app().font_downloads.list_version();
    panel.click_injected("Update sources");
    tick(&mut panel.app());
    assert_eq!(jobs.run_all(), 0);
    assert_eq!(panel.app().font_downloads.list_version(), version);

    panel.click("Update sources");
    tick(&mut panel.app());
    assert_eq!(panel.app().font_downloads.list_version(), version);
    assert!(jobs.run_all() > 0);
    panel.frame();
    tick(&mut panel.app());
    assert_ne!(panel.app().font_downloads.list_version(), version);
}

/// Font Sources over `store`, with its list read.
fn font_sources(store: Arc<FakeStore>, jobs: &Arc<ManualJobs>) -> Panel {
    let mut panel = Panel::new(app(store, jobs.clone()), crate::tests::picks::dialogs);
    crate::menus::invoke(&mut panel.app(), sources::CMD, Value::Null);
    panel.frame();
    assert!(jobs.run_all() > 0);
    panel.frame();
    panel.frame();
    panel
}

/// Closes Font Sources during an update of the sources. `seen_running` says that a tick ran during the update.
fn update_ends_after_font_sources_closed(seen_running: bool) {
    use crate::font_downloads::tests::{ADDED_URL, added_file, one_file_family};

    let folder = Folder::new("font-sources-closed");
    let file = added_file(&[one_file_family("Studio Only", "studio", 40)]);
    let store = Arc::new(FakeStore::new(folder.to_path_buf(), HashMap::new()).with_index(list()).serving_index(ADDED_URL, file));
    store.allow_downloads(true).unwrap();
    let jobs = Arc::new(ManualJobs::new());
    let mut panel = font_sources(store.clone(), &jobs);
    store.add_user_source(ADDED_URL).unwrap();
    panel.frame();
    assert!(!lists(&panel, "Studio Fonts"), "The source name is absent before the update.");
    let version = panel.app().font_downloads.list_version();
    panel.click("Update sources");
    if seen_running {
        tick(&mut panel.app());
    }
    panel.click("Close");
    panel.frame();
    assert!(!sources::is_open(&panel.app()));
    if seen_running {
        tick(&mut panel.app());
        assert!(matches!(panel.app().fonts_panel.model, Model::Open(_)), "the update goes on");
        assert_eq!(panel.app().font_downloads.list_version(), version);
    }

    assert!(jobs.run_all() > 0);
    tick(&mut panel.app());
    assert_ne!(panel.app().font_downloads.list_version(), version);
    assert!(!panel.app().fonts_panel.is_busy(), "the update ended");
    assert!(matches!(panel.app().fonts_panel.model, Model::Open(_)));
    crate::menus::invoke(&mut panel.app(), sources::CMD, Value::Null);
    panel.frame();
    panel.frame();
    assert!(lists(&panel, "Studio Fonts"), "{:?}", panel.texts());
}

#[test]
fn an_update_of_the_sources_that_ends_after_font_sources_closed_is_taken_up() {
    update_ends_after_font_sources_closed(true);
}

/// The update starts and ends between two frames' ticks.
#[test]
fn an_update_of_the_sources_that_no_tick_saw_running_is_taken_up() {
    update_ends_after_font_sources_closed(false);
}

/// Font Sources takes up the end of the read that Try Again starts in its own pass, before a tick sees it.
#[test]
fn a_font_list_read_again_in_font_sources_is_taken_up_once() {
    let folder = Folder::new("font-sources-again");
    let store = store(&folder);
    let jobs = Arc::new(ManualJobs::new());
    let mut app = app(store.clone(), jobs.clone());
    app.fonts_panel.model = Model::Open(Opened::new(store, Err("the file is damaged".into()), &app.ui.fonts_panel));
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    crate::menus::invoke(&mut panel.app(), sources::CMD, Value::Null);
    panel.frame();
    panel.frame();
    assert!(!lists(&panel, "Google Fonts"), "{:?}", panel.texts());
    tick(&mut panel.app());
    let version = panel.app().font_downloads.list_version();
    panel.click("Try Again");
    tick(&mut panel.app());
    assert_eq!(panel.app().font_downloads.list_version(), version, "the list is being read");

    assert!(jobs.run_all() > 0);
    panel.frame();
    assert!(lists(&panel, "Google Fonts"), "{:?}", panel.texts());
    tick(&mut panel.app());
    let read = panel.app().font_downloads.list_version();
    assert_eq!(read, version + 1);
    tick(&mut panel.app());
    assert_eq!(panel.app().font_downloads.list_version(), read, "one read is one change");
}

/// The Fonts panel shows the end of the read that `button` of Font Sources starts, before a tick sees it: Remove reads the
/// sources on this computer, and Update sources downloads them. `installing` says that an install goes on meanwhile and
/// ends after the read.
fn read_ends_in_the_fonts_panel(button: &str, installing: bool) {
    use crate::font_downloads::tests::{ADDED_URL, added_file, one_file_family};

    let folder = Folder::new("font-sources-read");
    let files = HashMap::from([(FETCHED_FILE.to_owned(), vectorcraft_testkit::fonts::renamed(FETCHED))]);
    let file = added_file(&[one_file_family("Studio Only", "studio", 40)]);
    let store = Arc::new(FakeStore::new(folder.to_path_buf(), files).with_index(list()).serving_index(ADDED_URL, file));
    store.allow_downloads(true).unwrap();
    store.add_user_source(ADDED_URL).unwrap();
    let jobs = Arc::new(ManualJobs::new());
    let mut panel =
        Panel::new(
            app(store.clone(), jobs.clone()),
            |app, ui| if sources::is_open(app) { crate::tests::picks::dialogs(app, ui) } else { show(app, ui) },
        );
    crate::menus::invoke(&mut panel.app(), sources::CMD, Value::Null);
    panel.frame();
    assert!(jobs.run_all() > 0);
    panel.frame();
    panel.frame();
    tick(&mut panel.app());

    panel.click(button);
    assert_eq!(store.user_sources().is_empty(), button == "Remove");
    tick(&mut panel.app());
    panel.click("Close");
    tick(&mut panel.app());
    assert!(!sources::is_open(&panel.app()) && panel.app().fonts_panel.is_busy(), "{button}: the sources are being read");
    if installing {
        panel.type_into("Search", FETCHED);
        panel.click("Install");
    }
    let version = panel.app().font_downloads.list_version();

    assert!(jobs.run_next(), "the read is the oldest job");
    panel.frame();
    assert_eq!(panel.app().fonts_panel.is_busy(), installing, "{button}: the panel shows the list that was read");
    let read = panel.app().font_downloads.list_version();
    assert_eq!(read, version + 1, "{button}");
    tick(&mut panel.app());
    assert_eq!(panel.app().font_downloads.list_version(), read, "{button}: one read is one change");

    jobs.run_all();
    assert_eq!(store.calls().contains(&Call::Install(FETCHED.into())), installing);
    panel.frame();
    assert!(!panel.app().fonts_panel.is_busy(), "nothing is left to finish");
    tick(&mut panel.app());
    assert_eq!(panel.app().font_downloads.list_version(), read, "{button}: an install leaves the font list as it is");
}

#[test]
fn a_read_of_the_sources_that_ends_in_the_fonts_panel_is_taken_up_once() {
    for button in ["Remove", "Update sources"] {
        read_ends_in_the_fonts_panel(button, false);
    }
}

#[test]
fn a_read_of_the_sources_that_ends_during_an_install_is_taken_up_once() {
    for button in ["Remove", "Update sources"] {
        read_ends_in_the_fonts_panel(button, true);
    }
}

#[test]
fn font_sources_says_why_an_update_failed_that_ended_after_it_closed() {
    let folder = Folder::new("font-sources-failed");
    let store = store(&folder);
    store.allow_downloads(true).unwrap();
    let jobs = Arc::new(ManualJobs::new());
    let mut panel = font_sources(store.clone(), &jobs);
    panel.click("Update sources");
    panel.click("Close");
    panel.frame();
    tick(&mut panel.app());

    store.allow_downloads(false).unwrap();
    assert!(jobs.run_all() > 0);
    store.allow_downloads(true).unwrap();
    for _ in 0..2 {
        tick(&mut panel.app());
        assert!(matches!(panel.app().fonts_panel.model, Model::Open(_)), "nobody saw the failure");
    }

    crate::menus::invoke(&mut panel.app(), sources::CMD, Value::Null);
    panel.frame();
    panel.frame();
    let why = |panel: &Panel| panel.texts().iter().any(|(text, _)| text.contains("downloading fonts is turned off"));
    assert!(why(&panel), "{:?}", panel.texts());
    tick(&mut panel.app());
    panel.click("Close");
    panel.frame();
    tick(&mut panel.app());
    assert!(matches!(panel.app().fonts_panel.model, Model::Closed));
}

#[test]
fn opening_font_sources_without_a_window_leaves_the_model_closed() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    assert!(app.dialogs().is_none());
    assert!(sources::open(&mut app).is_err());
    assert!(matches!(app.fonts_panel.model, Model::Closed));
}

/// A panel behind another tab keeps its search.
#[test]
fn a_panel_that_is_open_but_not_in_front_is_kept() {
    let folder = Folder::new("fonts-panel-tab");
    let mut app = app(store(&folder), Arc::new(InlineJobs));
    app.run("window.panel", json!({"panel": FONTS_ID})).unwrap();
    app.run("window.panel.float", json!({"panel": "glyphs", "onto": FONTS_ID})).unwrap();
    app.run("window.panel.activate", json!({"panel": "glyphs"})).unwrap();
    assert!(!crate::panel_docking::showing(&app.ui, FONTS_ID));
    open_sample(&mut app);
    tick(&mut app);
    assert!(matches!(app.fonts_panel.model, Model::Open(_)));
}

/// A font that another dialog or app put in the store stays out of the operating system's font folder.
#[test]
fn opening_the_panel_copies_no_font_for_the_other_apps() {
    let folder = Folder::new("fonts-panel-share");
    std::fs::create_dir_all(folder.to_path_buf().join("Kept Sans")).unwrap();
    let store = store(&folder);
    assert_eq!(store.store_families().len(), 1);
    let mut panel = Panel::new(app(store.clone(), Arc::new(InlineJobs)), show);
    panel.frame();
    assert!(lists(&panel, FETCHED));
    assert!(store.calls().is_empty(), "{:?}", store.calls());
}

/// The sample typed in the panel is saved with the interface's settings, and a panel opened later starts with it.
#[test]
fn the_sample_is_kept_after_the_panel_closes() {
    let folder = Folder::new("fonts-panel-settings");
    let mut panel = Panel::new(app(store(&folder), Arc::new(InlineJobs)), show);
    panel.frame();
    panel.click("Sample Text");
    panel.type_into("Text", "Kept");
    let saved = serde_json::to_value(&panel.app().ui).unwrap();
    let restored: crate::state::UiState = serde_json::from_value(saved).unwrap();
    assert_eq!(restored.fonts_panel.sample, "Kept");

    let mut app = app(store(&folder), Arc::new(InlineJobs));
    app.ui.fonts_panel = restored.fonts_panel;
    let mut panel = Panel::new(app, show);
    panel.frame();
    let model = &panel.app().fonts_panel.model;
    assert!(matches!(model, Model::Open(open) if lock(&open.panel).settings().sample == "Kept"));
}

#[test]
fn an_install_goes_on_after_the_panel_closes() {
    let folder = Folder::new("fonts-panel-busy");
    let store = store(&folder);
    let jobs = Arc::new(ManualJobs::new());
    let mut app = app(store.clone(), jobs.clone());
    open_over(&mut app, store.clone());
    let mut panel = Panel::new(app, show);
    store.allow_downloads(true).unwrap();
    panel.type_into("Search", FETCHED);
    panel.click("Install");
    panel.frame();
    tick(&mut panel.app());
    assert!(matches!(panel.app().fonts_panel.model, Model::Open(_)), "the install still runs");

    jobs.run_all();
    assert!(store.calls().contains(&Call::Install(FETCHED.into())));
    panel.frame();
    tick(&mut panel.app());
    assert!(matches!(panel.app().fonts_panel.model, Model::Closed), "nothing is left to finish");
}

#[test]
fn search_narrows_the_list_and_nothing_downloads_before_the_person_allows_it() {
    let folder = Folder::new("fonts-panel-consent");
    let store = store(&folder);
    let mut panel = Panel::new(app(store.clone(), Arc::new(InlineJobs)), show);
    panel.frame();
    panel.type_into("Search", FETCHED);
    panel.frame();
    assert!(lists(&panel, FETCHED));
    assert!(!lists(&panel, OTHER));

    panel.click("Install");
    panel.frame();
    assert!(store.calls().is_empty(), "Install asks first");
    assert!(!store.downloads_allowed());
    panel.click("Not Now");
    panel.frame();
    assert!(store.calls().is_empty() && !store.downloads_allowed());
}

/// The scanned folders are the whole process's, so this runs in one of its own.
#[test]
fn an_installed_font_is_in_the_font_menus_without_a_restart() {
    if !crate::testing::in_own_process("panels::fonts::tests::an_installed_font_is_in_the_font_menus_without_a_restart") {
        return;
    }
    let folder = Folder::new("fonts-panel-install");
    vectorcraft_text::set_user_font_dirs(vec![folder.to_path_buf()]);
    let in_menus = || FontDb::global().menu_family_list().iter().any(|family| family == FETCHED);
    assert!(!in_menus());

    let store = store(&folder);
    let mut panel = Panel::new(app(store, Arc::new(InlineJobs)), show);
    panel.frame();
    panel.type_into("Search", FETCHED);
    panel.click("Install");
    panel.frame();
    panel.click("Allow Downloads");
    panel.frame();
    assert!(in_menus());
}

/// Type that waited for the font is laid out in it, though the panel's own scan leaves the app's font watch nothing to
/// find. The scanned folders are the whole process's, so this runs in one of its own.
#[test]
fn open_documents_take_up_a_font_the_panel_installed() {
    if !crate::testing::in_own_process("panels::fonts::tests::open_documents_take_up_a_font_the_panel_installed") {
        return;
    }
    let folder = Folder::new("fonts-panel-relayout");
    vectorcraft_text::set_user_font_dirs(vec![folder.to_path_buf()]);
    let store = store(&folder);
    store.allow_downloads(true).unwrap();
    let mut app = app(store, Arc::new(InlineJobs));
    let id = create_text(&mut app);
    let mut panel = Panel::new(app, show);
    panel.frame();
    panel.type_into("Search", FETCHED);
    panel.app().follow_fonts();

    let stale = craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0);
    let bounds = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(text) => text.cached_bounds,
        _ => panic!("type"),
    };
    let make_stale = |app: &mut VectorcraftApp| {
        let edited = app.session.edit("Make the bounds stale", |doc, _| {
            let NodeKind::Text(text) = &mut doc.node_mut(id).unwrap().kind else { panic!("type") };
            text.cached_bounds = Some(stale);
            Ok(())
        });
        edited.unwrap();
    };
    make_stale(&mut panel.app());
    panel.app().follow_fonts();
    assert_eq!(bounds(&panel.app()), Some(stale), "no scan, no layout");
    catalog().rescan();
    panel.app().follow_fonts();
    assert_eq!(bounds(&panel.app()), Some(stale), "a scan the panel did not make is left to whoever made it");

    // The install ends while a script holds the documents, and the panel closes before the script ends.
    panel.app().session.script_frames = true;
    panel.app().run("script.run", json!({"source": "$.writeln('running')", "name": "fonts.js"})).unwrap();
    panel.click("Install");
    panel.frame();
    assert!(FontDb::global().menu_family_list().iter().any(|family| family == FETCHED));
    panel.app().follow_fonts();
    assert_eq!(bounds(&panel.app()), Some(stale), "the layout stays while the script runs");
    panel.app().fonts_panel.close();
    assert!(matches!(panel.app().fonts_panel.model, Model::Closed), "the install has shown how it ended");
    assert!(panel.app().session.script_abandon());
    panel.app().follow_fonts();
    assert!(bounds(&panel.app()).is_some_and(|bounds| bounds.width() > stale.width()), "{:?}", bounds(&panel.app()));
    let journal = panel.app().session.journal_for_action(0);
    assert!(journal.iter().all(|(id, _)| id != "text.rescanFonts"), "a recorded action holds no scan: {journal:?}");

    make_stale(&mut panel.app());
    panel.app().follow_fonts();
    assert_eq!(bounds(&panel.app()), Some(stale), "the documents are laid out once for one install");
}

/// A panel closed during an install stays busy until it is shown again, and Refresh Font List then scans once. The scans are
/// the whole process's, so this runs in one of its own.
#[test]
fn a_font_refresh_is_not_repeated_for_a_panel_closed_during_an_install() {
    if !crate::testing::in_own_process("panels::fonts::tests::a_font_refresh_is_not_repeated_for_a_panel_closed_during_an_install") {
        return;
    }
    let folder = Folder::new("fonts-panel-closed-busy");
    vectorcraft_text::set_user_font_dirs(vec![folder.to_path_buf()]);
    catalog().rescan();
    let store = store(&folder);
    store.allow_downloads(true).unwrap();
    let jobs = Arc::new(ManualJobs::new());
    let mut app = app(store.clone(), jobs.clone());
    open_over(&mut app, store);
    let mut panel = Panel::new(app, show);
    panel.type_into("Search", FETCHED);
    panel.app().follow_fonts();
    panel.click("Install");
    panel.frame();
    tick(&mut panel.app());
    jobs.run_all();

    let mut app = panel.app();
    let scans = || catalog().completed_scans();
    let installed = scans();
    app.follow_fonts();
    assert_eq!(scans(), installed + 1, "the install is taken up");
    assert!(app.fonts_panel.is_busy(), "the panel has not shown how the install ended");
    app.run("text.rescanFonts", json!({})).unwrap();
    app.follow_fonts();
    assert_eq!(scans(), installed + 2, "the fonts are scanned once for the command");
}

/// A second install that ends while the documents are laid out for the first is taken up after it. The scans are the
/// whole process's, so this runs in one of its own.
#[test]
fn a_scan_during_the_layout_of_an_earlier_one_is_not_lost() {
    if !crate::testing::in_own_process("panels::fonts::tests::a_scan_during_the_layout_of_an_earlier_one_is_not_lost") {
        return;
    }
    catalog().rescan();
    let mut panel = Runtime { scans: catalog().completed_scans(), ..Runtime::default() };
    let mut look = |scans: usize| {
        for _ in 0..scans {
            catalog().rescan();
        }
        panel.command_scanned();
        panel.worked = true;
        panel.fonts_scanned()
    };
    assert!(!look(1), "the command's own scan");
    assert!(look(2), "the command's scan and an install's");
    assert!(!look(1), "both were taken up");
}

#[test]
fn apply_sets_the_selected_type_in_one_undo_step() {
    let folder = Folder::new("fonts-panel-apply");
    let mut app = app(store(&folder), Arc::new(InlineJobs));
    let id = create_text(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let (before, steps) = (font_of(&app, id), undo_steps(&app));
    let face = bold();
    assert_ne!(before, (face.family.clone(), face.style.clone()));

    apply(&mut app, &face);
    assert_eq!(font_of(&app, id), (face.family.clone(), face.style.clone()));
    assert_eq!(undo_steps(&app), steps + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(font_of(&app, id), before);
}

#[test]
fn with_no_type_selected_apply_sets_the_font_of_the_next_type() {
    let folder = Folder::new("fonts-panel-next");
    let mut app = app(store(&folder), Arc::new(InlineJobs));
    let earlier = create_text(&mut app);
    app.run("select.none", json!({})).unwrap();
    let (before, steps) = (font_of(&app, earlier), undo_steps(&app));
    let face = bold();

    apply(&mut app, &face);
    assert_eq!(font_of(&app, earlier), before, "type already there keeps its font");
    assert_eq!(undo_steps(&app), steps);
    assert!(app.ui.status.contains(&face.family), "{}", app.ui.status);
    let next = crate::panels::character::char_style(&app).unwrap();
    assert_eq!((next.font_family, next.font_style), (face.family.clone(), face.style.clone()));

    // A font whose file went away between the list and the click.
    let mut gone = face;
    gone.family = "Gone Sans".into();
    apply(&mut app, &gone);
    assert!(!app.ui.status.starts_with("New type starts in"), "{}", app.ui.status);
}

/// The panel's texts come from the app's catalogs.
#[test]
fn the_panel_is_drawn_in_the_interface_language() {
    let folder = Folder::new("fonts-panel-language");
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({})).unwrap();
    app.run("window.panel", json!({"panel": FONTS_ID})).unwrap();
    open_over(&mut app, store(&folder));
    let shown = floated(app, FONTS_ID, "de", Place::Floating(PANEL_MIN_WIDTH), &["Sample Text"]);
    assert!(!shown.rects("Sample Text").is_empty(), "the button's German name");
    assert!(shown.nodes.iter().all(|(name, _)| name != "Sample Text"), "{:?}", shown.nodes);
}

/// "Script" is a writing system in the panel's filter and in the font pickers' filter, and a class of cursive fonts in
/// the pickers, so the filters share a translation that is not shown for the class.
#[test]
fn the_script_filters_and_the_script_class_are_translated_apart() {
    use craft::font_manager::{FontsBrowseWords, picker::FontPickerWords};
    use craft::i18n::{WordSet as _, Words};
    let words = Words::from_i18n(crate::i18n::shared(), crate::i18n::tests::lang("de"));
    let filter = FontsBrowseWords::word("fontsBrowse.script").expect("the panel's filter");
    let picker = FontPickerWords::word("fontPicker.scriptFilter").expect("the pickers' filter");
    let class = FontPickerWords::word("fontPicker.classScript").expect("the pickers' class");
    assert_eq!(filter.english, class.english);
    assert_ne!(words.get(filter), filter.english, "the filter has a German name");
    assert_ne!(words.get(class), class.english, "the class has a German name");
    assert_eq!(words.get(filter), words.get(picker));
    assert_ne!(words.get(filter), words.get(class));
}

/// "Display" is a category of fonts for headings in the panel and a section about the screen in the preferences, so the
/// panel does not show the preferences' translation.
#[test]
fn the_display_category_and_the_display_preferences_are_translated_apart() {
    use craft::font_manager::FontsPanelWords;
    use craft::i18n::{WordSet as _, Words};
    let ja = crate::i18n::tests::lang("ja");
    let words = Words::from_i18n(crate::i18n::shared(), ja);
    let category = FontsPanelWords::word("fontsPanel.display").expect("the panel's category");
    assert_ne!(words.get(category), category.english, "the category has a Japanese name");
    assert_ne!(words.get(category), crate::i18n::tr(ja, category.english));
}

/// "Variable" is a kind of font in the panel and the font pickers and a value that changes per data set in the Variables
/// dialogs, so the panel and the pickers share a translation that is not the dialogs'.
#[test]
fn variable_fonts_and_data_variables_are_translated_apart() {
    use craft::font_manager::{FontsBrowseWords, picker::FontPickerWords};
    use craft::i18n::{WordSet as _, Words};
    let ja = crate::i18n::tests::lang("ja");
    let words = Words::from_i18n(crate::i18n::shared(), ja);
    let panel = FontsBrowseWords::word("fontsBrowse.variable").expect("the panel's mark");
    let picker = FontPickerWords::word("fontPicker.formatVariable").expect("the pickers' format");
    assert_ne!(words.get(panel), panel.english, "the mark has a Japanese name");
    assert_eq!(words.get(panel), words.get(picker));
    assert_ne!(words.get(panel), crate::i18n::tr(ja, panel.english));
}

/// Font Studio, the composite fonts and the font menu label a sample with the word the panel's cards use. In Swedish the
/// verb "to sample" is another word.
#[test]
fn the_sample_label_is_the_same_word_across_the_font_windows() {
    use craft::font_manager::FontsBrowseWords;
    use craft::i18n::{WordSet as _, Words};
    let sv = crate::i18n::tests::lang("sv");
    let words = Words::from_i18n(crate::i18n::shared(), sv);
    let card = FontsBrowseWords::word("fontsBrowse.cardSample").expect("the cards' sample");
    assert_ne!(words.get(card), card.english, "the sample has a Swedish name");
    assert_eq!(words.get(card), crate::i18n::tr(sv, card.english));
}

/// The text of an empty Installed tab names the Browse tab with the name the tab shows.
#[test]
fn the_empty_installed_tab_names_the_browse_tab_as_it_is_shown() {
    use craft::font_manager::FontsBrowseWords;
    use craft::i18n::{WordSet as _, Words};
    let browse = FontsBrowseWords::word("fontsBrowse.tabBrowse").expect("the tab");
    let empty = FontsBrowseWords::word("fontsBrowse.installedEmpty").expect("the empty tab's text");
    for code in ["de", "ja", "lo"] {
        let words = Words::from_i18n(crate::i18n::shared(), crate::i18n::tests::lang(code));
        let (tab, text) = (words.get(browse), words.get(empty));
        assert_ne!(tab, browse.english, "{code}");
        assert!(text.contains(&*tab), "{code}: {text:?} does not name {tab:?}");
    }
}

#[test]
fn the_panel_fits_a_narrow_and_a_wide_dock() {
    let names = ["Search", "Filters", "Sample Text"];
    for width in [PANEL_MIN_WIDTH, 2.0 * PANEL_MIN_WIDTH] {
        let folder = Folder::new("fonts-panel-width");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({})).unwrap();
        app.run("window.panel", json!({"panel": FONTS_ID})).unwrap();
        open_over(&mut app, store(&folder));
        let shown = floated(app, FONTS_ID, "en", Place::Floating(width), &names);
        let past = shown.past_named(&names);
        assert!(past.is_empty(), "past the {width} pt wide panel: {past:?}");
        // The panel pads its own parts, so the dock adds no margin of its own around it.
        let whole = shown.rects("Fonts").into_iter().map(|rect| rect.width()).fold(0.0, f32::max);
        assert!((whole - shown.body.width()).abs() < 1.0, "the panel is {whole} pt wide in a body of {:?}", shown.body);
    }
}
