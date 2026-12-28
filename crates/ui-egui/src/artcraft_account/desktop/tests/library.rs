//! Window › ArtCraft Library, over the stand-in service.

use craft::automation::{ControlRequest, Reply as Answered};
use craft::keymap::CommandRef;
use craft::ui::runtime::commands::{FireSource, fire};
use vectorcraft_doc::{Node, NodeKind};

use super::super::library::no_side_over;
use super::*;
use crate::artcraft_generate::ID as GENERATE;
use crate::panel_docking::ONLY_THE_PERSON;
use crate::panels::ARTCRAFT_LIBRARY_ID;

/// The first two pages of mira's pictures, her pictures in no folder, her folders and the pictures of one of them.
const ALL: &str = "/v1/media_files/list/user/mira?filter_media_classes=image&include_user_uploads=true&page_index=0&page_size=60";
const MORE: &str = "/v1/media_files/list/user/mira?filter_media_classes=image&include_user_uploads=true&page_index=1&page_size=60";
const LOOSE: &str = "/v1/folders/media_files_without_folder?filter_media_class=image&limit=60";
const FOLDERS: &str = "/v1/folders/list_all?limit=100";
const FOXES: &str = "/v1/folders/media_files/folder_1?limit=60";
/// The pictures of the account noor.
const NOORS: &str = "/v1/media_files/list/user/noor?filter_media_classes=image&include_user_uploads=true&page_index=0&page_size=60";
/// The files of the picture Lake 1, and how those of all small pictures start.
const WHOLE: &str = "/whole/Lake%201.png";
const SMALL: &str = "/small/";

/// A blue PNG.
fn png(width: u32, height: u32) -> Vec<u8> {
    let pixels = [40, 90, 200, 255].repeat((width * height) as usize);
    let (rgba, bits) = (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8);
    let image = craft_image_codecs::Image::from_raw(width, height, rgba, bits, pixels).unwrap();
    craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// The list entry of a picture named `title`.
fn entry(service: &Service, title: &str) -> Value {
    let (address, file) = (service.address.lock().unwrap().clone(), title.replace(' ', "%20"));
    json!({
        "token": format!("needle_{file}"), "media_class": "image", "maybe_title": title, "created_at": "2026-12-12T10:42:00Z", "media_type": "png",
        "media_links": {
            "cdn_url": format!("{address}/whole/{file}.png"), "maybe_thumbnail_template": format!("{address}/small/{{WIDTH}}/{file}.png"),
        },
    })
}

fn numbered(entries: &[Value], page: usize, pages: usize) -> Reply {
    ok(json!({"success": true, "results": entries, "pagination": {"current": page, "total_page_count": pages}}))
}

fn marked(entries: &[Value]) -> Reply {
    ok(json!({"success": true, "media_files": entries, "maybe_cursor": null}))
}

fn folders(names: &[&str]) -> Reply {
    let folder = |(at, name): (usize, &&str)| json!({"token": format!("folder_{}", at + 1), "name": name, "maybe_parent_folder_token": null, "is_orphaned": false});
    ok(json!({"success": true, "folders": names.iter().enumerate().map(folder).collect::<Vec<_>>(), "maybe_cursor": null}))
}

impl Rig {
    /// Signed in as mira, with a new document of 400×300 points. Her library has the pictures Lake 1 to Lake `count` on
    /// one page and the folder Foxes. The panel is closed.
    fn with_lakes(count: usize) -> Self {
        let mut rig = Self::new();
        rig.kept.sign_in_as("user_1", "mira");
        let lakes: Vec<Value> = (1..=count).map(|at| entry(&rig.service, &format!("Lake {at}"))).collect();
        rig.service.always(ALL, numbered(&lakes, 0, 1));
        rig.service.always(FOLDERS, folders(&["Foxes"]));
        rig.service.always(WHOLE, Some((200, png(100, 60))));
        rig.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        rig
    }

    fn open_library(&mut self) {
        self.app.run("window.panel", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    }

    /// [`Self::with_lakes`] with the panel open and its pictures listed.
    fn library(count: usize) -> Self {
        let mut rig = Self::with_lakes(count);
        rig.open_library();
        rig.see("Lake 1");
        rig
    }

    /// Waits until every request the open panel sent by itself is answered: the sign-in, the list, the folders and the
    /// small pictures in view.
    #[track_caller]
    fn library_loads(&mut self) {
        self.until(Self::library_rests);
    }

    /// Whether no request of the open panel is on its way.
    fn library_rests(&self) -> bool {
        self.app.artcraft_account.read.is_none() && self.app.artcraft_account.library.is_loaded()
    }

    /// Picks `shown` in the Show menu.
    #[track_caller]
    fn list(&mut self, shown: &str) {
        self.open_show_menu();
        self.click(shown);
    }

    #[track_caller]
    fn open_show_menu(&mut self) {
        let tree = self.settle();
        let show = |node: &egui::accesskit::Node| node.role() == Role::ComboBox && node.label().is_some_and(|label| label == "Show");
        let bounds = tree.nodes.iter().find(|(_, node)| show(node)).and_then(|(_, node)| node.bounds()).expect("the Show menu");
        let at = center(&bounds);
        for pressed in [true, false] {
            let press = Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(0.05, true, vec![Event::PointerMoved(at), press]);
        }
        self.settle();
    }

    /// Selects Lake 1 and presses Place.
    #[track_caller]
    fn place(&mut self) {
        self.click("Lake 1");
        self.click("Place");
    }

    fn undo_steps(&self) -> usize {
        self.app.session.active().unwrap().history.undo.len()
    }

    /// The object that is selected in the document.
    fn placed(&self) -> &Node {
        let st = self.app.session.active().unwrap();
        st.doc.node(st.selection.objects[0]).unwrap()
    }

    /// The sessions that the requests for `path` carried, in their order.
    fn asked_with(&self, path: &str) -> Vec<String> {
        self.service.asked.lock().unwrap().iter().filter(|(asked, _)| asked == path).map(|(_, session)| session.clone()).collect()
    }

    /// What the control request `method` of an AI agent is answered at once.
    #[track_caller]
    fn agent_asks_now(&mut self, method: &str, params: Value) -> Value {
        let ctx = self.app.ui_ctx.clone().expect("a window context");
        let (request, _reply) = ControlRequest::new(method, params);
        match self.app.with_control_origin(|app| crate::control::handle(app, &ctx, &request)) {
            Ok(Answered::Done(done)) => done,
            Ok(_) => panic!("`{method}` is answered later"),
            Err(error) => panic!("`{method}`: {error}"),
        }
    }

    /// [`Self::agent_asks_now`], and the frames after it.
    #[track_caller]
    fn agent_asks(&mut self, method: &str, params: Value) -> Value {
        let answered = self.agent_asks_now(method, params);
        self.settle();
        answered
    }

    /// Runs the command `id` as an AI agent does.
    #[track_caller]
    fn agent_runs(&mut self, id: &str, params: Value) -> String {
        self.agent_asks("command", json!({"command": id, "params": params})).to_string()
    }

    /// A built-in workspace that is not in use.
    fn other_workspace(&self) -> &'static str {
        if crate::workspaces::current_name(&self.app.ui) == "Essentials Classic" { "Essentials" } else { "Essentials Classic" }
    }

    fn library_open(&self) -> bool {
        crate::panel_docking::open(&self.app.ui, ARTCRAFT_LIBRARY_ID)
    }

    fn library_showing(&self) -> bool {
        crate::panel_docking::panel_body_shown(&self.app, ARTCRAFT_LIBRARY_ID)
    }

    fn generate_showing(&self) -> bool {
        crate::panel_docking::panel_body_shown(&self.app, GENERATE)
    }

    /// The tabs of the group that holds the library.
    fn library_group(&self) -> Vec<String> {
        let layout = self.app.ui.dock_workspace.layout();
        let place = layout.place(&ARTCRAFT_LIBRARY_ID.to_owned()).expect("the open library");
        layout.group(&place).expect("its group").panels.clone()
    }

    /// An AI agent clicks where the control named `name` is.
    #[track_caller]
    fn agent_clicks_at(&mut self, name: &str) -> Vec<String> {
        let tree = self.settle();
        let (_, at) = named(&tree).into_iter().rfind(|(label, _)| label == name).expect("the control");
        self.agent_sends("ui.click", json!({"x": at.x, "y": at.y}))
    }

    /// An AI agent sends input. The words of every frame until the layout holds still.
    #[track_caller]
    fn agent_sends(&mut self, method: &str, params: Value) -> Vec<String> {
        let ctx = self.app.ui_ctx.clone().expect("a window context");
        let (request, _reply) = ControlRequest::new(method, params);
        let answered = self.app.with_control_origin(|app| crate::control::handle(app, &ctx, &request));
        assert!(matches!(answered, Ok(Answered::AfterInput)), "`{method}` is refused");
        (0..6).flat_map(|_| named(&self.frame(0.1, true, vec![]))).map(|(name, _)| name).collect()
    }

    /// Runs the script `source` to its end, as File › Scripts does while the warning about scripts is off.
    #[track_caller]
    fn runs_script(&mut self, source: &str) {
        self.app.session.prefs.show_external_script_warning = false;
        crate::menus::run_ui_command(&mut self.app, "ui.runScript", &json!({"source": source, "name": "s.js"})).unwrap().unwrap();
        assert!(self.app.session.script_running(), "{}", self.app.ui.status);
        while self.app.session.script_running() {
            crate::script_runs::poll(&mut self.app);
        }
    }

    /// The library docked at the right edge of the window, in front and in view.
    fn with_docked_library() -> Self {
        let mut rig = Self::with_lakes(1);
        rig.app.run("window.panel.dock", json!({"panel": ARTCRAFT_LIBRARY_ID, "side": "End"})).unwrap();
        rig.settle();
        assert!(rig.library_showing());
        rig
    }
}

#[test]
fn a_picture_is_placed_as_one_embedded_image_that_names_nothing_of_the_account() {
    let mut rig = Rig::library(2);
    assert!(rig.says("@mira's pictures"));
    let before = rig.undo_steps();
    rig.place();
    rig.see("Picture placed.");
    assert_eq!(rig.undo_steps(), before + 1);
    let node = rig.placed();
    assert_eq!(node.name.as_deref(), Some("Picture"));
    let NodeKind::Image(image) = &node.kind else { panic!("an image: {:?}", node.kind) };
    assert_eq!((image.width, image.height, image.link.is_none()), (100, 60, true));
    // At its own size, although the artboard has room for more.
    let bounds = node.geometric_bounds().unwrap();
    assert_eq!((bounds.width(), bounds.height()), (100.0, 60.0));

    let (id, params) = rig.app.session.journal.last().cloned().unwrap();
    let kept = String::from_utf8_lossy(&vectorcraft_format::save(&rig.app.session.active().unwrap().doc, true)).into_owned();
    let journal = params.to_string();
    for private in ["Lake", "needle", "mira", "user_1", "127.0.0.1", "getartcraft"] {
        assert!(!kept.contains(private) && !journal.contains(private) && !rig.app.ui.status.contains(private), "{private}");
    }
    // The recorded step places the same without the account, run in the engine as an action plays it.
    let mut again = Engine::new();
    again.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    again.execute(&id, &params).unwrap();
    let st = again.active().unwrap();
    assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds(), Some(bounds));
}

