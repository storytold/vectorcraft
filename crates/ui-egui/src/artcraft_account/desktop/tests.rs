//! Preferences › ArtCraft Account, over a stand-in for the account service and one for the shared sign-in. Nothing here
//! asks the live service, the browser or this computer's password storage.

use std::collections::{HashMap, VecDeque};
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

use craft::artcraft_account::{Account as Person, Clock};
use craft::platform::clipboard::{ClipboardBackend, ClipboardError, ClipboardImage, Flavor, MemoryClipboard};
use egui::accesskit::{Action, NodeId, Role, TreeUpdate};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};
use serde_json::{Value, json};
use vectorcraft_engine::Session as Engine;

use super::super::PAGE;
use super::*;
use crate::Services;

mod library;

impl Runtime {
    /// Shows the listed account before its sign-in is read.
    pub(crate) fn show_listed(app: &mut VectorcraftApp, ctx: &Context, id: &str, name: &str) {
        let job = app.artcraft_account.last_job;
        app.artcraft_account.read = Some(Reading { job, cancel: CancelToken::new(), asked: false, opened: false });
        take(app, None, ctx, Update { job, news: News::Listed(Who::new(id.to_owned(), name).unwrap()) });
        app.artcraft_account.read = None;
    }
}

include!("../../tests/support/artcraft_account/desktop/tests.rs");

/// A session of the account noor.
const NOOR_SESSION: &str = "needle-session.of_noor";
const DEVICE: &str = "needle-device-0123456789abcdefghijklmnopqrs";
const LINK: &str = "https://app.getartcraft.com/login/desktop#approval_token=needle-approval-0123456789abcdefghijklmnopq";
const CREATE: &str = "/v1/login_challenges/create";
const POLL: &str = "/v1/login_challenges/poll";
const CHECK: &str = "/v1/session";
const LOGOUT: &str = "/v1/logout";
const CREDITS: &str = "/v1/credits/namespace/artcraft";

/// A wait of a broken test ends after this instead of never.
const GIVE_UP: Duration = Duration::from_secs(120);

/// An answer: its status and its body. `None` cuts the connection.
type Reply = Option<(u16, Vec<u8>)>;

fn ok(body: Value) -> Reply {
    status(200, body)
}

fn status(status: u16, body: Value) -> Reply {
    Some((status, body.to_string().into_bytes()))
}

fn approved() -> Reply {
    ok(json!({"success": true, "status": "redeemed", "maybe_failure_type": null, "maybe_signed_session": SESSION}))
}

fn declined() -> Reply {
    ok(json!({"success": true, "status": "failed", "maybe_failure_type": "user_declined"}))
}

fn broken() -> Reply {
    status(500, json!({"success": false}))
}

