//! Apple events against an app whose automation reads `in` and writes `out`.

use std::path::Path;
use std::sync::mpsc::{Sender, TryRecvError, channel};

use craft::automation::ControlRequest;
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::AutomationRoots;

use super::*;
use crate::Services;

struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
    events: Sender<EventRequest>,
    /// Keeps the control channel, which other automation uses, open.
    _control: Sender<ControlRequest>,
    folder: tempfile::TempDir,
}

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#;

impl Window {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        for d in ["in", "out", "outside"] {
            std::fs::create_dir(folder.path().join(d)).unwrap();
        }
        for file in ["in/a.svg", "in/b.svg", "outside/c.svg"] {
            std::fs::write(folder.path().join(file), SVG).unwrap();
        }
        let services = Services {
            read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
            write: Some(Box::new(|p: &str, b: &[u8]| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()))),
            ..Default::default()
        };
        let roots = AutomationRoots::new(&[&folder.path().join("in")], &[&folder.path().join("out")]).unwrap();
        let (control, requests) = channel();
        let (events, arriving) = channel();
        let app = VectorcraftApp::new(Session::new(), services).with_control(requests).with_automation_roots(roots).with_apple_events(arriving);
        let app = crate::testing::windowed(app);
        let ctx = app.ui_ctx.clone().unwrap();
        Self { app, ctx, events, _control: control, folder }
    }

    fn file(&self, name: &str) -> Desc {
        Desc::File(self.folder.path().join(name))
    }

    fn send(&self, id: (&[u8; 4], &[u8; 4]), params: Vec<(u32, Desc)>, subject: Desc) -> Receiver<EventReply> {
        let (reply, answer) = channel();
        let event = Event { class: code(id.0), id: code(id.1), params, subject };
        self.events.send(EventRequest { event, reply, received: self.app.instant() }).unwrap();
        answer
    }

    /// The answer to one event, which the app gives in its next pass.
    fn ask(&mut self, id: (&[u8; 4], &[u8; 4]), params: Vec<(u32, Desc)>) -> EventReply {
        let answer = self.send(id, params, Desc::Missing);
        poll(&mut self.app, &self.ctx);
        answer.try_recv().expect("an answer in the same pass")
    }

    fn get(&mut self, what: Desc) -> EventReply {
        self.ask(GET, vec![(codes::DIRECT, what)])
    }

    /// Opens `name` and gives its document's uid.
    fn open(&mut self, name: &str) -> u64 {
        let file = self.file(name);
        self.ask(OPEN, vec![(codes::DIRECT, file)]).unwrap();
        self.front().unwrap()
    }

    /// A new document with an edit, never saved.
    fn drawn(&mut self) -> u64 {
        self.app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        self.draw();
        self.front().unwrap()
    }

    fn draw(&mut self) {
        self.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    }

    fn front(&self) -> Option<u64> {
        self.app.session.active().map(|d| d.uid)
    }

    fn uids(&self) -> Vec<u64> {
        self.app.session.documents().iter().map(|d| d.uid).collect()
    }
}

const GET: (&[u8; 4], &[u8; 4]) = (b"core", b"getd");
const COUNT: (&[u8; 4], &[u8; 4]) = (b"core", b"cnte");
const EXISTS: (&[u8; 4], &[u8; 4]) = (b"core", b"doex");
const SAVE: (&[u8; 4], &[u8; 4]) = (b"core", b"save");
const CLOSE: (&[u8; 4], &[u8; 4]) = (b"core", b"clos");
const OPEN: (&[u8; 4], &[u8; 4]) = (b"VCft", b"open");
const EXPORT: (&[u8; 4], &[u8; 4]) = (b"VCft", b"expo");
const DO_SCRIPT: (&[u8; 4], &[u8; 4]) = (b"misc", b"dosc");

fn object(want: u32, form: u32, key: Desc, from: Desc) -> Desc {
    Desc::Object(Box::new(Specifier { want, form, key, from }))
}

/// `document n`.
fn nth(n: i32) -> Desc {
    object(codes::DOCUMENT, codes::BY_INDEX, Desc::Int(n), Desc::Missing)
}

/// `document id uid`.
fn by_id(uid: u64) -> Desc {
    object(codes::DOCUMENT, codes::BY_ID, Desc::Int(uid.try_into().unwrap()), Desc::Missing)
}

fn every() -> Desc {
    object(codes::DOCUMENT, codes::BY_INDEX, Desc::Code(codes::ALL), Desc::Missing)
}

fn named(name: &str) -> Desc {
    object(codes::DOCUMENT, codes::BY_NAME, Desc::Text(name.into()), Desc::Missing)
}

fn property(code: u32, of: Desc) -> Desc {
    object(codes::PROPERTY, codes::PROPERTY, Desc::Code(code), of)
}

fn text(s: &str) -> Desc {
    Desc::Text(s.into())
}

fn number(reply: EventReply) -> i32 {
    reply.expect_err("an error").number
}

#[test]
fn documents_are_named_by_number_name_and_id_with_the_front_one_first() {
    let mut w = Window::new();
    let a = w.open("in/a.svg");
    let b = w.open("in/b.svg");
    for (what, uid) in [(nth(1), b), (nth(2), a), (nth(-1), a), (nth(-2), b), (named("a.svg"), a), (by_id(a), a)] {
        assert_eq!(w.get(what.clone()), Ok(Some(by_id(uid))), "{what:?}");
    }
    let ordinal = |code| object(codes::DOCUMENT, codes::BY_INDEX, Desc::Code(code), Desc::Missing);
    assert_eq!(w.get(ordinal(codes::FIRST)), Ok(Some(by_id(b))));
    assert_eq!(w.get(ordinal(codes::LAST)), Ok(Some(by_id(a))));
    assert_eq!(w.get(every()), Ok(Some(Desc::List(vec![by_id(b), by_id(a)]))));
    assert_eq!(w.get(property(codes::NAME, every())), Ok(Some(Desc::List(vec![text("b.svg"), text("a.svg")]))));

    for missing in [nth(0), nth(3), nth(-3), nth(i32::MIN), named("c.svg"), by_id(a + b + 1)] {
        assert_eq!(number(w.get(missing.clone())), -1728, "{missing:?}");
    }
    let test_form = object(codes::DOCUMENT, code(b"test"), Desc::Int(1), Desc::Missing);
    assert_eq!(number(w.get(test_form)), -10002, "a filter is not a way to name a document");
    let window = object(code(b"cwin"), codes::BY_INDEX, Desc::Int(1), Desc::Missing);
    assert_eq!(number(w.get(window)), -1728);
}

#[test]
fn the_application_and_documents_give_their_properties() {
    let mut w = Window::new();
    assert_eq!(w.get(property(codes::NAME, Desc::Missing)), Ok(Some(text("VectorCraft"))));
    assert_eq!(w.get(property(codes::VERSION, Desc::Missing)), Ok(Some(text(env!("CARGO_PKG_VERSION")))));
    let a = w.open("in/a.svg");
    let file = w.file("in/a.svg");
    assert_eq!(w.get(property(codes::FILE, nth(1))), Ok(Some(file)));
    assert_eq!(w.get(property(codes::ID, nth(1))), Ok(Some(Desc::Int(a.try_into().unwrap()))));
    assert_eq!(w.get(property(codes::MODIFIED, nth(1))), Ok(Some(Desc::Bool(false))));
    w.draw();
    assert_eq!(w.get(property(codes::MODIFIED, nth(1))), Ok(Some(Desc::Bool(true))));
    w.drawn();
    assert_eq!(w.get(property(codes::FILE, nth(1))), Ok(Some(Desc::Missing)), "never saved");
    assert_eq!(number(w.get(property(code(b"colr"), nth(1)))), -1728);
    assert_eq!(number(w.get(property(codes::NAME, property(codes::NAME, nth(1))))), -1728);
}

/// `file of document 1 as alias` and `POSIX file p as alias`: `get` with the type to answer in.
#[test]
fn get_answers_a_request_for_a_type_and_for_a_file() {
    let mut w = Window::new();
    w.open("in/a.svg");
    let file = w.file("in/a.svg");
    for what in [property(codes::FILE, nth(1)), file.clone()] {
        let as_alias = vec![(codes::DIRECT, what), (codes::TYPE_PARAM, Desc::Code(codes::ALIAS))];
        assert_eq!(w.ask(GET, as_alias), Ok(Some(file.clone())));
    }
}

