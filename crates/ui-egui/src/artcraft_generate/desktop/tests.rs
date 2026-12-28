//! Window › Generate Image, over a stand-in for the picture service and one for the shared sign-in. Nothing here asks the
//! live service, the browser or this computer's password storage.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use craft::artcraft_account::generate::SaveProblem;
use craft::artcraft_account::{AccountConfig, ArtCraftAccount, Clock, SavedSignIn, SignInStore};
use craft::artcraft_ui::{AccountName, Installation, ModelKey, SignedOut};
use craft::quit::CloseAnswer;
use craft::ui::dialog::HostedUnsavedChangesDialog;
use craft::ui::shell::embed::CloseDecision;
use egui::accesskit::{Action, ActionRequest, NodeId, Role, TreeId, TreeUpdate};
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session as Engine;

use super::*;
use crate::Services;
use crate::artcraft_account::{ArtCraftHost, ListedAccount, SharedSignIn};

impl Runtime {
    /// As while a request for a picture is on its way.
    pub(crate) fn set_sending(&mut self) {
        self.sending = 1;
    }

    /// What stops a request that has not gone out.
    pub(crate) fn unsent(&self) -> CancelToken {
        self.unsent.clone()
    }

    /// The description in the panel.
    pub(crate) fn description(&mut self) -> &mut String {
        &mut self.draft.description
    }
}

const SESSION: &str = "needle-session.signed_value";
const DESCRIPTION: &str = "A red fox in the snow";
const CHECK: &str = "/v1/session";
const CREDITS: &str = "/v1/credits/namespace/artcraft";
const MODELS: &str = "/v1/omni_gen/models/image?catalog_version=3";
const COST: &str = "/v1/omni_gen/cost/image";
const GENERATE: &str = "/v1/omni_gen/generate/image";
const JOB: &str = "/v1/jobs/job/needle_job";
const PRIVATE: &str = "/v1/media_files/visibility/needle_media";
const RECENT: &str = "/v1/jobs/session";
const FILE: &str = "/needle/file.png";

/// A broken test ends after nothing was reported for this long instead of never. Every report starts it anew.
const GIVE_UP: Duration = Duration::from_secs(120);
/// A broken test whose window keeps asking for frames ends after drawing them this many times.
const MOST_ROUNDS: usize = 10_000;

/// An answer: its status and its body. `None` cuts the connection.
type Reply = Option<(u16, Vec<u8>)>;

fn ok(body: &Value) -> Reply {
    Some((200, body.to_string().into_bytes()))
}

/// The state of the one job.
fn job(status: &Value, result: &Value) -> Reply {
    ok(&json!({"success": true, "state": {"job_token": "needle_job", "status": status, "maybe_result": result}}))
}

fn failed() -> Reply {
    job(&json!({"status": "complete_failure", "progress_percentage": 0}), &Value::Null)
}

fn picture() -> Vec<u8> {
    let mut png = Vec::new();
    let pixels = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba([(x * 4) as u8, (y * 4) as u8, 160, 255]));
    pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

/// The files in `folder` and below it.
fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().map(|entry| entry.unwrap().path()) {
        if entry.is_dir() { found.extend(files_in(&entry)) } else { found.push(entry) }
    }
    found
}

/// The stand-in service on a free port of this computer.
struct Service {
    address: String,
    folder: tempfile::TempDir,
    /// The path and the body of every request.
    asked: Mutex<Vec<(String, String)>>,
    /// The next request for a path waits for its answer here.
    held: Mutex<Vec<(&'static str, Receiver<Reply>)>>,
    price: Mutex<u64>,
    /// The stages of the records on the disk when a paid request came.
    stages: Mutex<Vec<String>>,
    /// The window that is woken when a request comes.
    window: Mutex<Option<Context>>,
}

impl Service {
    fn start() -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let service = Arc::new(Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            folder: tempfile::tempdir().unwrap(),
            asked: Mutex::default(),
            held: Mutex::default(),
            price: Mutex::new(5),
            stages: Mutex::default(),
            window: Mutex::default(),
        });
        let answers = Arc::downgrade(&service);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Some(service) = answers.upgrade() else { return };
                std::thread::spawn(move || service.serve(stream));
            }
        });
        service
    }

    fn folders(&self) -> Folders {
        Folders { records: self.folder.path().join("records"), pictures: self.folder.path().join("pictures") }
    }

    /// Holds the next request for `path` until the test sends its answer.
    fn hold(&self, path: &'static str) -> Sender<Reply> {
        let (send, held) = channel();
        self.held.lock().unwrap().push((path, held));
        send
    }

    fn bodies(&self, path: &str) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter(|(asked, _)| asked == path).map(|(_, body)| body.clone()).collect()
    }

    fn count(&self, path: &str) -> usize {
        self.bodies(path).len()
    }

    fn total(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    /// The saved pictures.
    fn pictures(&self) -> Vec<PathBuf> {
        files_in(&self.folders().pictures)
    }

    /// The file of the one record, and what it holds.
    #[track_caller]
    fn record(&self) -> (PathBuf, Value) {
        let read = |file: PathBuf| {
            let record: Value = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
            (record["description"] == DESCRIPTION).then_some((file, record))
        };
        files_in(&self.folders().records).into_iter().find_map(read).expect("the record")
    }

    /// Waits until no thread holds the one record. The library's thread can hold it after the app stopped waiting for it.
    #[track_caller]
    fn wait_for_record(&self) {
        let lock = std::fs::File::create(self.record().0.with_extension("lock")).unwrap();
        let (send, free) = channel();
        std::thread::spawn(move || {
            let locked = lock.lock();
            // The next one to work on the record needs the lock.
            drop(lock);
            let _ = send.send(locked);
        });
        free.recv_timeout(GIVE_UP).expect("the record is free").unwrap();
    }

    fn note_stages(&self) {
        for file in files_in(&self.folders().records) {
            let record = std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            if let Some(stage) = record.as_ref().and_then(|record| record["stage"].as_str()) {
                self.stages.lock().unwrap().push(stage.to_owned());
            }
        }
    }

    fn usual(&self, path: &str) -> Reply {
        match path {
            CHECK => ok(&json!({"success": true, "logged_in": true, "user": {"user_token": "user_1", "username": "mira"}})),
            CREDITS => ok(&json!({"success": true, "free_credits": 0, "monthly_credits": 312, "banked_credits": 200, "sum_total_credits": 512})),
            MODELS => ok(&json!({"success": true, "providers": [], "models": [{
                "model": "nano_banana_3", "full_name": "Three", "text_prompt_supported": true,
                "aspect_ratio_options": ["square", "wide_sixteen_by_nine"], "aspect_ratio_default": "square",
                "resolution_options": ["one_k", "two_k"], "resolution_default": "one_k",
            }]})),
            COST => ok(&json!({"success": true, "cost_in_credits": *self.price.lock().unwrap(), "is_free": false, "is_unlimited": false})),
            GENERATE => ok(&json!({"success": true, "inference_job_token": "needle_job"})),
            JOB => {
                let links = json!({"cdn_url": format!("{}{FILE}", self.address)});
                let media = json!({"entity_type": "media_file", "entity_token": "needle_media", "media_links": links});
                job(&json!({"status": "complete_success", "progress_percentage": 100}), &media)
            }
            FILE => Some((200, picture())),
            PRIVATE => ok(&json!({"success": true})),
            RECENT => ok(&json!({"success": true, "jobs": []})),
            _ => Some((404, json!({"success": false}).to_string().into_bytes())),
        }
    }

    /// Answers one request. A client that goes away early is not a fault.
    fn serve(&self, mut stream: TcpStream) -> Option<()> {
        stream.set_read_timeout(Some(GIVE_UP)).ok()?;
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).ok()?;
        let length = head.lines().filter_map(|line| line.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("content-length"));
        let mut body = vec![0; length.and_then(|(_, length)| length.trim().parse().ok()).unwrap_or(0)];
        stream.read_exact(&mut body).ok()?;
        let path = head.split(' ').nth(1)?.to_owned();
        if path == GENERATE {
            self.note_stages();
        }
        self.asked.lock().unwrap().push((path.clone(), String::from_utf8(body).ok()?));
        if let Some(window) = &*self.window.lock().unwrap() {
            window.request_repaint();
        }
        let held = {
            let mut held = self.held.lock().unwrap();
            held.iter().position(|(at, _)| *at == path).map(|at| held.remove(at).1)
        };
        let (status, body) = held.map_or_else(|| self.usual(&path), |held| held.recv().unwrap_or(None))?;
        let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        stream.write_all(&[head.into_bytes(), body].concat()).ok()
    }
}

impl Drop for Service {
    /// Wakes the thread that listens, which ends without the service.
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.address.trim_start_matches("http://"));
    }
}

/// Time that moves only when the account code pauses, on a date that stands still: an approval does not grow too old while
/// a test holds an answer back. The app saves a permission by the computer's date, so one that ends is not in force yet on
/// this date.
struct TestClock(Mutex<Duration>, SystemTime);

impl Default for TestClock {
    fn default() -> Self {
        Self(Mutex::default(), SystemTime::now())
    }
}

impl Clock for TestClock {
    fn now(&self) -> Duration {
        *self.0.lock().unwrap()
    }

    fn date(&self) -> SystemTime {
        self.1
    }

    fn pause(&self, time: Duration, cancel: Option<&CancelToken>) {
        if !cancel.is_some_and(CancelToken::is_cancelled) {
            *self.0.lock().unwrap() += time;
        }
    }
}

/// The stand-in for the shared sign-in.
struct Kept(Mutex<Option<SavedSignIn>>);

impl Kept {
    /// Signed in as mira.
    fn mira() -> Self {
        Self(Mutex::new(Some(SavedSignIn::new(Person::new("user_1", "mira"), Secret::new(SESSION)))))
    }
}

impl SignInStore for Kept {
    fn get(&self) -> Result<Option<SavedSignIn>, Error> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn set(&self, saved: &SavedSignIn) -> Result<(), Error> {
        *self.0.lock().unwrap() = Some(saved.clone());
        Ok(())
    }

    fn delete(&self) -> Result<(), Error> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }

    fn exclusive(&self, work: &mut dyn FnMut()) -> Result<(), Error> {
        work();
        Ok(())
    }
}

impl SharedSignIn for Kept {
    fn usable(&self) -> Result<(), Error> {
        Ok(())
    }

    fn listed(&self) -> Result<Option<ListedAccount>, Error> {
        let listed = |saved: &SavedSignIn| ListedAccount { id: saved.account.id.clone(), name: saved.account.username.clone(), sign_in: 0 };
        Ok(self.0.lock().unwrap().as_ref().map(listed))
    }
}

fn artcraft_at(address: &str, kept: Kept, folders: Option<Folders>) -> ArtCraftHost {
    let mut config = AccountConfig::new(address.to_owned());
    config.clock = Arc::new(TestClock::default());
    // An answer that a test holds back never comes too late, also on a slow computer.
    config.request_timeout = Duration::from_secs(3600);
    ArtCraftHost {
        account: ArtCraftAccount::new(config).unwrap(),
        store: Arc::new(kept),
        open_page: Arc::new(|_| false),
        installation: Installation::Shared,
        folders,
    }
}

/// Gives `app` an account whose panel shows the form, for tests of every panel. Nobody answers at the service's address,
/// and nobody's sign-in is kept, so nothing is asked.
pub(crate) fn open_sample(app: &mut VectorcraftApp) {
    app.services.artcraft = Some(artcraft_at("http://127.0.0.1:9", Kept(Mutex::default()), None));
    app.artcraft_account.account = Some(Account::SignedIn(SignedIn::new(AccountName::new("mira").unwrap(), Balance::Known(512))));
}

/// The app with its stand-ins.
struct Rig {
    app: VectorcraftApp,
    service: Arc<Service>,
    /// Says that a thread or the interface asked for another frame.
    woken: Receiver<()>,
}