/// The stand-in service on a free port of this computer.
#[derive(Default)]
struct Service {
    /// The path of every request, and the session it carried.
    asked: Mutex<Vec<(String, String)>>,
    /// Answers to give in place of the usual ones, each once.
    next: Mutex<VecDeque<(&'static str, Reply)>>,
    /// The next request for this path waits for its answer here.
    held: Mutex<Option<(&'static str, Receiver<Reply>)>>,
    arrives: Condvar,
    /// What it answers for other paths, every time. One that ends in `/` stands for every path under it.
    also: Mutex<HashMap<&'static str, Reply>>,
    /// Requests for the paths that start with this wait until it is open again.
    shut: Mutex<Option<&'static str>>,
    opens: Condvar,
    /// Its address, without a path.
    address: Mutex<String>,
}

impl Service {
    fn always(&self, path: &'static str, reply: Reply) {
        self.also.lock().unwrap().insert(path, reply);
    }

    /// Keeps every request for a path that starts with `paths` waiting, until the next call. `None` answers them all.
    fn shut(&self, paths: Option<&'static str>) {
        *self.shut.lock().unwrap() = paths;
        self.opens.notify_all();
    }

    fn then(&self, path: &'static str, reply: Reply) {
        self.next.lock().unwrap().push_back((path, reply));
    }

    /// Holds the next poll until the test sends its answer.
    fn hold(&self) -> Sender<Reply> {
        self.hold_at(POLL)
    }

    /// Holds the next request for `path` until the test sends its answer.
    fn hold_at(&self, path: &'static str) -> Sender<Reply> {
        let (send, held) = channel();
        *self.held.lock().unwrap() = Some((path, held));
        send
    }

    /// Waits for the request held by [`Self::hold_at`].
    #[track_caller]
    fn wait_for_held(&self) {
        let wait = self.arrives.wait_timeout_while(self.held.lock().unwrap(), GIVE_UP, |held| held.is_some()).unwrap().1;
        assert!(!wait.timed_out(), "the held request never arrived");
    }

    fn count(&self, path: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|(asked, _)| asked == path).count()
    }

    fn total(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    /// The sessions the app asked to end.
    fn ended(&self) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter(|(path, _)| path == LOGOUT).map(|(_, session)| session.clone()).collect()
    }

    fn answer(&self, path: &str, session: &str) -> Reply {
        drop(self.opens.wait_while(self.shut.lock().unwrap(), |shut| shut.is_some_and(|paths| path.starts_with(paths))).unwrap());
        let held = self.held.lock().unwrap().take_if(|(at, _)| *at == path);
        if let Some((_, held)) = held {
            self.arrives.notify_all();
            return held.recv().unwrap_or(None);
        }
        let mut next = self.next.lock().unwrap();
        if let Some(at) = next.iter().position(|(route, _)| *route == path) {
            return next.remove(at).and_then(|(_, reply)| reply);
        }
        drop(next);
        let known = |at: &str| at == path || (at.ends_with('/') && path.starts_with(at));
        if let Some((_, reply)) = self.also.lock().unwrap().iter().find(|(at, _)| known(at)) {
            return reply.clone();
        }
        match path {
            CREATE => ok(json!({
                "success": true, "device_token": DEVICE, "verification_url": LINK, "confirmation_code": "BCDFGHJK",
                "expires_at": "2026-12-23T10:20:00Z", "poll_interval_seconds": 5,
            })),
            POLL => approved(),
            CHECK if session == SESSION => ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_1", "username": "mira"}})),
            CHECK if session == NOOR_SESSION => ok(json!({"success": true, "logged_in": true, "user": {"user_token": "user_2", "username": "noor"}})),
            LOGOUT => ok(json!({"success": true})),
            CREDITS if session == SESSION => {
                ok(json!({"success": true, "free_credits": 0, "monthly_credits": 312, "banked_credits": 200, "sum_total_credits": 512}))
            }
            _ => status(401, json!({"success": false, "error_code": 401, "error_code_str": null})),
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
        let header = |name: &str| {
            let of = |line: &str| line.split_once(':').filter(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim().to_owned());
            head.lines().find_map(of).unwrap_or_default()
        };
        let mut body = vec![0; header("content-length").parse().unwrap_or(0)];
        stream.read_exact(&mut body).ok()?;
        let path = head.split(' ').nth(1)?.to_owned();
        let session = header("session");
        self.asked.lock().unwrap().push((path.clone(), session.clone()));
        let (status, body) = self.answer(&path, &session)?;
        let head = format!("HTTP/1.1 {status} X\r\nDate: Wed, 23 Dec 2026 10:00:00 GMT\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
        stream.write_all(format!("{head}\r\n").as_bytes()).ok()?;
        stream.write_all(&body).ok()
    }
}

/// Time that moves only when the account code pauses.
#[derive(Default)]
struct TestClock(Mutex<Duration>);

impl Clock for TestClock {
    fn now(&self) -> Duration {
        *self.0.lock().unwrap()
    }

    fn pause(&self, time: Duration, cancel: Option<&CancelToken>) {
        if !cancel.is_some_and(CancelToken::is_cancelled) {
            *self.0.lock().unwrap() += time;
        }
    }
}

/// The stand-in for the shared sign-in.
#[derive(Default)]
struct Kept {
    saved: Mutex<Option<SavedSignIn>>,
    /// How many times somebody signed in.
    sign_ins: AtomicU32,
    unusable: AtomicBool,
    /// The list of accounts can't be read.
    unlisted: AtomicBool,
    locked: AtomicBool,
    /// The session is gone, though the list has its account.
    lost: AtomicBool,
    no_saving: AtomicBool,
    /// Saving fails after it removed what was there.
    loses: AtomicBool,
    no_removing: AtomicBool,
    /// The next reading of the session waits here until the test lets go of the sender.
    slow: Mutex<Option<Receiver<()>>>,
    /// Another Craft app saves this right after the list was read.
    after_list: Mutex<Option<SavedSignIn>>,
}

/// A sign-in of the account `id` with the session `session`.
fn saved(id: &str, name: &str, session: &str) -> SavedSignIn {
    SavedSignIn::new(Person::new(id, name), Secret::new(session))
}

impl Kept {
    fn refuse(&self, how: &AtomicBool) -> Result<(), Error> {
        if how.load(Ordering::SeqCst) { Err(Error::new(ErrorKind::Storage, "refused")) } else { Ok(()) }
    }

    /// Keeps the next reading of the session waiting until the test lets go of what this gives.
    fn hold(&self) -> Sender<()> {
        let (let_go, slow) = channel();
        *self.slow.lock().unwrap() = Some(slow);
        let_go
    }

    fn holds_session(&self) -> bool {
        self.saved.lock().unwrap().is_some()
    }

    fn sign_in_as(&self, id: &str, name: &str) {
        *self.saved.lock().unwrap() = Some(saved(id, name, SESSION));
        self.sign_ins.fetch_add(1, Ordering::SeqCst);
    }
}

impl SignInStore for Kept {
    fn get(&self) -> Result<Option<SavedSignIn>, Error> {
        let slow = self.slow.lock().unwrap().take();
        if let Some(slow) = slow {
            let _ = slow.recv();
        }
        self.refuse(&self.locked)?;
        Ok(self.saved.lock().unwrap().clone().filter(|_| !self.lost.load(Ordering::SeqCst)))
    }

    fn set(&self, saved: &SavedSignIn) -> Result<(), Error> {
        self.refuse(&self.no_saving)?;
        self.refuse(&self.loses).inspect_err(|_| *self.saved.lock().unwrap() = None)?;
        *self.saved.lock().unwrap() = Some(saved.clone());
        self.sign_ins.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn delete(&self) -> Result<(), Error> {
        self.refuse(&self.no_removing)?;
        *self.saved.lock().unwrap() = None;
        Ok(())
    }

    fn exclusive(&self, work: &mut dyn FnMut()) -> Result<(), Error> {
        work();
        Ok(())
    }
}

impl SharedSignIn for Kept {
    fn usable(&self) -> Result<(), Error> {
        self.refuse(&self.unusable)
    }

    fn listed(&self) -> Result<Option<ListedAccount>, Error> {
        self.refuse(&self.unlisted)?;
        let mut saved = self.saved.lock().unwrap();
        let sign_in = self.sign_ins.load(Ordering::SeqCst);
        let listed = saved.as_ref().map(|saved| ListedAccount { id: saved.account.id.clone(), name: saved.account.username.clone(), sign_in });
        if let Some(next) = self.after_list.lock().unwrap().take() {
            *saved = Some(next);
        }
        Ok(listed)
    }
}

/// The app with its stand-ins.
struct Rig {
    app: VectorcraftApp,
    service: Arc<Service>,
    kept: Arc<Kept>,
    /// The addresses the browser was asked for.
    opened: Arc<Mutex<Vec<String>>>,
    /// Whether the browser opens.
    browser: Arc<AtomicBool>,
    /// The website pages the app opened.
    sites: Vec<String>,
}

impl Rig {
    fn new() -> Self {
        Self::with_clipboard(Box::new(MemoryClipboard::default()))
    }

    fn with_clipboard(clipboard: Box<dyn ClipboardBackend>) -> Self {
        let service = Arc::new(Service::default());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        address.clone_into(&mut service.address.lock().unwrap());
        let mut config = AccountConfig::new(address);
        config.clock = Arc::new(TestClock::default());
        // An answer that a test holds back never comes too late, also on a slow computer.
        config.request_timeout = Duration::from_secs(3600);
        let answers = Arc::clone(&service);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let service = Arc::clone(&answers);
                std::thread::spawn(move || service.serve(stream));
            }
        });
        let (kept, opened, browser) = (Arc::new(Kept::default()), Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(true)));
        let (log, opens) = (Arc::clone(&opened), Arc::clone(&browser));
        let artcraft = ArtCraftHost {
            account: ArtCraftAccount::new(config).unwrap(),
            store: kept.clone(),
            open_page: Arc::new(move |address| {
                log.lock().unwrap().push(address.to_owned());
                opens.load(Ordering::SeqCst)
            }),
            installation: Installation::Shared,
            folders: None,
        };
        let services = Services { artcraft: Some(artcraft), clipboard: Some(clipboard), ..Default::default() };
        let app = crate::testing::windowed(VectorcraftApp::new(Engine::new(), services));
        Self { app, service, kept, opened, browser, sites: Vec::new() }
    }

    /// With the page open and its first reading over.
    fn open() -> Self {
        let mut rig = Self::new();
        rig.open_page();
        rig
    }

    /// Signed in as mira, with the page open and her balance read.
    fn signed_in() -> Self {
        let mut rig = Self::new();
        rig.kept.sign_in_as("user_1", "mira");
        rig.open_page();
        rig
    }

    fn open_page(&mut self) {
        prefs_dialog::open(&mut self.app, Some(PAGE));
        self.until(|rig| rig.app.artcraft_account.read_at.is_some() && rig.app.artcraft_account.read.is_none());
    }