#[test]
fn documents_are_counted_and_checked_for() {
    let mut w = Window::new();
    let each = |class: u32| vec![(codes::CLASS_PARAM, Desc::Code(class))];
    assert_eq!(w.ask(COUNT, each(codes::DOCUMENT)), Ok(Some(Desc::Int(0))));
    let a = w.open("in/a.svg");
    w.open("in/b.svg");
    assert_eq!(w.ask(COUNT, each(codes::DOCUMENT)), Ok(Some(Desc::Int(2))));
    assert_eq!(w.ask(COUNT, vec![(codes::DIRECT, every())]), Ok(Some(Desc::Int(2))));
    assert_eq!(number(w.ask(COUNT, each(code(b"cwin")))), -1728);
    assert_eq!(number(w.ask(COUNT, vec![])), -1715);

    let there = |w: &mut Window, what: Desc| w.ask(EXISTS, vec![(codes::DIRECT, what)]);
    assert_eq!(there(&mut w, by_id(a)), Ok(Some(Desc::Bool(true))));
    assert_eq!(there(&mut w, nth(3)), Ok(Some(Desc::Bool(false))));
    assert_eq!(there(&mut w, property(code(b"colr"), nth(1))), Ok(Some(Desc::Bool(false))));
    let range = object(codes::DOCUMENT, code(b"rang"), Desc::Int(1), Desc::Missing);
    assert_eq!(number(there(&mut w, range)), -10002, "not read, so not known to be missing");
}

#[test]
fn nothing_runs_while_automation_may_not_use_the_window() {
    let mut w = Window::new();
    let channel = w.app.channel.take();
    let file = w.file("in/a.svg");
    assert_eq!(number(w.ask(OPEN, vec![(codes::DIRECT, file)])), -10004);
    assert_eq!(number(w.get(property(codes::NAME, Desc::Missing))), -10004);
    assert!(w.uids().is_empty());
    w.app.channel = channel;
    w.open("in/a.svg");
}

#[test]
fn a_refused_event_names_the_switch_that_decides() {
    let mut w = Window::new();
    w.app.channel = None;
    // The suite's flag, the launcher's switch and the saved Allow Agent Control.
    for (flag, launcher, control, named) in [
        (false, false, true, "Preferences › AI Integrations"),
        (true, false, true, "ArtCraft Launcher's Settings › AI agents"),
        (true, true, false, "Allow Agent Control is off"),
    ] {
        let switch = craft::automation::agents::AgentSwitch::fixed(flag, launcher);
        let mut settings = craft::automation::agents::AgentSettings::default();
        settings.allow_agent_control = control;
        let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), switch, settings, Box::new(|_, _| Ok(())));
        w.app.agents = Some(Box::new(agents.with_default_folder(None)));
        let error = w.get(property(codes::NAME, Desc::Missing)).unwrap_err();
        assert!(error.number == -10004 && error.message.contains(named), "{named}: {error:?}");
    }
}

/// Agents whose link is allowed and keeps its files in `settings`.
fn allowed_agents(settings: Option<PathBuf>) -> crate::agents::Agents {
    let switch = craft::automation::agents::AgentSwitch::fixed(true, true);
    crate::agents::Agents::new(settings, "VectorCraft test".into(), switch, Default::default(), Box::new(|_, _| Ok(()))).with_default_folder(None)
}

#[test]
fn an_event_waits_while_the_control_server_starts() {
    let mut w = Window::new();
    w.app.channel = None;
    w.app.agents = Some(Box::new(allowed_agents(Some(w.folder.path().join("settings")))));
    crate::agents::sync(&mut w.app, &w.ctx);
    assert!(w.app.agents.as_ref().is_some_and(|agents| agents.status().starting));
    let answer = w.send(GET, vec![(codes::DIRECT, property(codes::NAME, Desc::Missing))], Desc::Missing);
    poll(&mut w.app, &w.ctx);
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    let mut got = None;
    vectorcraft_testkit::wait_until("the answer", || {
        crate::agents::sync(&mut w.app, &w.ctx);
        poll(&mut w.app, &w.ctx);
        got = answer.try_recv().ok();
        got.is_some()
    });
    assert_eq!(got, Some(Ok(Some(text("VectorCraft")))));
}

#[test]
fn a_control_server_that_cannot_start_gives_its_own_error() {
    let mut w = Window::new();
    w.app.channel = None;
    // Without a settings folder it has no place for its token.
    w.app.agents = Some(Box::new(allowed_agents(None)));
    crate::agents::sync(&mut w.app, &w.ctx);
    let error = w.get(property(codes::NAME, Desc::Missing)).unwrap_err();
    assert!(error.number == -10000 && error.message.contains("cannot control VectorCraft now"), "{error:?}");
}

#[test]
fn files_outside_the_automation_folders_are_not_opened_written_or_named() {
    let mut w = Window::new();
    let outside = w.file("outside/c.svg");
    assert_eq!(number(w.ask(OPEN, vec![(codes::DIRECT, outside.clone())])), -10000);
    assert!(w.uids().is_empty());
    let path = w.folder.path().join("outside/c.svg");
    w.app.run("file.open", json!({"path": path})).unwrap();
    assert_eq!(w.get(property(codes::FILE, nth(1))), Ok(Some(Desc::Missing)));

    w.draw();
    for (event, target) in [(SAVE, "outside/d.svg"), (EXPORT, "outside/d.pdf"), (CLOSE, "outside/d.svg")] {
        let file = w.file(target);
        assert_eq!(number(w.ask(event, vec![(codes::DIRECT, nth(1)), (codes::FILE_PARAM, file)])), -10000, "{target}");
        assert!(!w.folder.path().join(target).exists());
    }
    assert_eq!(number(w.ask(SAVE, vec![(codes::DIRECT, nth(1))])), -10000, "its own file is outside as well");
    assert_eq!(std::fs::read_to_string(path).unwrap(), SVG);
    assert_eq!(w.uids().len(), 1);
}

/// The person's setting for any file counts for events, which name no folder, in a window that has the saved folders and in
/// one started with `--control` alone. Folders given with `--control` stay the limit. Off ends it at once.
#[test]
fn events_use_any_file_only_while_the_person_allows_it() {
    /// Where the window's folders come from.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Folders {
        Saved,
        Launch,
        LaunchWithout,
    }
    for folders in [Folders::Saved, Folders::Launch, Folders::LaunchWithout] {
        let mut w = Window::new();
        let agents = allowed_agents(None);
        w.app.agents = Some(Box::new(if folders == Folders::Saved { agents } else { agents.launched_with_control(Some(1)) }));
        if folders == Folders::LaunchWithout {
            let any = w.app.any_file_roots();
            w.app = w.app.with_automation_roots(Some(any));
        }
        std::fs::write(w.folder.path().join("outside/s.js"), "vc.log('ran')").unwrap();
        let (outside, script) = (w.file("outside/c.svg"), w.file("outside/s.js"));
        let refusal = match folders {
            Folders::Saved => SAVED_FOLDERS,
            Folders::Launch => LAUNCH_FOLDERS,
            Folders::LaunchWithout => file_access::ANY_FILE_TURNED_OFF,
        };
        let refused = |w: &mut Window, event, params| {
            let error = w.ask(event, params).unwrap_err();
            assert!(error.number == -10000 && error.message.contains(refusal), "{folders:?}: {error:?}");
        };
        refused(&mut w, OPEN, vec![(codes::DIRECT, outside.clone())]);

        crate::agents::set_files_outside_folders(&mut w.app, true).unwrap();
        if folders == Folders::Launch {
            refused(&mut w, OPEN, vec![(codes::DIRECT, outside)]);
            continue;
        }
        w.open("outside/c.svg");
        assert_eq!(w.get(property(codes::FILE, nth(1))), Ok(Some(outside.clone())), "{folders:?}");
        let export = w.file("outside/d.svg");
        assert_eq!(w.ask(EXPORT, vec![(codes::DIRECT, nth(1)), (codes::FILE_PARAM, export)]), Ok(None), "{folders:?}");
        assert!(w.folder.path().join("outside/d.svg").is_file(), "{folders:?}");
        let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, script.clone())], Desc::Missing);
        assert_eq!(finish(&mut w, &answer), Ok(Some(text("ran"))), "{folders:?}");
        // The error names the included file in full, as the event may see it.
        let failing = failing_script(&w, "outside");
        let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, failing)], Desc::Missing);
        let error = finish(&mut w, &answer).unwrap_err();
        assert!(names_the_folder(&w, &error), "{folders:?}: {error:?}");

        crate::agents::set_files_outside_folders(&mut w.app, false).unwrap();
        assert_eq!(w.get(property(codes::FILE, nth(1))), Ok(Some(Desc::Missing)), "{folders:?}");
        let export = w.file("outside/e.svg");
        refused(&mut w, OPEN, vec![(codes::DIRECT, outside)]);
        refused(&mut w, EXPORT, vec![(codes::DIRECT, nth(1)), (codes::FILE_PARAM, export)]);
        refused(&mut w, SAVE, vec![(codes::DIRECT, nth(1))]);
        refused(&mut w, DO_SCRIPT, vec![(codes::DIRECT, script)]);
        assert!(!w.folder.path().join("outside/e.svg").exists());
        assert_eq!(w.get(property(codes::NAME, nth(1))), Ok(Some(text("c.svg"))), "a command without a file still works");
    }
}