impl Rig {
    /// The app after a start, with mira signed in at `service` and the panel closed.
    fn started(service: Arc<Service>) -> Self {
        let artcraft = artcraft_at(&service.address, Kept::mira(), Some(service.folders()));
        let services = Services { artcraft: Some(artcraft), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Engine::new(), services));
        app.now_override = Some(0.0);
        let ctx = app.ui_ctx.clone().unwrap();
        let (wake, woken) = channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = wake.send(());
        });
        *service.window.lock().unwrap() = Some(ctx);
        Self { app, service, woken }
    }

    /// With a drawing, a description in the open panel and its price on Generate.
    fn ready() -> Self {
        let mut rig = Self::started(Service::start());
        rig.app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        rig.app.run("window.panel", json!({"panel": ID})).unwrap();
        rig.app.artcraft_generate.draft.description = DESCRIPTION.to_owned();
        rig.see("Generate for 5 credits");
        rig
    }

    /// With a picture being made, whose state the returned sender answers for.
    fn making() -> (Self, Sender<Reply>) {
        let mut rig = Self::ready();
        let state = rig.service.hold(JOB);
        rig.click("Generate for 5 credits");
        rig.click("Send for 5 credits");
        rig.see("Making your picture...");
        // The panel says so from before the request goes out. The answer has the list read again.
        rig.until("the row", |rig| {
            let runtime = &rig.app.artcraft_generate;
            let open = runtime.open.as_ref().unwrap();
            runtime.sending == 0 && open.readings == 0 && !open.list.jobs.is_empty()
        });
        (rig, state)
    }

    /// Ends the work on the picture that [`Self::making`] left waiting for `state`, as the end of the app does.
    #[track_caller]
    fn work_ends(&mut self, state: Sender<Reply>) {
        // The thread has the record from before it asks.
        self.until("the question", |rig| rig.service.count(JOB) > 0);
        self.app.artcraft_generate.work.cancel();
        drop(state);
        // A canceled work has the list read again.
        self.until("the end of the work", |rig| {
            finishing(&rig.app) == 0 && rig.app.artcraft_generate.open.as_ref().is_some_and(|open| open.readings == 0)
        });
        self.service.wait_for_record();
    }

    /// One frame of the whole app, `later` seconds after the one before.
    fn frame(&mut self, later: f64, events: Vec<Event>) -> TreeUpdate {
        let ctx = self.app.ui_ctx.clone().unwrap();
        self.app.now_override = Some(self.app.now() + later);
        // The buttons that wait before they take a press count only in a window that reports its place and the focus.
        let place = Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 1000.0));
        let window = egui::ViewportInfo { focused: Some(true), inner_rect: Some(place), ..Default::default() };
        let raw = RawInput {
            viewports: std::iter::once((egui::ViewportId::ROOT, window)).collect(),
            events,
            time: Some(ctx.input(|input| input.time) + later),
            screen_rect: Some(place),
            focused: true,
            ..Default::default()
        };
        let out = crate::testing::part_frame(&mut self.app, &ctx, raw, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
        out.platform_output.accesskit_update.unwrap()
    }

    /// Frames until the layout holds still.
    fn settle(&mut self) -> TreeUpdate {
        for _ in 0..5 {
            self.frame(0.1, vec![]);
        }
        self.frame(0.1, vec![])
    }

    /// Runs the app until `done`, one report of a thread or a request at a time.
    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..MOST_ROUNDS {
            self.settle();
            if done(self) {
                return;
            }
            if self.woken.recv_timeout(GIVE_UP).is_err() {
                break;
            }
            while self.woken.try_recv().is_ok() {}
        }
        panic!("{what} never came: {:?}", self.words());
    }

    /// Moves the app's clock to the planned look, which the frames of [`Self::until`] would reach one step at a time.
    #[track_caller]
    fn look_is_due(&mut self) {
        let due = self.app.artcraft_generate.next_look.expect("a look is planned");
        self.app.now_override = Some(due.max(self.app.now()));
    }

    fn words(&mut self) -> Vec<String> {
        named(&self.settle()).into_iter().map(|(_, _, name, _)| name).collect()
    }

    fn says(&mut self, part: &str) -> bool {
        self.words().iter().any(|name| name.contains(part))
    }

    /// Waits until the window says `part`.
    #[track_caller]
    fn see(&mut self, part: &str) {
        self.until(part, |rig| rig.says(part));
    }

    /// The buttons named `name` that are not scrolled out of view, in the order they are drawn: one in a dialog comes after
    /// what it covers.
    #[track_caller]
    fn buttons(&mut self, name: &str) -> Vec<(NodeId, Pos2)> {
        let tree = self.settle();
        let has_height = |node: &egui::accesskit::Node| node.bounds().is_some_and(|bounds| bounds.y1 > bounds.y0);
        let shown: BTreeSet<_> = tree.nodes.iter().filter(|(_, node)| has_height(node)).map(|(id, _)| *id).collect();
        let found = named(&tree).into_iter().filter(|(id, role, label, _)| *role == Role::Button && label == name && shown.contains(id));
        let found: Vec<_> = found.collect();
        assert!(!found.is_empty(), "no button is named `{name}`: {:?}", self.words());
        found.into_iter().map(|(id, _, _, at)| (id, at)).collect()
    }

    /// The person's own click on the last button named `name`.
    #[track_caller]
    fn click(&mut self, name: &str) {
        self.click_where(&format!("the button `{name}`"), |rig| rig.buttons(name).last().unwrap().1);
    }

    /// The person's own click at the place that `find` gives for `what`, once it holds still under the pointer: news of a
    /// thread can move a control.
    #[track_caller]
    fn click_where(&mut self, what: &str, find: impl Fn(&mut Self) -> Pos2) {
        let mut at = find(self);
        for _ in 0..20 {
            // Past the moment in which a new button takes no press.
            self.frame(2.0, vec![Event::PointerMoved(at)]);
            self.settle();
            let now = find(self);
            if now == at {
                return self.press(at);
            }
            at = now;
        }
        panic!("{what} never held still");
    }

    fn press(&mut self, at: Pos2) {
        for pressed in [true, false] {
            self.frame(0.05, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        self.settle();
    }

    /// A screen reader's press of the button named `name`.
    #[track_caller]
    fn screen_reader_click(&mut self, name: &str) {
        self.frame(2.0, vec![]);
        let target_node = self.buttons(name).last().unwrap().0;
        let press = ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node, data: None };
        self.frame(0.1, vec![Event::AccessKitActionRequest(press)]);
        self.settle();
    }

    /// The answer to the control request `method`.
    fn control(&mut self, method: &str, params: Value) -> craft::automation::Reply {
        let ctx = self.app.ui_ctx.clone().unwrap();
        let (request, _reply) = craft::automation::ControlRequest::new(method, params);
        let reply = crate::control::handle(&mut self.app, &ctx, &request);
        self.settle();
        reply
    }

    /// An agent's click on the button named `name`, by its name and by its place.
    #[track_caller]
    fn agent_click(&mut self, name: &str) {
        self.frame(2.0, vec![]);
        let at = self.buttons(name).last().unwrap().1;
        let _ = self.control("ui.click", json!({"control": {"name": name}}));
        let _ = self.control("ui.click", json!({"x": at.x, "y": at.y}));
    }

    fn undo_steps(&self) -> usize {
        self.app.session.active().unwrap().history.undo.len()
    }

    /// The name of each image in the active drawing, and whether it is embedded.
    fn images(&self) -> Vec<(Option<String>, bool)> {
        let mut found = Vec::new();
        self.app.session.active().unwrap().doc.walk(|node| {
            if let NodeKind::Image(image) = &node.kind {
                found.push((node.name.clone(), image.link.is_none()));
            }
        });
        found
    }

    fn quits(&self) -> bool {
        self.app.ui.status == "quit"
    }
}

/// The controls on screen, in the order they are drawn: the role and the name of each, and where it is.
fn named(tree: &TreeUpdate) -> Vec<(NodeId, Role, String, Pos2)> {
    let of = |id: NodeId, node: &egui::accesskit::Node| {
        let bounds = node.bounds()?;
        let name = node.label().or_else(|| node.value())?.trim().to_owned();
        Some((id, node.role(), name, Pos2::new((bounds.x0 + bounds.x1) as f32 * 0.5, (bounds.y0 + bounds.y1) as f32 * 0.5)))
    };
    // The list of the nodes has no order of its own.
    let nodes: BTreeMap<_, _> = tree.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let mut next = vec![tree.tree.as_ref().expect("the whole tree").root];
    let mut found = Vec::new();
    while let Some(id) = next.pop() {
        if let Some(node) = nodes.get(&id) {
            found.extend(of(id, node));
            next.extend(node.children().iter().rev());
        }
    }
    found
}

#[test]
fn one_press_sends_one_request_and_the_saved_picture_is_placed_in_one_step() {
    let mut rig = Rig::ready();
    let asked = rig.service.count(CHECK);
    let (session, state) = (rig.service.hold(CHECK), rig.service.hold(JOB));
    rig.click("Generate for 5 credits");
    assert!(rig.says("Send to ArtCraft?"));
    assert_eq!(rig.service.count(GENERATE), 0, "the person has not answered yet");
    rig.click("Send for 5 credits");
    rig.until("the question about the session", |rig| rig.service.count(CHECK) == asked + 1);
    assert!(rig.says("Making your picture..."));
    assert_eq!(rig.service.count(GENERATE), 0, "the app still asks whose session it is");
    session.send(rig.service.usual(CHECK)).unwrap();
    rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
    assert_eq!(*rig.service.stages.lock().unwrap(), ["sending"], "the record is on the disk before the request");
    let sent = rig.service.bodies(GENERATE);
    let sent: Value = serde_json::from_str(&sent[0]).unwrap();
    assert_eq!(sent["prompt"], DESCRIPTION);

    state.send(rig.service.usual(JOB)).unwrap();
    rig.see("Your picture is ready.");
    assert_eq!(rig.service.pictures().len(), 1);
    assert_eq!(rig.service.count(PRIVATE), 1);
    assert!(rig.images().is_empty(), "it is placed only when the person asks");
    let before = rig.undo_steps();
    // The balance that is read again changes the line above the button.
    rig.until("the balance", |rig| rig.app.artcraft_account.balance_is_current());
    rig.see("You have 512 left.");
    rig.click_where("Place", |rig| rig.buttons("Place")[0].1);
    rig.until("the placed picture", |rig| !rig.images().is_empty());
    assert_eq!(rig.images(), [(Some("Picture.png".to_owned()), true)]);
    assert_eq!(rig.undo_steps(), before + 1);
    assert_eq!(rig.service.count(GENERATE), 1);
}

#[test]
fn a_price_that_changed_is_shown_and_nothing_is_sent() {
    let mut rig = Rig::ready();
    rig.click("Generate for 5 credits");
    *rig.service.price.lock().unwrap() = 6;
    rig.click("Send for 5 credits");
    rig.see("Generate for 6 credits");
    assert_eq!(rig.service.count(GENERATE), 0);
}

/// The settings can change and change back while a price is asked for.
#[test]
fn only_the_answer_to_the_last_question_about_the_price_counts() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let hold = rig.service.hold(COST);
    read_price(&mut rig.app, &ctx);
    let first = rig.app.artcraft_generate.open.as_ref().unwrap().pricing.unwrap();
    take_price(&mut rig.app, &ctx, first - 1, Err(lost()));
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert!(open.pricing == Some(first) && matches!(open.price, Price::Checking));
    hold.send(rig.service.usual(COST)).unwrap();
    rig.see("Generate for 5 credits");
}

/// A paid picture is not left until the next start because its record could not be read once.
#[test]
fn records_that_do_not_open_behind_a_closed_panel_are_opened_again() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.run("window.panel.close", json!({"panel": ID})).unwrap();
    rig.settle();
    let runtime = &mut rig.app.artcraft_generate;
    (runtime.open, runtime.next_look, runtime.looks) = (None, None, 0);
    let news = News::Opened(Box::new(Err(lost())));
    let opening = runtime.opening;
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    assert!(rig.app.artcraft_generate.next_look.is_some());
    rig.until("the records", |rig| {
        rig.frame(RECORD_PAUSE.as_secs_f64(), vec![]);
        rig.app.artcraft_generate.open.as_ref().is_some_and(|open| open.list.jobs.len() == 1)
    });
    assert!(rig.app.artcraft_generate.trouble.is_none());
}

/// Another window can give or take back the permission meanwhile.
#[test]
fn the_account_page_reads_the_permission_again() {
    let mut rig = Rig::ready();
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert!(open.list.permission.is_none());
    open.records.allow(Permission::Always, SystemTime::now(), Actor::Person).unwrap();
    crate::prefs_dialog::open(&mut rig.app, Some(artcraft_account::PAGE));
    rig.until("the permission", |rig| rig.app.artcraft_generate.open.as_ref().unwrap().list.permission.is_some());
}

#[test]
fn a_request_without_an_answer_is_asked_about_and_not_sent_again() {
    let mut rig = Rig::ready();
    let answer = rig.service.hold(GENERATE);
    rig.click("Generate for 5 credits");
    rig.click("Send for 5 credits");
    rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
    answer.send(None).unwrap();
    rig.see("Did ArtCraft start this picture?");

    // Nor after the next start.
    let mut rig = Rig::started(rig.service);
    rig.app.run("window.panel", json!({"panel": ID})).unwrap();
    rig.see("Did ArtCraft start this picture?");
    assert_eq!(rig.service.count(GENERATE), 1);
}

#[test]
fn a_request_refused_out_of_sight_is_told_in_the_status_bar() {
    for (hide, params) in [("close", json!({"panel": ID})), ("minimize", json!({"panel": ID, "minimized": true}))] {
        let mut rig = Rig::ready();
        let answer = rig.service.hold(GENERATE);
        rig.click("Generate for 5 credits");
        rig.click("Send for 5 credits");
        rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
        rig.app.run(&format!("window.panel.{hide}"), params).unwrap();
        answer.send(Some((402, json!({"success": false}).to_string().into_bytes()))).unwrap();
        rig.until("the answer", |rig| rig.app.artcraft_generate.sending == 0);
        assert_eq!(rig.app.ui.status, "The picture was not started, and no credits were used.", "{hide}");
    }
}

#[test]
fn the_reason_nothing_was_sent_stays_in_the_status_bar() {
    let mut rig = Rig::ready();
    rig.app.run("window.panel.close", json!({"panel": ID})).unwrap();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let with = rig.app.artcraft_generate.open.as_ref().unwrap().following.clone();
    let news = News::Sent(Box::new((Err(NotSent::Busy), with)));
    let opening = rig.app.artcraft_generate.opening;
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    assert_eq!(rig.app.ui.status, "One picture is being made. You can start another when it finishes.");
}

#[test]
fn automation_can_neither_generate_nor_answer_and_a_screen_reader_can() {
    let mut rig = Rig::ready();
    rig.agent_click("Generate for 5 credits");
    assert!(rig.app.artcraft_generate.question.is_none());
    let found = rig.control("ui.find", json!({"name": "Generate for 5 credits"}));
    assert!(matches!(found, craft::automation::Reply::Done(answer) if answer["ok"] != json!(true)), "the panel is not described");

    rig.screen_reader_click("Generate for 5 credits");
    assert!(rig.says("Send to ArtCraft?"));
    rig.agent_click("Send for 5 credits");
    assert!(rig.app.artcraft_generate.question.is_some(), "the question stays open");
    assert_eq!(rig.app.artcraft_generate.sending, 0);
    assert_eq!(rig.service.count(GENERATE), 0);

    rig.screen_reader_click("Send for 5 credits");
    rig.see("Your picture is ready.");
    assert_eq!(rig.service.count(GENERATE), 1);
}

/// The picture in `file`, decoded for the drawing `drawing` as the panel's threads do.
fn decoded(app: &mut VectorcraftApp, file: &Path, drawing: (u64, u64)) -> Result<Box<PlaceRead>, String> {
    let Some(decode) = place::go_on(app, Step::Read(place::params(file)), drawing, false)? else { panic!("the picture is decoded first") };
    decode().map(Box::new).map_err(|error| error.to_string())
}