    /// One frame of the whole app, `later` seconds after the one before.
    fn frame(&mut self, later: f64, focused: bool, events: Vec<Event>) -> TreeUpdate {
        let ctx = self.app.ui_ctx.clone().expect("a window context");
        // The buttons that wait before they take a press count only in a window that reports its place and the focus.
        let place = Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 1000.0));
        let window = egui::ViewportInfo { focused: Some(focused), inner_rect: Some(place), ..Default::default() };
        let raw = RawInput {
            viewports: std::iter::once((egui::ViewportId::ROOT, window)).collect(),
            events,
            time: Some(ctx.input(|input| input.time) + later),
            screen_rect: Some(place),
            focused,
            ..Default::default()
        };
        let output = crate::testing::app_frame(&mut self.app, &ctx, raw).platform_output;
        self.sites.extend(output.commands.into_iter().filter_map(|command| match command {
            egui::OutputCommand::OpenUrl(open) => Some(open.url),
            _ => None,
        }));
        output.accesskit_update.expect("an accessibility tree")
    }

    /// Frames until the layout holds still.
    fn settle(&mut self) -> TreeUpdate {
        for _ in 0..5 {
            self.frame(0.1, true, vec![]);
        }
        self.frame(0.1, true, vec![])
    }

    /// Settles, and takes one report of a job at a time until `done`.
    #[track_caller]
    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        self.settle();
        while !done(self) {
            let ctx = self.app.ui_ctx.clone().expect("a window context");
            let Ok(update) = self.app.artcraft_account.updates.1.recv_timeout(GIVE_UP) else {
                panic!("it never came: {:?}", self.words());
            };
            prefs_dialog::with_nested(&mut self.app, |app, nested| take(app, nested, &ctx, update));
            self.settle();
        }
    }

    fn words(&mut self) -> Vec<String> {
        named(&self.settle()).into_iter().map(|(name, _)| name).collect()
    }

    fn says(&mut self, part: &str) -> bool {
        self.words().iter().any(|name| name.contains(part))
    }

    /// Waits until the window says `part`.
    #[track_caller]
    fn see(&mut self, part: &str) {
        while !self.says(part) {
            let ctx = self.app.ui_ctx.clone().expect("a window context");
            let Ok(update) = self.app.artcraft_account.updates.1.recv_timeout(GIVE_UP) else {
                panic!("`{part}` never came: {:?}", self.words());
            };
            prefs_dialog::with_nested(&mut self.app, |app, nested| take(app, nested, &ctx, update));
        }
    }

    /// `tree` with only the nodes of the dialog or menu that takes the input, which leaves out what it covers.
    fn on_top(&self, mut tree: TreeUpdate) -> TreeUpdate {
        let ctx = self.app.ui_ctx.as_ref().expect("a window context");
        let dialog = craft::ui::runtime::overlay::top(ctx).expect("a dialog is open");
        // An open menu has no node of its own, so these are the options and buttons at its place.
        if let Some((.., place)) = craft::ui::runtime::overlay::open_popups(ctx).into_iter().find(|(id, ..)| *id == dialog) {
            let options = |node: &egui::accesskit::Node| [Role::ListBoxOption, Role::Button].contains(&node.role());
            tree.nodes.retain(|(_, node)| options(node) && node.bounds().is_some_and(|bounds| place.contains(center(&bounds))));
            return tree;
        }
        let mut inside = vec![NodeId(dialog.value())];
        let mut next = 0;
        while let Some(id) = inside.get(next) {
            let children = tree.nodes.iter().filter(|(node, _)| node == id).flat_map(|(_, node)| node.children());
            inside.extend(children.copied().collect::<Vec<_>>());
            next += 1;
        }
        tree.nodes.retain(|(id, _)| inside.contains(id));
        tree
    }

    /// The person's own click on the control named `name` of the dialog on top.
    #[track_caller]
    fn click(&mut self, name: &str) {
        let mut at = self.place_of(name);
        for _ in 0..20 {
            // Past the moment in which a new dialog's buttons take no press.
            self.frame(2.0, true, vec![Event::PointerMoved(at)]);
            // News of a thread can move a control under the pointer.
            let now = self.place_of(name);
            if now == at {
                return self.click_at(at);
            }
            at = now;
        }
        panic!("`{name}` never held still");
    }

    /// Where the one control on top that is named `name` is.
    #[track_caller]
    fn place_of(&mut self, name: &str) -> Pos2 {
        let tree = self.settle();
        let mut dialog = self.on_top(tree);
        // The text beside a checkbox has the checkbox's name.
        dialog.nodes.retain(|(_, node)| node.supports_action(Action::Click));
        let shown = named(&dialog);
        let found: Vec<Pos2> = shown.iter().filter(|(label, _)| label == name).map(|(_, at)| *at).collect();
        assert_eq!(found.len(), 1, "one control on top is named `{name}`: {shown:?}");
        found[0]
    }

    /// The person's own click at the place `at`.
    fn click_at(&mut self, at: Pos2) {
        // Past the moment in which a new dialog's buttons take no press.
        self.frame(2.0, true, vec![Event::PointerMoved(at)]);
        self.settle();
        for pressed in [true, false] {
            self.frame(0.05, true, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        self.settle();
    }

    /// Closes the dialog on top, as Escape does.
    fn escape(&mut self) {
        for pressed in [true, false] {
            let key = Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            self.frame(0.1, true, vec![key]);
        }
        self.settle();
    }

    /// An agent's click on the control named `name`, through the control channel.
    fn agent_click(&mut self, name: &str) {
        let ctx = self.app.ui_ctx.clone().expect("a window context");
        let (request, _reply) = craft::automation::ControlRequest::new("ui.click", json!({"control": {"name": name}}));
        let _ = crate::control::handle(&mut self.app, &ctx, &request);
        self.settle();
    }

    /// Starts a sign-in and waits until the browser has the request.
    fn sign_in_waits(&mut self) -> Sender<Reply> {
        let approval = self.service.hold();
        self.click("Sign In with Browser");
        self.see("Waiting for your approval...");
        approval
    }

    /// Waits until the threads of the sign-ins and sign-outs have ended.
    #[track_caller]
    fn jobs_end(&mut self) {
        self.until(|rig| rig.app.artcraft_account.finishing.is_empty() && rig.app.artcraft_account.read.is_none());
    }

    /// Waits until the last job's thread has ended, and drops the news on the way.
    #[track_caller]
    fn last_job_ends(&mut self) {
        let runtime = &mut self.app.artcraft_account;
        loop {
            let update = runtime.updates.1.recv_timeout(GIVE_UP).expect("the job ends");
            if update.job == runtime.last_job && matches!(update.news, News::Over) {
                return;
            }
        }
    }

    /// Confirms the new account while the store loses the one before, and waits for what the page finds then.
    #[track_caller]
    fn use_another_and_lose_both(&mut self) {
        let approval = self.service.hold();
        self.click("Use Another Account...");
        self.see("Waiting for your approval...");
        approval.send(approved()).unwrap();
        self.see("Is this you?");
        self.kept.loses.store(true, Ordering::SeqCst);
        self.click("Continue");
        self.see("This computer could not save your sign-in");
        self.jobs_end();
        self.kept.loses.store(false, Ordering::SeqCst);
    }
}

/// The names on screen and where each is.
fn named(tree: &TreeUpdate) -> Vec<(String, Pos2)> {
    let of = |node: &egui::accesskit::Node| {
        let bounds = node.bounds()?;
        let name = node.label().or_else(|| node.value())?.trim().to_owned();
        Some((name, center(&bounds)))
    };
    tree.nodes.iter().filter_map(|(_, node)| of(node)).collect()
}

fn center(bounds: &egui::accesskit::Rect) -> Pos2 {
    Pos2::new((bounds.x0 + bounds.x1) as f32 * 0.5, (bounds.y0 + bounds.y1) as f32 * 0.5)
}

#[test]
fn on_by_default_asks_the_service_for_nothing_until_the_person_signs_in() {
    let mut rig = Rig::open();
    assert!(rig.says("Sign In with Browser"));
    // Coming back to the window much later is no reason to ask either.
    rig.frame(100.0, false, vec![]);
    rig.frame(100.0, true, vec![]);
    rig.jobs_end();
    assert_eq!(rig.service.total(), 0);
    assert!(rig.opened.lock().unwrap().is_empty());
}

#[test]
fn the_page_is_there_only_with_a_host_that_keeps_a_sign_in() {
    let mut without = crate::testing::windowed(VectorcraftApp::new(Engine::new(), Services::default()));
    let found = |app: &VectorcraftApp| prefs_dialog::setting_names(app, app.ui_language()).any(|(page, ..)| page == PAGE);
    assert!(!found(&without));
    prefs_dialog::open(&mut without, Some(PAGE));
    assert_ne!(prefs_dialog::page(&without), Some(PAGE));
    let mut rig = Rig::new();
    assert!(found(&rig.app), "the command search finds its setting");
    prefs_dialog::open(&mut rig.app, Some(PAGE));
    assert_eq!(prefs_dialog::page(&rig.app), Some(PAGE));
}

#[test]
fn everything_but_the_balance_is_on_the_website() {
    let mut rig = Rig::signed_in();
    rig.click("Buy Credits on Website");
    rig.click("Open ArtCraft Website");
    rig.click("Get Help");
    assert_eq!(rig.sites, [Address::BuyCredits.address(), Address::Account.address(), Address::Help.address()]);
    assert!(rig.opened.lock().unwrap().is_empty(), "only a sign-in opens the approval page");
}

/// Another page's link lands on the page it names.
#[test]
fn the_link_to_ai_integrations_changes_the_page() {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    let mut rig = Rig::new();
    let save: crate::agents::SaveFn = Box::new(|_, _| Ok(()));
    let agents = crate::agents::Agents::new(None, "a test".into(), AgentSwitch::fixed(true, false), AgentSettings::default(), save);
    rig.app = rig.app.with_agents(agents.with_default_folder(None));
    rig.open_page();
    rig.click("AI Integrations");
    assert_eq!(prefs_dialog::page(&rig.app), Some(crate::agents::PAGE_TITLE));
}

#[test]
fn a_sign_in_is_saved_only_after_the_person_confirmed_the_account() {
    let mut rig = Rig::open();
    let approval = rig.sign_in_waits();
    assert_eq!(*rig.opened.lock().unwrap(), [LINK]);
    // Neither the status bar nor what an agent can read holds the link.
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let (request, _reply) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
    let craft::automation::Reply::Done(seen) = crate::control::handle(&mut rig.app, &ctx, &request) else { panic!("answered at once") };
    assert!(!seen.to_string().contains("needle") && !rig.app.ui.status.contains("needle"));

    approval.send(approved()).unwrap();
    rig.see("Is this you?");
    assert!(rig.says("mira"));
    assert!(!rig.kept.holds_session(), "not saved before the answer");
    rig.click("Continue");
    rig.see("512 credits");
    assert!(rig.kept.holds_session());
    assert!(rig.service.ended().is_empty());
    assert!(!rig.says("You signed in from another Craft app."), "it was this one");
    let settings = serde_json::to_string(&rig.app.ui.artcraft).unwrap();
    assert!(!settings.contains("mira") && !settings.contains("user_1") && !settings.contains("needle"), "{settings}");
}

#[test]
fn not_me_ends_the_session_and_saves_nothing() {
    let mut rig = Rig::open();
    rig.sign_in_waits().send(approved()).unwrap();
    rig.see("Is this you?");
    rig.click("Not Me");
    rig.jobs_end();
    assert_eq!(rig.service.ended(), [SESSION]);
    assert!(!rig.kept.holds_session());
    assert!(rig.says("Sign In with Browser"));
}

#[test]
fn a_session_that_arrives_after_cancel_is_ended() {
    let mut rig = Rig::open();
    let approval = rig.sign_in_waits();
    rig.escape();
    assert!(!rig.says("Approve the sign-in in your browser."), "the dialog closed");
    assert!(rig.app.prefs.is_some(), "and Preferences stays open");
    // The poll under way brings the approval all the same.
    approval.send(approved()).unwrap();
    rig.jobs_end();
    assert_eq!(rig.service.ended(), [SESSION]);
    assert!(!rig.kept.holds_session());
}

#[test]
fn closing_preferences_gives_up_the_sign_in() {
    let mut rig = Rig::open();
    let approval = rig.sign_in_waits();
    rig.app.prefs = None;
    rig.settle();
    approval.send(approved()).unwrap();
    rig.jobs_end();
    assert_eq!(rig.service.ended(), [SESSION]);
    assert!(!rig.kept.holds_session());
}

#[test]
fn a_session_that_cannot_be_ended_is_reported_and_ended_on_try_again() {
    let mut rig = Rig::open();
    let approval = rig.sign_in_waits();
    rig.escape();
    // Every attempt to end it is lost.
    for _ in 0..3 {
        rig.service.then(LOGOUT, None);
    }
    approval.send(approved()).unwrap();
    rig.see("it could not be ended");
    rig.click("Try Again");
    rig.jobs_end();
    assert!(!rig.says("it could not be ended"));
    assert!(rig.app.artcraft_account.left_open.is_empty());
    assert!(rig.service.ended().iter().all(|session| session == SESSION));
}

#[test]
fn a_declined_sign_in_says_so_and_can_be_tried_again() {
    let mut rig = Rig::open();
    rig.sign_in_waits().send(declined()).unwrap();
    rig.see("The sign-in was declined in the browser.");
    let approval = rig.service.hold();
    rig.click("Try Again");
    rig.see("Approve the sign-in in your browser.");
    assert_eq!(rig.service.count(CREATE), 2, "a new request");
    approval.send(approved()).unwrap();
    rig.see("Is this you?");
}

#[test]
fn a_failed_request_says_why() {
    for (reply, says) in [(broken(), "ArtCraft is not responding right now."), (status(429, json!({})), "Too many sign-in attempts")] {
        let mut rig = Rig::open();
        // A server that stays busy is asked more than once.
        for _ in 0..10 {
            rig.service.then(CREATE, reply.clone());
        }
        rig.click("Sign In with Browser");
        rig.see(says);
        assert!(rig.opened.lock().unwrap().is_empty());
    }
}

#[test]
fn the_browser_opens_only_when_a_sign_in_can_be_kept() {
    for locked in [false, true] {
        let mut rig = Rig::open();
        let how = if locked { &rig.kept.locked } else { &rig.kept.unusable };
        how.store(true, Ordering::SeqCst);
        rig.click("Sign In with Browser");
        rig.see("found no secure place to keep your sign-in");
        assert_eq!(rig.service.total(), 0);
        assert!(rig.opened.lock().unwrap().is_empty());
    }
}

#[test]
fn a_sign_in_that_cannot_be_saved_is_ended() {
    let mut rig = Rig::open();
    rig.sign_in_waits().send(approved()).unwrap();
    rig.see("Is this you?");
    rig.kept.no_saving.store(true, Ordering::SeqCst);
    rig.click("Continue");
    rig.see("This computer could not save your sign-in");
    rig.jobs_end();
    assert_eq!(rig.service.ended(), [SESSION]);
    rig.escape();
    assert!(rig.says("Sign In with Browser"), "nobody is signed in");
}

#[test]
fn a_copied_link_leaves_the_clipboard_with_its_request() {
    for (text_copied_later, left) in [(None, ""), (Some("my text"), "my text")] {
        let mut rig = Rig::open();
        rig.browser.store(false, Ordering::SeqCst);
        let approval = rig.sign_in_waits();
        rig.see("Your browser did not open.");
        rig.click("Copy Link");
        assert_eq!(rig.app.clipboard.read_text().unwrap().as_deref(), Some(LINK));
        assert!(!rig.app.ui.status.contains("needle"));
        if let Some(text) = text_copied_later {
            let _ = rig.app.clipboard.write_text(text).unwrap();
        }
        rig.escape();
        assert_eq!(rig.app.clipboard.read_text().unwrap().unwrap_or_default(), left);
        drop(approval);
        rig.jobs_end();
    }
}

/// The app's clipboard while another program holds the system's open.
struct Busy(MemoryClipboard, Arc<AtomicBool>);

impl Busy {
    fn ready(&mut self) -> Result<&mut MemoryClipboard, ClipboardError> {
        if self.1.load(Ordering::SeqCst) { Err(ClipboardError::Busy) } else { Ok(&mut self.0) }
    }
}

impl ClipboardBackend for Busy {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        self.ready()?.write(flavors)
    }

    fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
        self.ready()?.read(mimes, limit)
    }

    fn read_image(&mut self, limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        self.ready()?.read_image(limit)
    }

    fn read_files(&mut self, limit: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        self.ready()?.read_files(limit)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        self.0.has(mimes)
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

#[test]
fn a_clipboard_that_another_program_holds_is_cleared_of_the_link_once_it_is_free() {
    let busy = Arc::new(AtomicBool::new(false));
    let mut rig = Rig::with_clipboard(Box::new(Busy(MemoryClipboard::default(), Arc::clone(&busy))));
    rig.open_page();
    rig.browser.store(false, Ordering::SeqCst);
    let approval = rig.sign_in_waits();
    rig.see("Your browser did not open.");
    rig.click("Copy Link");
    busy.store(true, Ordering::SeqCst);
    rig.escape();
    busy.store(false, Ordering::SeqCst);
    assert_eq!(rig.app.clipboard.read_text().unwrap().as_deref(), Some(LINK));
    rig.settle();
    assert_eq!(rig.app.clipboard.read_text().unwrap().unwrap_or_default(), "");
    drop(approval);
    rig.jobs_end();
}

#[test]
fn an_account_list_that_cannot_be_read_is_no_sign_out() {
    let mut rig = Rig::signed_in();
    let known = rig.app.ui.artcraft.known.clone();
    rig.kept.unlisted.store(true, Ordering::SeqCst);
    rig.click("Refresh");
    rig.jobs_end();
    assert!(rig.says("The last known balance was 512 credits"));
    assert!(rig.says("@mira"));
    assert_eq!(rig.app.ui.artcraft.known, known);
    // Nor does the page say that nobody is signed in when the first reading fails.
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    rig.kept.unlisted.store(true, Ordering::SeqCst);
    rig.open_page();
    assert!(rig.says("could not be read"));
    assert!(!rig.says("Sign In with Browser"));
    rig.kept.unlisted.store(false, Ordering::SeqCst);
    rig.click("Try Again");
    rig.see("512 credits");
}

/// A window of its own counts its passes from the start, whatever the count of the one before.
#[test]
fn preferences_opened_again_reads_again_and_offers_the_open_session_again() {
    let mut rig = Rig::open();
    let approval = rig.sign_in_waits();
    rig.app.prefs = None;
    rig.settle();
    for _ in 0..3 {
        rig.service.then(LOGOUT, None);
    }
    approval.send(approved()).unwrap();
    rig.jobs_end();
    assert!(rig.app.ui.status.contains("could not be ended"), "{}", rig.app.ui.status);
    // As the closed window left it, had it drawn the page many times.
    rig.app.artcraft_account.page.drawn = Some(u64::MAX - 1);
    rig.settle();
    prefs_dialog::open(&mut rig.app, Some(PAGE));
    rig.see("it could not be ended");
}

/// What the job that ends sessions did not come to is still open, and what it lost is not reported as ended.
#[test]
fn a_try_again_that_breaks_off_is_not_reported_as_ended() {
    let mut rig = Rig::open();
    let approval = rig.sign_in_waits();
    rig.escape();
    for _ in 0..3 {
        rig.service.then(LOGOUT, None);
    }
    approval.send(approved()).unwrap();
    rig.see("it could not be ended");
    let ctx = rig.app.ui_ctx.clone().unwrap();
    let break_off = |rig: &mut Rig, keeps: bool| {
        let runtime = &mut rig.app.artcraft_account;
        let left = std::mem::take(&mut runtime.left_open);
        let ending = runtime.ending.as_mut().expect("the dialog that tries again");
        ending.job = Some(u64::MAX);
        ending.left = LeftOpen::new(Mutex::new(if keeps { left } else { Vec::new() }));
        let over = Update { job: u64::MAX, news: News::Over };
        prefs_dialog::with_nested(&mut rig.app, |app, nested| take(app, nested, &ctx, over));
    };
    break_off(&mut rig, true);
    assert!(rig.says("it could not be ended"));
    assert_eq!(rig.app.artcraft_account.left_open.len(), 1);
    break_off(&mut rig, false);
    assert!(!rig.says("it could not be ended"));
    assert!(!rig.app.ui.status.contains("ended the sign-in"), "{}", rig.app.ui.status);
}

#[test]
fn an_unread_balance_is_unknown_and_never_zero() {
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    for _ in 0..10 {
        rig.service.then(CREDITS, broken());
    }
    rig.open_page();
    assert!(rig.says("Your credit balance is not available right now."));
    assert!(!rig.says("0 credits"));
    // The balance of a reading before is not shown as the current one.
    rig.service.next.lock().unwrap().clear();
    rig.click("Refresh");
    rig.see("512 credits");
    for _ in 0..10 {
        rig.service.then(CREDITS, broken());
    }
    rig.click("Refresh");
    rig.see("The last known balance was 512 credits");
}

#[test]
fn a_session_the_service_ended_asks_for_a_new_sign_in() {
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    rig.service.then(CREDITS, status(401, json!({"success": false, "error_code": 401})));
    rig.open_page();
    assert!(rig.says("You were signed out of ArtCraft."));
    assert!(rig.says("Sign In"));
}

#[test]
fn a_second_failed_balance_asks_about_the_session_itself() {
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    for _ in 0..20 {
        rig.service.then(CREDITS, broken());
    }
    rig.open_page();
    assert_eq!(rig.service.count(CHECK), 0);
    rig.service.then(CHECK, ok(json!({"success": true, "logged_in": false, "user": null})));
    rig.click("Refresh");
    rig.jobs_end();
    assert_eq!(rig.service.count(CHECK), 1);
    assert!(!rig.says("Sign Out..."), "the page no longer shows the account as signed in");
    assert!(rig.says("Sign In"));
}

#[test]
fn a_locked_password_storage_is_no_sign_out() {
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    rig.kept.locked.store(true, Ordering::SeqCst);
    rig.open_page();
    assert!(rig.says("could not open your saved sign-in"));
    assert_eq!(rig.service.total(), 0);
    // Coming back to the window does not ask for the password again.
    rig.kept.locked.store(false, Ordering::SeqCst);
    rig.frame(READ_AGAIN_SECS, false, vec![]);
    rig.settle();
    assert!(rig.app.artcraft_account.read.is_none());
    rig.click("Try Again");
    rig.see("512 credits");
}

#[test]
fn a_sign_in_from_another_app_is_said_until_the_person_knows_it() {
    let mut rig = Rig::signed_in();
    assert!(rig.says("You signed in from another Craft app."));
    // The next run of the app knows the account.
    let known = rig.app.ui.artcraft.clone();
    assert!(rig.app.prefs_changed, "it is saved");
    let mut next = Rig::new();
    next.kept.sign_in_as("user_1", "mira");
    next.app.ui.artcraft = known.clone();
    next.open_page();
    next.see("512 credits");
    assert!(!next.says("You signed in from another Craft app."));
    let mut other = Rig::new();
    other.kept.sign_in_as("user_2", "noor");
    other.app.ui.artcraft = known;
    other.open_page();
    assert!(other.says("You signed in from another Craft app."), "another account is news");
}

#[test]
fn signing_out_ends_the_session_and_removes_it() {
    let mut rig = Rig::signed_in();
    rig.click("Sign Out...");
    assert!(rig.service.ended().is_empty(), "not before the person confirms");
    rig.click("Sign Out");
    rig.jobs_end();
    assert_eq!(rig.service.ended(), [SESSION]);
    assert!(!rig.kept.holds_session());
    assert!(rig.says("Sign In with Browser"));
    assert!(rig.app.ui.artcraft.known.is_empty());
}

/// An account that the list still has once the person signed out is no sign-in, until another app signs somebody in.
#[test]
fn an_account_left_in_the_list_does_not_count_after_a_sign_out() {
    let signed_in = |rig: &Rig| match access(&rig.app) {
        Access::SignedOut => false,
        Access::Ask(ask) => ask(),
    };
    let mut rig = Rig::signed_in();
    assert!(signed_in(&rig));
    rig.kept.lost.store(true, Ordering::SeqCst);
    rig.click("Sign Out...");
    rig.click("Sign Out");
    rig.jobs_end();
    assert!(rig.kept.holds_session(), "the list has it");
    assert!(!signed_in(&rig));
    rig.kept.sign_in_as("user_2", "ana");
    assert!(signed_in(&rig));
}

/// The service ended the session. The list still has its account, until another app signs the same person in.
#[test]
fn a_new_sign_in_of_the_same_account_counts() {
    let signed_in = |rig: &Rig| match access(&rig.app) {
        Access::SignedOut => false,
        Access::Ask(ask) => ask(),
    };
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    rig.service.then(CREDITS, Some((401, json!({"success": false, "error_code": 401}).to_string().into_bytes())));
    rig.open_page();
    assert!(rig.says("You were signed out of ArtCraft."));
    assert!(!signed_in(&rig));
    *rig.kept.saved.lock().unwrap() = Some(saved("user_1", "", SESSION));
    assert!(!signed_in(&rig), "another name is no new sign-in");
    rig.kept.sign_in_as("user_1", "mira");
    assert!(signed_in(&rig));
    // The page reads it when its window comes back to the front.
    rig.frame(READ_AGAIN_SECS, false, vec![]);
    rig.frame(0.1, true, vec![]);
    rig.jobs_end();
    assert!(rig.says("512 credits"));
}

/// The list can't be read when the sign-out ends, and it still has the account as it was.
#[test]
fn a_list_that_cannot_be_read_after_a_sign_out_does_not_make_its_account_new() {
    let signed_in = |rig: &Rig| match access(&rig.app) {
        Access::SignedOut => false,
        Access::Ask(ask) => ask(),
    };
    let mut rig = Rig::signed_in();
    rig.kept.lost.store(true, Ordering::SeqCst);
    rig.kept.unlisted.store(true, Ordering::SeqCst);
    rig.app.artcraft_account.updates.0.send(Update { job: u64::MAX, news: News::SignedOut }).unwrap();
    rig.settle();
    assert!(matches!(rig.app.artcraft_account.account, Some(Account::SignedOut(_))));
    rig.kept.unlisted.store(false, Ordering::SeqCst);
    assert!(rig.kept.holds_session(), "the list has it");
    assert!(!signed_in(&rig));
    rig.kept.sign_in_as("user_1", "mira");
    assert!(signed_in(&rig));
}

/// Another app can sign somebody in between the end of a sign-out and its news.
#[test]
fn a_sign_in_just_after_a_sign_out_counts() {
    let mut rig = Rig::signed_in();
    rig.kept.sign_in_as("user_2", "ana");
    rig.app.artcraft_account.updates.0.send(Update { job: u64::MAX, news: News::SignedOut }).unwrap();
    rig.settle();
    assert!(matches!(rig.app.artcraft_account.account, Some(Account::SignedOut(_))));
    let Access::Ask(ask) = access(&rig.app) else { panic!("the list is asked") };
    assert!(ask());

    // The window gets the focus back before the news is taken, and has read the list by then.
    for (id, name) in [("user_2", "ana"), ("user_1", "mira")] {
        let mut rig = Rig::signed_in();
        rig.click("Sign Out...");
        rig.app.artcraft_account.sign_out.as_mut().unwrap().job = Some(u64::MAX);
        rig.kept.sign_in_as(id, name);
        rig.frame(0.1, true, vec![Event::WindowFocused(true)]);
        rig.app.artcraft_account.updates.0.send(Update { job: u64::MAX, news: News::SignedOut }).unwrap();
        rig.settle();
        assert!(matches!(rig.app.artcraft_account.account, Some(Account::SignedOut(_))));
        let Access::Ask(ask) = access(&rig.app) else { panic!("the list is asked") };
        assert!(ask(), "{id}");
    }
}

/// The panel pays with the sign-in, which goes with an account that left the shared list.
#[test]
fn an_account_that_left_the_list_pays_for_nothing() {
    let mut rig = Rig::signed_in();
    forget_if_changed(&mut rig.app);
    assert!(rig.app.artcraft_account.login.is_some(), "the list still has the account");
    rig.kept.sign_in_as("user_2", "ana");
    forget_if_changed(&mut rig.app);
    assert!(rig.app.artcraft_account.login.is_none());
}

/// The reading loaded the first account before another Craft app signed someone else in.
#[test]
fn an_account_that_left_the_list_during_a_reading_is_replaced_after_it() {
    let mut rig = Rig::signed_in();
    let reply = rig.service.hold_at(CREDITS);
    rig.app.artcraft_account.login = None;
    rig.click("Refresh");
    rig.until(|rig| rig.app.artcraft_account.login.is_some());
    rig.kept.sign_in_as("user_2", "ana");
    rig.frame(0.1, true, vec![Event::WindowFocused(true)]);
    assert!(rig.app.artcraft_account.read.is_some());
    reply.send(broken()).unwrap();
    rig.until(|rig| rig.app.artcraft_account.shown.as_deref() == Some("user_2") && rig.app.artcraft_account.read.is_none());
    let pays = rig.app.artcraft_account.login.as_ref().map(|login| login.person.id.as_str());
    assert_eq!(pays, Some("user_2"));
}

#[test]
fn a_sign_out_that_removes_the_descriptions_clears_the_one_in_the_panel() {
    for (forget, left) in [(false, "A red fox"), (true, "")] {
        let mut rig = Rig::signed_in();
        *rig.app.artcraft_generate.description() = "A red fox".to_owned();
        rig.click("Sign Out...");
        if forget {
            rig.click("Also remove this account's descriptions and picture list from this computer");
        }
        assert_eq!(rig.app.artcraft_generate.description(), "A red fox", "not before the person confirms");
        rig.click("Sign Out");
        rig.jobs_end();
        assert!(!rig.kept.holds_session());
        assert_eq!(rig.app.artcraft_generate.description(), left);
    }
}

#[test]
fn use_another_account_asks_first_while_a_picture_is_being_made() {
    let mut rig = Rig::signed_in();
    let _approval = rig.service.hold();
    rig.app.artcraft_generate.set_sending();
    rig.click("Use Another Account...");
    assert!(rig.says("A picture is still being made."));
    rig.escape();
    assert!(!rig.says("A picture is still being made."));
    assert!(rig.app.artcraft_account.sign_in.is_none() && rig.app.artcraft_account.switching.is_none());

    rig.click("Use Another Account...");
    rig.agent_click("Continue");
    assert!(rig.app.artcraft_account.sign_in.is_none(), "automation starts no sign-in");
    assert_eq!(rig.service.count(CREATE), 0);

    if rig.app.artcraft_account.switching.is_none() {
        rig.click("Use Another Account...");
    }
    rig.click("Continue");
    rig.see("Waiting for your approval...");
    assert_eq!(rig.service.count(CREATE), 1);
}

#[test]
fn confirming_a_sign_out_stops_a_request_that_has_not_gone_out() {
    let mut rig = Rig::signed_in();
    // The sign-out does not succeed, so the account stays open.
    for _ in 0..3 {
        rig.service.then(LOGOUT, None);
    }
    let unsent = rig.app.artcraft_generate.unsent();
    rig.click("Sign Out...");
    assert!(!unsent.is_cancelled(), "not before the person confirms");
    rig.click("Sign Out");
    rig.see("ArtCraft could not be reached.");
    assert!(unsent.is_cancelled() && rig.kept.holds_session());
}

#[test]
fn a_sign_out_without_the_service_offers_to_remove_the_sign_in_here() {
    let mut rig = Rig::signed_in();
    for _ in 0..3 {
        rig.service.then(LOGOUT, None);
    }
    rig.click("Sign Out...");
    rig.click("Sign Out");
    rig.see("ArtCraft could not be reached.");
    assert!(rig.kept.holds_session(), "still signed in");
    rig.click("Remove from This Computer");
    rig.click("Remove Sign-In");
    rig.jobs_end();
    assert!(!rig.kept.holds_session());
    assert!(rig.says("Sign In with Browser"));
}

#[test]
fn signing_out_leaves_a_sign_in_that_another_app_saved_meanwhile() {
    // Another account, before the person confirms.
    let mut rig = Rig::signed_in();
    rig.click("Sign Out...");
    rig.kept.sign_in_as("user_2", "noor");
    rig.click("Sign Out");
    rig.jobs_end();
    assert!(rig.service.ended().is_empty() && rig.kept.holds_session());
    assert!(rig.app.ui.status.contains("Nobody was signed out"), "{}", rig.app.ui.status);
    assert!(rig.says("@noor"), "the page shows who is signed in now");

    // A newer session of the same account, after a sign-out that did not reach the service.
    let mut rig = Rig::signed_in();
    for _ in 0..3 {
        rig.service.then(LOGOUT, None);
    }
    rig.click("Sign Out...");
    rig.click("Sign Out");
    rig.see("ArtCraft could not be reached.");
    *rig.kept.saved.lock().unwrap() = Some(saved("user_1", "mira", "needle-session.newer"));
    rig.click("Remove from This Computer");
    rig.click("Remove Sign-In");
    rig.jobs_end();
    assert!(rig.kept.holds_session());
    assert!(rig.app.ui.status.contains("Nobody was signed out"), "{}", rig.app.ui.status);
}

#[test]
fn a_sign_in_this_computer_cannot_remove_is_not_reported_as_removed() {
    let mut rig = Rig::signed_in();
    rig.kept.no_removing.store(true, Ordering::SeqCst);
    rig.click("Sign Out...");
    rig.click("Sign Out");
    rig.see("could not remove your sign-in");
    assert!(rig.kept.holds_session());
}

#[test]
fn automation_changes_nothing_on_the_page() {
    let mut rig = Rig::open();
    rig.agent_click("Sign In with Browser");
    rig.agent_click(USE_ARTCRAFT);
    rig.agent_click("Open ArtCraft Website");
    assert!(rig.app.ui.artcraft.on);
    assert!(rig.app.artcraft_account.sign_in.is_none());
    assert!(rig.sites.is_empty() && rig.opened.lock().unwrap().is_empty());
    assert_eq!(rig.service.total(), 0);

    let mut rig = Rig::signed_in();
    let asked = rig.service.total();
    rig.agent_click("Sign Out...");
    rig.agent_click("Refresh");
    assert!(rig.app.artcraft_account.sign_out.is_none());
    assert_eq!(rig.service.total(), asked);

    // Nor does it answer a dialog the person opened.
    rig.click("Sign Out...");
    rig.agent_click("Sign Out");
    rig.settle();
    assert!(rig.service.ended().is_empty() && rig.kept.holds_session());
}

#[test]
fn turned_off_the_page_reads_nothing_and_keeps_the_sign_in() {
    let mut rig = Rig::signed_in();
    let asked = rig.service.total();
    rig.click(USE_ARTCRAFT);
    assert!(!rig.app.ui.artcraft.on);
    assert!(rig.app.prefs_changed, "it is saved without OK");
    assert!(!rig.says("512 credits"));
    assert!(!rig.says("Sign Out..."));
    rig.app.prefs = None;
    rig.settle();
    prefs_dialog::open(&mut rig.app, Some(PAGE));
    rig.frame(100.0, true, vec![]);
    rig.settle();
    assert_eq!(rig.service.total(), asked);
    assert!(rig.kept.holds_session());
    rig.click(USE_ARTCRAFT);
    rig.see("512 credits");
}

#[test]
fn turning_artcraft_off_stops_a_reading_before_its_next_request() {
    // While the password storage has not answered.
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    let (answer, slow) = channel();
    *rig.kept.slow.lock().unwrap() = Some(slow);
    prefs_dialog::open(&mut rig.app, Some(PAGE));
    rig.settle();
    assert!(rig.app.artcraft_account.read.is_some());
    rig.click(USE_ARTCRAFT);
    assert!(!rig.app.ui.artcraft.on);
    drop(answer);
    rig.last_job_ends();
    assert_eq!(rig.service.total(), 0);

    // While the balance is on its way, before the question about the session itself.
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    for _ in 0..20 {
        rig.service.then(CREDITS, broken());
    }
    rig.open_page();
    let reply = rig.service.hold_at(CREDITS);
    rig.click("Refresh");
    rig.click(USE_ARTCRAFT);
    reply.send(broken()).unwrap();
    rig.last_job_ends();
    assert_eq!(rig.service.count(CHECK), 0);
}

#[test]
fn a_charge_during_a_sign_in_is_read_once_the_sign_in_is_given_up() {
    let mut rig = Rig::signed_in();
    let _approval = rig.service.hold();
    rig.click("Use Another Account...");
    rig.see("Waiting for your approval...");
    let read = rig.service.count(CREDITS);
    let ctx = rig.app.ui_ctx.clone().unwrap();
    read_after_charge(&mut rig.app, &ctx);
    rig.settle();
    assert_eq!(rig.service.count(CREDITS), read);
    assert!(!rig.app.artcraft_account.balance_is_current(), "the balance shown is from before the charge");

    rig.escape();
    rig.until(|rig| rig.app.artcraft_account.balance_is_current());
    assert_eq!(rig.service.count(CREDITS), read + 1);
}

#[test]
fn the_account_before_is_not_signed_in_while_another_ones_sign_in_is_saved() {
    let mut runtime = Runtime::default();
    assert!(!runtime.is_not("user_1"), "nothing is known before the first reading");
    runtime.account = Some(Account::Locked(AccountName::new("mira").unwrap()));
    runtime.shown = Some("user_1".to_owned());
    assert!(!runtime.is_not("user_1"));
    assert!(runtime.is_not("user_2"));

    runtime.sign_in = Some(SignIn {
        job: 1,
        cancel: CancelToken::new(),
        answer: None,
        link: None,
        dialog: None,
        name: None,
        no_browser: false,
        interrupted: false,
        stopped: false,
    });
    assert!(runtime.is_not("user_1"));
}

#[test]
fn the_previous_account_is_hidden_while_a_replacement_sign_in_is_saved() {
    let account = |name| Some(Account::SignedIn(SignedIn::new(AccountName::new(name).unwrap(), Balance::Loading)));
    let mut runtime = Runtime { shown: Some("user_1".to_owned()), account: account("mira"), ..Runtime::default() };
    assert!(runtime.shows("user_1"));

    runtime.sign_in = Some(SignIn {
        job: 1,
        cancel: CancelToken::new(),
        answer: None,
        link: None,
        dialog: None,
        name: None,
        no_browser: false,
        interrupted: false,
        stopped: false,
    });
    runtime.account = account("noor");
    assert!(!runtime.shows("user_1"));
}

#[test]
fn coming_back_to_the_window_reads_the_balance_again_after_a_rest() {
    let mut rig = Rig::signed_in();
    let read = |rig: &Rig| rig.service.count(CREDITS);
    let first = read(&rig);
    rig.frame(0.1, false, vec![]);
    rig.frame(0.1, true, vec![]);
    rig.jobs_end();
    assert_eq!(read(&rig), first, "a quick look away");
    rig.frame(READ_AGAIN_SECS, true, vec![]);
    rig.jobs_end();
    assert_eq!(read(&rig), first, "no timer");
    rig.frame(0.1, false, vec![]);
    rig.frame(0.1, true, vec![]);
    rig.jobs_end();
    assert_eq!(read(&rig), first + 1);
}

#[test]
fn quitting_ends_a_session_nobody_confirmed() {
    let mut rig = Rig::open();
    rig.sign_in_waits().send(approved()).unwrap();
    rig.see("Is this you?");
    assert!(!rig.app.finish_artcraft(GIVE_UP));
    assert_eq!(rig.service.ended(), [SESSION]);
    assert!(!rig.kept.holds_session());
}

#[test]
fn quitting_while_a_sign_in_is_saved_keeps_whose_it_is() {
    let mut rig = Rig::open();
    let who = Who::new("user_1".to_owned(), "mira").unwrap();
    // The job's news come after the last frame.
    let mut quit_after = |news: News| {
        rig.app.artcraft_account.finishing.insert(u64::MAX);
        for news in [news, News::Over] {
            rig.app.artcraft_account.updates.0.send(Update { job: u64::MAX, news }).unwrap();
        }
        (rig.app.finish_artcraft(GIVE_UP), rig.app.ui.artcraft.known.clone())
    };
    assert_eq!(quit_after(News::Saved(who.clone(), None)), (true, who.mark()), "the preferences need saving");
    assert_eq!(quit_after(News::Saved(who.clone(), None)), (false, who.mark()));
    assert_eq!(quit_after(News::SignedOut), (true, String::new()));
}

/// The dialogs of a sign-in and of a session that stays open have one name.
#[test]
fn no_sign_in_starts_while_an_earlier_one_is_being_ended() {
    let mut rig = Rig::open();
    let approval = rig.sign_in_waits();
    rig.escape();
    for _ in 0..3 {
        rig.service.then(LOGOUT, None);
    }
    approval.send(approved()).unwrap();
    rig.see("it could not be ended");
    rig.app.artcraft_account.ending.as_mut().expect("the dialog that tries again").job = Some(u64::MAX);
    rig.escape();
    rig.click("Sign In with Browser");
    assert!(rig.app.artcraft_account.sign_in.is_none());
    assert!(rig.app.ui.status.contains("still ending"), "{}", rig.app.ui.status);
}

#[test]
fn an_account_lost_by_a_failed_save_is_reported_and_can_be_ended() {
    let mut rig = Rig::signed_in();
    rig.use_another_and_lose_both();
    rig.escape();
    rig.see("The old account is signed out here");
    let before = rig.service.ended().len();
    rig.click("Try Again");
    rig.jobs_end();
    assert_eq!(rig.service.ended().len(), before + 1);
    assert!(rig.app.artcraft_account.left_open.is_empty());
}

#[test]
fn trying_a_failed_sign_in_again_ends_the_session_it_lost_first() {
    let mut rig = Rig::signed_in();
    rig.use_another_and_lose_both();
    let before = rig.service.ended().len();
    rig.click("Try Again");
    assert!(rig.says("The old account is signed out here"));
    assert_eq!(rig.service.count(CREATE), 1, "no new request yet");
    rig.click("Try Again");
    rig.jobs_end();
    assert_eq!(rig.service.ended().len(), before + 1);
    assert!(rig.app.artcraft_account.left_open.is_empty());
    let _approval = rig.service.hold();
    rig.click("Sign In with Browser");
    rig.see("Waiting for your approval...");
    assert_eq!(rig.service.count(CREATE), 2);
}

#[test]
fn a_failed_sign_in_is_not_tried_again_before_it_is_known_what_it_lost() {
    let mut rig = Rig::signed_in();
    rig.kept.unlisted.store(true, Ordering::SeqCst);
    rig.use_another_and_lose_both();
    rig.kept.unlisted.store(false, Ordering::SeqCst);
    // A reading waits for the password storage, which holds a newer session of another Craft app by now.
    *rig.kept.saved.lock().unwrap() = Some(saved("user_1", "mira", "needle-session.newer"));
    let (answer, slow) = channel();
    *rig.kept.slow.lock().unwrap() = Some(slow);
    let ctx = rig.app.ui_ctx.clone().unwrap();
    start_reading(&mut rig.app, &ctx, true);
    rig.click("Try Again");
    assert!(rig.app.ui.status.contains("Still checking"), "{}", rig.app.ui.status);
    assert_eq!(rig.service.count(CREATE), 1);
    drop(answer);
    rig.jobs_end();
    rig.click("Try Again");
    assert!(rig.says("The old account is signed out here"));
    assert_eq!(rig.service.count(CREATE), 1);
}

/// An account list that stays unread does not keep the person from signing in, and the session that turns out to have
/// been there is replaced and ended as any other.
#[test]
fn a_failed_sign_in_can_be_tried_again_when_nothing_tells_what_it_lost() {
    let older = || Some(saved("user_1", "mira", "needle-session.older"));
    let mut rig = Rig::new();
    *rig.kept.saved.lock().unwrap() = older();
    rig.open_page();
    rig.kept.unlisted.store(true, Ordering::SeqCst);
    rig.sign_in_waits().send(approved()).unwrap();
    rig.see("Is this you?");
    rig.kept.loses.store(true, Ordering::SeqCst);
    rig.click("Continue");
    rig.see("This computer could not save your sign-in");
    rig.jobs_end();
    assert_eq!(rig.app.artcraft_account.displaced.len(), 1);
    rig.kept.loses.store(false, Ordering::SeqCst);
    *rig.kept.saved.lock().unwrap() = older();
    let approval = rig.service.hold();
    rig.click("Try Again");
    rig.see("Waiting for your approval...");
    assert_eq!(rig.service.count(CREATE), 2);
    approval.send(approved()).unwrap();
    rig.see("Is this you?");
    rig.kept.unlisted.store(false, Ordering::SeqCst);
    rig.click("Continue");
    rig.see("512 credits");
    rig.jobs_end();
    assert!(rig.service.ended().iter().any(|session| session == "needle-session.older"));
    assert!(rig.app.artcraft_account.displaced.is_empty() && rig.app.artcraft_account.left_open.is_empty());
}

#[test]
fn a_failed_save_that_loses_an_account_this_app_never_showed_is_reported() {
    let mut rig = Rig::open();
    rig.sign_in_waits().send(approved()).unwrap();
    rig.see("Is this you?");
    // Another Craft app signs in before the person answers.
    rig.kept.sign_in_as("user_2", "noor");
    rig.kept.loses.store(true, Ordering::SeqCst);
    rig.click("Continue");
    rig.see("This computer could not save your sign-in");
    rig.jobs_end();
    rig.escape();
    rig.see("The old account is signed out here");
    assert_eq!(rig.app.artcraft_account.left_open.len(), 1, "it can still be ended");
}

#[test]
fn a_session_that_is_still_saved_after_a_failed_save_is_not_offered_to_be_ended() {
    // The same account can also have a newer session there, from another Craft app: then the one before is still open.
    for (now, says, left_open) in [(SESSION, "512 credits", 0), ("needle-session.newer", "The old account is signed out here", 1)] {
        let mut rig = Rig::signed_in();
        let approval = rig.service.hold();
        rig.click("Use Another Account...");
        rig.see("Waiting for your approval...");
        approval.send(approved()).unwrap();
        rig.see("Is this you?");
        rig.kept.sign_in_as("user_2", "noor");
        rig.kept.loses.store(true, Ordering::SeqCst);
        // Nothing is read while ArtCraft is off, so the reading comes when the store shows its account again.
        rig.app.ui.artcraft.on = false;
        rig.click("Continue");
        rig.see("This computer could not save your sign-in");
        rig.jobs_end();
        rig.escape();
        assert_eq!(rig.app.artcraft_account.displaced.len(), 1);
        *rig.kept.saved.lock().unwrap() = Some(saved("user_2", "noor", now));
        rig.app.ui.artcraft.on = true;
        rig.see(says);
        assert!(rig.app.artcraft_account.displaced.is_empty());
        assert_eq!(rig.app.artcraft_account.left_open.len(), left_open, "{now}");
    }
}

/// The list names one account, and the session read after it is of another one by then.
#[test]
fn a_balance_is_shown_with_the_account_whose_session_was_asked() {
    let mut rig = Rig::new();
    rig.kept.sign_in_as("user_1", "mira");
    *rig.kept.after_list.lock().unwrap() = Some(saved("user_2", "noor", SESSION));
    rig.open_page();
    assert!(rig.says("512 credits"));
    assert!(rig.says("@noor") && !rig.says("@mira"));
    forget_if_changed(&mut rig.app);
    assert!(rig.app.artcraft_account.login.is_some(), "the list has this account now");
}

/// The person can turn ArtCraft off while the sign-in they confirmed is being saved.
#[test]
fn a_failed_save_of_a_sign_in_that_was_given_up_is_said() {
    let mut rig = Rig::open();
    rig.app.artcraft_account.updates.0.send(Update { job: u64::MAX, news: News::NotSaved }).unwrap();
    rig.settle();
    assert!(rig.app.ui.status.contains("could not save your ArtCraft sign-in"), "{}", rig.app.ui.status);
}