/// In a window whose folders can't be used, a command on a file says where a person sets them, and one without a file works.
#[test]
fn events_without_folders_say_where_a_person_sets_them() {
    let mut w = Window::new();
    w.app.agents = Some(Box::new(allowed_agents(None)));
    w.app = w.app.with_automation_roots(Some(AutomationRoots::none()));
    w.drawn();
    let (read, write) = (w.file("in/a.svg"), w.file("out/a.svg"));
    let document = (codes::DIRECT, nth(1));
    for (event, params) in [
        (OPEN, vec![(codes::DIRECT, read)]),
        (SAVE, vec![document.clone(), (codes::FILE_PARAM, write.clone())]),
        (EXPORT, vec![document.clone(), (codes::FILE_PARAM, write.clone())]),
        (CLOSE, vec![document, (codes::FILE_PARAM, write)]),
    ] {
        let error = w.ask(event, params).unwrap_err();
        assert!(error.message.contains("not granted") && error.message.contains(SAVED_FOLDERS), "{error:?}");
    }
    let every_document = vec![(codes::DIRECT, every())];
    assert_eq!(w.ask(COUNT, every_document), Ok(Some(Desc::Int(1))));
}

/// The error of a save to the document's own file outside the folders does not name that file.
#[test]
fn a_save_to_a_file_outside_the_folders_does_not_name_it() {
    let mut w = Window::new();
    let path = w.folder.path().join("outside/c.svg");
    w.app.run("file.open", json!({"path": path})).unwrap();
    w.draw();
    let yes = (codes::SAVING_PARAM, Desc::Code(codes::YES));
    for (event, params) in [(SAVE, vec![]), (CLOSE, vec![yes])] {
        let error = w.ask(event, [vec![(codes::DIRECT, nth(1))], params].concat()).unwrap_err();
        assert!(error.message.contains(LAUNCH_FOLDERS) && !error.message.contains("c.svg"), "{error:?}");
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), SVG);
}

#[test]
fn an_event_does_not_leave_the_folders_through_a_link_or_a_parent_folder() {
    let mut w = Window::new();
    #[cfg(unix)]
    for (target, link) in [("outside/c.svg", "in/link.svg"), ("outside", "out/link")] {
        std::os::unix::fs::symlink(w.folder.path().join(target), w.folder.path().join(link)).unwrap();
    }
    w.drawn();
    for (event, name, other_params) in [
        (OPEN, "in/../outside/c.svg", vec![]),
        (OPEN, "in/link.svg", vec![]),
        (SAVE, "out/../outside/new.svg", vec![(codes::DIRECT, nth(1))]),
        (EXPORT, "out/link/new.svg", vec![(codes::DIRECT, nth(1))]),
    ] {
        if cfg!(not(unix)) && name.contains("link") {
            continue;
        }
        let key = if event == OPEN { codes::DIRECT } else { codes::FILE_PARAM };
        let file = w.file(name);
        let error = w.ask(event, [other_params, vec![(key, file)]].concat()).unwrap_err();
        assert!(error.message.contains("automation path rejected: outside the"), "{name}: {error:?}");
    }
    assert!(!w.folder.path().join("outside/new.svg").exists());
    assert_eq!(w.uids().len(), 1);
}

/// `file "…"` with a name the system did not turn into a file.
fn file_named(name: &str) -> Desc {
    object(codes::FILE, codes::BY_NAME, text(name), Desc::Missing)
}

/// A file is named by a full path of the system the app runs on. A path that depends on the current
/// folder or the current drive names none.
#[test]
fn only_a_full_path_names_a_file() {
    let folder = tempfile::tempdir().unwrap();
    let full = folder.path().join("a.svg").to_str().unwrap().to_owned();
    for file in [Desc::File(full.clone().into()), text(&full), file_named(&full)] {
        assert_eq!(path(&file), Ok(full.clone()), "{file:?}");
    }
    let without_drive: &[&str] = if cfg!(windows) { &["/Users/me/a.svg", "\\Users\\me\\a.svg"] } else { &[] };
    for part in ["", "a.svg", "./a.svg", "../a.svg", "~/a.svg", "C:a.svg", "Macintosh HD:a.svg"].iter().chain(without_drive) {
        for file in [Desc::File(part.into()), text(part), file_named(part)] {
            assert_eq!(number(path(&file).map(|_| None)), -1700, "{file:?}");
        }
    }
}

#[test]
fn a_list_of_files_opens_in_order_and_a_value_that_is_no_file_opens_none() {
    let mut w = Window::new();
    let files = Desc::List(vec![w.file("in/a.svg"), w.file("in/b.svg")]);
    let opened = w.ask(OPEN, vec![(codes::DIRECT, files)]).unwrap();
    let uids = w.uids();
    assert_eq!(opened, Some(Desc::List(vec![by_id(uids[0]), by_id(uids[1])])));

    let mut w = Window::new();
    let files = Desc::List(vec![w.file("in/a.svg"), text("Macintosh HD:b.svg")]);
    assert_eq!(number(w.ask(OPEN, vec![(codes::DIRECT, files)])), -1700);
    assert!(w.uids().is_empty());
    assert_eq!(number(w.ask(OPEN, vec![])), -1715);
}

#[test]
fn a_file_the_window_would_ask_about_opens_without_a_question() {
    let mut w = Window::new();
    let folder = w.folder.path().join("in");
    std::fs::write(folder.join("notes.txt"), "One line").unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><text y="20" font-family="No Such Face">Hi</text></svg>"#;
    std::fs::write(folder.join("type.svg"), svg).unwrap();
    // Text Import Options, and the Missing Fonts question that waits for the next frame.
    let notes = w.open("in/notes.txt");
    let type_art = w.open("in/type.svg");
    let missing = vectorcraft_engine::cmd::fontfiles::missing_fonts(&w.app.session.doc().unwrap().doc);
    assert!(!missing.is_empty(), "the font is missing");
    assert!(opening::may_switch(&mut w.app));
    assert!(crate::tests_picks::open_dialogs(&w.app).is_empty());
    let file = w.file("out/notes.svg");
    assert_eq!(w.ask(EXPORT, vec![(codes::DIRECT, by_id(notes)), (codes::FILE_PARAM, file)]), Ok(None));
    // A document open from its file is shown, not read again.
    assert_eq!(w.open("in/type.svg"), type_art);
    assert_eq!(w.uids().len(), 2);
}

#[test]
fn a_file_that_is_no_document_is_neither_opened_nor_installed() {
    let mut w = Window::new();
    for name in ["in/script.jsx", "in/plugin.wasm", "in/keys.kys", "in/material.mtlx"] {
        std::fs::write(w.folder.path().join(name), "x").unwrap();
        let file = w.file(name);
        let error = w.ask(OPEN, vec![(codes::DIRECT, file)]).unwrap_err();
        assert!(error.number == -10000 && error.message.contains("not a document"), "{name}: {error:?}");
        assert!(crate::tests_picks::open_dialogs(&w.app).is_empty(), "{name}");
    }
    assert!(w.uids().is_empty());
}

#[test]
fn a_dialog_keeps_the_document_it_acts_on() {
    let mut w = Window::new();
    let back = w.open("in/a.svg");
    let front = w.open("in/b.svg");
    crate::dialogs::confirm::ask(&mut w.app, "Really?", "", "file.close", json!({}));
    let file = w.file("in/a.svg");
    let no = (codes::SAVING_PARAM, Desc::Code(codes::NO));
    for (event, params) in
        [(CLOSE, vec![(codes::DIRECT, by_id(front))]), (CLOSE, vec![(codes::DIRECT, by_id(back)), no]), (OPEN, vec![(codes::DIRECT, file)])]
    {
        let error = w.ask(event, params).unwrap_err();
        assert!(error.message.contains("a dialog is open"), "{error:?}");
    }
    assert_eq!((w.uids(), w.front()), (vec![back, front], Some(front)));
    assert_eq!(crate::tests_picks::open_dialogs(&w.app).len(), 1, "the dialog stays");
}

/// Opens a dialog about an update of the app with `open` and draws a frame with it.
fn show_update_dialog(w: &mut Window, open: fn(&VectorcraftApp)) {
    open(&w.app);
    crate::testing::app_frame(&mut w.app, &w.ctx, egui::RawInput::default());
    assert!(w.app.asking_dialog_open(), "the dialog is open");
}

/// Opens the notice about a new version of the app and draws a frame with it.
fn show_update_notice(w: &mut Window) {
    show_update_dialog(w, crate::updates_ui::show_prompt_for_test);
}