#[test]
fn a_closed_panel_and_another_drawing_lose_no_picture() {
    let (mut rig, state) = Rig::making();
    let first = place::active_drawing(&rig.app).unwrap();
    rig.app.run("window.panel.close", json!({"panel": ID})).unwrap();
    state.send(rig.service.usual(JOB)).unwrap();
    rig.until("the picture", |rig| rig.app.ui.status.contains("Your picture is ready."));
    let [file] = &rig.service.pictures()[..] else { panic!("one picture is saved") };

    let read = decoded(&mut rig.app, file, first).unwrap();
    rig.app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let error = place::go_on(&mut rig.app, Step::Decoded(Ok(read)), first, false).err().unwrap();
    assert!(error.contains("another drawing is open now"), "{error}");
    assert!(rig.images().is_empty());
    rig.app.run("window.panel", json!({"panel": ID})).unwrap();
    rig.see("Recent Pictures");
    assert!(rig.says(DESCRIPTION) && file.is_file());
}

#[test]
fn a_picture_is_not_placed_after_revert() {
    let mut rig = Rig::started(Service::start());
    let folder = rig.service.folder.path();
    let file = folder.join("small.png");
    std::fs::write(&file, picture()).unwrap();
    rig.app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rig.app.session.execute("document.save", &json!({"path": folder.join("drawing.vectorcraft")})).unwrap();
    rig.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    let drawing = place::active_drawing(&rig.app).unwrap();
    let read = decoded(&mut rig.app, &file, drawing).unwrap();
    rig.app.run("file.revert", json!({"confirmed": true})).unwrap();
    let error = place::go_on(&mut rig.app, Step::Decoded(Ok(read)), drawing, false).err().unwrap();
    assert!(error.contains("the drawing was reverted") && rig.images().is_empty());
    assert_eq!(decoded(&mut rig.app, &file, drawing).err(), Some(error), "nor is it decoded then");
}

/// A picture larger than the artboard is placed as large as the artboard allows, also when the artboard became smaller
/// after the picture was decoded.
#[test]
fn a_large_picture_is_placed_inside_the_artboard() {
    let mut rig = Rig::started(Service::start());
    rig.app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let file = rig.service.folder.path().join("large.png");
    std::fs::write(&file, picture()).unwrap();
    let drawing = place::active_drawing(&rig.app).unwrap();
    let read = decoded(&mut rig.app, &file, drawing).unwrap();
    rig.app.run("artboard.setProps", json!({"index": 0, "x": 0, "y": 0, "width": 40, "height": 20})).unwrap();
    assert!(place::go_on(&mut rig.app, Step::Decoded(Ok(read)), drawing, false).unwrap().is_none());
    let mut placed = Vec::new();
    rig.app.session.active().unwrap().doc.walk(|node| {
        if let NodeKind::Image(image) = &node.kind {
            let corner = |x: u32, y: u32| image.xf * craft::behavior::kurbo::Point::new(f64::from(x), f64::from(y));
            placed.push((corner(0, 0), corner(image.width, image.height)));
        }
    });
    let [(from, to)] = placed[..] else { panic!("one image is placed: {placed:?}") };
    assert!(from.x >= -0.01 && from.y >= -0.01 && to.x <= 40.01 && to.y <= 20.01, "{from:?} to {to:?}");
}

#[test]
fn quitting_asks_about_a_picture_and_the_next_start_finishes_it() {
    let mut rig = Rig::ready();
    let (answer, state) = (rig.service.hold(GENERATE), rig.service.hold(JOB));
    rig.click("Generate for 5 credits");
    rig.click("Send for 5 credits");
    rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
    assert!(matches!(rig.app.close_decision(), CloseDecision::Hold), "while it is sent");
    assert!(rig.says("Quit VectorCraft"));
    rig.click("Cancel");
    assert!(!rig.quits());

    answer.send(rig.service.usual(GENERATE)).unwrap();
    rig.until("the question how far it is", |rig| rig.service.count(JOB) == 1);
    assert!(rig.says("Making your picture..."));
    assert!(matches!(rig.app.close_decision(), CloseDecision::Hold), "while it is made");
    rig.click("Quit");
    assert!(rig.quits());

    // The next start goes on with it while the panel is closed.
    let service = Arc::clone(&rig.service);
    rig.app.artcraft_generate.work.cancel();
    drop((rig, state));
    service.wait_for_record();
    let mut rig = Rig::started(service);
    rig.until("the picture", |rig| rig.app.ui.status.contains("Your picture is ready."));
    assert_eq!((rig.service.pictures().len(), rig.service.count(GENERATE)), (1, 1));
}

#[test]
fn quitting_asks_about_the_picture_before_any_drawing_closes() {
    let (mut rig, _state) = Rig::making();
    rig.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    let answer = |rig: &mut Rig, answer: CloseAnswer| {
        let ctx = rig.app.ui_ctx.clone().unwrap();
        rig.app.dialogs().unwrap().with(|host| {
            host.get_mut::<HostedUnsavedChangesDialog>().unwrap().set_answer(answer);
            assert!(host.confirm::<HostedUnsavedChangesDialog>(&ctx));
        });
        rig.settle();
    };
    assert!(matches!(rig.app.close_decision(), CloseDecision::Hold));
    assert!(rig.says("Quit VectorCraft") && rig.app.closing.is_none(), "the drawing waits for the first answer");
    rig.click("Quit");
    assert!(rig.app.closing.is_some(), "then the drawing with changes is asked about");
    answer(&mut rig, CloseAnswer::Cancel);
    assert!(rig.app.session.active().is_some() && !rig.quits());

    // The first answer was for the Quit that was canceled.
    assert_eq!(rig.app.run("app.quit", json!({})).unwrap(), json!({"pending": "generateImageQuit"}));
    rig.settle();
    rig.click("Quit");
    answer(&mut rig, CloseAnswer::DontSave);
    assert!(rig.quits());
    assert!(matches!(rig.app.close_decision(), CloseDecision::Close), "the window that closes asks nothing more");
}

/// The answer about the picture does not make a client's Quit the person's: the closed drawing is listed for reopening
/// only when a person asked to quit.
#[test]
fn a_quit_after_the_answer_about_a_picture_is_still_by_who_asked() {
    for (asked, listed) in [(vec![By::Other], 0), (vec![By::Other, By::Person(None)], 1), (vec![By::Person(None), By::Other], 1)] {
        let (mut rig, _state) = Rig::making();
        rig.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        for by in asked {
            assert!(asks_to_quit(&mut rig.app, by));
        }
        rig.settle();
        rig.click("Quit");
        let ctx = rig.app.ui_ctx.clone().unwrap();
        rig.app.dialogs().unwrap().with(|host| {
            host.get_mut::<HostedUnsavedChangesDialog>().unwrap().set_answer(CloseAnswer::DontSave);
            assert!(host.confirm::<HostedUnsavedChangesDialog>(&ctx));
        });
        rig.settle();
        assert!(rig.quits());
        assert_eq!(rig.app.session.closed_documents().len(), listed);
    }
}

#[test]
fn a_quit_question_stays_open_when_the_picture_is_done_meanwhile() {
    let (mut rig, state) = Rig::making();
    assert!(asks_to_quit(&mut rig.app, By::Person(None)));
    state.send(rig.service.usual(JOB)).unwrap();
    rig.until("the end of the work", |rig| finishing(&rig.app) == 0);
    assert_eq!(unfinished(&rig.app), (false, 0));
    assert!(asks_to_quit(&mut rig.app, By::Other), "the person has not answered");
    assert!(matches!(rig.app.artcraft_generate.question, Some((_, Question::Quit(By::Person(None))))));
}

#[test]
fn a_picture_is_not_placed_under_an_open_dialog() {
    let mut rig = Rig::ready();
    let file = rig.service.folder.path().join("small.png");
    std::fs::write(&file, picture()).unwrap();
    rig.click("Generate for 5 credits");
    assert!(rig.says("Send to ArtCraft?"));
    let drawing = place::active_drawing(&rig.app).unwrap();
    let id = JobId::parse(&"0".repeat(32)).unwrap();
    let step = Step::Decoded(decoded(&mut rig.app, &file, drawing));
    rig.app.artcraft_generate.placing = Some(Placing { id: id.clone(), trace: false, drawing, step });
    rig.settle();
    assert!(rig.images().is_empty());
    rig.click("Cancel");
    assert_eq!(rig.images().len(), 1);

    // Another drawing is the active one only while the dialog is open.
    rig.click("Generate for 5 credits");
    rig.app.artcraft_generate.placing = Some(Placing { id, trace: false, drawing, step: Step::Read(place::params(&file)) });
    rig.app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    rig.settle();
    assert!(rig.app.artcraft_generate.placing.as_ref().is_some_and(|placing| matches!(placing.step, Step::Read(Ok(_)))));
    rig.app.session.execute("document.activate", &json!({"index": 0})).unwrap();
    rig.click("Cancel");
    rig.until("the second picture", |rig| rig.images().len() == 2);
}

#[test]
fn a_picture_is_decoded_on_a_thread_before_it_is_placed() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let file = rig.service.folder.path().join("small.png");
    let drawing = place::active_drawing(&rig.app).unwrap();
    let id = JobId::parse(&"0".repeat(32)).unwrap();
    let take_file = |app: &mut VectorcraftApp| {
        app.artcraft_generate.placing = Some(Placing { id: id.clone(), trace: false, drawing, step: Step::Running });
        take_open(app, &ctx, "user_1", News::Read(id.clone(), place::params(&file)));
    };
    std::fs::write(&file, "no picture").unwrap();
    take_file(&mut rig.app);
    rig.until("the error", |rig| rig.app.artcraft_generate.placing.is_none());
    assert!(rig.app.ui.status.contains("The picture could not be read"), "{}", rig.app.ui.status);
    assert!(rig.images().is_empty());

    std::fs::write(&file, picture()).unwrap();
    let before = rig.undo_steps();
    take_file(&mut rig.app);
    place_when_free(&mut rig.app, &ctx);
    assert!(rig.images().is_empty(), "a thread decodes it first");
    assert!(rig.app.artcraft_generate.placing.as_ref().is_some_and(|placing| matches!(placing.step, Step::Running)));
    rig.until("the picture", |rig| !rig.images().is_empty());
    assert_eq!((rig.images().len(), rig.undo_steps()), (1, before + 1));
}

/// A picture decoded before Color Settings changed is taken in again with the new settings, on a thread.
#[test]
fn a_picture_follows_color_settings_changed_after_it_was_decoded() {
    if !crate::testing::in_own_process("artcraft_generate::desktop::tests::a_picture_follows_color_settings_changed_after_it_was_decoded") {
        return;
    }
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let file = rig.service.folder.path().join("small.png");
    std::fs::write(&file, picture()).unwrap();
    let drawing = place::active_drawing(&rig.app).unwrap();
    let step = Step::Decoded(decoded(&mut rig.app, &file, drawing));
    rig.app.run("edit.colorSettings", json!({"rgbPolicy": "convert"})).unwrap();
    let id = JobId::parse(&"0".repeat(32)).unwrap();
    rig.app.artcraft_generate.placing = Some(Placing { id, trace: false, drawing, step });
    place_when_free(&mut rig.app, &ctx);
    assert!(rig.images().is_empty(), "it is not placed with the old settings");
    assert!(rig.app.artcraft_generate.placing.as_ref().is_some_and(|placing| matches!(placing.step, Step::Running)));
    rig.until("the picture", |rig| !rig.images().is_empty());
    assert_eq!(rig.images().len(), 1);
}

#[test]
fn a_picture_waits_until_a_running_script_ends() {
    let mut rig = Rig::ready();
    let file = rig.service.folder.path().join("small.png");
    std::fs::write(&file, picture()).unwrap();
    let drawing = place::active_drawing(&rig.app).unwrap();
    let id = JobId::parse(&"0".repeat(32)).unwrap();
    let step = Step::Decoded(decoded(&mut rig.app, &file, drawing));
    rig.app.run("script.run", json!({"source": "while (true) {}", "name": "long.js"})).unwrap();
    rig.app.artcraft_generate.placing = Some(Placing { id, trace: false, drawing, step });
    rig.settle();
    assert!(rig.app.session.script_running() && !rig.app.asking_dialog_open(), "only the script keeps it waiting");
    assert!(rig.images().is_empty());
    assert!(rig.app.artcraft_generate.placing.as_ref().is_some_and(|placing| matches!(placing.step, Step::Decoded(Ok(_)))));

    rig.app.run("script.stop", json!({})).unwrap();
    rig.until("the picture", |rig| !rig.images().is_empty());
    assert!(!rig.app.session.script_running());
    assert_eq!((rig.images().len(), rig.app.ui.status.as_str()), (1, "Picture placed."));
}

/// The status bar names a color profile that can't be used, for a traced picture once its trace ends.
#[test]
fn a_warning_about_a_placed_picture_is_shown() {
    use image::ImageEncoder as _;

    if !crate::testing::in_own_process("artcraft_generate::desktop::tests::a_warning_about_a_placed_picture_is_shown") {
        return;
    }
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.run("edit.colorSettings", json!({"rgbPolicy": "convert"})).unwrap();
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_icc_profile(vec![7; 200]).unwrap();
    image::RgbImage::from_pixel(8, 8, image::Rgb([200, 40, 40])).write_with_encoder(encoder).unwrap();
    let file = rig.service.folder.path().join("damaged.png");
    std::fs::write(&file, png).unwrap();
    let drawing = place::active_drawing(&rig.app).unwrap();
    let id = JobId::parse(&"0".repeat(32)).unwrap();
    rig.app.trace_runs.off_the_ui_thread = true;
    for trace in [false, true] {
        rig.app.status("");
        let step = Step::Decoded(decoded(&mut rig.app, &file, drawing));
        rig.app.artcraft_generate.placing = Some(Placing { id: id.clone(), trace, drawing, step });
        place_when_free(&mut rig.app, &ctx);
        assert!(!rig.images().is_empty(), "trace {trace}");
        assert_eq!(rig.app.trace_runs.running.len(), usize::from(trace));
        crate::trace_runs::finish_all(&mut rig.app);
        let status = &rig.app.ui.status;
        assert!(status.starts_with("Placed with 1 note: ") && status.contains("RGB profile"), "trace {trace}: {status}");
    }
}

