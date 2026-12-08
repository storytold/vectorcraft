//! Preferences › Language Packs and the missing-pack bar, over a stand-in for the font store. The packs backend is
//! the whole process's, and with one set the bar shows over any document in a language without a dictionary, so
//! each test that sets it runs in a process of its own ([`crate::testing::in_own_process`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use egui::accesskit::TreeUpdate;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::packs::{self, Backend, Cancel, Pack};

use super::*;
use crate::Services;

/// A stand-in for the font store: it lists a Konkani pack once the list was fetched (or from the start), and installs
/// it by writing its files. Konkani: no system has a Hunspell dictionary for it, so what the bar offers doesn't
/// depend on the machine.
struct Fake {
    dir: PathBuf,
    network: AtomicBool,
    fetched: AtomicBool,
    install_gate: Mutex<Option<mpsc::Receiver<()>>>,
}

impl Fake {
    fn new(name: &str, fetched: bool) -> Arc<Fake> {
        let dir = std::env::temp_dir().join(format!("vc-ui-packs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = Arc::new(Fake { dir, network: AtomicBool::new(false), fetched: AtomicBool::new(fetched), install_gate: Mutex::default() });
        packs::set_backend(Some(fake.clone()));
        fake
    }

    fn downloads(&self) -> bool {
        self.network.load(Ordering::Relaxed)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn konkani() -> Pack {
    Pack {
        locale: "kok".into(),
        name: "कोंकणी".into(),
        size: 2_400_000,
        licence: "MIT".into(),
        class: "Embeddable".into(),
        spelling: true,
        hyphenation: true,
    }
}

/// Writes a small Konkani pack into `packs/kok`, laid out as the font store unpacks one.
fn write_konkani_pack(packs: &Path) {
    let dir = packs.join("kok");
    std::fs::create_dir_all(dir.join("LICENCES")).unwrap();
    std::fs::write(dir.join("pack.toml"), "locale = \"kok\"\nname = \"कोंकणी\"\nlicence = \"MIT\"\n").unwrap();
    std::fs::write(dir.join("LICENCES").join("COPYING"), "Test licence text.").unwrap();
    std::fs::write(dir.join("spelling.aff"), "SET UTF-8\n").unwrap();
    std::fs::write(dir.join("spelling.dic"), "1\nघर\n").unwrap();
}

impl Backend for Fake {
    fn packs_dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn downloads_on(&self) -> bool {
        self.downloads()
    }

    fn cached_index(&self) -> Vec<Pack> {
        if self.fetched.load(Ordering::Relaxed) { vec![konkani()] } else { Vec::new() }
    }

    fn fetch_index(&self, _: &Cancel) -> Result<Vec<Pack>, String> {
        assert!(self.downloads(), "a fetch only once downloading is on");
        self.fetched.store(true, Ordering::Relaxed);
        Ok(self.cached_index())
    }

    fn install(&self, locale: &str, _: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
        assert!(self.downloads(), "an install only once downloading is on");
        assert_eq!(locale, "kok");
        let gate = self.install_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.recv_timeout(Duration::from_secs(10)).map_err(|e| e.to_string())?;
        }
        progress(1, 1);
        write_konkani_pack(&self.dir);
        Ok(())
    }

    fn remove(&self, locale: &str) -> Result<(), String> {
        std::fs::remove_dir_all(self.dir.join(locale)).map_err(|e| e.to_string())
    }

    fn enable_downloads(&self) -> Result<(), String> {
        self.network.store(true, Ordering::Relaxed);
        Ok(())
    }
}

/// Takes the backend away when the test ends, also when it failed.
struct NoBackend;

impl Drop for NoBackend {
    fn drop(&mut self) {
        packs::run_in_background(false);
        packs::set_backend(None);
    }
}

fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()))
}