/// The notice about an update and the result of Check for Updates ask nothing about a document: behind them, other
/// programs open a file and one that is open already, and save, export and close a document that is not in front. The
/// dialog stays open.
#[test]
fn documents_open_save_and_close_behind_the_update_notice() {
    for dialog in [crate::updates_ui::show_prompt_for_test as fn(&VectorcraftApp), crate::updates_ui::show_check_for_test] {
        let mut w = Window::new();
        let a = w.open("in/a.svg");
        let drawn = w.drawn();
        show_update_dialog(&mut w, dialog);
        let path = w.folder.path().join("in/a.svg");
        assert_eq!(crate::io::open_reporting(&mut w.app, &path.to_string_lossy()).unwrap(), Value::Null);
        assert_eq!(w.app.opening.activate.len(), 1);
        assert_eq!(w.front(), Some(drawn));
        assert_eq!(w.open("in/a.svg"), a);
        assert!(w.app.opening.activate.is_empty());
        let b = w.open("in/b.svg");
        for (event, name) in [(SAVE, "out/drawn.svg"), (EXPORT, "out/drawn.pdf")] {
            let to = (codes::FILE_PARAM, w.file(name));
            assert_eq!(w.ask(event, vec![(codes::DIRECT, by_id(drawn)), to]), Ok(None), "{name}");
            assert!(w.folder.path().join(name).exists(), "{name}");
        }
        assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(drawn))]), Ok(None));
        assert_eq!((w.uids(), w.front()), (vec![a, b], Some(b)));
        assert_eq!(crate::tests_picks::open_dialogs(&w.app).len(), 1, "the dialog stays");
    }
}

/// A file of a document behind the front one that waits to be written is written for a command behind the notice, so
/// the document closes.
#[test]
fn a_waiting_file_is_written_for_a_command_behind_the_update_notice() {
    use crate::background::{Kind, Waits, queue_for};
    let mut w = Window::new();
    let uid = w.open("in/a.svg");
    let front = w.open("in/b.svg");
    show_update_notice(&mut w);
    let exported = std::rc::Rc::new(std::cell::Cell::new(false));
    let ran = exported.clone();
    queue_for(&mut w.app, uid, Waits::Document, Kind::Export, String::new(), move |_| {
        ran.set(true);
        Ok(Value::Null)
    });
    crate::testing::app_frame(&mut w.app, &w.ctx, egui::RawInput::default());
    assert!(!exported.get(), "the person's own work waits for the notice");
    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid))]), Ok(None));
    assert_eq!((w.uids(), exported.get()), (vec![front], true));
}

/// Any other dialog or window beside the notice still stops the commands, whether the dialog host holds it or not.
#[test]
fn a_dialog_beside_the_update_notice_stops_commands() {
    type Opens = fn(&mut VectorcraftApp);
    let beside: [(&str, Opens); _] = [
        ("a question", |app| crate::dialogs::confirm::ask(app, "Really?", "", "file.close", json!({}))),
        ("Preferences", |app| crate::prefs_dialog::open(app, None)),
        ("Keyboard Shortcuts", |app| drop(app.run("edit.keyboardShortcuts", json!({})).unwrap())),
        ("What's New", |app| drop(crate::whats_new::open(app).unwrap())),
        ("the command palette", |app| app.ui.palette_open = true),
    ];
    for (what, open) in beside {
        let mut w = Window::new();
        let uid = w.drawn();
        show_update_notice(&mut w);
        open(&mut w.app);
        let (file, target) = (w.file("in/a.svg"), w.file("out/drawn.svg"));
        for (event, params) in [(OPEN, vec![(codes::DIRECT, file)]), (SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, target)])] {
            let error = w.ask(event, params).unwrap_err();
            assert!(error.message.contains("a dialog is open"), "{what}: {error:?}");
        }
        assert_eq!(w.uids(), [uid], "{what}");
    }
}

/// A popup that stays open as the notice comes stops the commands too, before the notice shows over it and after: what it
/// edits may belong to the front document.
#[test]
fn a_popup_open_with_the_update_notice_stops_commands() {
    use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
    use craft::ui::display::Text;
    use craft::ui::popover::Popover;
    let draw = |w: &mut Window, popup: bool| {
        for _ in 0..3 {
            crate::testing::part_frame(&mut w.app, &w.ctx, egui::RawInput::default(), |app, ui| {
                app.tick(ui.ctx());
                app.ui(ui);
                if popup {
                    let options = Popover::new("Options", Bind::given(true)).at_point(egui::pos2(100.0, 100.0)).stays_under_modal();
                    options.show(ui, |ui, _| {
                        Text::new("An option").show(ui);
                    });
                }
            });
        }
    };
    let mut w = Window::new();
    draw(&mut w, true);
    crate::updates_ui::show_prompt_for_test(&w.app);
    for shown in [false, true] {
        if shown {
            draw(&mut w, true);
        }
        let file = w.file("in/a.svg");
        let error = w.ask(OPEN, vec![(codes::DIRECT, file)]).unwrap_err();
        assert!(error.message.contains("a dialog is open"), "the notice shows: {shown}, {error:?}");
    }
    draw(&mut w, false);
    w.open("in/a.svg");
}

#[test]
fn a_parameter_that_is_missing_value_does_nothing() {
    let mut w = Window::new();
    let uid = w.open("in/a.svg");
    w.draw();
    let path = w.folder.path().join("in/a.svg");
    // Left out, `in` is the document's own file, and the document is the `tell` block's.
    let no = (codes::SAVING_PARAM, Desc::Code(codes::NO));
    assert_eq!(number(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, Desc::Missing)])), -1700);
    let answer = w.send(CLOSE, vec![(codes::DIRECT, Desc::Missing), no], by_id(uid));
    poll(&mut w.app, &w.ctx);
    assert_eq!(number(answer.try_recv().unwrap()), -1700);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SVG);
    assert_eq!(w.uids(), [uid]);
}

/// The person's Save of a document with changes, whose file is written and whose job the app has not
/// taken in yet → the document's uid.
fn saved_behind(w: &mut Window) -> u64 {
    let uid = w.drawn();
    let file = w.file("out/mine.svg");
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, file)]), Ok(None));
    w.draw();
    w.app.session.prefs.background_save = true;
    w.app.services.write_shared =
        Some(std::sync::Arc::new(|p: &str, b: &[u8]| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string())));
    let path = w.folder.path().join("out/mine.svg");
    let before = std::fs::read(&path).unwrap();
    let started = w.app.run("file.save", json!({"path": path})).unwrap();
    assert_eq!(started["background"], true, "{started}");
    vectorcraft_testkit::wait_until("the file", || std::fs::read(&path).unwrap() != before);
    uid
}

#[test]
fn a_save_in_the_background_is_not_another_programs_change() {
    let mut w = Window::new();
    let uid = saved_behind(&mut w);
    w.draw();
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid))]), Ok(None));
}

#[test]
fn close_counts_a_save_in_the_background_as_done() {
    let mut w = Window::new();
    let uid = saved_behind(&mut w);
    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid))]), Ok(None));
    assert!(w.uids().is_empty());
}

/// While the save of the front document is held up, the other documents close: one without changes, one
/// with changes, and one whose own save started before the held one. The front document closes once its
/// file is written.
#[test]
fn close_waits_only_for_the_files_of_its_own_document() {
    use crate::tests_background::{Gate, threaded};
    let mut w = Window::new();
    let clean = w.open("in/a.svg");
    let changed = w.drawn();
    threaded(&mut w.app);
    w.ctx = w.app.ui_ctx.clone().unwrap();
    let gate = Gate::default();
    let held = gate.clone();
    w.app.session.prefs.background_save = true;
    w.app.services.write_shared = Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
        if p.ends_with("held.vectorcraft") {
            held.wait();
        }
        vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string())
    }));
    let mut save = |name: &str| {
        let uid = w.drawn();
        let path = w.folder.path().join(name);
        let started = w.app.run("file.save", json!({"path": path})).unwrap();
        assert_eq!(started["background"], true, "{started}");
        (uid, path)
    };
    let (first, first_file) = save("out/first.vectorcraft");
    let (front, front_file) = save("out/held.vectorcraft");
    // A close that waits for the held save applies its result, so the document then has no file to write.
    gate.open_on_wait();

    let no = (codes::SAVING_PARAM, Desc::Code(codes::NO));
    for (uid, saving) in [(clean, None), (changed, Some(no)), (first, None)] {
        let params = std::iter::once((codes::DIRECT, by_id(uid))).chain(saving).collect();
        assert_eq!(w.ask(CLOSE, params), Ok(None));
        assert!(w.app.background.writes_for(front), "closing document {uid} waited for the save of another one");
    }
    assert!(first_file.exists());
    assert_eq!((w.uids(), w.front()), (vec![front], Some(front)));

    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(front))]), Ok(None));
    assert!(front_file.exists());
    assert!(w.uids().is_empty());
}