#[test]
fn a_trace_that_does_not_start_hides_no_warning() {
    let mut rig = Rig::ready();
    place::tell_not_traced(&mut rig.app, "no image", vec!["the first".to_owned(), "the second".to_owned()]);
    let status = rig.app.ui.status.clone();
    assert!(status.contains("could not be traced: no image"), "{status}");
    let notes = vec![status.clone(), "the first".to_owned(), "the second".to_owned()];
    assert_eq!(rig.app.ui.status_notes, Some((status, notes)));
}

#[test]
fn a_list_read_before_the_picture_was_ready_does_not_undo_that() {
    let (mut rig, state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let open = rig.app.artcraft_generate.open.as_mut().unwrap();
    // A reading is under way when the news of the picture comes.
    (open.readings, open.stale) = (1, false);
    let making = open.list.jobs[0].clone();
    state.send(rig.service.usual(JOB)).unwrap();
    rig.see("Your picture is ready.");
    rig.until("the end of the work", |rig| finishing(&rig.app) == 0);
    rig.app.artcraft_generate.used = None;

    let old = Listing { jobs: vec![making], unreadable: 0, permission: None, low_told: None };
    take_open(&mut rig.app, &ctx, "user_1", News::Listed(Ok(old), None));
    let is_ready = |rig: &Rig| matches!(rig.app.artcraft_generate.open.as_ref().unwrap().list.jobs[0].state, JobState::Ready { .. });
    assert!(is_ready(&rig));
    rig.until("the next reading", |rig| rig.app.artcraft_generate.open.as_ref().unwrap().readings == 0);
    assert!(is_ready(&rig) && rig.app.artcraft_generate.used.is_none(), "it is told once");
}

#[test]
fn a_list_read_drops_previews_past_the_first_rows() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let open = rig.app.artcraft_generate.open.as_mut().unwrap();
    let mut ready = open.list.jobs[0].clone();
    ready.state = JobState::Ready { file: PathBuf::from("picture.png") };
    let mut jobs = vec![ready; PREVIEWS + 1];
    for (n, job) in jobs.iter_mut().enumerate() {
        job.id = JobId::parse(&format!("{n:032x}")).unwrap();
    }
    let kept = jobs[PREVIEWS - 1].id.clone();
    let dropped = jobs[PREVIEWS].id.clone();
    for id in [&kept, &dropped] {
        let image = egui::ColorImage::filled([1, 1], egui::Color32::WHITE);
        let texture = ctx.load_texture("generated picture", image, egui::TextureOptions::LINEAR);
        open.previews.insert(id.clone(), Some(Thumbnail::new(texture)));
    }
    let list = Listing { jobs, unreadable: 0, permission: None, low_told: None };
    take_list(&mut rig.app, &ctx, list);

    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert!(open.previews.get(&kept).is_some_and(Option::is_some));
    assert!(!open.previews.contains_key(&dropped));

    // The pictures and the dialog of a graphics context go with it.
    assert!(asks_to_quit(&mut rig.app, By::Person(None)));
    rig.app.adopt_context(&crate::testing::ui_context());
    assert!(rig.app.artcraft_generate.open.as_ref().unwrap().previews.is_empty());
    assert!(rig.app.artcraft_generate.question.is_none());
}

#[test]
fn of_two_readings_at_once_neither_brings_back_the_permission() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.artcraft_generate.open.as_ref().unwrap().records.allow(Permission::Always, SystemTime::now(), Actor::Person).unwrap();
    read_list(&mut rig.app, &ctx);
    rig.until("the permission", |rig| rig.app.artcraft_generate.open.as_ref().unwrap().list.permission.is_some());

    let old = rig.app.artcraft_generate.open.as_ref().unwrap().list.permission;
    rig.app.artcraft_generate.open.as_mut().unwrap().readings += 1;
    forbid(&mut rig.app, &ctx);
    rig.until("the change", |rig| rig.app.artcraft_generate.open.as_ref().unwrap().readings == 1);
    let old = Listing { jobs: vec![], unreadable: 0, permission: old, low_told: None };
    take_open(&mut rig.app, &ctx, "user_1", News::Listed(Ok(old), None));
    assert!(rig.app.artcraft_generate.open.as_ref().unwrap().list.permission.is_none());
}

#[test]
fn a_second_try_for_a_picture_does_not_replace_the_one_that_runs() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let open = rig.app.artcraft_generate.open.as_mut().unwrap();
    let job = open.list.jobs[0].clone();
    open.again.insert(job.id.clone(), Again::Download);
    try_again(&mut rig.app, &ctx, job.id.clone(), Again::Private, None);
    assert!(rig.app.artcraft_generate.open.as_ref().unwrap().again.get(&job.id) == Some(&Again::Download));
    assert!(rig.app.ui.status.contains("still working on this picture"));

    // Its answer shows that ArtCraft can be reached, and the previews are read from the new file.
    rig.app.artcraft_generate.reach = Reach::NotResponding;
    let open = rig.app.artcraft_generate.open.as_mut().unwrap();
    open.previews.insert(job.id.clone(), None);
    open.large = Some((job.id.clone(), None));
    take_retried(&mut rig.app, &ctx, &job.id.clone(), Again::Download, Ok(job.clone()));
    assert!(rig.app.artcraft_generate.reach == Reach::Online);
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert!(open.large.is_none() && !open.previews.contains_key(&job.id));
}

#[test]
fn a_failed_download_retry_is_reported_if_the_panel_has_no_error() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let open = rig.app.artcraft_generate.open.as_mut().unwrap();
    let id = open.list.jobs[0].id.clone();
    open.list.jobs[0].state = JobState::FileMissing { file: PathBuf::from("picture.png") };
    assert!(rig.app.artcraft_generate.front == Front::Job(id.clone()) && panel_shown(&rig.app));

    let failed = || Err(Error::new(ErrorKind::Storage, "disk full"));
    take_retried(&mut rig.app, &ctx, &id, Again::Download, failed());
    assert_eq!(rig.app.ui.status, "The picture could not be downloaded.");

    rig.app.artcraft_generate.open.as_mut().unwrap().list.jobs[0].state = JobState::Finished { why: Some(SaveProblem::Disk) };
    rig.app.ui.status.clear();
    take_retried(&mut rig.app, &ctx, &id, Again::Download, failed());
    assert!(rig.app.ui.status.is_empty());
}

#[test]
fn a_failed_download_retry_for_the_front_picture_is_reported_with_artcraft_off() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let runtime = &mut rig.app.artcraft_generate;
    let open = runtime.open.as_mut().unwrap();
    open.list.jobs[0].state = JobState::Finished { why: Some(SaveProblem::Disk) };
    let job = open.list.jobs[0].clone();
    open.again.insert(job.id.clone(), Again::Download);
    turn(&mut rig, false);
    assert!(rig.app.artcraft_generate.front == Front::Job(job.id.clone()));

    let notices = rig.app.ui.status_sets;
    take_retried(&mut rig.app, &ctx, &job.id, Again::Download, Err(Error::new(ErrorKind::Storage, "disk full")));
    assert_eq!(rig.app.ui.status, "The picture could not be downloaded. Turn on ArtCraft in Preferences to try again.");
    take_job(&mut rig.app, &ctx, job);
    assert_eq!(rig.app.ui.status_sets, notices + 1);
}

#[test]
fn the_connection_is_tried_again_also_without_a_price_to_ask_for() {
    let mut rig = Rig::ready();
    rig.app.artcraft_generate.draft.model = Some(ModelKey::new("gone"));
    rig.app.artcraft_generate.reach = Reach::NotResponding;
    let [models, prices] = [MODELS, COST].map(|path| rig.service.count(path));
    rig.click("Try Again");
    rig.until("the answer", |rig| rig.app.artcraft_generate.reach == Reach::Online);
    assert_eq!([MODELS, COST].map(|path| rig.service.count(path)), [models + 1, prices]);
}

#[test]
fn news_of_a_picture_does_not_take_back_an_answered_quit() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.run("window.panel.close", json!({"panel": ID})).unwrap();
    let mut job = rig.app.artcraft_generate.open.as_ref().unwrap().list.jobs[0].clone();
    job.state = JobState::Unsure;
    crate::unsaved::quit_with_picture(&mut rig.app, By::Person(None)).unwrap();
    let update = Update { account: "user_1".to_owned(), opening: rig.app.artcraft_generate.opening, news: News::Job(Box::new(job)) };
    rig.app.artcraft_generate.updates.0.send(update).unwrap();
    tick(&mut rig.app, &ctx);
    assert!(rig.quits());
}

#[test]
fn nothing_is_sent_while_the_app_is_quitting() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let quote = rig.app.artcraft_generate.open.as_ref().unwrap().quote.clone().unwrap();
    rig.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    rig.app.run("app.quit", json!({})).unwrap();
    assert!(!rig.quits(), "the drawing with changes is asked about");
    send(&mut rig.app, &ctx, quote, DESCRIPTION.to_owned(), Some(Term::ThisTime));
    assert!(rig.app.artcraft_generate.front != Front::Sending && rig.app.artcraft_generate.sending == 0);
    assert!(rig.app.ui.status.contains("nothing was sent"));
}

#[test]
fn a_closed_panel_tells_of_a_picture_that_needs_the_person() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.run("window.panel.close", json!({"panel": ID})).unwrap();
    rig.settle();
    // No page of Preferences shows the pictures, not even the one of the account.
    crate::prefs_dialog::open(&mut rig.app, Some(artcraft_account::PAGE));
    let making = rig.app.artcraft_generate.open.as_ref().unwrap().list.jobs[0].clone();
    let ready = || JobState::Ready { file: PathBuf::from("picture.png") };
    let steps = [
        (JobState::Finished { why: Some(SaveProblem::Disk) }, Privacy::NotYet, "is not saved"),
        (JobState::Unsure, Privacy::NotYet, "did not answer"),
        (ready(), Privacy::NotYet, "It used 5 credits."),
        (ready(), Privacy::Failed, "could not make it private"),
        (JobState::Sending, Privacy::NotYet, ""),
        (ready(), Privacy::Failed, "could not make it private"),
    ];
    for (state, private, says) in steps {
        rig.app.ui.status.clear();
        let mut job = making.clone();
        (job.state, job.private) = (state, private);
        take_job(&mut rig.app, &ctx, job);
        assert!(rig.app.ui.status.contains(says), "{}", rig.app.ui.status);
    }
}

#[test]
fn a_control_elsewhere_is_found_also_when_a_description_has_its_name() {
    let mut rig = Rig::ready();
    let finds = |rig: &mut Rig, name: &str| {
        let found = rig.control("ui.find", json!({"name": name}));
        matches!(found, craft::automation::Reply::Done(answer) if answer["ok"] == json!(true))
    };
    let body = rig.app.artcraft_generate.drawn.as_ref().unwrap().place;
    let elsewhere = named(&rig.settle()).into_iter().filter(|(_, role, _, at)| *role == Role::Button && !body.contains(*at));
    let name = elsewhere.map(|(_, _, name, _)| name).find(|name| finds(&mut rig, name)).expect("a button outside the panel");
    rig.app.artcraft_generate.draft.description.clone_from(&name);
    rig.settle();
    assert!(finds(&mut rig, &name), "{name}");

    // As for a control that is scrolled out of the panel.
    rig.app.artcraft_generate.drawn.as_mut().unwrap().place = Rect::NOTHING;
    assert!(!finds(&mut rig, "Generate for 5 credits"));

    // No frame was drawn since.
    rig.app.run("window.panel.close", json!({"panel": ID})).unwrap();
    assert!(!finds(&mut rig, "Generate for 5 credits"));
}