#[test]
fn a_picture_larger_than_the_first_artboard_is_made_to_fit_it() {
    let mut rig = Rig::with_lakes(1);
    rig.service.always(WHOLE, Some((200, png(800, 200))));
    rig.open_library();
    rig.see("Lake 1");
    rig.place();
    rig.see("Picture placed.");
    let bounds = rig.placed().geometric_bounds().unwrap();
    assert_eq!((bounds.x0, bounds.y0, bounds.x1, bounds.y1), (0.0, 100.0, 400.0, 200.0));
}

#[test]
fn a_picture_waits_for_the_edit_in_progress() {
    let mut rig = Rig::library(1);
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    rig.app.session.begin_interaction("Move").unwrap();
    let job = rig.app.artcraft_account.last_job;
    file.send(Some((200, png(100, 60)))).unwrap();
    rig.until(|rig| rig.app.artcraft_account.library.placing_waits());
    assert_eq!(rig.app.artcraft_account.last_job, job, "it is not even decoded");
    rig.app.session.cancel_interaction().unwrap();
    rig.see("Picture placed.");
}

#[test]
fn a_picture_is_not_placed_in_another_document() {
    let mut rig = Rig::library(1);
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    rig.app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let steps = rig.app.session.journal.len();
    file.send(Some((200, png(100, 60)))).unwrap();
    rig.see("The document changed before the picture arrived.");
    assert_eq!(rig.app.session.journal.len(), steps, "no command ran in either document");
}

#[test]
fn a_canceled_picture_is_not_placed() {
    let mut rig = Rig::library(1);
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    let before = rig.undo_steps();
    rig.click("Cancel");
    assert!(!rig.says("Downloading..."));
    // The connection may be gone already.
    let _ = file.send(Some((200, png(100, 60))));
    rig.settle();
    assert_eq!(rig.undo_steps(), before);
    // The one that is placed now is the only one.
    rig.click("Place");
    rig.see("Picture placed.");
    assert_eq!(rig.undo_steps(), before + 1);
}

#[test]
fn the_panel_says_why_a_picture_was_not_placed() {
    // A picture that another try cannot help keeps Place off.
    for (reply, says, again) in [
        (status(500, json!({})), "The picture could not be downloaded.", true),
        (Some((200, b"no picture".to_vec())), "This picture could not be read.", false),
        (status(404, json!({})), "This picture is no longer available.", false),
    ] {
        let mut rig = Rig::library(1);
        let before = rig.undo_steps();
        rig.service.always(WHOLE, reply);
        rig.place();
        rig.see(says);
        assert_eq!(rig.undo_steps(), before);
        rig.service.always(WHOLE, Some((200, png(100, 60))));
        assert_eq!(rig.says("Try Again"), again, "{says}");
        if again {
            rig.click("Try Again");
            rig.until(|rig| rig.undo_steps() == before + 1);
        }
    }
}