/// The person chose Close All and Save for a document whose file is still being written, and another one
/// has changes: a script's close of a third document leaves that Close All alone.
#[test]
fn close_leaves_a_close_all_in_progress_alone() {
    use crate::tests_background::{Gate, threaded};
    use craft::quit::CloseAnswer;
    use craft::ui::dialog::HostedUnsavedChangesDialog;
    let mut w = Window::new();
    let clean = w.open("in/a.svg");
    let saved = w.drawn();
    let file = w.file("out/mine.vectorcraft");
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(saved)), (codes::FILE_PARAM, file)]), Ok(None));
    w.draw();
    let changed = w.drawn();
    threaded(&mut w.app);
    w.ctx = w.app.ui_ctx.clone().unwrap();
    let gate = Gate::default();
    let held = gate.clone();
    w.app.session.prefs.background_save = true;
    w.app.services.write_shared = Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
        held.wait();
        vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string())
    }));
    w.app.run("file.closeAll", json!({})).unwrap();
    w.app.dialogs().unwrap().with(|h| {
        h.get_mut::<HostedUnsavedChangesDialog>().expect("the question about the first one").set_answer(CloseAnswer::Save);
        assert!(h.confirm::<HostedUnsavedChangesDialog>(&w.ctx));
    });
    // The save compares its file on another thread first.
    vectorcraft_testkit::wait_until("the write of the file", || {
        crate::testing::app_frame(&mut w.app, &w.ctx, egui::RawInput::default());
        w.app.background.running_for(saved)
    });
    w.app.menus.set_behind(false);
    gate.open_on_wait();

    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(clean))]), Ok(None));
    assert!(w.app.background.writes_for(saved), "the close waited for the save of another document");
    assert_eq!(w.uids(), [saved, changed]);

    // The Close All goes on with the last document once the file is written.
    gate.open();
    crate::background::wait_all(&mut w.app);
    unsaved::pump(&mut w.app, &w.ctx);
    assert_eq!(w.uids(), [changed]);
    assert!(w.app.dialogs().unwrap().with(|h| h.is_open::<HostedUnsavedChangesDialog>()), "it asks about the last one");
}

/// An unfinished drag in a document holds its queued export back: the document stays open until the export can
/// run, also with `saving no`.
#[test]
fn a_document_with_a_file_that_cannot_be_written_yet_stays_open() {
    use crate::background::{Kind, Waits, queue_for};
    let mut w = Window::new();
    let uid = w.open("in/a.svg");
    let front = w.open("in/b.svg");
    w.app.session.begin_interaction("Move").unwrap();
    let drag = w.app.session.active().unwrap().interaction.clone();
    w.app.session.cancel_interaction().unwrap();
    w.app.session.document_mut(uid).unwrap().interaction = drag;
    let exported = std::rc::Rc::new(std::cell::Cell::new(false));
    let ran = exported.clone();
    queue_for(&mut w.app, uid, Waits::Document, Kind::Export, String::new(), move |_| {
        ran.set(true);
        Ok(Value::Null)
    });
    let close = || vec![(codes::DIRECT, by_id(uid)), (codes::SAVING_PARAM, Desc::Code(codes::NO))];
    let error = w.ask(CLOSE, close()).unwrap_err();
    assert!(error.message.contains("waits to be written"), "{error:?}");
    assert_eq!((w.uids(), exported.get()), (vec![uid, front], false));

    w.app.session.document_mut(uid).unwrap().interaction = None;
    assert_eq!(w.ask(CLOSE, close()), Ok(None));
    assert_eq!((w.uids(), exported.get()), (vec![front], true));
}

/// A queued save of the front document opens its question while a script saves or exports another
/// document, or closes the document itself: the command fails, and the question keeps its own document
/// in front. Closing another document does not start the queued save.
#[test]
fn a_question_of_a_queued_save_keeps_its_document_in_front() {
    use crate::background::{Kind, Waits, queue_for};
    for event in [SAVE, EXPORT, CLOSE] {
        let mut w = Window::new();
        let asked = saved_behind(&mut w);
        let other = w.open("in/b.svg");
        w.app.run("document.activate", json!({"index": 0})).unwrap();
        assert_eq!(w.front(), Some(asked));
        queue_for(&mut w.app, asked, Waits::Document, Kind::Save, String::new(), |app| {
            crate::dialogs::confirm::ask(app, "Really?", "", "file.close", json!({}));
            Ok(Value::Null)
        });
        let (error, left) = if event == CLOSE {
            assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(other))]), Ok(None));
            assert!(crate::tests_picks::open_dialogs(&w.app).is_empty(), "the save still waits its turn");
            (w.ask(CLOSE, vec![(codes::DIRECT, by_id(asked))]), vec![asked])
        } else {
            (w.ask(event, vec![(codes::DIRECT, by_id(other)), (codes::FILE_PARAM, w.file("out/b.svg"))]), vec![asked, other])
        };
        let error = error.unwrap_err();
        assert!(error.message.contains("a dialog is open"), "{error:?}");
        assert_eq!((w.front(), w.uids()), (Some(asked), left));
        assert_eq!(crate::tests_picks::open_dialogs(&w.app).len(), 1, "the question stays");
    }
}

#[test]
fn an_unfinished_drag_is_not_written() {
    let mut w = Window::new();
    let uid = w.drawn();
    let write = |w: &mut Window, event| {
        let file = w.file("out/drag.svg");
        w.ask(event, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, file)])
    };
    w.app.session.begin_interaction("Move").unwrap();
    for event in [SAVE, EXPORT] {
        let error = write(&mut w, event).unwrap_err();
        assert!(error.message.contains("a drag goes on"), "{error:?}");
        assert!(!w.folder.path().join("out/drag.svg").exists());
    }
    w.app.session.cancel_interaction().unwrap();
    crate::dialogs::confirm::ask(&mut w.app, "Really?", "", "file.close", json!({}));
    assert!(write(&mut w, EXPORT).unwrap_err().message.contains("a dialog is open"));
    assert!(!w.folder.path().join("out/drag.svg").exists());
}

#[test]
fn a_file_the_window_is_reading_does_not_open_twice() {
    let mut w = Window::new();
    let path = w.folder.path().join("in/a.svg");
    crate::opening::start(&mut w.app, &path.to_string_lossy(), SVG.as_bytes().to_vec());
    let file = w.file("in/a.svg");
    let error = w.ask(OPEN, vec![(codes::DIRECT, file)]).unwrap_err();
    assert!(error.message.contains("already opening"), "{error:?}");
    assert!(w.uids().is_empty());
}

#[test]
fn a_file_with_a_new_time_and_the_same_contents_is_saved() {
    let mut w = Window::new();
    let uid = w.drawn();
    // Saves the document to `name`, puts a copy of that file in its place, edits the document and saves again.
    let saves_over_a_copy = |w: &mut Window, name: &str| {
        let file = w.file(name);
        assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, file)]), Ok(None), "{name}");
        let path = w.folder.path().join(name);
        let before = std::fs::read(&path).unwrap();
        let copy = w.folder.path().join("out/copy");
        std::fs::write(&copy, &before).unwrap();
        std::fs::rename(&copy, &path).unwrap();
        w.draw();
        assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid))]), Ok(None), "{name}");
        assert_ne!(std::fs::read(&path).unwrap(), before, "{name}");
    };
    // `out` is no read folder; the app compares the contents there all the same.
    saves_over_a_copy(&mut w, "out/unread.vectorcraft");
    let folder = w.folder.path().to_path_buf();
    w.app = w.app.with_automation_roots(AutomationRoots::new(&[&folder], &[&folder]).unwrap());
    saves_over_a_copy(&mut w, "out/synced.vectorcraft");
}

#[test]
fn a_file_another_program_changed_is_not_replaced() {
    let mut w = Window::new();
    let uid = w.drawn();
    let file = w.file("out/shared.svg");
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, file.clone())]), Ok(None));
    let path = w.folder.path().join("out/shared.svg");
    std::fs::write(&path, "another program's version").unwrap();
    w.draw();
    let yes = (codes::SAVING_PARAM, Desc::Code(codes::YES));
    // The same file by another path.
    let respelled = w.file("in/../out/shared.svg");
    let named = |file| vec![(codes::FILE_PARAM, file)];
    for (event, params) in [
        (SAVE, vec![]),
        (SAVE, named(file.clone())),
        (SAVE, named(respelled.clone())),
        (CLOSE, vec![yes]),
        (EXPORT, named(file)),
        (EXPORT, named(respelled)),
    ] {
        let error = w.ask(event, [vec![(codes::DIRECT, by_id(uid))], params].concat()).unwrap_err();
        assert!(error.message.contains("another program changed the file"), "{error:?}");
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "another program's version");
    let other = w.file("out/mine.svg");
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, other)]), Ok(None));
}

#[test]
fn exports_over_the_documents_file_are_the_apps_own_version() {
    let mut w = Window::new();
    let uid = w.drawn();
    let file = w.file("out/own.svg");
    let named = vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, file)];
    for event in [SAVE, EXPORT, EXPORT, SAVE] {
        assert_eq!(w.ask(event, named.clone()), Ok(None));
    }
}