#[test]
fn a_control_of_the_panel_is_answered_as_one_that_is_not_there() {
    let mut rig = Rig::ready();
    let (there, missing) = ("Generate for 5 credits", "Generate for 6 credits");
    assert!(rig.says(there) && !rig.says(missing));
    let mut answer = |params: &str| match rig.control("ui.find", serde_json::from_str(params).unwrap()) {
        craft::automation::Reply::Done(answer) => answer,
        _ => panic!("{params} is answered later"),
    };
    for more in [
        "",
        r#", "index": 0"#,
        r#", "index": 1"#,
        r#", "role": "Button""#,
        r#", "role": "Button", "within": "Nowhere", "index": 2"#,
        r#", "label": "x""#,
    ] {
        let asked = format!(r#"{{"name": "{there}"{more}}}"#);
        let (answered, expected) = (answer(&asked), answer(&asked.replace(there, missing)));
        assert_eq!(answered["ok"], false, "{asked}: {answered}");
        assert_eq!(answered.to_string(), expected.to_string().replace(missing, there), "{asked}");
    }
}

/// Draws a frame, has the panel's place be `place`, and tells whether `ui.find` finds the control `target`.
fn finds_with_panel_at(rig: &mut Rig, place: Rect, target: Value) -> bool {
    rig.settle();
    rig.app.artcraft_generate.drawn.as_mut().unwrap().place = place;
    let found = rig.control("ui.find", target);
    matches!(found, craft::automation::Reply::Done(answer) if answer["ok"] == json!(true))
}

#[test]
fn a_dialog_over_the_panel_is_found_and_the_panel_under_it_is_not() {
    let mut rig = Rig::ready();
    rig.click("Generate for 5 credits");
    assert!(rig.says("Send to ArtCraft?"));
    assert!(finds_with_panel_at(&mut rig, Rect::EVERYTHING, json!({"name": "Send for 5 credits"})));
    assert!(!finds_with_panel_at(&mut rig, Rect::EVERYTHING, json!({"name": "Generate for 5 credits"})));
}

#[test]
fn an_open_menu_of_the_panel_is_not_described() {
    let mut rig = Rig::ready();
    let shape = |rig: &mut Rig| {
        let menu = named(&rig.settle()).into_iter().find(|(_, role, name, _)| *role == Role::ComboBox && name == "Shape");
        menu.expect("the Shape menu").3
    };
    rig.click_where("the Shape menu", shape);
    let rows: Vec<_> = named(&rig.settle()).into_iter().filter(|(_, role, ..)| *role == Role::ListBoxOption).map(|(_, _, name, _)| name).collect();
    assert!(!rows.is_empty(), "the menu is open");
    for name in rows {
        // The menu can reach past the panel's edge.
        let found = finds_with_panel_at(&mut rig, Rect::NOTHING, json!({"name": name, "role": "ListBoxOption"}));
        assert!(!found, "{name}");
    }
}

#[test]
fn a_recent_pictures_more_actions_menu_is_not_described() {
    let (mut rig, _state) = Rig::making();
    // The row is below the end of the panel, where its button has no height until the form is scrolled away.
    let panel = rig.app.artcraft_generate.drawn.as_ref().unwrap().place;
    rig.frame(0.1, vec![Event::PointerMoved(panel.center())]);
    rig.frame(0.1, vec![craft::ui::testing::pointer::wheel(-400.0)]);
    rig.click("More Actions");
    let shown = named(&rig.settle());
    let is_open = shown.iter().any(|(_, role, name, _)| *role == Role::MenuItem && name == "Stop Waiting");
    assert!(is_open, "the menu is open: {shown:?}");
    assert!(!finds_with_panel_at(&mut rig, Rect::NOTHING, json!({"name": "Stop Waiting", "role": "MenuItem"})));
}

#[test]
fn a_tooltip_with_a_description_is_not_described() {
    let (mut rig, _state) = Rig::making();
    let body = rig.app.artcraft_generate.drawn.as_ref().unwrap().place;
    let buttons = named(&rig.settle()).into_iter().filter(|(_, role, _, at)| *role == Role::Button && !body.contains(*at));
    let mut tips = buttons.filter_map(|(_, _, _, at)| {
        rig.frame(2.0, vec![Event::PointerMoved(at)]);
        rig.frame(2.0, vec![]);
        named(&rig.settle()).into_iter().find(|(_, role, _, at)| *role == Role::Tooltip && !body.contains(*at))
    });
    let tip = tips.next().expect("a tooltip outside the panel").2;
    drop(tips);
    let finds = |rig: &mut Rig| {
        let found = rig.control("ui.find", json!({"name": tip, "role": "Tooltip"}));
        matches!(found, craft::automation::Reply::Done(answer) if answer["ok"] == json!(true))
    };
    assert!(finds(&mut rig), "{tip}");
    rig.app.artcraft_generate.open.as_mut().unwrap().list.jobs[0].description.clone_from(&tip);
    assert!(!finds(&mut rig), "{tip}");
}

#[test]
fn news_from_before_the_account_was_opened_again_does_not_replace_the_list() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let before = rig.app.artcraft_generate.opening;
    leave(&mut rig.app, &ctx, false);
    rig.until("the records", |rig| rig.app.artcraft_generate.open.is_some());
    let is_read = |rig: &mut Rig| rig.app.artcraft_generate.open.as_ref().unwrap().readings == 0;
    rig.until("the list", is_read);

    let old = Listing { jobs: vec![], unreadable: 7, permission: Some(Permission::Always), low_told: None };
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening: before, news: News::Listed(Ok(old), None) });
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert!(open.list.unreadable == 0 && open.list.permission.is_none());
    assert_eq!(open.readings, 1, "what the thread changed is read");
    rig.until("the list", is_read);

    // The person still hears that something they asked for did not work.
    let failed = News::Retried(JobId::parse(&"0".repeat(32)).unwrap(), Again::Private, Box::new(Err(lost())));
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening: before, news: failed });
    assert!(rig.app.ui.status.contains("could not be made private"), "{}", rig.app.ui.status);
}

#[test]
fn a_start_that_cannot_read_the_records_looks_again() {
    let (mut rig, state) = Rig::making();
    let service = Arc::clone(&rig.service);
    rig.work_ends(state);
    drop(rig);
    let (records, aside) = (service.folders().records, service.folder.path().join("aside"));
    std::fs::rename(&records, &aside).unwrap();
    std::fs::write(&records, "in the way").unwrap();
    let mut rig = Rig::started(service);
    rig.until("the first look", |rig| rig.app.artcraft_generate.looks > 0 && rig.app.artcraft_generate.next_look.is_some());
    assert!(rig.app.artcraft_account.account.is_none(), "the sign-in is read only for a picture");

    std::fs::remove_file(&records).unwrap();
    std::fs::rename(&aside, &records).unwrap();
    rig.look_is_due();
    rig.until("the picture", |rig| rig.app.ui.status.contains("Your picture is ready."));
}

#[test]
fn a_start_tells_of_a_picture_without_an_answer() {
    let mut rig = Rig::ready();
    let answer = rig.service.hold(GENERATE);
    rig.click("Generate for 5 credits");
    rig.click("Send for 5 credits");
    rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
    answer.send(None).unwrap();
    rig.see("Did ArtCraft start this picture?");

    let mut rig = Rig::started(rig.service);
    rig.until("the question", |rig| rig.app.ui.status.contains("did not answer about your picture"));
    assert!(rig.app.artcraft_account.account.is_none(), "the panel reads the sign-in when it is opened");
}

#[test]
fn a_start_does_not_tell_of_a_picture_of_an_account_that_left() {
    let mut rig = Rig::started(Service::start());
    let ctx = rig.app.ui_ctx.clone().unwrap();
    artcraft_account::start_reading(&mut rig.app, &ctx, false);
    rig.until("the account", |rig| rig.app.artcraft_account.login.is_some());

    let left = Left { unsure: true, ..Left::default() };
    let tells = |app: &mut VectorcraftApp, id: &str| {
        app.ui.status.clear();
        take_left(app, &ctx, id, left);
        app.ui.status.contains("did not answer about your picture")
    };
    assert!(!tells(&mut rig.app, "user_2"), "mira is signed in");
    assert!(tells(&mut rig.app, "user_1"));
    assert!(!tells(&mut rig.app, "user_1"), "a later look does not tell it again");
    rig.app.artcraft_generate.unsure_told.clear();
    rig.app.artcraft_account.login = None;
    rig.app.artcraft_account.account = Some(Account::SignedOut(SignedOut::ByChoice));
    assert!(!tells(&mut rig.app, "user_1"), "nobody is signed in");
}

#[test]
fn a_picture_without_an_answer_is_told_once_its_account_is_back() {
    let mut rig = Rig::ready();
    let answer = rig.service.hold(GENERATE);
    rig.click("Generate for 5 credits");
    rig.click("Send for 5 credits");
    rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
    answer.send(None).unwrap();
    rig.see("Did ArtCraft start this picture?");

    let mut rig = Rig::started(rig.service);
    let told = |rig: &Rig| rig.app.ui.status.contains("did not answer about your picture");
    rig.app.artcraft_account.account = Some(Account::SignedOut(SignedOut::ByChoice));
    rig.until("the look", |rig| rig.app.artcraft_generate.untold.is_some());
    assert!(!told(&rig), "nobody is signed in");

    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.artcraft_generate.looks = LOOKS;
    artcraft_account::start_reading(&mut rig.app, &ctx, false);
    rig.until("the question", |rig| told(rig));
    assert_eq!(rig.app.artcraft_generate.untold, None);

    // A list with a row that could not be read may lack the picture, so the notice waits for a later look.
    let runtime = &mut rig.app.artcraft_generate;
    (runtime.untold, runtime.next_look) = (Some("user_1".to_owned()), None);
    let open = runtime.open.as_mut().unwrap();
    open.list.jobs.clear();
    open.list.unreadable = 1;
    rig.app.ui.status.clear();
    tell_untold(&mut rig.app, &ctx);
    assert!(!told(&rig) && rig.app.artcraft_generate.untold.is_some());
    assert!(rig.app.artcraft_generate.next_look.is_some());

    // The look has started a refresh and that refresh fails.
    let runtime = &mut rig.app.artcraft_generate;
    runtime.next_look = None;
    let open = runtime.open.as_mut().unwrap();
    (open.readings, open.stale) = (1, false);
    take_open(&mut rig.app, &ctx, "user_1", News::Listed(Err(lost()), None));
    assert!(rig.app.artcraft_generate.next_look.is_some());
    assert_eq!(rig.app.artcraft_generate.untold.as_deref(), Some("user_1"));

    rig.look_is_due();
    rig.until("the question after the look", |rig| told(rig));
    assert_eq!(rig.app.artcraft_generate.untold, None);
    rig.until("the rows", |rig| rig.app.artcraft_generate.open.as_ref().is_some_and(|open| open.list.unreadable == 0 && !open.list.jobs.is_empty()));

    // A look that tells of it leaves nothing to tell again.
    let runtime = &mut rig.app.artcraft_generate;
    runtime.untold = Some("user_1".to_owned());
    runtime.unsure_told.clear();
    take_left(&mut rig.app, &ctx, "user_1", Left { unsure: true, ..Left::default() });
    assert_eq!(rig.app.artcraft_generate.untold, None);

    // A failed refresh still needs another look after the notice was shown.
    let runtime = &mut rig.app.artcraft_generate;
    (runtime.next_look, runtime.looks) = (None, 0);
    let open = runtime.open.as_mut().unwrap();
    open.list.jobs.clear();
    open.list.unreadable = 1;
    (open.readings, open.stale) = (1, false);
    take_open(&mut rig.app, &ctx, "user_1", News::Listed(Err(lost()), None));
    assert!(rig.app.artcraft_generate.next_look.is_some());
}

/// The frame clock stands still in a hidden window.
#[test]
fn a_look_is_due_by_the_apps_clock() {
    let mut rig = Rig::started(Service::start());
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.artcraft_generate.next_look = None;
    look_later(&mut rig.app, &ctx);
    look_at_start(&mut rig.app, &ctx);
    assert_eq!(rig.app.artcraft_generate.looks, 0);

    rig.app.now_override = Some(rig.app.now() + RECORD_PAUSE.as_secs_f64());
    look_at_start(&mut rig.app, &ctx);
    assert_eq!(rig.app.artcraft_generate.looks, 1);
}

#[test]
fn a_search_that_failed_before_the_question_showed_is_made_again() {
    let mut rig = Rig::ready();
    let answer = rig.service.hold(GENERATE);
    rig.click("Generate for 5 credits");
    rig.click("Send for 5 credits");
    rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
    answer.send(None).unwrap();
    let question = |rig: &Rig| rig.app.artcraft_generate.open.as_ref().unwrap().question.as_ref().map(|asking| (asking.looking, asking.searched));
    rig.until("the end of the search", |rig| question(rig) == Some((false, true)));

    let asking = rig.app.artcraft_generate.open.as_mut().unwrap().question.as_mut().unwrap();
    asking.searched = false;
    let id = asking.id.clone();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.ui.status.clear();
    take_found(&mut rig.app, &ctx, &id, Err(Error::new(ErrorKind::Storage, "disk full")));
    assert_eq!(rig.app.ui.status, "");

    // As after a restart without a connection.
    rig.app.artcraft_generate.open.as_mut().unwrap().question.as_mut().unwrap().was = None;
    assert_eq!(question(&rig), Some((false, false)));
    take_found(&mut rig.app, &ctx, &id, Err(Error::new(ErrorKind::Storage, "disk full")));
    assert_eq!(rig.app.ui.status, "The app could not look for your picture. Choose Answer the Question... in Recent Pictures to try again.");
    assert!(!rig.says("ArtCraft is not responding right now."));

    let search = rig.service.hold(RECENT);
    settle_front(&mut rig.app, &ctx);
    assert_eq!(question(&rig), Some((true, false)));
    search.send(Some((503, b"{}".to_vec()))).unwrap();
    rig.until("the failed search", |rig| question(rig) == Some((false, false)));
    // Also when ArtCraft has answered about something else since.
    note_answer(&mut rig.app);
    assert!(rig.says("ArtCraft is not responding right now."));

    rig.click("Try Again");
    rig.see("Did ArtCraft start this picture?");
    assert!(!rig.says("ArtCraft is not responding right now."));
}

#[test]
fn turned_off_the_panel_asks_for_nothing() {
    let mut rig = Rig::started(Service::start());
    rig.app.ui.artcraft.on = false;
    assert!(rig.app.run("window.panel", json!({"panel": ID})).is_err());
    rig.settle();
    assert_eq!(rig.service.total(), 0);

    // A workspace can still hold the panel.
    let mut rig = Rig::ready();
    let asked = rig.service.total();
    rig.app.ui.artcraft.on = false;
    assert!(rig.says("This app does not use ArtCraft now."));
    assert_eq!(rig.service.total(), asked);
}

/// Turns ArtCraft on or off, as the checkbox in Preferences does.
fn turn(rig: &mut Rig, on: bool) {
    let ctx = rig.app.ui_ctx.clone().unwrap();
    artcraft_account::turn(&mut rig.app, &ctx, on);
}

#[test]
fn permission_belongs_to_the_account_on_screen() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.artcraft_generate.open.as_mut().unwrap().list.permission = Some(Permission::Always);
    turn(&mut rig, false);
    turn(&mut rig, true);
    artcraft_account::Runtime::show_listed(&mut rig.app, &ctx, "user_1", "mira");
    assert!(rig.app.artcraft_account.login.is_none());
    assert!(permission(&rig.app).is_some());

    turn(&mut rig, false);
    turn(&mut rig, true);
    artcraft_account::Runtime::show_listed(&mut rig.app, &ctx, "user_2", "noor");
    let readings = rig.app.artcraft_generate.open.as_ref().unwrap().readings;
    forbid(&mut rig.app, &ctx);
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert!(open.list.permission.is_some());
    assert_eq!(open.readings, readings);
    assert!(permission(&rig.app).is_none());
}