/// One frame of the whole app, as the hosts run it → its accessibility tree.
fn frame(a: &mut VectorcraftApp, events: Vec<Event>) -> TreeUpdate {
    let ctx = a.ui_ctx.clone().expect("a window context");
    let time = ctx.input(|i| i.time) + 0.1;
    let raw = RawInput {
        events,
        time: Some(time),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 900.0))),
        focused: true,
        ..Default::default()
    };
    crate::testing::app_frame(a, &ctx, raw).platform_output.accesskit_update.expect("an accessibility tree")
}

/// Frames until no install or fetch of the list runs and none waits to start (the bar's wanted pack), then one more,
/// whose tick announces what ended.
fn idle(a: &mut VectorcraftApp) {
    let start = std::time::Instant::now();
    loop {
        frame(a, vec![]);
        let status = packs::status();
        if status.installing.is_empty() && !status.refreshing && a.language_packs.wanted.is_none() {
            break;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "the pack work never ended");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    frame(a, vec![]);
}

/// [`idle`], then frames until the layout holds still → the last one's tree.
fn settled(a: &mut VectorcraftApp) -> TreeUpdate {
    idle(a);
    for _ in 0..5 {
        frame(a, vec![]);
    }
    frame(a, vec![])
}

fn labels(tree: &TreeUpdate) -> Vec<String> {
    tree.nodes.iter().filter_map(|(_, n)| n.label().map(str::to_string)).collect()
}

fn has(tree: &TreeUpdate, part: &str) -> bool {
    labels(tree).iter().any(|l| l.contains(part))
}

/// The centre of the control named `label` exactly (Install, not the Installed heading).
fn spot(tree: &TreeUpdate, label: &str) -> Option<Pos2> {
    spot_where(tree, |l| l == label)
}

/// The centre of the control whose name starts with `start` (`Install (` and the size).
fn spot_starting(tree: &TreeUpdate, start: &str) -> Option<Pos2> {
    spot_where(tree, |l| l.starts_with(start))
}

fn spot_where(tree: &TreeUpdate, named: impl Fn(&str) -> bool) -> Option<Pos2> {
    let (_, node) = tree.nodes.iter().find(|(_, n)| n.label().is_some_and(|l| named(l.trim())) && n.bounds().is_some())?;
    let b = node.bounds()?;
    Some(Pos2::new((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5))
}

/// The person's own click at `at` (not the control channel's).
fn click(a: &mut VectorcraftApp, at: Pos2) {
    frame(a, vec![Event::PointerMoved(at)]);
    for pressed in [true, false] {
        frame(a, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    }
    idle(a);
}

/// An agent's click on the control named `name`, through the control channel.
fn agent_click(a: &mut VectorcraftApp, name: &str) {
    let ctx = a.ui_ctx.clone().expect("a window context");
    let (request, _reply) = craft::automation::ControlRequest::new("ui.click", json!({"control": {"name": name}}));
    let _ = crate::control::handle(a, &ctx, &request);
    for _ in 0..3 {
        frame(a, vec![]);
    }
    idle(a);
}

fn installed() -> Vec<String> {
    packs::installed().into_iter().map(|p| p.locale).collect()
}

/// A document with type in Konkani.
fn konkani_document(a: &mut VectorcraftApp) {
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = a.run("text.create", json!({"x": 10, "y": 50, "text": "घर"})).unwrap()["id"].clone();
    a.run("text.setFormat", json!({"ids": [id], "language": "Konkani"})).unwrap();
}

#[test]
fn the_page_installs_and_removes_a_pack_on_the_persons_click() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::the_page_installs_and_removes_a_pack_on_the_persons_click") {
        return;
    }
    let _none = NoBackend;
    let fake = Fake::new("page", true);
    let mut a = app();
    crate::prefs_dialog::open(&mut a, Some("language packs"));
    let tree = settled(&mut a);
    assert!(has(&tree, "Konkani (कोंकणी)"), "the pack is listed by name: {:?}", labels(&tree));
    assert!(has(&tree, "Spelling and hyphenation"), "with what it provides");
    assert!(has(&tree, "Downloading is off"), "and says downloading is off");
    let install = spot(&tree, "Install").expect("an Install button");
    click(&mut a, install);
    assert!(fake.downloads(), "the person's click turned downloading on");
    assert_eq!(installed(), ["kok"]);
    assert!(a.ui.status.contains("installed"), "the end is announced: {}", a.ui.status);
    let tree = settled(&mut a);
    assert!(!has(&tree, "Downloading is off"));
    let remove = spot(&tree, "Remove").expect("a Remove button for the installed pack");
    click(&mut a, remove);
    assert!(installed().is_empty(), "removed");
    assert!(spot(&settled(&mut a), "Install").is_some(), "the pack can be installed again");
}

#[test]
fn a_faked_click_never_turns_on_downloading() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::a_faked_click_never_turns_on_downloading") {
        return;
    }
    let _none = NoBackend;
    let fake = Fake::new("agent", true);
    let mut a = app();
    crate::prefs_dialog::open(&mut a, Some("Language Packs"));
    settled(&mut a);
    agent_click(&mut a, "Install");
    assert!(!fake.downloads(), "an injected click is no consent");
    assert!(installed().is_empty(), "nothing installed");
    assert!(has(&settled(&mut a), "Only you can turn on downloading"), "the row says why");
    // Once the person turned it on, the refusal goes, and an agent installs.
    fake.enable_downloads().unwrap();
    assert!(!has(&settled(&mut a), "Only you can turn on downloading"), "the refusal no longer holds");
    agent_click(&mut a, "Install");
    assert_eq!(installed(), ["kok"]);
}