#[test]
fn a_picture_that_fails_after_the_panel_closed_is_reported_in_the_status_bar() {
    let mut rig = Rig::library(1);
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    rig.app.run("window.panel.close", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    rig.settle();
    file.send(status(404, json!({}))).unwrap();
    rig.until(|rig| rig.app.ui.status.contains("was not placed"));
    assert!(!rig.app.ui.status.contains("Lake"));
}

#[test]
fn a_closed_panel_forgets_its_pictures_while_one_is_being_placed() {
    let mut rig = Rig::library(1);
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    let before = rig.undo_steps();
    rig.app.run("window.panel.close", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    rig.settle();
    rig.service.always(ALL, numbered(&[entry(&rig.service, "Lake 2")], 0, 1));
    rig.open_library();
    assert!(!rig.says("Lake 1"));
    rig.see("Lake 2");
    file.send(Some((200, png(100, 60)))).unwrap();
    rig.until(|rig| rig.undo_steps() == before + 1);
}

#[test]
fn an_answer_that_comes_after_the_panel_closed_asks_for_nothing_more() {
    let mut rig = Rig::library(1);
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    let folder = rig.service.hold_at(FOXES);
    rig.list("Foxes");
    rig.app.run("window.panel.close", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    folder.send(status(404, json!({"success": false}))).unwrap();
    // The answer waits for the next frame, which is the first one after the panel closed.
    let runtime = &mut rig.app.artcraft_account;
    let answer = loop {
        let update = runtime.updates.1.recv_timeout(GIVE_UP).expect("the folder's answer");
        if update.job == runtime.last_job && matches!(update.news, News::Library(_)) {
            break update;
        }
    };
    runtime.updates.0.send(answer).unwrap();
    let last = runtime.last_job;
    rig.settle();
    assert_eq!(rig.app.artcraft_account.last_job, last);
}

#[test]
fn a_picture_that_fails_behind_another_tab_is_reported_in_the_status_bar() {
    let mut rig = Rig::library(1);
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    rig.app.run("window.panel.move", json!({"panel": "layers", "anchor": ARTCRAFT_LIBRARY_ID, "zone": "tab"})).unwrap();
    rig.settle();
    assert!(rig.library_open() && !crate::panel_docking::showing(&rig.app.ui, ARTCRAFT_LIBRARY_ID));
    file.send(status(404, json!({}))).unwrap();
    rig.until(|rig| rig.app.ui.status.contains("was not placed"));
}

#[test]
fn load_more_adds_the_next_page() {
    let mut rig = Rig::with_lakes(1);
    let (first, second) = (entry(&rig.service, "Lake 1"), entry(&rig.service, "Lake 2"));
    rig.service.always(ALL, numbered(&[first], 0, 2));
    rig.service.always(MORE, broken());
    rig.open_library();
    rig.see("Load More");
    rig.click("Load More");
    rig.see("More pictures could not be loaded.");
    assert!(rig.says("Lake 1"));
    rig.service.always(MORE, numbered(&[second], 1, 2));
    rig.click("Try Again");
    rig.see("Lake 2");
    assert!(rig.says("Lake 1") && !rig.says("Load More"));
}

#[test]
fn load_more_cancels_placement_when_the_account_changes() {
    let mut rig = Rig::with_lakes(1);
    rig.service.always(ALL, numbered(&[entry(&rig.service, "Lake 1")], 0, 2));
    rig.open_library();
    rig.see("Load More");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.jobs_end();
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    let before = rig.undo_steps();
    rig.app.session.begin_interaction("Move").unwrap();
    file.send(Some((200, png(100, 60)))).unwrap();
    rig.until(|rig| rig.app.artcraft_account.library.placing_waits());

    // Check the same session without updating the panel's list.
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_2", "username": "noor"}})));
    let page = numbered(&[entry(&rig.service, "Field")], 0, 1);
    rig.service.always(NOORS, page.clone());
    let library = rig.app.artcraft_account.library.library().unwrap();
    let checked = library.first_page(&craft::artcraft_account::LibraryView::AllPictures, &CancelToken::new()).unwrap();
    assert_eq!(checked.account.id, "user_2");

    let next = rig.service.hold_at(NOORS);
    rig.click("Load More");
    rig.see("Loading your pictures...");
    assert_eq!(rig.service.count(MORE), 0);
    assert!(!rig.says("Downloading..."));
    assert!(!rig.app.artcraft_account.library.placing_waits());
    assert!(rig.app.ui.status.contains("was not placed"), "{}", rig.app.ui.status);
    rig.app.session.cancel_interaction().unwrap();
    next.send(page).unwrap();
    rig.see("Field");
    assert_eq!(rig.undo_steps(), before);
}

#[test]
fn a_failed_list_says_what_is_wrong_and_can_be_tried_again() {
    for (reply, says) in
        [(broken(), "Your pictures could not be loaded."), (status(429, json!({"success": false})), "ArtCraft is busy."), (None, "You are offline.")]
    {
        let mut rig = Rig::with_lakes(1);
        rig.service.always(ALL, reply);
        rig.open_library();
        rig.see(says);
        assert!(rig.says("@mira's pictures"), "she stays signed in");
        let lake = entry(&rig.service, "Lake 1");
        rig.service.always(ALL, numbered(&[lake], 0, 1));
        rig.click("Try Again");
        rig.see("Lake 1");
        assert!(!rig.says(says));
    }
}

#[test]
fn an_answer_of_the_service_ends_being_offline() {
    let mut rig = Rig::with_lakes(1);
    rig.service.always(ALL, None);
    rig.open_library();
    rig.see("You are offline.");
    rig.service.always(ALL, status(429, json!({"success": false})));
    rig.click("Try Again");
    rig.see("ArtCraft is busy.");
    assert!(!rig.says("You are offline."));
}

#[test]
fn a_folder_lists_its_own_pictures() {
    let mut rig = Rig::with_lakes(1);
    rig.service.always(FOXES, marked(&[entry(&rig.service, "Fox")]));
    rig.service.always(LOOSE, marked(&[entry(&rig.service, "Stray")]));
    rig.open_library();
    rig.see("Lake 1");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.list("Foxes");
    rig.see("Fox");
    rig.until(|rig| rig.service.count(FOXES) == 1 && rig.app.artcraft_account.library.is_listed());
    assert!(!rig.says("Lake 1"));
    rig.list("Not in a Folder");
    rig.see("Stray");
}

#[test]
fn a_deleted_folder_leads_back_to_all_pictures() {
    let mut rig = Rig::library(1);
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.service.always(FOXES, status(404, json!({"success": false})));
    rig.service.always(FOLDERS, folders(&[]));
    rig.list("Foxes");
    rig.see("This folder is no longer available.");
    rig.see("Lake 1");
    rig.until(|rig| rig.service.count(FOLDERS) == 2 && rig.app.artcraft_account.library.folders_are_named());
    rig.open_show_menu();
    assert!(!rig.says("Foxes"));
}

#[test]
fn a_deleted_folder_leaves_the_menu_without_waiting_for_an_older_reading() {
    let mut rig = Rig::library(1);
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.service.always(FOXES, marked(&[entry(&rig.service, "Fox")]));
    rig.list("Foxes");
    rig.see("Fox");
    rig.jobs_end();
    rig.service.always(FOXES, status(404, json!({"success": false})));
    rig.service.shut(Some(FOXES));
    // The reading of the folders that Refresh starts gets no answer.
    let _older = rig.service.hold_at(FOLDERS);
    rig.click("Refresh");
    rig.until(|rig| !rig.app.artcraft_account.library.folders_are_named());
    rig.service.wait_for_held();
    rig.service.always(FOLDERS, folders(&[]));
    rig.service.shut(None);
    rig.see("This folder is no longer available.");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.open_show_menu();
    assert!(!rig.says("Foxes"));
}

#[test]
fn folder_names_that_did_not_load_can_be_tried_again() {
    let mut rig = Rig::with_lakes(1);
    rig.service.always(FOLDERS, broken());
    rig.open_library();
    rig.see("Lake 1");
    rig.until(|rig| rig.app.artcraft_account.library.folders_failed());
    rig.open_show_menu();
    assert!(rig.says("Folders could not be loaded."));
    rig.service.always(FOLDERS, folders(&["Foxes"]));
    rig.click("Try Again");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.open_show_menu();
    assert!(rig.says("Foxes"));
}

#[test]
fn small_pictures_are_loaded_six_at_a_time() {
    let jobs = |lakes| {
        let mut rig = Rig::with_lakes(lakes);
        rig.service.always(SMALL, Some((200, png(256, 154))));
        rig.service.shut(Some(SMALL));
        rig.open_library();
        rig.see("Lake 1");
        rig.until(|rig| rig.app.artcraft_account.library.folders_are_named() && rig.app.artcraft_account.read.is_none());
        rig.settle();
        (rig.app.artcraft_account.last_job, rig)
    };
    let ((one, _), (many, mut rig)) = (jobs(1), jobs(9));
    assert_eq!(many - one, 5);
    // As these come, the others go.
    let small = |rig: &Rig| rig.service.asked.lock().unwrap().iter().filter(|(path, _)| path.starts_with(SMALL)).count();
    rig.service.shut(None);
    rig.until(|rig| small(rig) == 9);
    rig.settle();

    // They were uploaded to a graphics context that is replaced, so they are loaded again.
    rig.app.adopt_context(&crate::testing::window_context());
    rig.until(|rig| small(rig) > 9);
}

#[test]
fn another_account_replaces_everything_that_was_on_its_way() {
    let mut rig = Rig::library(1);
    let old = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    let before = rig.undo_steps();
    rig.kept.sign_in_as("user_2", "noor");
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_2", "username": "noor"}})));
    rig.service.always(NOORS, numbered(&[entry(&rig.service, "Field")], 0, 1));
    rig.frame(100.0, false, vec![]);
    rig.frame(100.0, true, vec![]);
    rig.see("@noor's pictures");
    rig.see("Field");
    assert!(!rig.says("Lake 1") && !rig.says("Downloading..."));
    let _ = old.send(Some((200, png(100, 60))));
    rig.settle();
    assert_eq!(rig.undo_steps(), before);
}

#[test]
fn refresh_forgets_the_previous_accounts_folders_and_download() {
    let mut rig = Rig::library(1);
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    let old = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    let before = rig.undo_steps();
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_2", "username": "noor"}})));
    rig.service.always(NOORS, numbered(&[entry(&rig.service, "Field")], 0, 1));
    rig.service.always(FOLDERS, folders(&["Meadow"]));
    rig.click("Refresh");
    rig.see("@noor's pictures");
    rig.see("Field");
    assert!(!rig.says("Lake 1") && !rig.says("Downloading..."));
    assert!(rig.app.artcraft_account.shows("user_2"), "the sign-in of the account before is not used");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.open_show_menu();
    assert!(rig.says("Meadow") && !rig.says("Foxes"));
    let _ = old.send(Some((200, png(100, 60))));
    rig.settle();
    assert_eq!(rig.undo_steps(), before);
}

#[test]
fn an_ended_session_shows_no_pictures() {
    let mut rig = Rig::library(1);
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": false})));
    rig.click("Refresh");
    rig.see("Sign in to see the pictures in your ArtCraft account.");
    assert!(!rig.says("Lake 1") && !rig.says("Foxes"));
}

#[test]
fn a_session_that_the_list_refuses_is_not_used_again() {
    for path in [ALL, FOLDERS] {
        let mut rig = Rig::with_lakes(1);
        rig.service.always(path, status(401, json!({"success": false})));
        // The balance still answers for it.
        rig.open_library();
        rig.see("Sign in to see the pictures in your ArtCraft account.");
        rig.jobs_end();
        let asked = rig.service.count(path);
        rig.frame(100.0, false, vec![]);
        rig.frame(100.0, true, vec![]);
        rig.jobs_end();
        assert_eq!(rig.service.count(path), asked, "{path}");
        assert!(rig.says("Sign in to see the pictures in your ArtCraft account."), "{path}");
    }
}

#[test]
fn a_sign_in_that_another_app_renewed_is_used_after_the_old_session_ended() {
    let mut rig = Rig::library(1);
    *rig.kept.saved.lock().unwrap() = Some(saved("user_1", "mira", "renewed"));
    rig.service.always(CREDITS, ok(json!({"success": true, "free_credits": 0, "monthly_credits": 7, "banked_credits": 0, "sum_total_credits": 7})));
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_1", "username": "mira"}})));
    rig.service.always(ALL, numbered(&[entry(&rig.service, "Lake 2")], 0, 1));
    // For the old session.
    rig.service.then(LOOSE, status(401, json!({"success": false})));
    rig.list("Not in a Folder");
    rig.see("Lake 2");
    assert!(rig.says("@mira's pictures"));
    assert_eq!(rig.asked_with(ALL).last().unwrap(), "renewed");
}

#[test]
fn refresh_keeps_the_folder_shown_when_the_same_account_renews_its_session() {
    let mut rig = Rig::library(1);
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named() && rig.app.artcraft_account.read.is_none());
    rig.service.always(FOXES, marked(&[entry(&rig.service, "Red Tail")]));
    rig.list("Foxes");
    rig.see("Red Tail");
    *rig.kept.saved.lock().unwrap() = Some(saved("user_1", "mira", "renewed"));
    rig.service.always(CREDITS, ok(json!({"success": true, "free_credits": 0, "monthly_credits": 7, "banked_credits": 0, "sum_total_credits": 7})));
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_1", "username": "mira"}})));
    rig.service.always(FOXES, marked(&[entry(&rig.service, "Vixen")]));
    rig.click("Refresh");
    rig.see("Vixen");
    assert_eq!(rig.asked_with(FOXES).last().unwrap(), "renewed");
    assert_eq!(rig.service.count(ALL), 1);
}

#[test]
fn refresh_shows_the_account_that_another_app_just_signed_in() {
    let mut rig = Rig::library(1);
    rig.jobs_end();
    *rig.kept.saved.lock().unwrap() = Some(saved("user_2", "noor", NOOR_SESSION));
    rig.service.always(CREDITS, ok(json!({"success": true, "free_credits": 0, "monthly_credits": 7, "banked_credits": 0, "sum_total_credits": 7})));
    rig.service.always(NOORS, numbered(&[entry(&rig.service, "Field")], 0, 1));
    rig.click("Refresh");
    rig.see("Field");
    assert!(rig.says("@noor's pictures") && !rig.says("Lake 1"));
    assert_eq!(rig.asked_with(NOORS), [NOOR_SESSION]);
    // The session from before still works, and nothing more was asked with it.
    assert_eq!(rig.asked_with(ALL), [SESSION]);
}

#[test]
fn refresh_after_another_app_signed_out_shows_no_pictures() {
    let mut rig = Rig::library(1);
    rig.jobs_end();
    *rig.kept.saved.lock().unwrap() = None;
    rig.click("Refresh");
    rig.see("Sign in to see the pictures in your ArtCraft account.");
    assert!(!rig.says("Lake 1"));
    assert_eq!(rig.service.count(ALL), 1);
}

#[test]
fn refresh_goes_on_with_the_open_session_when_the_sign_in_cannot_be_read() {
    let mut rig = Rig::library(1);
    rig.jobs_end();
    rig.kept.unlisted.store(true, Ordering::SeqCst);
    rig.service.always(ALL, numbered(&[entry(&rig.service, "Lake 2")], 0, 1));
    rig.click("Refresh");
    rig.see("Lake 2");
    assert!(rig.says("@mira's pictures") && !rig.says("Lake 1"));
}

#[test]
fn a_password_storage_that_was_locked_for_a_moment_loses_nothing() {
    let mut rig = Rig::library(1);
    rig.jobs_end();
    rig.kept.locked.store(true, Ordering::SeqCst);
    rig.click("Refresh");
    rig.until(|rig| matches!(rig.app.artcraft_account.account, Some(Account::Locked(_))));
    assert!(!rig.says("Lake 1"));
    assert!(rig.kept.holds_session());
    rig.kept.locked.store(false, Ordering::SeqCst);
    rig.click("Try Again");
    rig.see("Lake 1");
    assert!(rig.says("@mira's pictures"));
}

#[test]
fn refresh_reads_the_folders_anew_while_their_first_reading_runs() {
    let mut rig = Rig::with_lakes(1);
    let first = rig.service.hold_at(FOLDERS);
    rig.open_library();
    rig.see("Lake 1");
    rig.service.wait_for_held();
    rig.service.always(FOLDERS, folders(&["Wolves"]));
    rig.click("Refresh");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.open_show_menu();
    assert!(rig.says("Wolves"));
    drop(first);
}

#[test]
fn failed_folders_are_not_tried_again_while_refresh_reads_the_sign_in() {
    let mut rig = Rig::with_lakes(1);
    rig.service.always(FOLDERS, broken());
    rig.open_library();
    rig.see("Lake 1");
    rig.until(|rig| rig.app.artcraft_account.library.folders_failed() && rig.app.artcraft_account.read.is_none());
    let sign_in = rig.kept.hold();
    rig.click("Refresh");
    rig.open_show_menu();
    assert!(!rig.says("Folders could not be loaded."));
    assert_eq!(rig.service.count(FOLDERS), 1);
    rig.service.always(FOLDERS, folders(&["Foxes"]));
    drop(sign_in);
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
}

#[test]
fn a_page_of_another_account_does_not_stop_the_reading_of_a_newer_sign_in() {
    let mut rig = Rig::library(1);
    rig.jobs_end();
    rig.service.always(CREDITS, ok(json!({"success": true, "free_credits": 0, "monthly_credits": 7, "banked_credits": 0, "sum_total_credits": 7})));
    *rig.kept.saved.lock().unwrap() = Some(saved("user_1", "mira", "renewed"));
    let sign_in = rig.kept.hold();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    start_reading(&mut rig.app, &ctx, false);
    // The service names another account for the old session.
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_2", "username": "noor"}})));
    rig.service.always(LOOSE, marked(&[]));
    rig.service.always(NOORS, numbered(&[entry(&rig.service, "Field")], 0, 1));
    rig.list("Not in a Folder");
    rig.see("Field");
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_1", "username": "mira"}})));
    rig.service.always(ALL, numbered(&[entry(&rig.service, "Lake 2")], 0, 1));
    drop(sign_in);
    rig.see("Lake 2");
    assert!(rig.says("@mira's pictures"));
    assert_eq!(rig.asked_with(ALL).last().unwrap(), "renewed");
}

#[test]
fn a_page_of_another_account_ends_the_reading_that_gave_its_session() {
    let mut rig = Rig::library(1);
    rig.jobs_end();
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_2", "username": "noor"}})));
    rig.service.always(NOORS, numbered(&[entry(&rig.service, "Field")], 0, 1));
    let credits = rig.service.hold_at(CREDITS);
    rig.click("Refresh");
    rig.see("Field");
    assert!(rig.app.artcraft_account.read.is_none(), "it would show the account that is saved for this session");
    drop(credits);
}

#[test]
fn a_list_picked_while_refresh_reads_the_sign_in_waits_for_it() {
    let mut rig = Rig::library(1);
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named() && rig.app.artcraft_account.read.is_none());
    rig.service.always(FOXES, marked(&[entry(&rig.service, "Vixen")]));
    let sign_in = rig.kept.hold();
    rig.click("Refresh");
    assert!(rig.says("Lake 1"), "the pictures stay until the new ones came");
    rig.list("Foxes");
    assert!(!rig.says("Lake 1"));
    assert_eq!((rig.service.count(FOXES), rig.service.count(FOLDERS)), (0, 1));
    drop(sign_in);
    rig.see("Vixen");
    rig.until(|rig| rig.service.count(FOLDERS) == 2 && rig.app.artcraft_account.library.folders_are_named());
    assert_eq!((rig.service.count(FOXES), rig.service.count(ALL)), (1, 1));
}

#[test]
fn a_panel_that_closes_while_refresh_reads_the_sign_in_forgets_its_pictures() {
    let mut rig = Rig::library(1);
    rig.jobs_end();
    let sign_in = rig.kept.hold();
    rig.click("Refresh");
    rig.app.run("window.panel.close", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    rig.settle();
    rig.service.always(ALL, numbered(&[entry(&rig.service, "Lake 2")], 0, 1));
    rig.open_library();
    assert!(!rig.says("Lake 1"));
    assert_eq!(rig.service.count(ALL), 1);
    drop(sign_in);
    rig.see("Lake 2");
}

#[test]
fn a_panel_that_closes_while_refresh_reads_an_empty_list_opens_with_all_pictures() {
    let mut rig = Rig::with_lakes(1);
    rig.service.always(LOOSE, marked(&[]));
    rig.service.always(FOLDERS, status(500, json!({"success": false})));
    rig.open_library();
    rig.see("Lake 1");
    rig.until(|rig| rig.app.artcraft_account.library.folders_failed());
    rig.list("Not in a Folder");
    rig.until(|rig| rig.app.artcraft_account.library.is_listed());
    let sign_in = rig.kept.hold();
    rig.click("Refresh");
    rig.app.run("window.panel.close", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    rig.settle();
    rig.open_library();
    drop(sign_in);
    rig.see("Lake 1");
    assert_eq!(rig.service.count(LOOSE), 1);
}

#[test]
fn a_renewed_sign_in_of_the_same_account_does_not_stop_a_picture_that_is_being_placed() {
    let mut rig = Rig::library(1);
    let file = rig.service.hold_at(WHOLE);
    rig.place();
    rig.see("Downloading...");
    let before = rig.undo_steps();
    *rig.kept.saved.lock().unwrap() = Some(saved("user_1", "mira", "renewed"));
    rig.service.always(CREDITS, ok(json!({"success": true, "free_credits": 0, "monthly_credits": 7, "banked_credits": 0, "sum_total_credits": 7})));
    rig.service.always(CHECK, ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_1", "username": "mira"}})));
    rig.frame(100.0, false, vec![]);
    rig.frame(100.0, true, vec![]);
    rig.until(|rig| rig.service.asked.lock().unwrap().iter().any(|(path, session)| path == ALL && session == "renewed"));
    file.send(Some((200, png(100, 60)))).unwrap();
    // The list that is read again replaces the panel's line about the placed picture.
    rig.until(|rig| rig.undo_steps() == before + 1);
    assert_eq!(rig.placed().name.as_deref(), Some("Picture"));
}

#[test]
fn a_small_picture_with_a_very_long_side_is_made_smaller() {
    let strip = egui::ColorImage::filled([256, 16384], egui::Color32::RED);
    let small = no_side_over(2048, strip);
    assert_eq!((small.size, small.pixels.len()), ([32, 2048], 32 * 2048));
    let usual = egui::ColorImage::filled([256, 171], egui::Color32::RED);
    assert_eq!(no_side_over(2048, usual.clone()), usual);
}
#[test]
fn nothing_is_asked_before_the_person_opens_the_panel_signed_in() {
    let mut rig = Rig::with_lakes(1);
    rig.settle();
    assert_eq!(rig.service.total(), 0, "the panel is closed");

    let mut rig = Rig::new();
    rig.open_library();
    rig.see("Sign in to see the pictures in your ArtCraft account.");
    rig.jobs_end();
    assert_eq!(rig.service.total(), 0, "nobody is signed in");
    assert!(rig.opened.lock().unwrap().is_empty());
}

#[test]
fn sign_in_in_the_panel_starts_it_on_the_page() {
    let mut rig = Rig::new();
    rig.open_library();
    rig.see("Sign in to see the pictures in your ArtCraft account.");
    let _approval = rig.service.hold();
    let sign_in = rig.words().into_iter().rfind(|word| word.starts_with("Sign In")).expect("a button that signs in");
    rig.click(&sign_in);
    rig.see("Waiting for your approval...");
    assert_eq!(prefs_dialog::page(&rig.app), Some(PAGE));
    assert_eq!(*rig.opened.lock().unwrap(), [LINK]);
}

#[test]
fn turned_off_the_panel_asks_nothing_and_shows_no_pictures() {
    let mut rig = Rig::library(1);
    rig.library_loads();
    let asked = rig.service.total();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    turn(&mut rig.app, &ctx, false);
    assert!(rig.says("This app does not use ArtCraft now."));
    rig.frame(100.0, false, vec![]);
    rig.frame(100.0, true, vec![]);
    assert!(!rig.says("Lake 1"));
    assert_eq!(rig.service.total(), asked);
    rig.click("Open Preferences");
    assert_eq!(prefs_dialog::page(&rig.app), Some(PAGE));
}

#[test]
fn automation_neither_opens_the_panel_nor_uses_it() {
    let mut rig = Rig::with_lakes(1);
    let refused = ONLY_THE_PERSON;
    let panel = json!({"panel": ARTCRAFT_LIBRARY_ID});
    for id in ["window.panel", "window.panel.activate", "window.panel.float", "window.panel.dock"] {
        let answered = rig.agent_runs(id, panel.clone());
        assert!(answered.contains(refused), "{id}: {answered}");
        assert!(!rig.library_open(), "{id}");
    }
    let place = json!({"panel": ARTCRAFT_LIBRARY_ID, "rect": [100, 100, 300, 420]});
    for action in [json!({"Float": place}), json!({"Open": {"panel": ARTCRAFT_LIBRARY_ID, "anchor": null}}), json!({"Reveal": panel})] {
        let answered = rig.agent_runs("window.panel.layout", json!({"action": action}));
        assert!(answered.contains(refused), "{action}: {answered}");
        assert!(!rig.library_open(), "{action}");
    }
    assert_eq!(rig.service.total(), 0);

    rig.open_library();
    rig.see("Lake 1");
    rig.library_loads();
    let (asked, steps) = (rig.service.total(), rig.undo_steps());
    rig.click("Lake 1");
    for control in ["Refresh", "Place", "Open Library on Website"] {
        rig.agent_click(control);
        assert!(rig.library_rests(), "{control}: a request is on its way");
    }
    assert_eq!((rig.service.total(), rig.undo_steps()), (asked, steps));
    assert!(rig.sites.is_empty());
}

#[test]
fn automation_does_not_change_which_picture_is_selected() {
    let mut rig = Rig::library(2);
    let selected = |rig: &Rig| rig.app.artcraft_account.library.selected_title().map(str::to_owned);
    rig.agent_clicks_at("Lake 2");
    assert_eq!(selected(&rig), None);
    rig.click("Lake 1");
    assert_eq!(selected(&rig).as_deref(), Some("Lake 1"));
    rig.agent_clicks_at("Lake 2");
    assert_eq!(selected(&rig).as_deref(), Some("Lake 1"));
    // The person goes on where they were.
    rig.click("Lake 2");
    assert_eq!(selected(&rig).as_deref(), Some("Lake 2"));
}

#[test]
fn automation_finds_a_control_elsewhere_that_has_the_account_in_its_name() {
    let mut rig = Rig::with_docked_library();
    rig.until(|rig| rig.app.artcraft_account.library.is_listed());
    rig.app.run("file.new", json!({"width": 40, "height": 30, "name": "The @miramar map"})).unwrap();
    let tab = rig.settle().nodes.into_iter().filter_map(|(_, node)| node.label().map(str::to_owned)).find(|name| name.contains("@miramar"));
    let answered = rig.agent_asks_now("ui.find", json!({"name": tab.expect("the document's tab"), "index": 0}));
    assert_eq!(answered["ok"], true, "{answered}");
}

#[test]
fn automation_does_not_find_a_tooltip_of_the_panel_with_the_title_of_a_picture() {
    let mut rig = Rig::library(1);
    let role = |node: &egui::accesskit::Node, role: Role| node.role() == role;
    let finds = |rig: &mut Rig, tip: &str| rig.agent_asks_now("ui.find", json!({"name": tip, "role": "Tooltip"}))["ok"] == true;
    let hover = |rig: &mut Rig, at: Pos2| {
        rig.frame(2.0, true, vec![Event::PointerMoved(at)]);
        rig.frame(2.0, true, vec![]);
        let tips = rig.settle().nodes.into_iter().filter(|(_, node)| role(node, Role::Tooltip));
        tips.filter_map(|(_, node)| node.label().map(str::to_owned)).next()
    };
    let buttons = rig.settle().nodes.into_iter().filter(|(_, node)| role(node, Role::Button));
    let places: Vec<Pos2> =
        buttons.filter_map(|(_, node)| node.bounds()).map(|at| Pos2::new((at.x0 + at.x1) as f32 * 0.5, (at.y0 + at.y1) as f32 * 0.5)).collect();
    let panel = rig.app.artcraft_account.library.stands_at().expect("the panel");
    let (at, tip) = places
        .into_iter()
        .filter(|at| !panel.contains(*at))
        .find_map(|at| hover(&mut rig, at).filter(|tip| finds(&mut rig, tip)).map(|tip| (at, tip)))
        .expect("a tooltip outside the panel");

    let mut picture = entry(&rig.service, "Lake 1");
    picture["maybe_title"] = json!(tip);
    rig.service.always(ALL, numbered(&[picture], 0, 1));
    let asked = rig.service.count(ALL);
    rig.click("Refresh");
    rig.until(|rig| rig.service.count(ALL) > asked && rig.app.artcraft_account.library.is_listed());
    assert_eq!(hover(&mut rig, at).as_deref(), Some(&*tip));
    assert!(finds(&mut rig, &tip), "{tip}: the tooltip of a control elsewhere");

    // As when the pointer is over the panel and the tooltip reaches past its edge.
    let layer = rig.app.ui_ctx.as_ref().and_then(|ctx| ctx.layer_id_at(at)).expect("the layer of the control");
    rig.app.artcraft_account.library.stand_at(layer, Rect::from_center_size(at, egui::Vec2::splat(1.0)));
    assert!(!finds(&mut rig, &tip), "{tip}");
}

#[test]
fn automation_does_not_find_the_pictures_in_the_panel() {
    let mut rig = Rig::library(1);
    for index in [0, 99] {
        let answered = rig.agent_asks("ui.find", json!({"name": "Lake 1", "index": index}));
        assert_ne!(answered["ok"], true, "{answered}");
        let missing = rig.agent_asks("ui.find", json!({"name": "Lake 7", "index": index}));
        assert_eq!(answered.to_string(), missing.to_string().replace("Lake 7", "Lake 1"), "it does not tell that the picture is there");
    }
    assert_ne!(rig.agent_asks("ui.find", json!({"name": "Refresh"}))["ok"], true);

    // The rows of the open Show menu are not found either.
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.open_show_menu();
    rig.settle();
    for row in ["Foxes", "Not in a Folder"] {
        assert!(rig.says(row));
        let answered = rig.agent_asks_now("ui.find", json!({"name": row}));
        let missing = rig.agent_asks_now("ui.find", json!({"name": "Wolves"}));
        assert_eq!(answered["ok"], false, "{answered}");
        assert_eq!(answered.to_string(), missing.to_string().replace("Wolves", row));
    }
}

#[test]
fn automation_finds_an_option_outside_the_panel_with_the_name_of_a_folder_while_the_show_menu_is_open() {
    let mut rig = Rig::with_lakes(1);
    let drawn = rig.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    rig.app.run("paint.setFill", json!({"ids": [drawn["id"]], "color": {"c": 10, "m": 60, "y": 20, "k": 5}, "keepModel": true})).unwrap();
    rig.app.run("window.panel.dock", json!({"panel": "swatches", "side": "Start"})).unwrap();
    // The chip of the recent color.
    let chips = |tree: &TreeUpdate| -> Vec<String> {
        let options = tree.nodes.iter().filter(|(_, node)| node.role() == egui::accesskit::Role::ListBoxOption);
        options.filter_map(|(_, node)| node.label()).filter(|name| name.starts_with("C 10%")).map(str::to_owned).collect()
    };
    let found = chips(&rig.settle());
    let chip = found.first().expect("the chip").as_str();
    rig.service.always(FOLDERS, folders(&[chip]));
    rig.app.run("window.panel.dock", json!({"panel": ARTCRAFT_LIBRARY_ID, "side": "End"})).unwrap();
    rig.see("Lake 1");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    let outside = chips(&rig.settle()).len();
    rig.open_show_menu();
    assert_eq!(chips(&rig.settle()).len(), outside + 1, "the folder has a row");
    let mut find = |index: usize| rig.agent_asks_now("ui.find", json!({"name": chip, "role": "ListBoxOption", "index": index}));
    let (chip_found, row_found) = (find(outside - 1), find(outside));
    assert_eq!(chip_found["ok"], true, "{chip_found}");
    assert_eq!(row_found["ok"], false, "{row_found}");
}

#[test]
fn automation_does_not_find_the_pictures_right_after_it_hid_the_panel() {
    let mut rig = Rig::with_docked_library();
    rig.until(|rig| rig.app.artcraft_account.library.is_listed());
    rig.settle();
    rig.agent_asks_now("command", json!({"command": "view.presentation", "params": {}}));
    assert!(!rig.library_showing());
    // The window was not drawn again, so its controls are still the ones from before.
    let answered = rig.agent_asks_now("ui.find", json!({"name": "Lake 1"}));
    let missing = rig.agent_asks_now("ui.find", json!({"name": "Lake 7"}));
    assert_eq!(answered["ok"], false, "{answered}");
    assert_eq!(answered.to_string(), missing.to_string().replace("Lake 7", "Lake 1"));
}

#[test]
fn automation_is_answered_the_same_for_a_name_in_the_panel_as_for_one_that_is_not_there() {
    let mut rig = Rig::library(1);
    // Each name in the panel, and one of the same form that nothing has.
    for (there, missing) in
        [("Lake 1:", "Lake 7:"), ("lake 1", "lake 7"), ("Lake 1", "Lake 7"), ("@mira's pictures", "@nora's pictures"), ("Refresh", "Refind")]
    {
        for (method, params) in [
            ("ui.find", json!({"name": there})),
            ("ui.find", json!({"name": there, "index": 99})),
            ("ui.find", json!({"name": "Close", "within": there})),
            ("ui.move", json!({"label": there})),
            ("ui.click", json!({"label": there})),
            ("ui.click", json!({"control": {"name": there}})),
        ] {
            let other: Value = serde_json::from_str(&params.to_string().replace(there, missing)).unwrap();
            let answered = rig.agent_asks_now(method, params.clone());
            let expected = rig.agent_asks_now(method, other);
            assert_eq!(answered["ok"], false, "{method} {params}: {answered}");
            assert_eq!(answered.to_string(), expected.to_string().replace(missing, there), "{method} {params}");
        }
    }
}

#[test]
fn automation_does_not_reach_a_control_of_the_panel_by_its_id() {
    let mut rig = Rig::library(1);
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let tree = craft::ui::runtime::windows::WindowHost::of(&ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let id = tree.keys().into_iter().find(|key| tree.name_of(*key) == Some("Lake 1")).unwrap().raw().to_string();
    let answered = rig.agent_asks_now("ui.click", json!({"id": id}));
    let missing = rig.agent_asks_now("ui.click", json!({"id": "12"}));
    assert_eq!(answered["ok"], false, "{answered}");
    assert_eq!(answered.to_string(), missing.to_string().replace("id 12 ", &format!("id {id} ")));
}

#[test]
fn hidden_panels_that_automation_shows_again_do_not_bring_the_library() {
    for (hide, show) in [
        (("window.dock", json!({})), ("window.dock", json!({}))),
        (("window.panels", json!({})), ("window.panels", json!({}))),
        (("window.panels", json!({})), ("window.panels.peek", json!({"side": "right"}))),
        (("view.presentation", json!({})), ("view.presentation", json!({}))),
        (("view.screenMode", json!({"mode": 3})), ("view.screenMode", json!({"mode": 0}))),
        (("view.screenMode", json!({"mode": 2})), ("view.screenMode", json!({"mode": 0}))),
        (("window.dock", json!({})), ("view.screenMode", json!({"mode": 1}))),
    ] {
        for by_agent in [true, false] {
            let mut rig = Rig::with_docked_library();
            rig.app.run(hide.0, hide.1.clone()).unwrap();
            rig.settle();
            assert!(rig.library_open() && !rig.library_showing(), "{hide:?}");
            if by_agent {
                rig.agent_runs(show.0, show.1.clone());
            } else {
                rig.app.run(show.0, show.1.clone()).unwrap();
            }
            rig.settle();
            assert_eq!(rig.library_showing(), !by_agent, "{show:?}");
        }
    }
}

#[test]
fn hidden_panels_that_injected_input_shows_do_not_bring_the_library() {
    // Tab, and the pointer at rest at the window's right edge.
    for (method, params) in [("ui.key", json!({"key": "Tab"})), ("ui.move", json!({"x": 1398, "y": 500}))] {
        let mut rig = Rig::with_docked_library();
        rig.app.run("window.dock", json!({})).unwrap();
        rig.settle();
        assert!(rig.library_open() && !rig.library_showing());
        rig.agent_sends(method, params);
        rig.settle();
        assert!(!rig.library_open(), "{method} shows the panels, and the library closes");
    }

    // The person's own Tab shows it, also after a request of an agent.
    let mut rig = Rig::with_docked_library();
    rig.app.run("window.dock", json!({})).unwrap();
    rig.settle();
    rig.agent_asks("ui.find", json!({"name": "Refresh"}));
    for pressed in [true, false] {
        rig.frame(0.05, true, vec![Event::Key { key: Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }]);
    }
    rig.settle();
    assert!(rig.library_showing());
}

#[test]
fn the_persons_mouse_does_not_bring_the_library_with_panels_that_automation_shows() {
    let mut rig = Rig::with_docked_library();
    rig.app.run("window.dock", json!({})).unwrap();
    rig.settle();
    rig.agent_asks_now("command", json!({"command": "window.dock", "params": {}}));
    rig.frame(0.05, true, vec![Event::PointerMoved(Pos2::new(600.0, 400.0))]);
    rig.settle();
    assert!(!rig.library_open());
}

#[test]
fn a_command_of_automation_that_shows_no_panels_leaves_the_library_open() {
    let mut rig = Rig::with_docked_library();
    rig.app.run("window.dock", json!({})).unwrap();
    rig.settle();
    rig.agent_runs("window.panels", json!({}));
    assert!(rig.library_open() && !rig.library_showing());
    rig.app.run("window.dock", json!({})).unwrap();
    rig.settle();
    assert!(rig.library_showing());
}

#[test]
fn a_menu_item_that_injected_input_picks_does_not_open_the_library() {
    // Also in a window that keeps no ArtCraft sign-in.
    for (injected, with_host) in [(true, true), (false, true), (true, false), (false, false)] {
        let mut rig = Rig::with_lakes(1);
        if !with_host {
            rig.app.services.artcraft = None;
        }
        rig.settle();
        if injected {
            let ctx = rig.app.ui_ctx.clone().unwrap();
            let (request, _reply) = ControlRequest::new("ui.move", json!({"x": 600, "y": 400}));
            let answered = rig.app.with_control_origin(|app| crate::control::handle(app, &ctx, &request));
            assert!(matches!(answered, Ok(Answered::AfterInput)));
        }
        // The pass of the input fires the menu's command, which runs after it.
        let ctx = rig.app.ui_ctx.clone().unwrap();
        let place = Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 1000.0));
        let raw = RawInput { time: Some(ctx.input(|input| input.time) + 0.05), screen_rect: Some(place), focused: true, ..Default::default() };
        crate::testing::part_frame(&mut rig.app, &ctx, raw, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
            let command = CommandRef::with_params("window.panel", json!({"panel": ARTCRAFT_LIBRARY_ID}));
            assert!(fire(ui.ctx(), command, FireSource::Menu));
        });
        rig.settle();
        assert_eq!(rig.library_open(), !injected);
        // The next one is the person's. It opens a closed library and closes an open one.
        rig.open_library();
        assert_eq!(rig.library_open(), injected);
    }
}

#[test]
fn a_picture_with_the_name_of_another_control_does_not_change_the_answers_about_that_control() {
    let answers = |title: &str| {
        let mut rig = Rig::with_lakes(1);
        rig.service.always(ALL, numbered(&[entry(&rig.service, title)], 0, 1));
        rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
        rig.open_library();
        rig.until(|rig| rig.app.artcraft_account.library.is_listed());
        rig.settle();
        [
            ("ui.find", json!({"name": "Layers"})),
            ("ui.find", json!({"name": "Layers", "index": 0})),
            ("ui.find", json!({"name": "Layers", "index": 99})),
            ("ui.find", json!({"name": "Layers", "index": 0.0})),
            ("ui.find", json!({"name": "Layers", "index": 5000.0})),
            ("ui.find", json!({"name": "Layers", "index": -1})),
            ("ui.find", json!({"name": "Layers", "role": "ListBoxOption"})),
            ("ui.click", json!({"control": {"name": "Layers", "role": "ListBoxOption"}})),
        ]
        .map(|(method, params)| rig.agent_asks_now(method, params).to_string())
    };
    let (same, other) = (answers("Layers"), answers("Lake 1"));
    assert_eq!(same, other);
    assert!(same[1].contains(r#""ok":true"#), "the panel's tab is found: {}", same[1]);
}

#[test]
fn a_script_that_ends_presentation_mode_does_not_bring_the_library() {
    let mut rig = Rig::with_lakes(1);
    rig.open_library();
    rig.app.run("view.presentation", json!({})).unwrap();
    rig.settle();
    rig.runs_script("app.activeDocument.views[0].screenMode = ScreenMode.DESKTOP;");
    rig.settle();
    assert_ne!(rig.app.ui.screen_mode, 3);
    assert!(!rig.library_open());
}

#[test]
fn automation_does_not_uncover_a_library_that_is_behind_a_tab_or_minimized() {
    let mut rig = Rig::with_lakes(1);
    rig.open_library();
    rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    rig.app.run("window.panel.move", json!({"panel": "layers", "anchor": ARTCRAFT_LIBRARY_ID, "zone": "tab"})).unwrap();
    let showing = |rig: &Rig| crate::panel_docking::panel_body_shown(&rig.app, ARTCRAFT_LIBRARY_ID);
    assert!(rig.library_open() && !showing(&rig));
    let refused = ONLY_THE_PERSON;
    assert!(rig.agent_runs("window.panel.close", json!({"panel": "layers"})).contains(refused));
    assert!(!showing(&rig));

    let minimize = |minimized: bool| json!({"panel": ARTCRAFT_LIBRARY_ID, "minimized": minimized});
    rig.app.run("window.panel.activate", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    rig.app.run("window.panel.minimize", minimize(true)).unwrap();
    assert!(rig.agent_runs("window.panel.minimize", minimize(false)).contains(refused));
    assert!(!showing(&rig));
    rig.app.run("window.panel.minimize", minimize(false)).unwrap();
    assert!(showing(&rig));
}

#[test]
fn a_command_before_the_person_uncovers_the_library_does_not_blank_it() {
    let mut rig = Rig::with_lakes(1);
    rig.open_library();
    rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    rig.app.run("window.panel.move", json!({"panel": "layers", "anchor": ARTCRAFT_LIBRARY_ID, "zone": "tab"})).unwrap();
    rig.settle();
    rig.app.run("select.all", json!({})).unwrap();
    assert!(!rig.library_showing());
    // What a click on the tab does.
    let to_front = craft::behavior::dock::Action::activate(ARTCRAFT_LIBRARY_ID.to_owned());
    crate::panel_docking::apply(&mut rig.app, None, vec![to_front]).unwrap();
    assert!(rig.library_showing() && !crate::artcraft_account::library_comes_by_automation(&rig.app));
}

#[test]
fn an_injected_click_on_the_tab_does_not_uncover_the_library() {
    let mut rig = Rig::library(1);
    rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    rig.app.run("window.panel.move", json!({"panel": "layers", "anchor": ARTCRAFT_LIBRARY_ID, "zone": "tab"})).unwrap();
    let words = rig.agent_clicks_at("ArtCraft Library");
    assert!(!rig.library_showing());
    // Not for one frame either.
    assert!(!words.iter().any(|word| word.contains("Lake 1")), "{words:?}");
    // The person's own click on it does.
    rig.click("ArtCraft Library");
    assert!(rig.library_showing());
}

#[test]
fn automation_does_not_open_the_library_from_its_icon() {
    let mut rig = Rig::with_lakes(1);
    rig.app.run("window.panel.dock", json!({"panel": ARTCRAFT_LIBRARY_ID, "icon": true})).unwrap();
    rig.settle();
    rig.app.ui.open_panel = None;
    let icon = |rig: &mut Rig| named(&rig.settle()).into_iter().rfind(|(label, _)| label == "ArtCraft Library").expect("the icon").1;
    rig.agent_clicks_at("ArtCraft Library");
    assert!(rig.library_open() && !rig.library_showing());
    let expand = json!({"action": {"SetIconic": {"panel": ARTCRAFT_LIBRARY_ID, "iconic": false}}});
    let answered = rig.agent_runs("window.panel.layout", expand);
    assert!(answered.contains(ONLY_THE_PERSON), "{answered}");
    assert!(!rig.library_showing());
    // The person's own click on the icon does.
    let at = icon(&mut rig);
    rig.click_at(at);
    assert!(rig.library_showing());
}

#[test]
fn automation_does_not_open_the_library_from_its_icon_in_a_group_with_another_tab_in_front() {
    let mut rig = Rig::with_docked_library();
    rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    rig.app.run("window.panel.move", json!({"panel": "layers", "anchor": ARTCRAFT_LIBRARY_ID, "zone": "tab"})).unwrap();
    let collapse = json!({"action": {"SetIconic": {"panel": "layers", "iconic": true}}});
    rig.app.run("window.panel.layout", collapse).unwrap();
    rig.app.ui.open_panel = None;
    let words = rig.agent_clicks_at("ArtCraft Library");
    assert!(!rig.library_showing());
    assert!(!words.iter().any(|word| word.contains("Lake 1")), "{words:?}");

    // The person's own click on the icon does, and the panel stays when automation then moves the pointer.
    rig.app.ui.open_panel = None;
    let icon = named(&rig.settle()).into_iter().find(|(label, _)| label == "ArtCraft Library").expect("the icon").1;
    rig.click_at(icon);
    rig.see("Lake 1");
    assert!(rig.library_showing());
    let words = rig.agent_sends("ui.move", json!({"x": icon.x, "y": icon.y}));
    assert!(words.iter().any(|word| word.contains("Lake 1")), "{words:?}");
}

#[test]
fn a_panel_that_automation_reopens_does_not_bring_the_library_that_closed_with_it() {
    for by_agent in [true, false] {
        let mut rig = Rig::with_lakes(1);
        rig.open_library();
        rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
        rig.app.run("window.panel.move", json!({"panel": "layers", "anchor": ARTCRAFT_LIBRARY_ID, "zone": "tab"})).unwrap();
        crate::panel_docking::hide_group(&mut rig.app, "layers").unwrap();
        rig.settle();
        let layers_open = |rig: &Rig| crate::panel_docking::open(&rig.app.ui, "layers");
        assert!(!layers_open(&rig) && !rig.library_open());
        let show = json!({"panel": "layers"});
        if by_agent {
            rig.agent_runs("window.panel", show);
        } else {
            rig.app.run("window.panel", show).unwrap();
        }
        rig.settle();
        assert!(layers_open(&rig));
        assert_eq!(rig.library_open(), !by_agent);
    }
}

#[test]
fn a_workspace_change_of_a_script_does_not_bring_the_panel() {
    let mut rig = Rig::with_lakes(1);
    let other = rig.other_workspace();
    rig.open_library();
    rig.app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    rig.app.run("window.workspace", json!({"name": other})).unwrap();
    assert!(!rig.library_open());
    for source in ["app.switchWorkspace('Mine');", "app.resetWorkspace();"] {
        rig.runs_script(source);
        assert_eq!(crate::workspaces::current_name(&rig.app.ui), "Mine", "{source}");
        assert!(!rig.library_open(), "{source}");
    }
    // The person's own reset does.
    rig.app.run("window.workspace.reset", json!({})).unwrap();
    assert!(rig.library_open());

    // Nor does it come with the panels that the person hid, which a workspace change shows again.
    rig.settle();
    assert!(rig.library_showing());
    rig.app.run("window.dock", json!({})).unwrap();
    rig.settle();
    assert!(rig.library_open() && !rig.library_showing());
    rig.runs_script("app.resetWorkspace();");
    rig.settle();
    assert!(!crate::panel_docking::tab_hidden(&rig.app) && !rig.library_open());
}

#[test]
fn a_workspace_that_automation_switches_to_does_not_bring_the_panel() {
    let mut rig = Rig::with_lakes(1);
    rig.open_library();
    let (home, other) = (crate::workspaces::current_name(&rig.app.ui).to_owned(), rig.other_workspace());
    rig.app.run("window.workspace", json!({"name": other})).unwrap();
    assert!(!rig.library_open());
    rig.agent_runs("window.workspace", json!({"name": home}));
    assert_eq!(crate::workspaces::current_name(&rig.app.ui), home);
    assert!(!rig.library_open());

    // The person's own switch does.
    rig.open_library();
    rig.app.run("window.workspace", json!({"name": other})).unwrap();
    rig.app.run("window.workspace", json!({"name": home})).unwrap();
    assert!(rig.library_open());

    // The panel that is behind a tab in one workspace does not come to the front with the other.
    rig.app.run("window.workspace", json!({"name": other})).unwrap();
    rig.open_library();
    rig.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    rig.app.run("window.panel.move", json!({"panel": "layers", "anchor": ARTCRAFT_LIBRARY_ID, "zone": "tab"})).unwrap();
    assert!(rig.library_open() && !rig.library_showing());
    rig.agent_runs("window.workspace", json!({"name": home}));
    assert_eq!(crate::workspaces::current_name(&rig.app.ui), home);
    assert!(!rig.library_showing());
}

#[test]
fn the_empty_library_opens_generate_image_in_its_group() {
    let mut rig = Rig::with_lakes(0);
    rig.open_library();
    rig.see("No pictures yet.");
    rig.click("Open Generate Image");
    assert!(rig.generate_showing() && !rig.library_showing());
    assert_eq!(rig.library_group(), [ARTCRAFT_LIBRARY_ID, GENERATE]);
    // It brings the panel that is open already to the front, and does not put it away.
    rig.app.run("window.panel.activate", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    assert!(rig.library_showing() && !rig.generate_showing());
    rig.click("Open Generate Image");
    assert!(rig.generate_showing());
    // In a window of its own it stays there.
    rig.app.run("window.panel.float", json!({"panel": GENERATE, "x": 600, "y": 100, "width": 300, "height": 640})).unwrap();
    rig.app.run("window.panel.activate", json!({"panel": ARTCRAFT_LIBRARY_ID})).unwrap();
    rig.click("Open Generate Image");
    assert!(rig.generate_showing() && rig.library_showing());
}

#[test]
fn a_folder_without_pictures_does_not_offer_generate_image() {
    let mut rig = Rig::with_lakes(0);
    rig.service.always(LOOSE, marked(&[]));
    rig.open_library();
    rig.see("Open Generate Image");
    rig.until(|rig| rig.app.artcraft_account.library.folders_are_named());
    rig.list("Not in a Folder");
    rig.until(|rig| rig.app.artcraft_account.library.is_listed());
    assert!(!rig.says("Open Generate Image"));
}

#[test]
fn the_library_opens_in_the_group_of_generate_image() {
    let mut rig = Rig::with_lakes(1);
    rig.app.run("window.panel", json!({"panel": GENERATE})).unwrap();
    rig.open_library();
    rig.settle();
    assert_eq!(rig.library_group(), [GENERATE, ARTCRAFT_LIBRARY_ID]);
    assert!(rig.library_showing() && !rig.generate_showing());
}

#[test]
fn automation_opens_generate_image_without_the_library() {
    let mut rig = Rig::with_lakes(1);
    rig.agent_runs("window.panel", json!({"panel": GENERATE}));
    assert!(rig.generate_showing() && !rig.library_open());

    // In the group of an open library it covers the library, and automation cannot close it to uncover the library.
    let mut rig = Rig::library(1);
    rig.agent_runs("window.panel", json!({"panel": GENERATE}));
    assert!(rig.generate_showing() && !rig.library_showing());
    let answered = rig.agent_runs("window.panel.close", json!({"panel": GENERATE}));
    assert!(answered.contains(ONLY_THE_PERSON), "{answered}");
    assert!(rig.generate_showing() && !rig.library_showing());
}

#[test]
fn the_libraries_panel_names_the_artcraft_library_while_artcraft_is_on() {
    let line = "For pictures in your ArtCraft account, open ArtCraft Library.";
    let mut rig = Rig::with_lakes(1);
    rig.app.run("window.panel", json!({"panel": "libraries"})).unwrap();
    assert!(rig.says(line));
    let ctx = rig.app.ui_ctx.clone().unwrap();
    turn(&mut rig.app, &ctx, false);
    assert!(!rig.says(line));
}