#[test]
fn only_the_shown_accounts_records_appear_and_take_actions() {
    use craft::artcraft_ui::{CreditNewsKind, GenerateAction, Work};

    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    turn(&mut rig, false);
    turn(&mut rig, true);
    rig.app.artcraft_generate.open.as_mut().unwrap().list.permission = Some(Permission::Always);
    rig.app.artcraft_generate.used = Some((5, None));
    artcraft_account::Runtime::show_listed(&mut rig.app, &ctx, "user_1", "mira");
    let view = panel::view(&rig.app);
    assert!(!view.recent.is_empty() && !view.first_time && view.credit.is_some());
    assert!(person_may(&rig.app));
    assert!(!may_ask(&rig.app));

    turn(&mut rig, false);
    turn(&mut rig, true);
    artcraft_account::Runtime::show_listed(&mut rig.app, &ctx, "user_2", "noor");
    let open = rig.app.artcraft_generate.open.as_mut().unwrap();
    open.list.permission = None;
    let mut job = open.list.jobs[0].clone();
    job.state = JobState::Finished { why: Some(SaveProblem::Disk) };
    let view = panel::view(&rig.app);
    assert!(view.recent.is_empty() && matches!(view.work, Work::Idle) && view.credit.is_none() && !view.first_time);
    assert!(!person_may(&rig.app));
    panel::act(&mut rig.app, &ctx, GenerateAction::Dismissed(CreditNewsKind::Used));
    assert!(rig.app.artcraft_generate.used.is_some());

    rig.app.run("window.panel", json!({"panel": ID})).unwrap();
    assert!(crate::panel_docking::visible(&rig.app, ID));
    let opening = rig.app.artcraft_generate.opening;
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news: News::Job(Box::new(job)) });
    assert!(rig.app.ui.status.contains("Your picture is not saved"));
}

/// Another Craft app signs noor in, and this app reads that. Her balance does not arrive while the returned sender lives.
fn sign_in_noor(rig: &mut Rig) -> Sender<Reply> {
    rig.until("the balance", |rig| balance(&rig.app) == Some(512) && rig.app.artcraft_account.balance_is_current());
    let credits = rig.service.hold(CREDITS);
    let noor = SavedSignIn::new(Person::new("user_2", "noor"), Secret::new("other-session.signed_value"));
    rig.app.services.artcraft.as_ref().unwrap().store.set(&noor).unwrap();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    artcraft_account::start_reading(&mut rig.app, &ctx, false);
    rig.until("the other session", |rig| rig.app.artcraft_account.login.as_ref().is_some_and(|login| login.person.id == "user_2"));
    credits
}

#[test]
fn the_account_that_pays_is_shown_before_its_balance_is_read() {
    let mut rig = Rig::ready();
    let _credits = sign_in_noor(&mut rig);
    let Some(Account::SignedIn(shown)) = &rig.app.artcraft_account.account else { panic!("somebody is signed in") };
    assert_eq!(shown.name.as_str(), "@noor");
    assert_eq!(balance(&rig.app), None, "the credits of the account before are not hers");
}

#[test]
fn nothing_is_sent_for_an_account_that_is_not_the_one_shown() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let quote = rig.app.artcraft_generate.open.as_ref().unwrap().quote.clone().unwrap();
    // As while the sign-in of another account is being saved.
    rig.app.artcraft_account.login = None;
    send(&mut rig.app, &ctx, quote, DESCRIPTION.to_owned(), Some(Term::ThisTime));
    assert!(rig.app.artcraft_generate.front != Front::Sending && rig.app.artcraft_generate.sending == 0);
    assert!(rig.app.ui.status.contains("nothing was sent"), "{}", rig.app.ui.status);
}

#[test]
fn a_request_that_has_not_gone_out_stops_with_artcraft_or_its_account() {
    for turned_off in [true, false] {
        let mut rig = Rig::ready();
        // The app asks whose session it is before it sends the request.
        let asked = rig.service.count(CHECK);
        let session = rig.service.hold(CHECK);
        rig.click("Generate for 5 credits");
        rig.click("Send for 5 credits");
        rig.until("the question about the session", |rig| rig.service.count(CHECK) == asked + 1);
        let _credits = if turned_off {
            turn(&mut rig, false);
            None
        } else {
            Some(sign_in_noor(&mut rig))
        };
        // The stopped request no longer waits for it.
        let _ = session.send(rig.service.usual(CHECK));
        rig.until("the end of the request", |rig| rig.app.artcraft_generate.sending == 0);
        assert_eq!(rig.service.count(GENERATE), 0, "turned off: {turned_off}");
        assert!(rig.app.ui.status.contains("no credits were used"), "{}", rig.app.ui.status);
    }
}

#[test]
fn revoking_permission_stops_an_unsent_request() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let asked = rig.service.count(CHECK);
    let session = rig.service.hold(CHECK);
    let quote = rig.app.artcraft_generate.open.as_ref().unwrap().quote.clone().unwrap();
    send(&mut rig.app, &ctx, quote, DESCRIPTION.to_owned(), Some(Term::ThisTime));
    rig.until("the session check", |rig| rig.service.count(CHECK) == asked + 1);
    forbid(&mut rig.app, &ctx);
    let _ = session.send(rig.service.usual(CHECK));
    rig.until("the end of the request", |rig| rig.app.artcraft_generate.sending == 0);
    assert_eq!(rig.service.count(GENERATE), 0);
}

#[test]
fn a_canceled_submission_saves_no_permission() {
    let rig = Rig::ready();
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    let unsent = CancelToken::new();
    unsent.cancel();
    let sent = submit(&open.following.generator, &open.records, open.quote.as_ref().unwrap(), DESCRIPTION, Some(Permission::Always), &unsent);
    assert!(matches!(sent, Err(NotSent::Cancelled)));
    assert!(open.records.permission(SystemTime::now()).is_none());

    // The person turned the permission off while it was being saved.
    assert!(matches!(allow(&open.records, Permission::Always, &unsent), Err(NotSent::Cancelled)));
    assert!(open.records.permission(SystemTime::now()).is_none());
    assert!(allow(&open.records, Permission::Always, &CancelToken::new()).is_ok());
    assert!(open.records.permission(SystemTime::now()).is_some());
}

/// Quitting does not ask about it, since waiting does not change it.
#[test]
fn a_picture_that_could_not_be_made_private_is_told_of_at_sign_out() {
    let (mut rig, _state) = Rig::making();
    let jobs = &mut rig.app.artcraft_generate.open.as_mut().unwrap().list.jobs;
    (jobs[0].state, jobs[0].private) = (JobState::Ready { file: PathBuf::from("picture.png") }, Privacy::Failed);
    assert!(leaves_visible(&rig.app));
    assert_eq!(unfinished(&rig.app), (false, 0));
    rig.app.artcraft_generate.open.as_mut().unwrap().list.jobs[0].private = Privacy::Private;
    assert!(!leaves_visible(&rig.app));

    // Quitting asks while the app still works on a picture whose row is off the list.
    rig.app.artcraft_generate.open.as_mut().unwrap().list.jobs.clear();
    assert_eq!(unfinished(&rig.app), (true, 0));
}

#[test]
fn using_another_account_warns_about_a_finished_picture_that_is_still_visible() {
    let (mut rig, state) = Rig::making();
    let private = rig.service.hold(PRIVATE);
    state.send(rig.service.usual(JOB)).unwrap();
    rig.until("the privacy request", |rig| rig.service.count(PRIVATE) == 1);
    let ctx = rig.app.ui_ctx.clone().unwrap();
    read_list(&mut rig.app, &ctx);
    rig.until("the finished picture", |rig| unfinished(&rig.app) == (false, 1));

    crate::prefs_dialog::open(&mut rig.app, Some(artcraft_account::PAGE));
    rig.see("Use Another Account...");
    rig.click("Use Another Account...");
    assert!(rig.says("Other people may be able to see your new picture until you sign in here again"));
    assert!(!rig.says("A picture is still being made."));
    rig.click("Cancel");
    assert!(!rig.says("Use another ArtCraft account?"));
    private.send(rig.service.usual(PRIVATE)).unwrap();
    rig.until("the end of the work", |rig| finishing(&rig.app) == 0);
}

#[test]
fn a_request_that_went_out_before_artcraft_was_turned_off_is_finished_and_told() {
    let mut rig = Rig::ready();
    let answer = rig.service.hold(GENERATE);
    rig.click("Generate for 5 credits");
    rig.click("Send for 5 credits");
    rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
    rig.until("the balance", |rig| rig.app.artcraft_account.balance_is_current());
    turn(&mut rig, false);
    let asked = [COST, MODELS, CREDITS, RECENT].map(|path| rig.service.count(path));
    answer.send(rig.service.usual(GENERATE)).unwrap();
    rig.until("the picture", |rig| rig.app.ui.status.contains("Your picture is ready."));
    rig.until("the end of the work", |rig| finishing(&rig.app) == 0);
    assert_eq!((rig.service.pictures().len(), rig.service.count(PRIVATE), rig.service.count(GENERATE)), (1, 1, 1));
    assert_eq!([COST, MODELS, CREDITS, RECENT].map(|path| rig.service.count(path)), asked, "nothing else is asked for");
}

#[test]
fn what_came_of_a_picture_is_told_also_with_artcraft_turned_off() {
    let (mut rig, state) = Rig::making();
    turn(&mut rig, false);
    state.send(failed()).unwrap();
    rig.until("the failure", |rig| rig.app.ui.status.contains("ArtCraft did not make the picture. Turn on ArtCraft"));

    let (mut rig, _state) = Rig::making();
    turn(&mut rig, false);
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let making = rig.app.artcraft_generate.open.as_ref().unwrap().list.jobs[0].clone();
    let steps = [
        (JobState::Finished { why: Some(SaveProblem::Disk) }, Privacy::NotYet, "is not saved"),
        (JobState::Unsure, Privacy::NotYet, "did not answer"),
        (JobState::Ready { file: PathBuf::from("picture.png") }, Privacy::Failed, "could not make it private"),
    ];
    for (state, private, says) in steps {
        rig.app.ui.status.clear();
        let mut job = making.clone();
        (job.state, job.private) = (state, private);
        take_job(&mut rig.app, &ctx, job);
        let status = &rig.app.ui.status;
        assert!(status.contains(says) && status.contains("Turn on ArtCraft in Preferences"), "{status}");
    }

    // The sign-in ended, or the picture's record is gone.
    rig.app.ui.status.clear();
    let news = News::Followed(making.id, Some(Error::new(ErrorKind::Auth, "the sign-in has ended")));
    let opening = rig.app.artcraft_generate.opening;
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    assert!(rig.app.ui.status.contains("could not finish a picture"), "{}", rig.app.ui.status);
}

#[test]
fn a_lost_follow_thread_is_reported_with_artcraft_on() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let runtime = &rig.app.artcraft_generate;
    let id = runtime.open.as_ref().unwrap().list.jobs[0].id.clone();
    let opening = runtime.opening;
    let news = News::Followed(id, Some(lost()));
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });

    assert_eq!(rig.app.ui.status, "The app stopped working on a picture. Quit and open the app again to finish it.");
    assert_eq!(finishing(&rig.app), 0);
}

#[test]
fn a_start_with_artcraft_turned_off_finishes_a_picture_that_was_paid_for() {
    let (mut rig, state) = Rig::making();
    rig.until("the balance", |rig| rig.app.artcraft_account.balance_is_current());
    turn(&mut rig, false);
    let service = Arc::clone(&rig.service);
    rig.work_ends(state);
    drop(rig);

    let asked = [COST, MODELS, CREDITS].map(|path| service.count(path));
    let mut rig = Rig::started(service);
    rig.app.ui.artcraft.on = false;
    rig.until("the picture", |rig| rig.app.ui.status.contains("Your picture is ready."));
    assert_eq!((rig.service.pictures().len(), rig.service.count(GENERATE)), (1, 1));
    assert_eq!([COST, MODELS, CREDITS].map(|path| rig.service.count(path)), asked);
    assert!(rig.app.artcraft_account.account.is_none(), "the account page has read nothing");
}

/// The person took the row off the list, so only the records tell that a picture is left to download.
#[test]
fn a_start_downloads_a_paid_picture_whose_row_was_removed() {
    let (mut rig, state) = Rig::making();
    rig.work_ends(state);
    let service = Arc::clone(&rig.service);
    drop(rig);
    let (file, mut record) = service.record();
    (record["stage"], record["media"]) = (json!("finished"), json!("needle_media"));
    (record["private"], record["removed"]) = (json!("yes"), json!(true));
    std::fs::write(&file, record.to_string()).unwrap();
    assert!(service.pictures().is_empty());

    let mut rig = Rig::started(service);
    rig.until("the picture", |rig| rig.service.pictures().len() == 1 && finishing(&rig.app) == 0);
    assert_eq!(rig.service.count(GENERATE), 1, "it is not made again");
    assert_eq!(rig.service.record().1["stage"], "saved");
}

#[test]
fn a_partial_look_with_artcraft_off_checks_open_records_again() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    turn(&mut rig, false);
    let runtime = &mut rig.app.artcraft_generate;
    (runtime.next_look, runtime.looks) = (None, 1);
    let readings = runtime.open.as_ref().unwrap().readings;
    let left = Left { unsure: true, unread: true, ..Left::default() };
    take_left(&mut rig.app, &ctx, "user_1", left);
    assert!(rig.app.artcraft_generate.next_look.is_some());
    assert!(rig.app.ui.status.contains("did not answer about your picture"));

    rig.app.ui.status.clear();
    let runtime = &mut rig.app.artcraft_generate;
    (runtime.next_look, runtime.looks) = (None, 2);
    take_left(&mut rig.app, &ctx, "user_1", Left { unfinished: true, ..left });
    let runtime = &rig.app.artcraft_generate;
    assert!(runtime.next_look.is_some());
    assert!(runtime.open.as_ref().unwrap().readings > readings);
    assert!(rig.app.ui.status.is_empty());

    // Every row can be read now, and no picture is unfinished.
    let open = rig.app.artcraft_generate.open.as_mut().unwrap();
    open.list.unreadable = 1;
    let readings = open.readings;
    take_left(&mut rig.app, &ctx, "user_1", Left::default());
    assert_eq!(rig.app.artcraft_generate.open.as_ref().unwrap().readings, readings + 1);
}