#[test]
fn a_canceled_save_returns_an_event_error() {
    let mut w = Window::new();
    let uid = w.drawn();
    w.app.services.save_write = Some(std::sync::Arc::new(|_, _| Err(vectorcraft_engine::EngineError::Cancelled)));
    let name = "out/canceled.svg";
    let file = w.file(name);
    let reply = w.ask(SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, file)]);
    assert_eq!(number(reply), EventError::failed("").number);
    assert_eq!(w.app.ui.status, crate::io::save::SAVE_CANCELED);
    assert!(!w.folder.path().join(name).exists());
}

/// `save` writes the drawing without an SVG Source edit that can't be applied, and its error says so.
#[test]
fn a_save_without_the_svg_source_edit_is_an_error() {
    let mut w = Window::new();
    let uid = w.drawn();
    let path = w.folder.path().join("out/source.svg");
    let file = w.file("out/source.svg");
    w.app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
    crate::panels::svg_source::stage_draft_for_test(&mut w.app, |svg| svg.replace("</svg>", ""));
    let error = w.ask(SAVE, vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, file)]).unwrap_err();
    assert_eq!(error.message, SAVED_WITHOUT_DRAFT);
    assert!(path.exists(), "the drawing is saved");
    let yes = (codes::SAVING_PARAM, Desc::Code(codes::YES));
    let error = w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid)), yes]).unwrap_err();
    assert_eq!(error.message, SAVED_WITHOUT_DRAFT);
    assert_eq!(w.uids(), [uid], "the document stays open with the edit");
    assert!(w.app.ui.svg_source_editor.dirty_for(uid));
    crate::panels::svg_source::stage_draft_for_test(&mut w.app, |svg| svg.replace("L50 10", "L70 10"));
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid))]), Ok(None));
    assert!(!w.app.ui.svg_source_editor.dirty_for(uid), "the edit is in the saved drawing");
}

#[test]
fn a_save_that_would_ask_about_other_files_fails_and_leaves_no_question() {
    let mut w = Window::new();
    let uid = w.drawn();
    w.app.services.exists = Some(std::sync::Arc::new(|p: &str| Path::new(p).exists()));
    let own = w.folder.path().join("out/doc.vectorcraft");
    w.app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
    let ctx = w.ctx.clone();
    answer(&mut w.app, &ctx, "app.save", json!({"path": own, "separateArtboards": true, "wait": true})).unwrap();
    // The next save writes a file for the new artboard, whose name another file has.
    let taken = w.folder.path().join("out/doc-C.vectorcraft");
    std::fs::write(&taken, "other art").unwrap();
    w.app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 80, "name": "C"})).unwrap();
    let error = w.ask(SAVE, vec![(codes::DIRECT, by_id(uid))]).unwrap_err();
    assert!(error.message.contains("would replace files"), "{error:?}");
    assert!(crate::tests_picks::open_dialogs(&w.app).is_empty());
    assert_eq!(std::fs::read_to_string(&taken).unwrap(), "other art");
    std::fs::remove_file(&taken).unwrap();
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(uid))]), Ok(None), "the document can be saved again");
    assert!(taken.exists());
}

#[test]
fn save_writes_the_named_document_and_leaves_the_front_one_in_front() {
    let mut w = Window::new();
    let back = w.drawn();
    let front = w.open("in/a.svg");
    assert_eq!(number(w.ask(SAVE, vec![(codes::DIRECT, by_id(back))])), -1715, "it has no file yet");
    let file = w.file("out/new.vectorcraft");
    assert_eq!(w.ask(SAVE, vec![(codes::DIRECT, by_id(back)), (codes::FILE_PARAM, file)]), Ok(None));
    assert!(w.folder.path().join("out/new.vectorcraft").exists());
    assert_eq!(w.front(), Some(front));
    assert_eq!(w.get(property(codes::MODIFIED, by_id(back))), Ok(Some(Desc::Bool(false))));
    assert_eq!(w.get(property(codes::NAME, by_id(back))), Ok(Some(text("new.vectorcraft"))));

    // From then on it saves to that file, here through the `tell` block's object.
    w.app.session.set_active(0);
    w.draw();
    let answer = w.send(SAVE, vec![], by_id(back));
    poll(&mut w.app, &w.ctx);
    assert_eq!(answer.try_recv().unwrap(), Ok(None));
    assert_eq!(w.get(property(codes::MODIFIED, by_id(back))), Ok(Some(Desc::Bool(false))));

    let file = w.file("out/both.vectorcraft");
    assert_eq!(number(w.ask(SAVE, vec![(codes::DIRECT, every()), (codes::FILE_PARAM, file)])), -1715, "one file for two documents");
    assert_eq!(number(w.ask(SAVE, vec![])), -1715, "the application is not saved");
}

#[test]
fn a_file_that_opened_with_losses_is_not_replaced() {
    let mut w = Window::new();
    let uid = w.drawn();
    let path = w.folder.path().join("out/lossy.svg");
    std::fs::write(&path, SVG).unwrap();
    let doc = w.app.session.document_mut(uid).unwrap();
    doc.imported_from = Some(path.to_string_lossy().into_owned());
    doc.import_losses = vec!["hidden layers".into()];
    for event in [SAVE, EXPORT, CLOSE] {
        let error = w.ask(event, vec![(codes::DIRECT, nth(1)), (codes::FILE_PARAM, Desc::File(path.clone()))]).unwrap_err();
        assert!(error.message.contains("hidden layers"), "{error:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SVG);
        assert!(crate::tests_picks::open_dialogs(&w.app).is_empty(), "no question opens");
    }
}

#[test]
fn a_modified_document_closes_only_with_an_answer_about_its_changes() {
    let mut w = Window::new();
    let uid = w.drawn();
    let saving = |code: u32| (codes::SAVING_PARAM, Desc::Code(code));
    for params in [vec![], vec![saving(codes::ASK)]] {
        let params = [vec![(codes::DIRECT, by_id(uid))], params].concat();
        assert_eq!(number(w.ask(CLOSE, params)), -10000);
        assert!(crate::tests_picks::open_dialogs(&w.app).is_empty(), "no question opens");
    }
    assert_eq!(number(w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid)), saving(codes::YES)])), -1715, "it has no file to save to");
    assert_eq!(number(w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid)), saving(code(b"mayb"))])), -1700);
    let file = (codes::FILE_PARAM, w.file("out/closed.vectorcraft"));
    assert_eq!(number(w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid)), saving(codes::NO), file.clone()])), -1715);
    assert_eq!(w.uids(), [uid]);
    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid)), file]), Ok(None), "saving in means saving yes");
    assert!(w.folder.path().join("out/closed.vectorcraft").exists());
    assert!(w.uids().is_empty());
}

#[test]
fn closing_a_document_behind_the_front_one_keeps_the_front_one() {
    let mut w = Window::new();
    let modified = w.drawn();
    let clean = w.open("in/a.svg");
    let front = w.open("in/b.svg");
    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(modified)), (codes::SAVING_PARAM, Desc::Code(codes::NO))]), Ok(None));
    assert_eq!((w.uids(), w.front()), (vec![clean, front], Some(front)));
    assert!(w.app.session.closed_documents().is_empty(), "a document that a script closes is not listed for reopening");
    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, by_id(clean))]), Ok(None));
    assert_eq!((w.uids(), w.front()), (vec![front], Some(front)));
    assert_eq!(w.ask(CLOSE, vec![(codes::DIRECT, every())]), Ok(None));
    assert!(w.uids().is_empty());
}

#[test]
fn export_writes_a_copy_and_the_document_keeps_its_file() {
    let mut w = Window::new();
    let uid = w.open("in/a.svg");
    w.draw();
    let own = w.file("in/a.svg");
    let target = w.file("out/copy");
    let params = |format: Desc| vec![(codes::DIRECT, by_id(uid)), (codes::FILE_PARAM, target.clone()), (codes::FORMAT_PARAM, format)];
    assert_eq!(w.ask(EXPORT, params(text("pdf"))), Ok(None));
    assert!(std::fs::read(w.folder.path().join("out/copy")).unwrap().starts_with(b"%PDF"));
    assert_eq!(w.get(property(codes::FILE, by_id(uid))), Ok(Some(own)));
    assert_eq!(w.get(property(codes::MODIFIED, by_id(uid))), Ok(Some(Desc::Bool(true))));
    assert_eq!(number(w.ask(EXPORT, params(text("nosuch")))), -10000);
    assert_eq!(number(w.ask(EXPORT, params(Desc::Int(1)))), -1700);
    assert_eq!(number(w.ask(EXPORT, vec![(codes::DIRECT, by_id(uid))])), -1715);
}