/// A failure that took a refusal's place is a failure: downloading coming on drops refusals only.
#[test]
fn a_failure_after_a_refusal_outlasts_downloading_coming_on() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::a_failure_after_a_refusal_outlasts_downloading_coming_on") {
        return;
    }
    let _none = NoBackend;
    let fake = Fake::new("refused-then-failed", true);
    let mut a = app();
    crate::prefs_dialog::open(&mut a, Some("Language Packs"));
    settled(&mut a);
    agent_click(&mut a, "Install");
    assert!(has(&settled(&mut a), "Only you can turn on downloading"), "refused first");
    // Removing a pack that isn't installed fails under the same locale.
    remove(&mut a, "kok");
    let failure = a.language_packs.errors.get("kok").cloned().expect("the removal's failure");
    assert!(!failure.contains("Only you can turn on downloading"), "{failure}");
    fake.enable_downloads().unwrap();
    settled(&mut a);
    assert_eq!(a.language_packs.errors.get("kok"), Some(&failure), "the failure stays once downloading is on");
}

#[test]
fn immediate_pack_errors_reach_the_status_bar() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::immediate_pack_errors_reach_the_status_bar") {
        return;
    }
    let _none = NoBackend;
    let _fake = Fake::new("immediate-errors", true);
    let mut a = app();

    // The engine rejects the install before starting a worker because downloading is off.
    install(&mut a, "kok");
    let install_error = &a.language_packs.errors["kok"];
    assert!(a.ui.status.contains("Couldn't install") && a.ui.status.contains(install_error), "{}", a.ui.status);
    assert!(packs::status().installing.is_empty());

    // The backend rejects removal synchronously because the pack does not exist.
    remove(&mut a, "kok");
    let remove_error = &a.language_packs.errors["kok"];
    assert!(a.ui.status.contains("Couldn't remove") && a.ui.status.contains(remove_error), "{}", a.ui.status);
}