#[test]
fn a_save_failure_after_a_retry_with_artcraft_off_is_reported_once() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.ui.artcraft.on = false;
    let runtime = &mut rig.app.artcraft_generate;
    let opening = runtime.opening;
    let row = &mut runtime.open.as_mut().unwrap().list.jobs[0];
    let making = row.clone();
    row.state = JobState::Finished { why: Some(SaveProblem::Disk) };
    let failed = row.clone();
    let report = |app: &mut VectorcraftApp, news| take(app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    let done = || News::Followed(failed.id.clone(), None);
    let notice = "Your picture is not saved on this computer yet. Turn on ArtCraft in Preferences to try again.";

    rig.app.ui.status.clear();
    report(&mut rig.app, News::Job(Box::new(failed.clone())));
    assert!(rig.app.ui.status.is_empty());
    report(&mut rig.app, done());
    assert!(rig.app.ui.status.contains(notice));

    let runtime = &mut rig.app.artcraft_generate;
    runtime.open.as_mut().unwrap().list.jobs[0] = making;
    runtime.following.insert(failed.id.clone(), Worker { work: runtime.work.clone(), told: false });
    rig.app.ui.status.clear();
    report(&mut rig.app, News::Job(Box::new(failed.clone())));
    assert!(rig.app.ui.status.contains(notice));
    rig.app.ui.status.clear();
    report(&mut rig.app, done());
    assert!(rig.app.ui.status.is_empty());
}

#[test]
fn a_start_with_artcraft_off_retries_unsuccessful_resumes_until_looks_run_out() {
    for (first, last) in [(Ok(None), Ok(None)), (Err(lost()), Err(lost()))] {
        let mut rig = Rig::started(Service::start());
        let ctx = rig.app.ui_ctx.clone().unwrap();
        rig.app.ui.artcraft.on = false;
        let runtime = &mut rig.app.artcraft_generate;
        (runtime.next_look, runtime.looks) = (None, 1);
        take_resumed(&mut rig.app, &ctx, first, true);
        assert!(rig.app.artcraft_generate.next_look.is_some());

        let runtime = &mut rig.app.artcraft_generate;
        (runtime.next_look, runtime.looks) = (None, LOOKS);
        take_resumed(&mut rig.app, &ctx, last, true);
        assert!(rig.app.ui.status.contains("could not check for unfinished pictures"));
    }
}

#[test]
fn unreadable_rows_in_resumed_records_schedule_another_look() {
    let mut rig = Rig::started(Service::start());
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.ui.artcraft.on = false;
    rig.app.artcraft_generate.next_look = None;
    let host = rig.app.services.artcraft.as_ref().unwrap();
    let mut resumed = open_saved(host, host.folders.as_ref().unwrap(), "user_1", None).unwrap().unwrap();
    resumed.opened.list.unreadable = 1;
    take_resumed(&mut rig.app, &ctx, Ok(Some(resumed)), true);
    let runtime = &rig.app.artcraft_generate;
    assert_eq!(runtime.next_look, Some(rig.app.now() + RECORD_PAUSE.as_secs_f64()));
    assert_eq!(runtime.open.as_ref().unwrap().account, "user_1");
}

/// The panel is open with the rows that could be read, and an unfinished picture beside them goes on.
#[test]
fn a_record_that_could_not_be_read_at_the_start_is_looked_at_again_with_artcraft_on() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.until("the balance", |rig| rig.app.artcraft_account.balance_is_current());
    let runtime = &mut rig.app.artcraft_generate;
    (runtime.next_look, runtime.looks) = (None, 1);
    let open = runtime.open.as_mut().unwrap();
    open.list.unreadable = 1;
    let readings = open.readings;
    take_left(&mut rig.app, &ctx, "user_1", Left { unfinished: true, unread: true, ..Left::default() });
    let runtime = &rig.app.artcraft_generate;
    assert_eq!(runtime.next_look, Some(rig.app.now() + RECORD_PAUSE.as_secs_f64()));
    assert_eq!(runtime.open.as_ref().unwrap().readings, readings + 1);

    rig.until("the whole list", |rig| rig.app.artcraft_generate.open.as_ref().unwrap().list.unreadable == 0);
    let readings = rig.app.artcraft_generate.open.as_ref().unwrap().readings;
    take_left(&mut rig.app, &ctx, "user_1", Left { unfinished: true, ..Left::default() });
    assert_eq!(rig.app.artcraft_generate.open.as_ref().unwrap().readings, readings, "every row is there");
}

/// Another Craft app signed in to the same account again while this one does not use ArtCraft.
#[test]
fn pictures_go_on_with_the_newer_session_of_their_account_with_artcraft_off() {
    let mut rig = Rig::started(Service::start());
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.ui.artcraft.on = false;
    let (host, folders) = (rig.app.services.artcraft.clone().unwrap(), rig.service.folders());
    let (older, saved) = (Secret::new("needle-session.older"), Secret::new(SESSION));
    assert!(open_saved(&host, &folders, "user_1", Some(&saved)).unwrap().is_none(), "the records are open with this session");

    let runtime = &mut rig.app.artcraft_generate;
    runtime.key = Some(("user_1".to_owned(), older.clone()));
    let work = runtime.work.clone();
    let newer = open_saved(&host, &folders, "user_1", Some(&older)).unwrap();
    take_resumed(&mut rig.app, &ctx, Ok(newer), false);
    assert!(!work.is_cancelled(), "the account was left since");

    resume(&mut rig.app, &ctx, "user_1".to_owned());
    rig.until("the newer session", |_| work.is_cancelled());
    let runtime = &rig.app.artcraft_generate;
    assert!(runtime.key == Some(("user_1".to_owned(), saved.clone())));
    assert_eq!(runtime.open.as_ref().unwrap().account, "user_1");

    // ArtCraft does not accept the session any more while a picture is being finished.
    let runtime = &mut rig.app.artcraft_generate;
    runtime.key = Some(("user_1".to_owned(), older));
    let (work, opening) = (runtime.work.clone(), runtime.opening);
    let ended = Error::new(ErrorKind::Auth, "the sign-in has ended");
    let news = News::Followed(JobId::parse(&"0".repeat(32)).unwrap(), Some(ended));
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    rig.until("the newer session", |_| work.is_cancelled());
    assert!(rig.app.artcraft_generate.key == Some(("user_1".to_owned(), saved)));
}

/// The answer that the older session has ended can come after the records were opened again with the newer one.
#[test]
fn a_picture_goes_on_with_the_newer_session_after_the_older_ones_worker_fails() {
    let (mut rig, state) = Rig::making();
    rig.until("the question how far it is", |rig| rig.service.count(JOB) == 1);
    let ctx = rig.app.ui_ctx.clone().unwrap();
    turn(&mut rig, false);
    let (host, folders) = (rig.app.services.artcraft.clone().unwrap(), rig.service.folders());
    let runtime = &mut rig.app.artcraft_generate;
    let older = Secret::new("needle-session.older");
    runtime.key = Some(("user_1".to_owned(), older.clone()));
    let (work, opening) = (runtime.work.clone(), runtime.opening);
    let newer = open_saved(&host, &folders, "user_1", Some(&older)).unwrap();
    take_resumed(&mut rig.app, &ctx, Ok(newer), true);
    assert!(work.is_cancelled() && finishing(&rig.app) == 1, "the older worker still stops");
    drop(state);
    let id = loop {
        if let News::Followed(id, _) = rig.app.artcraft_generate.updates.1.recv_timeout(GIVE_UP).unwrap().news {
            break id;
        }
    };

    rig.app.ui.status.clear();
    let news = News::Followed(id, Some(Error::new(ErrorKind::Auth, "the sign-in has ended")));
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    assert_eq!(rig.app.ui.status, "", "the error is about the older session");
    rig.until("the picture", |rig| rig.service.pictures().len() == 1);
}

#[test]
fn an_open_account_with_artcraft_off_retries_a_current_resume_error() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.ui.artcraft.on = false;
    let runtime = &mut rig.app.artcraft_generate;
    (runtime.next_look, runtime.looks) = (None, 1);
    let key = runtime.key.clone().unwrap();
    let work = runtime.work.clone();

    take_resumed(&mut rig.app, &ctx, Err(lost()), false);
    assert!(rig.app.artcraft_generate.next_look.is_none());
    take_resumed(&mut rig.app, &ctx, Ok(None), true);
    assert!(rig.app.artcraft_generate.next_look.is_none());

    take_resumed(&mut rig.app, &ctx, Err(lost()), true);
    let runtime = &rig.app.artcraft_generate;
    assert!(runtime.next_look.is_some());
    assert!(!work.is_cancelled());
    assert_eq!(runtime.open.as_ref().unwrap().account, key.0);
    assert!(runtime.key == Some(key));
}

#[test]
fn a_stale_resume_with_artcraft_off_and_no_key_schedules_another_look() {
    let mut rig = Rig::started(Service::start());
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.ui.artcraft.on = false;
    rig.app.artcraft_generate.next_look = None;
    let host = rig.app.services.artcraft.as_ref().unwrap();
    let resumed = open_saved(host, host.folders.as_ref().unwrap(), "user_1", None).unwrap().unwrap();

    take_resumed(&mut rig.app, &ctx, Ok(Some(resumed)), false);
    let runtime = &rig.app.artcraft_generate;
    assert!(runtime.key.is_none());
    assert!(runtime.open.is_none());
    assert!(runtime.next_look.is_some());
}

#[test]
fn resuming_another_account_waits_for_the_current_request() {
    let mut rig = Rig::started(Service::start());
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.app.ui.artcraft.on = false;
    let runtime = &mut rig.app.artcraft_generate;
    runtime.key = Some(("user_2".to_owned(), Secret::new(SESSION)));
    runtime.sending = 1;
    runtime.next_look = None;
    let work = runtime.work.clone();

    resume(&mut rig.app, &ctx, "user_1".to_owned());
    let runtime = &mut rig.app.artcraft_generate;
    assert!(runtime.next_look.is_some() && !work.is_cancelled());
    (runtime.sending, runtime.next_look) = (0, None);
    resume(&mut rig.app, &ctx, "user_1".to_owned());
    assert!(work.is_cancelled());
    rig.until("the saved records", |rig| rig.app.artcraft_generate.open.as_ref().is_some_and(|open| open.account == "user_1"));
}

#[test]
fn the_last_unsuccessful_look_is_told_once_with_artcraft_off() {
    let reports: [fn(&mut VectorcraftApp, &Context); 2] = [
        |app: &mut VectorcraftApp, ctx: &Context| take_left(app, ctx, "", Left { unread: true, ..Left::default() }),
        |app: &mut VectorcraftApp, ctx: &Context| take_resumed(app, ctx, Ok(None), true),
    ];
    for report in reports {
        let mut rig = Rig::started(Service::start());
        let ctx = rig.app.ui_ctx.clone().unwrap();
        (rig.app.artcraft_generate.next_look, rig.app.artcraft_generate.looks) = (None, LOOKS);
        rig.app.ui.status.clear();
        report(&mut rig.app, &ctx);
        assert!(rig.app.ui.status.is_empty());

        rig.app.ui.artcraft.on = false;
        rig.app.artcraft_generate.looks -= 1;
        report(&mut rig.app, &ctx);
        assert!(rig.app.artcraft_generate.next_look.is_some());
        assert!(rig.app.ui.status.is_empty());

        (rig.app.artcraft_generate.next_look, rig.app.artcraft_generate.looks) = (None, LOOKS);
        report(&mut rig.app, &ctx);
        assert!(rig.app.artcraft_generate.next_look.is_none());
        assert!(rig.app.ui.status.contains("could not check for unfinished pictures"));
        rig.app.ui.status.clear();
        report(&mut rig.app, &ctx);
        assert!(rig.app.ui.status.is_empty());
    }
}

#[test]
fn turning_artcraft_off_and_on_does_not_interrupt_a_picture() {
    let (mut rig, state) = Rig::making();
    let work = rig.app.artcraft_generate.work.clone();
    turn(&mut rig, false);
    rig.settle();
    turn(&mut rig, true);
    rig.settle();
    rig.app.run("window.panel", json!({"panel": ID})).unwrap();
    rig.until("the balance", |rig| balance(&rig.app) == Some(512));
    assert!(!work.is_cancelled());
    assert!(rig.says("Making your picture..."));
    state.send(rig.service.usual(JOB)).unwrap();
    rig.see("Your picture is ready.");
    assert_eq!((rig.service.pictures().len(), rig.service.count(GENERATE)), (1, 1));
}

#[test]
fn turned_on_again_the_panel_asks_nothing_until_the_sign_in_was_read() {
    let mut rig = Rig::ready();
    rig.until("the balance", |rig| balance(&rig.app) == Some(512));
    let ctx = rig.app.ui_ctx.clone().unwrap();
    turn(&mut rig, false);
    turn(&mut rig, true);
    let asked = [COST, MODELS].map(|path| rig.service.count(path));
    // The records of the account are still open, and nobody has read who is signed in now.
    assert!(rig.app.artcraft_generate.open.is_some() && rig.app.artcraft_account.login.is_none());
    assert!(!person_may(&rig.app), "an answer to a file dialog from before starts nothing");
    read_models(&mut rig.app, &ctx);
    read_price(&mut rig.app, &ctx);
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert!(open.models_read == Asked::No && open.pricing.is_none() && open.quote.is_none());
    assert_eq!([COST, MODELS].map(|path| rig.service.count(path)), asked);

    rig.app.run("window.panel", json!({"panel": ID})).unwrap();
    rig.see("Generate for 5 credits");
}

#[test]
fn an_unanswered_request_is_asked_about_after_artcraft_is_turned_back_on() {
    for stopped_before in [true, false] {
        let mut rig = Rig::ready();
        let answer = rig.service.hold(GENERATE);
        rig.click("Generate for 5 credits");
        rig.click("Send for 5 credits");
        rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
        if !stopped_before {
            turn(&mut rig, false);
        }
        answer.send(None).unwrap();
        if stopped_before {
            rig.see("Did ArtCraft start this picture?");
            rig.until("the first search", |rig| rig.service.count(RECENT) == 1);
            turn(&mut rig, false);
        } else {
            rig.until("the notice", |rig| rig.app.ui.status.contains("did not answer about your picture. Turn on ArtCraft"));
        }
        let searches = usize::from(stopped_before);
        assert_eq!(rig.service.count(RECENT), searches);

        turn(&mut rig, true);
        rig.app.run("window.panel", json!({"panel": ID})).unwrap();
        rig.see("Did ArtCraft start this picture?");
        rig.until("one more search", |rig| rig.service.count(RECENT) == searches + 1);
        assert_eq!(rig.service.count(GENERATE), 1);
    }
}