/// Runs passes until `answer` comes, as the window's frames do while a script runs.
fn finish(w: &mut Window, answer: &Receiver<EventReply>) -> EventReply {
    for _ in 0..1000 {
        match answer.try_recv() {
            Ok(reply) => return reply,
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => panic!("the event was dropped without an answer"),
        }
        crate::script_runs::poll(&mut w.app);
        poll(&mut w.app, &w.ctx);
    }
    panic!("no answer after 1000 passes")
}

/// An AppleScript command waits for its script's alert, which opens after the update notice closes.
#[test]
fn do_script_alert_waits_behind_the_update_notice() {
    use crate::dialogs::script_run::ScriptNotice;

    let mut w = Window::new();
    show_update_notice(&mut w);
    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text("alert('Ready'); vc.log('Answered');"))], Desc::Missing);
    for _ in 0..1000 {
        crate::testing::app_frame(&mut w.app, &w.ctx, egui::RawInput::default());
        if w.app.session.script_dialog().is_some() {
            break;
        }
    }
    assert!(w.app.session.script_dialog().is_some());
    crate::testing::app_frame(&mut w.app, &w.ctx, egui::RawInput::default());
    let dialogs = w.app.dialogs().unwrap();
    assert!(w.app.only_update_notice_open());
    assert_eq!(crate::tests_picks::open_dialogs(&w.app).len(), 1);
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));

    crate::updates_ui::close_dialogs_for_test(&mut w.app);
    for _ in 0..1000 {
        crate::testing::app_frame(&mut w.app, &w.ctx, egui::RawInput::default());
        if dialogs.with(|host| host.is_open::<ScriptNotice>()) {
            break;
        }
    }
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    assert!(dialogs.with(|host| host.confirm::<ScriptNotice>(&w.ctx)));
    crate::testing::app_frame(&mut w.app, &w.ctx, egui::RawInput::default());
    assert_eq!(finish(&mut w, &answer), Ok(Some(text("Answered"))));
    assert!(!w.app.session.script_running());
}

#[test]
fn do_script_answers_with_what_the_script_wrote_when_it_ends() {
    let mut w = Window::new();
    let source = "vc.log('one'); $.writeln('two');";
    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text(source))], Desc::Missing);
    poll(&mut w.app, &w.ctx);
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty), "it runs over the next frames");
    // Other events are answered meanwhile, and a second script is refused.
    assert_eq!(w.get(property(codes::NAME, Desc::Missing)), Ok(Some(text("VectorCraft"))));
    assert_eq!(number(w.ask(DO_SCRIPT, vec![(codes::DIRECT, text("1"))])), -10000);
    assert_eq!(finish(&mut w, &answer), Ok(Some(text("one\ntwo"))));

    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text("var quiet = 1;"))], Desc::Missing);
    assert_eq!(finish(&mut w, &answer), Ok(None));

    // The console cuts a line this long.
    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text("vc.log(new Array(5000).join('x'))"))], Desc::Missing);
    let error = finish(&mut w, &answer).unwrap_err();
    assert!(error.message.contains("output is not complete"), "{error:?}");
}

/// A program that launches the app sends its first command while the startup scripts still run.
#[test]
fn an_event_waits_for_the_startup_scripts() {
    let mut w = Window::new();
    let scripts = w.folder.path().join("Startup Scripts");
    std::fs::create_dir(&scripts).unwrap();
    for name in ["a.jsx", "b.jsx"] {
        std::fs::write(scripts.join(name), "vc.log('ready');").unwrap();
    }
    w.app.session.attach_startup_scripts_dir(scripts);
    w.app.session.prefs.run_startup_scripts = true;
    crate::script_runs::run_at_launch(&mut w.app);
    assert!(w.app.session.script_running());
    let count = w.ask(COUNT, vec![(codes::CLASS_PARAM, Desc::Code(codes::DOCUMENT))]);
    assert_eq!(count, Ok(Some(Desc::Int(0))), "a command that only reads does not wait");
    let file = w.file("in/a.svg");
    let answer = w.send(OPEN, vec![(codes::DIRECT, file)], Desc::Missing);
    poll(&mut w.app, &w.ctx);
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    assert!(w.uids().is_empty());
    let opened = finish(&mut w, &answer);
    let uid = w.front().expect("the file is open");
    assert_eq!(opened, Ok(Some(by_id(uid))));
    assert!(!w.app.session.script_running(), "both scripts ran first");
}

#[test]
fn a_script_that_fails_or_cannot_be_read_gives_its_error() {
    let mut w = Window::new();
    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text("var a = 1;\nthrow new Error('no luck');"))], Desc::Missing);
    let error = finish(&mut w, &answer).unwrap_err();
    assert!(error.number == -10000 && error.message.contains("no luck") && error.message.contains("line 2"), "{error:?}");

    std::fs::write(w.folder.path().join("in/s.js"), "vc.log('file')").unwrap();
    std::fs::write(w.folder.path().join("outside/s.js"), "vc.log('file')").unwrap();
    let inside = w.file("in/s.js");
    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, inside)], Desc::Missing);
    assert_eq!(finish(&mut w, &answer), Ok(Some(text("file"))));
    let outside = w.file("outside/s.js");
    assert_eq!(number(w.ask(DO_SCRIPT, vec![(codes::DIRECT, outside)])), -10000);
    assert_eq!(number(w.ask(DO_SCRIPT, vec![(codes::DIRECT, Desc::Int(1))])), -1700);
    assert_eq!(number(w.ask(DO_SCRIPT, vec![])), -1715);
}

/// A script in `folder` of the window's folder that includes a file whose error holds that file's path.
fn failing_script(w: &Window, folder: &str) -> Desc {
    let folder = w.folder.path().join(folder);
    std::fs::write(folder.join("fails.jsxinc"), "throw new Error($.fileName);").unwrap();
    std::fs::write(folder.join("fails.js"), "#include \"fails.jsxinc\"").unwrap();
    Desc::File(folder.join("fails.js"))
}

/// Whether `error` holds the full path of a file in the window's folder.
fn names_the_folder(w: &Window, error: &EventError) -> bool {
    error.message.contains(w.folder.path().file_name().unwrap().to_str().unwrap())
}

/// The error of a script names its files in full only while they are still in a read folder when the script ends.
#[test]
fn a_script_error_follows_a_change_of_the_folders() {
    for narrowed in [false, true] {
        let mut w = Window::new();
        let script = failing_script(&w, "in");
        let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, script)], Desc::Missing);
        poll(&mut w.app, &w.ctx);
        if narrowed {
            let out = w.folder.path().join("out");
            w.app.set_automation_roots(AutomationRoots::new(&[&out], &[&out]).unwrap());
        }
        let error = finish(&mut w, &answer).unwrap_err();
        assert!(error.message.contains("fails.jsxinc") && names_the_folder(&w, &error) != narrowed, "{error:?}");
    }
}

#[test]
fn a_script_whose_result_is_replaced_or_no_longer_allowed_gives_an_error() {
    let mut w = Window::new();
    let start = |w: &mut Window| {
        let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text("vc.log('mine')"))], Desc::Missing);
        poll(&mut w.app, &w.ctx);
        answer
    };
    let answer = start(&mut w);
    assert!(w.app.session.script_abandon());
    w.app.run("script.run", json!({"source": "vc.log('other')"})).unwrap();
    poll(&mut w.app, &w.ctx);
    let error = answer.try_recv().expect("an answer while the other script runs").unwrap_err();
    assert!(error.message.contains("no longer available"), "{error:?}");
    assert!(w.app.session.script_abandon());

    let answer = start(&mut w);
    w.app.channel = None;
    assert_eq!(number(finish(&mut w, &answer)), -10004);
}

/// Turning Allow Agent Control off stops a script that an event started, also while it waits at a dialog of its own. What
/// it drew is undone, and the event gets the error of a window that other programs may not use.
#[test]
fn a_running_script_stops_when_other_programs_may_no_longer_use_the_window() {
    let mut w = Window::new();
    w.app.agents = Some(Box::new(allowed_agents(None)));
    w.drawn();
    let objects = |w: &Window| w.app.session.active().unwrap().doc.node_count();
    let before = objects(&w);
    let source = "vc.run('shape.rectangle', {x: 0, y: 0, width: 5, height: 5}); alert('drawn');";
    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text(source))], Desc::Missing);
    poll(&mut w.app, &w.ctx);
    for _ in 0..1000 {
        if w.app.session.script_dialog().is_some() {
            break;
        }
        crate::script_runs::poll(&mut w.app);
    }
    assert!(w.app.session.script_dialog().is_some(), "the script waits at its alert");

    w.app.run("prefs.agents", json!({"allowAgentControl": false})).unwrap();
    // The control channel of this window is the test's own, so the agents' link does not close it.
    w.app.channel = None;
    assert_eq!(number(finish(&mut w, &answer)), -10004);
    assert!(!w.app.session.script_running());
    assert_eq!(objects(&w), before, "what the script drew is undone");
}