#[test]
fn a_deferred_install_schedules_its_completion_frame() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::a_deferred_install_schedules_its_completion_frame") {
        return;
    }
    let _none = NoBackend;
    let fake = Fake::new("deferred-repaint", false);
    fake.enable_downloads().unwrap();
    packs::run_in_background(true);
    let (finish, gate) = mpsc::channel();
    *fake.install_gate.lock().unwrap() = Some(gate);
    let mut a = app();
    let ctx = a.ui_ctx.clone().expect("a window context");

    // Tick the host without drawing widgets, which can independently ask for repaints.
    let tick = |app: &mut VectorcraftApp| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.tick(ui.ctx()));
        out.textures_delta.clear();
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    for _ in 0..3 {
        tick(&mut a);
    }
    assert_eq!(tick(&mut a), Duration::MAX, "the idle host does not request a frame");

    // The bar's request is pending when the fetch finishes and the host next ticks.
    assert!(refresh(&mut a, "kok"));
    a.language_packs.wanted = Some("kok".into());
    wait_for_pack_worker(|| !packs::status().refreshing);
    let repaint_delay = tick(&mut a);
    assert!(!packs::status().installing.is_empty(), "the deferred install started during the tick");
    assert!(repaint_delay < Duration::MAX, "the host must wake with no further input");

    finish.send(()).unwrap();
    wait_for_pack_worker(|| packs::status().installing.is_empty());
    frame(&mut a, vec![]);
    assert_eq!(installed(), ["kok"]);
    assert!(a.ui.status.contains("is installed"), "the scheduled frame announces completion: {}", a.ui.status);
}

fn wait_for_pack_worker(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "the pack worker did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_bar_gets_the_pack_for_the_documents_language() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::the_bar_gets_the_pack_for_the_documents_language") {
        return;
    }
    let _none = NoBackend;
    // No list yet: the bar offers the language alone, and its button gets the list, then the pack.
    let fake = Fake::new("bar", false);
    let mut a = app();
    konkani_document(&mut a);
    let tree = settled(&mut a);
    assert!(has(&tree, "Konkani spelling and hyphenation need a Language pack."), "{:?}", labels(&tree));
    let get = spot(&tree, "Get Language Pack").expect("the bar's button");
    click(&mut a, get);
    let tree = settled(&mut a);
    assert!(fake.downloads(), "the person's click turned downloading on");
    assert_eq!(installed(), ["kok"], "the list came, then the pack");
    assert!(!has(&tree, "need a Language pack"), "the bar is gone once the language spells: {:?}", labels(&tree));
}

#[test]
fn closing_the_bar_hides_it_for_that_document() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::closing_the_bar_hides_it_for_that_document") {
        return;
    }
    let _none = NoBackend;
    let _fake = Fake::new("close", true);
    let mut a = app();
    konkani_document(&mut a);
    let tree = settled(&mut a);
    assert!(spot_starting(&tree, "Install (").is_some(), "the bar offers the pack with its size: {:?}", labels(&tree));
    let close = ["Dismiss", "Close"].iter().find_map(|l| spot(&tree, l)).unwrap_or_else(|| panic!("the bar's close button: {:?}", labels(&tree)));
    click(&mut a, close);
    assert!(!has(&settled(&mut a), "need a Language pack"), "closed for this document");
    konkani_document(&mut a);
    assert!(has(&settled(&mut a), "need a Language pack"), "another document in the language offers it again");
    assert!(installed().is_empty(), "nothing installed without a click");
}

/// Text from the index isn't ours to trust: control, bidi and tag characters are taken out and it is cut short.
#[test]
fn index_text_is_shown_without_hidden_characters() {
    let hostile = "Nederlands\u{202E}lmth.exe\u{E0041}\u{200B}\n";
    let shown = language_name("zz", Some(hostile));
    assert!(!shown.chars().any(|c| c.is_control() || ('\u{202A}'..='\u{202E}').contains(&c) || ('\u{E0000}'..='\u{E007F}').contains(&c)));
    assert!(shown.starts_with("Nederlands"));
    assert!(language_name("zz", Some(&"x".repeat(100))).chars().count() <= 40, "cut short");
}