#[test]
fn records_that_do_not_open_after_artcraft_was_turned_off_are_looked_at_again() {
    let mut rig = Rig::started(Service::start());
    let ctx = rig.app.ui_ctx.clone().unwrap();
    rig.until("the first look", |rig| rig.app.artcraft_generate.looks == 1);
    let runtime = &mut rig.app.artcraft_generate;
    runtime.key = Some(("user_1".to_owned(), Secret::new(SESSION)));
    let opening = runtime.opening;
    turn(&mut rig, false);
    let news = News::Opened(Box::new(Err(lost())));
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    let runtime = &rig.app.artcraft_generate;
    assert!(runtime.key.is_none() && runtime.next_look.is_some() && runtime.trouble.is_none());
}

#[test]
fn a_request_without_an_answer_is_told_once_the_account_that_left_is_back() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    let (mut job, following) = (open.list.jobs[0].clone(), open.following.clone());
    job.state = JobState::Unsure;
    let news = News::Sent(Box::new((Ok(Submitted::Unsure(job)), following)));
    take(&mut rig.app, &ctx, Update { account: "user_2".to_owned(), opening: 0, news });
    assert_eq!(rig.app.artcraft_generate.untold.as_deref(), Some("user_2"));

    // A thread that stopped does not tell whether its request had gone out, so nothing is said about credits.
    let following = rig.app.artcraft_generate.open.as_ref().unwrap().following.clone();
    let news = News::Sent(Box::new((Err(NotSent::Unreachable(lost())), following.clone())));
    take(&mut rig.app, &ctx, Update { account: "user_2".to_owned(), opening: 0, news });
    assert!(!rig.app.ui.status.contains("no credits were used"), "{}", rig.app.ui.status);

    let opening = rig.app.artcraft_generate.opening;
    let news = News::Sent(Box::new((Err(NotSent::Unreachable(lost())), following)));
    take(&mut rig.app, &ctx, Update { account: "user_1".to_owned(), opening, news });
    assert!(rig.app.ui.status.contains("it is not known whether a picture was started"), "{}", rig.app.ui.status);
}

#[test]
fn a_failed_row_the_person_removed_stays_off_the_list() {
    let (mut rig, state) = Rig::making();
    state.send(failed()).unwrap();
    rig.until("the failure", |rig| matches!(rig.app.artcraft_generate.front, Front::Failed(..)));
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let runtime = &mut rig.app.artcraft_generate;
    runtime.front = Front::Form;
    let job = runtime.open.as_mut().unwrap().list.jobs.remove(0);
    take_job(&mut rig.app, &ctx, job);
    assert!(rig.app.artcraft_generate.open.as_ref().unwrap().list.jobs.is_empty());
}

#[test]
fn removing_the_descriptions_at_sign_out_leaves_only_the_picture() {
    let (mut rig, state) = Rig::making();
    let folders = rig.service.folders();
    let written = || files_in(&folders.records).iter().any(|file| std::fs::read_to_string(file).is_ok_and(|text| text.contains(DESCRIPTION)));
    assert!(!forget_pictures(&folders, "user_1"), "the picture is not done");
    assert!(written());

    state.send(rig.service.usual(JOB)).unwrap();
    rig.see("Your picture is ready.");
    rig.until("the end of the work", |rig| finishing(&rig.app) == 0);
    // While another app holds the lock of the records, the row goes in this process alone.
    let record = files_in(&folders.records).into_iter().find(|file| file.extension().is_some_and(|extension| extension == "json"));
    let lock = std::fs::File::create(record.unwrap().with_file_name("change.lock")).unwrap();
    lock.lock().unwrap();
    assert!(!forget_pictures(&folders, "user_1"), "the description is still on the disk");
    assert!(written());
    drop(lock);

    assert!(forget_pictures(&folders, "user_1"));
    assert!(!written());
    assert_eq!(rig.service.pictures().len(), 1);
}

#[test]
fn removing_a_row_already_off_the_list_leaves_its_file_while_the_change_lock_is_held() {
    let service = Service::start();
    let folders = service.folders();
    let account = "user_1";
    let records = Records::open(&folders, &Person::new(account, "mira")).unwrap();
    let folder = folders.records.join("other");
    std::fs::create_dir_all(&folder).unwrap();
    let id = JobId::parse(&"a".repeat(32)).unwrap();
    let file = folder.join(format!("{}.json", id.as_str()));
    std::fs::write(&file, json!({"account": account, "stage": "failed", "removed": true}).to_string()).unwrap();

    let held = hold(&folder.join("change.lock")).unwrap();
    let mut kept = BTreeSet::new();
    assert!(!erase_records(&records, &folders.records, account, &mut kept).unwrap());
    assert!(kept.contains(&id) && file.exists());
    drop(held);

    assert!(erase_records(&records, &folders.records, account, &mut kept).unwrap());
    assert!(!file.exists());
}

#[test]
fn removing_the_descriptions_leaves_records_and_staging_files_over_the_size_limit() {
    let service = Service::start();
    let folders = service.folders();
    let account = "user_1";
    let records = Records::open(&folders, &Person::new(account, "mira")).unwrap();
    let folder = folders.records.join("other");
    std::fs::create_dir_all(&folder).unwrap();
    let job = "a".repeat(32);
    let mut bytes = json!({"account": account, "stage": "failed", "removed": true}).to_string().into_bytes();
    let limit = 256 * 1024;
    for name in [format!("{job}.json"), format!(".{job}.json.123-0.craft_tmp")] {
        let file = folder.join(name);
        bytes.resize(limit + 1, b' ');
        std::fs::write(&file, &bytes).unwrap();
        assert!(!erase_records(&records, &folders.records, account, &mut BTreeSet::new()).unwrap());
        assert!(file.exists());

        std::fs::write(&file, &bytes[..limit]).unwrap();
        assert!(erase_records(&records, &folders.records, account, &mut BTreeSet::new()).unwrap());
        assert!(!file.exists());
    }
}

#[test]
fn removing_the_descriptions_reports_staging_files_while_their_locks_are_held() {
    let service = Service::start();
    let folders = service.folders();
    let account = "user_1";
    let records = Records::open(&folders, &Person::new(account, "mira")).unwrap();
    records.allow(Permission::Always, SystemTime::now(), Actor::Person).unwrap();
    let settings = files_in(&folders.records).into_iter().find(|file| file.ends_with("account.json")).unwrap();
    let other = folders.records.join("other");
    std::fs::create_dir(&other).unwrap();
    let job = "a".repeat(32);
    let name = format!(".{job}.json.123-0.craft_tmp");
    let own = settings.with_file_name(&name);
    let elsewhere = other.join(&name);
    let unknown = other.join(format!(".{job}.json.123-1.craft_tmp"));
    let description = json!({"account": account, "description": DESCRIPTION});
    std::fs::write(&own, "an incomplete record").unwrap();
    std::fs::write(&unknown, "an incomplete record").unwrap();

    let change = hold(&settings.with_file_name("change.lock")).unwrap();
    assert!(!forget_pictures(&folders, account));
    assert!(own.exists());
    drop(change);

    let writer = hold(&other.join(format!("{job}.lock"))).unwrap();
    std::fs::write(&elsewhere, description.to_string()).unwrap();
    assert!(!forget_pictures(&folders, account));
    assert!(!own.exists() && elsewhere.exists());
    drop(writer);
    assert!(forget_pictures(&folders, account));
    assert!(!elsewhere.exists() && unknown.exists());
}

#[test]
fn removing_the_descriptions_takes_a_record_whose_file_was_lost() {
    for can_write in [true, false] {
        let mut rig = Rig::ready();
        let answer = rig.service.hold(GENERATE);
        rig.click("Generate for 5 credits");
        rig.click("Send for 5 credits");
        rig.until("the request", |rig| rig.service.count(GENERATE) == 1);
        let folders = rig.service.folders();
        let is_record = |file: &PathBuf| {
            file.extension().is_some_and(|extension| extension == "json") && std::fs::read_to_string(file).unwrap().contains(DESCRIPTION)
        };
        let record = files_in(&folders.records).into_iter().find(is_record).unwrap();
        std::fs::remove_file(&record).unwrap();
        // Without `success`, the answer would not say whether the picture was asked for.
        answer.send(Some((400, json!({"success": false}).to_string().into_bytes()))).unwrap();
        rig.until("the refusal", |rig| matches!(rig.app.artcraft_generate.front, Front::Failed(..)));
        let rows = || Records::open(&folders, &Person::new("user_1", "")).unwrap().jobs().unwrap().jobs.len();
        assert!(!record.exists() && rows() == 1, "the record is in memory alone");

        let lock = std::fs::File::create(record.with_file_name("change.lock")).unwrap();
        if !can_write {
            lock.lock().unwrap();
        }
        assert_eq!(forget_pictures(&folders, "user_1"), can_write, "a record in memory can still be written");
        assert!(!record.exists() && rows() == 0);
    }
}

/// A paid picture that is not on this computer yet can be downloaded after the next sign-in only with its record.
#[test]
fn removing_the_descriptions_keeps_the_record_of_a_picture_that_was_not_saved() {
    let (mut rig, state) = Rig::making();
    rig.work_ends(state);
    let folders = rig.service.folders();
    let (file, mut record) = rig.service.record();
    record["media"] = json!("needle_media");
    record["private"] = json!("yes");
    // ArtCraft is asked again for a picture that it did not find.
    for (stage, missing_since) in [("finished", Value::Null), ("failed", json!(1_766_700_000))] {
        for removed in [false, true] {
            (record["stage"], record["missing_since"], record["removed"]) = (json!(stage), missing_since.clone(), json!(removed));
            let text = record.to_string();
            std::fs::write(&file, &text).unwrap();
            assert!(!forget_pictures(&folders, "user_1"), "a description stays, and the person is told");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "{stage}, removed: {removed}");
        }
    }

    record["missing_since"] = Value::Null;
    for (stage, saved) in [("failed", Value::Null), ("saved", json!(folders.pictures.join("picture.png")))] {
        (record["stage"], record["file"], record["removed"]) = (json!(stage), saved, json!(false));
        std::fs::write(&file, record.to_string()).unwrap();
        assert!(forget_pictures(&folders, "user_1"));
        assert!(!file.exists(), "nothing is left to do for the record: {stage}");
    }
}

#[test]
fn removing_the_descriptions_keeps_the_record_of_a_picture_that_is_downloaded_again() {
    let (mut rig, state) = Rig::making();
    state.send(rig.service.usual(JOB)).unwrap();
    rig.see("Your picture is ready.");
    rig.until("the end of the work", |rig| finishing(&rig.app) == 0);
    std::fs::remove_file(&rig.service.pictures()[0]).unwrap();
    let (folders, ctx) = (rig.service.folders(), rig.app.ui_ctx.clone().unwrap());
    let id = rig.app.artcraft_generate.open.as_ref().unwrap().list.jobs[0].id.clone();
    let (file, downloaded) = (rig.service.hold(FILE), rig.service.count(FILE));
    try_again(&mut rig.app, &ctx, id, Again::Download, None);
    rig.until("the second download", |rig| rig.service.count(FILE) == downloaded + 1);
    let before = rig.service.record();
    assert!(!forget_pictures(&folders, "user_1"), "a description stays, and the person is told");
    assert_eq!(rig.service.record(), before, "its row stays too");

    file.send(rig.service.usual(FILE)).unwrap();
    rig.until("the picture", |rig| rig.app.artcraft_generate.open.as_ref().unwrap().again.is_empty());
    assert_eq!(rig.service.pictures().len(), 1);
    assert!(forget_pictures(&folders, "user_1"));
    assert!(!before.0.exists());
}

#[test]
fn records_that_could_not_be_opened_are_opened_again() {
    let service = Service::start();
    let records = service.folders().records;
    std::fs::write(&records, "in the way").unwrap();
    let mut rig = Rig::started(service);
    rig.app.run("window.panel", json!({"panel": ID})).unwrap();
    rig.see("The model list could not be loaded.");
    std::fs::remove_file(&records).unwrap();
    rig.click("Try Again");
    rig.until("the records", |rig| rig.app.artcraft_generate.open.is_some());
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    assert_eq!((open.account.as_str(), open.list.unreadable), ("user_1", 0));
}

#[test]
fn a_lasting_permission_counts_also_when_the_price_changed() {
    let mut rig = Rig::ready();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let quote = rig.app.artcraft_generate.open.as_ref().unwrap().quote.clone().unwrap();
    *rig.service.price.lock().unwrap() = 6;
    send(&mut rig.app, &ctx, quote, DESCRIPTION.to_owned(), Some(Term::UntilTurnedOff));
    rig.see("Generate for 6 credits");
    rig.until("the permission", |rig| rig.app.artcraft_generate.open.as_ref().unwrap().list.permission.is_some());
    assert_eq!(rig.service.count(GENERATE), 0);
}

#[test]
fn a_picture_another_window_finished_is_told() {
    let (mut rig, _state) = Rig::making();
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let open = rig.app.artcraft_generate.open.as_ref().unwrap();
    let mut job = open.list.jobs[0].clone();
    job.state = JobState::Ready { file: rig.service.folder.path().join("picture.png") };
    let list = Listing { jobs: vec![job], unreadable: 0, permission: None, low_told: None };
    take_list(&mut rig.app, &ctx, list);
    assert_eq!(rig.app.artcraft_generate.used.map(|(used, _)| used), Some(5));
}

#[test]
fn a_model_that_is_gone_is_kept_and_another_ones_missing_choices_are_filled_in() {
    let mut rig = Rig::ready();
    let runtime = &mut rig.app.artcraft_generate;
    let models = &runtime.open.as_ref().unwrap().models;
    let offered = runtime.draft.clone();
    let mut gone = offered.clone();
    gone.model = Some(ModelKey::new("gone"));
    convert::complete(&mut gone, models);
    assert_eq!(gone.model, Some(ModelKey::new("gone")), "the panel asks for another one");
    assert!(convert::settings(&gone, models).is_none());

    let mut bare = offered.clone();
    (bare.shape, bare.size) = (None, None);
    convert::complete(&mut bare, models);
    assert_eq!((bare.shape, bare.size), (offered.shape, offered.size));
}