/// While the app is not ready, a fixed number of events wait, and the ones that come after them get an error at once. A
/// ready app runs every event that came.
#[test]
fn a_fixed_number_of_events_wait_for_the_app() {
    let mut w = Window::new();
    let name = || vec![(codes::DIRECT, property(codes::NAME, Desc::Missing))];
    w.app.menus.set_behind(true);
    let answers: Vec<_> = (0..MAX_WAITING + 2).map(|_| w.send(GET, name(), Desc::Missing)).collect();
    poll(&mut w.app, &w.ctx);
    let (waiting, refused) = answers.split_at(MAX_WAITING);
    assert_eq!(refused.len(), 2);
    for answer in refused {
        assert_eq!(answer.try_recv(), Ok(Err(EventError::too_many())));
    }
    for answer in waiting {
        assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    }
    w.app.menus.set_behind(false);
    let more: Vec<_> = (0..MAX_WAITING + 2).map(|_| w.send(GET, name(), Desc::Missing)).collect();
    poll(&mut w.app, &w.ctx);
    for answer in waiting.iter().chain(&more) {
        assert_eq!(answer.try_recv(), Ok(Ok(Some(text("VectorCraft")))));
    }
}

#[test]
fn an_event_waits_for_the_menus_and_gives_up_after_a_minute() {
    let mut w = Window::new();
    w.app.now_override = Some(0.0);
    let first = w.send(GET, vec![(codes::DIRECT, property(codes::NAME, Desc::Missing))], Desc::Missing);
    w.app.menus.set_behind(true);
    poll(&mut w.app, &w.ctx);
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
    w.app.menus.set_behind(false);
    poll(&mut w.app, &w.ctx);
    assert_eq!(first.try_recv().unwrap(), Ok(Some(text("VectorCraft"))));

    let second = w.send(GET, vec![(codes::DIRECT, property(codes::NAME, Desc::Missing))], Desc::Missing);
    w.app.menus.set_behind(true);
    poll(&mut w.app, &w.ctx);
    w.app.now_override = Some(WAIT.as_secs_f64());
    poll(&mut w.app, &w.ctx);
    assert_eq!(number(second.try_recv().unwrap()), -10000);
}

#[test]
fn an_event_whose_minute_ended_does_not_run_when_the_app_becomes_ready() {
    let mut w = Window::new();
    w.app.now_override = Some(0.0);
    w.app.menus.set_behind(true);
    let file = w.file("in/a.svg");
    let answer = w.send(OPEN, vec![(codes::DIRECT, file)], Desc::Missing);
    poll(&mut w.app, &w.ctx);
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    w.app.now_override = Some(WAIT.as_secs_f64());
    w.app.menus.set_behind(false);
    poll(&mut w.app, &w.ctx);
    assert_eq!(number(answer.try_recv().unwrap()), -10000);
    assert!(w.uids().is_empty(), "the late command opened its file");
}

#[test]
fn the_minute_starts_when_the_event_arrives_and_not_when_the_app_takes_it() {
    let mut w = Window::new();
    w.app.now_override = Some(0.0);
    let file = w.file("in/a.svg");
    let answer = w.send(OPEN, vec![(codes::DIRECT, file)], Desc::Missing);
    // The app draws its first frame a minute later.
    w.app.now_override = Some(WAIT.as_secs_f64());
    poll(&mut w.app, &w.ctx);
    assert_eq!(number(answer.try_recv().unwrap()), -10000);
    assert!(w.uids().is_empty(), "the late command opened its file");
}

#[test]
fn events_that_arrive_together_give_up_together() {
    let mut w = Window::new();
    w.app.now_override = Some(0.0);
    w.app.menus.set_behind(true);
    let name = || vec![(codes::DIRECT, property(codes::NAME, Desc::Missing))];
    let together = [w.send(GET, name(), Desc::Missing), w.send(GET, name(), Desc::Missing)];
    poll(&mut w.app, &w.ctx);
    w.app.now_override = Some(WAIT.as_secs_f64() / 2.0);
    let later = w.send(GET, name(), Desc::Missing);
    poll(&mut w.app, &w.ctx);
    w.app.now_override = Some(WAIT.as_secs_f64());
    poll(&mut w.app, &w.ctx);
    for answer in together {
        assert_eq!(number(answer.try_recv().unwrap()), -10000);
    }
    assert_eq!(later.try_recv(), Err(TryRecvError::Empty));
    w.app.menus.set_behind(false);
    poll(&mut w.app, &w.ctx);
    assert_eq!(later.try_recv().unwrap(), Ok(Some(text("VectorCraft"))));
}

/// Asserts that the events that open a document, close document `back` or write document `front` fail with `why`, and that
/// the documents stay as they are.
fn documents_stay(w: &mut Window, (back, front): (u64, u64), why: &EngineError) {
    let no = (codes::SAVING_PARAM, Desc::Code(codes::NO));
    let to = (codes::FILE_PARAM, w.file("out/half.svg"));
    for (event, params) in [
        (OPEN, vec![(codes::DIRECT, w.file("in/a.svg"))]),
        (CLOSE, vec![(codes::DIRECT, by_id(back)), no]),
        (SAVE, vec![(codes::DIRECT, by_id(front)), to.clone()]),
        (EXPORT, vec![(codes::DIRECT, by_id(front)), to]),
    ] {
        let error = w.ask(event, params).unwrap_err();
        assert_eq!(error.message, why.to_string());
    }
    assert_eq!((w.uids(), w.front()), (vec![back, front], Some(front)));
    assert!(!w.folder.path().join("out/half.svg").exists());
}

#[test]
fn documents_stay_as_they_are_while_a_script_sleeps() {
    let mut w = Window::new();
    let back = w.drawn();
    let front = w.open("in/b.svg");
    let answer = w.send(DO_SCRIPT, vec![(codes::DIRECT, text("while (true) $.sleep(1000);"))], Desc::Missing);
    poll(&mut w.app, &w.ctx);
    crate::script_runs::poll(&mut w.app);
    assert!(w.app.session.script_running());
    documents_stay(&mut w, (back, front), &EngineError::Busy);
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty), "the script still runs");
    assert!(w.app.session.script_abandon());
}

/// The run of a filter that calls commands holds the documents, as a running script does.
#[test]
fn documents_stay_as_they_are_while_a_plugin_run_holds_them() {
    use vectorcraft_engine::cmd::plugin::FilterRun;

    let mut w = Window::new();
    let back = w.drawn();
    let front = w.open("in/b.svg");
    let id = "test.ui.appleevents.held";
    w.app.session.allow_plugin_grants_from_requests();
    crate::tests::plugin_runs::install_calling(&mut w.app, id, "select.all", "{}", r#"{"objects":[]}"#);
    FilterRun::begin_calls(&mut w.app.session, "plugin.run", &json!({"id": id})).unwrap();
    documents_stay(&mut w, (back, front), &EngineError::PluginBusy);
    assert!(w.app.session.plugin_calls_open() && w.app.session.in_interaction(), "the run goes on");
    w.app.session.end_plugin_calls();
    w.app.run("plugin.remove", json!({"id": id})).unwrap();
}

#[test]
fn an_unknown_command_or_parameter_is_an_error() {
    let mut w = Window::new();
    let uid = w.open("in/a.svg");
    assert_eq!(number(w.ask((b"core", b"setd"), vec![(codes::DIRECT, by_id(uid))])), -1708);
    let format = (codes::FORMAT_PARAM, text("pdf"));
    assert_eq!(number(w.ask(CLOSE, vec![(codes::DIRECT, by_id(uid)), format])), -1715);
    assert_eq!(w.uids(), [uid], "it did not close");
}

/// The dictionary offers the commands the app answers and no others, each with the parameters it takes.
#[test]
fn the_dictionary_names_the_events_and_parameters_the_app_reads() {
    let code_of = |tag: &str| tag.split("code=\"").nth(1).and_then(|rest| rest.split('"').next()).expect("a code").to_owned();
    let mut w = Window::new();
    let mut commands = Vec::new();
    for command in DICTIONARY.split("<command ").skip(1) {
        let command = command.split("</command>").next().unwrap();
        let event = code_of(command);
        let (class, id) = event.as_bytes().split_at(4);
        for parameter in command.split("<parameter ").skip(1) {
            let key = code_of(parameter);
            let params = vec![(code(key.as_bytes().try_into().unwrap()), Desc::Other(0))];
            let error = w.ask((class.try_into().unwrap(), id.try_into().unwrap()), params).unwrap_err();
            assert!(!error.message.contains("does not take the parameter"), "{event} {key}: {error:?}");
        }
        commands.push(event);
    }
    let mut events: Vec<String> = EVENTS.iter().map(|(class, id)| shown(*class) + &shown(*id)).collect();
    commands.sort_unstable();
    events.sort_unstable();
    assert_eq!(commands, events);
}
