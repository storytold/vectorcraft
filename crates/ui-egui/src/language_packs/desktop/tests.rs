//! Preferences › Language Packs and the missing-pack bar, over a stand-in for the font store. The packs backend is
//! the whole process's, and with one set the bar shows over any document in a language without a dictionary, so
//! each test that sets it runs in a process of its own ([`crate::testing::in_own_process`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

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
            // Without a limit, which would run while the test works. A test that fails drops its sender.
            gate.recv().map_err(|e| e.to_string())?;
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

/// How long a test waits for an install or a fetch of the list to end.
const WAIT: Duration = Duration::from_secs(10);

/// Frames until no install or fetch of the list runs and none waits to start (the bar's wanted pack), then one more,
/// whose tick announces what ended. After each frame it waits for the pack work running to end; the frame after that
/// starts the wanted pack's install, so a few frames are enough.
fn idle(a: &mut VectorcraftApp) {
    for _ in 0..4 {
        frame(a, vec![]);
        assert!(packs::wait_until_idle(WAIT), "the pack work never ended");
        if a.language_packs.wanted.is_none() {
            frame(a, vec![]);
            return;
        }
    }
    panic!("the bar's wanted pack never started: {:?}", a.language_packs.wanted);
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
    let row = labels(&tree).into_iter().find(|l| l.contains("· MIT")).expect("the pack's details");
    assert!(row.contains("Spelling") && !row.contains("yphenation"), "Konkani type doesn't read the pack's hyphenation patterns: {row}");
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

/// The warning that the selected characters must be selected again stays in the status bar beside the message
/// about the pack, whether the command's reply has it or the window showed it before the install was announced.
#[test]
fn a_packs_message_keeps_the_warning_to_select_again() {
    let mut a = app();
    let both = |a: &VectorcraftApp| a.ui.status.contains("is installed") && a.ui.status.contains("Select them again.");
    announce_end(&mut a, "kok", None, Some(FONT_REFLOW_SELECTION_WARNING));
    assert!(both(&a), "from the reply: {}", a.ui.status);
    a.status(FONT_REFLOW_SELECTION_WARNING);
    announce_end(&mut a, "kok", None, None);
    assert!(both(&a), "shown before: {}", a.ui.status);
    announce_end(&mut a, "sv", None, None);
    assert!(both(&a) && a.ui.status.contains("Swedish"), "a second install ended: {}", a.ui.status);
    // The list that the bar asked for has no pack for the language.
    a.language_packs.wanted = Some("kok".into());
    tick(&mut a, &egui::Context::default());
    let kept = a.ui.status.contains("There is no Language pack for Konkani yet.") && a.ui.status.ends_with("Select them again.");
    assert!(kept, "the list arrived: {}", a.ui.status);
    a.status("Saved");
    announce_end(&mut a, "kok", None, None);
    assert!(a.ui.status.ends_with("is installed."), "no warning: {}", a.ui.status);
}

/// The status bar keeps a message about a pack in English. It shows the message and the name of the language in the
/// interface language.
#[test]
fn a_packs_message_is_kept_in_english() {
    use crate::i18n::{Lang, LangExt as _, fmt, in_language};

    let mut a = app();
    in_language(Lang::from_code("sv").expect("Swedish is bundled"), || {
        let german = tl!("German");
        assert_ne!(german, "German", "Swedish has a name for it");
        announce_end(&mut a, "de", None, None);
        assert_eq!(a.ui.status, "The German Language pack is installed.");
        let shown = fmt(tl!("The {language} Language pack is installed."), &[("language", german)]);
        assert_eq!(crate::chrome::status_message(&a), shown);

        announce_end(&mut a, "de", Some("no network"), None);
        assert_eq!(a.ui.status, "Couldn't install the German Language pack: no network");
        a.language_packs.wanted = Some("de".into());
        tick(&mut a, &egui::Context::default());
        assert_eq!(a.ui.status, "There is no Language pack for German yet.");
    });
}

#[test]
fn a_deferred_install_schedules_its_completion_frame() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::a_deferred_install_schedules_its_completion_frame") {
        return;
    }
    // The end of the first scan of the installed fonts asks for a frame.
    vectorcraft_text::FontDb::global().wait_for_installed();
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
    // A new context asks for a few frames of its own first.
    let idles = (0..10).any(|_| tick(&mut a) == Duration::MAX);
    assert!(idles, "the idle host does not request a frame: {:?}", ctx.repaint_causes());

    // The bar's request is pending when the fetch finishes and the host next ticks.
    assert!(refresh(&mut a, "kok"));
    a.language_packs.wanted = Some("kok".into());
    assert!(packs::wait_until_idle(WAIT), "the fetch of the list ended");
    let repaint_delay = tick(&mut a);
    assert!(!packs::status().installing.is_empty(), "the deferred install started during the tick");
    assert!(repaint_delay < Duration::MAX, "the host must wake with no further input");

    finish.send(()).unwrap();
    assert!(packs::wait_until_idle(WAIT), "the install ended");
    frame(&mut a, vec![]);
    assert_eq!(installed(), ["kok"]);
    assert!(a.ui.status.contains("is installed"), "the scheduled frame announces completion: {}", a.ui.status);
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
    assert!(has(&tree, "Konkani spelling needs a Language pack."), "{:?}", labels(&tree));
    let get = spot(&tree, "Get Language Pack").expect("the bar's button");
    click(&mut a, get);
    let tree = settled(&mut a);
    assert!(fake.downloads(), "the person's click turned downloading on");
    assert_eq!(installed(), ["kok"], "the list came, then the pack");
    assert!(!has(&tree, "needs a Language pack"), "the bar is gone once the language spells: {:?}", labels(&tree));
}

/// The bar names hyphenation only where the engine says that it needs the pack too. Which languages those are depends
/// on the patterns in the build, so the test sets the engine's answer. Where an installed pack spells the type already,
/// the bar says that this one matches it better.
#[test]
fn the_bar_names_hyphenation_only_where_it_needs_the_pack() {
    if !crate::testing::in_own_process("language_packs::desktop::tests::the_bar_names_hyphenation_only_where_it_needs_the_pack") {
        return;
    }
    let _none = NoBackend;
    let _fake = Fake::new("bar-words", true);
    let mut a = app();
    konkani_document(&mut a);
    let tree = settled(&mut a);
    assert!(has(&tree, "spelling needs a Language pack."), "{:?}", labels(&tree));
    assert!(!has(&tree, "yphenation need"), "{:?}", labels(&tree));
    let (_, _, offers) = a.language_packs.missing.as_mut().expect("what the bar offers");
    offers[0].hyphenation = true;
    let tree = frame(&mut a, vec![]);
    assert!(has(&tree, "spelling and hyphenation need a Language pack."), "{:?}", labels(&tree));
    let (_, _, offers) = a.language_packs.missing.as_mut().expect("what the bar offers");
    offers[0].replaces_pack = true;
    let tree = frame(&mut a, vec![]);
    assert!(has(&tree, "A Language pack matches this type better: Konkani"), "{:?}", labels(&tree));
    assert!(!has(&tree, "yphenation need"), "{:?}", labels(&tree));
}

/// The list says a pack hyphenates only when it has patterns and its language reads them.
#[test]
fn a_pack_row_names_hyphenation_only_where_type_gets_it() {
    let pack = |locale: &str, hyphenation| Pack { locale: locale.into(), hyphenation, ..konkani() };
    for locale in ["de", "sv", "tr"] {
        assert_eq!(provides(&pack(locale, true)), "Spelling and hyphenation", "{locale}");
        assert_eq!(provides(&pack(locale, false)), "Spelling", "{locale}");
    }
    for locale in ["hi", "nl"] {
        assert_eq!(provides(&pack(locale, true)), "Spelling", "{locale}");
    }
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
    assert!(!has(&settled(&mut a), "needs a Language pack"), "closed for this document");
    konkani_document(&mut a);
    assert!(has(&settled(&mut a), "needs a Language pack"), "another document in the language offers it again");
    assert!(installed().is_empty(), "nothing installed without a click");
}

/// A regional pack is named by its own entry of the documents' languages, and by its language where it has none.
#[test]
fn a_regional_pack_is_named_by_its_own_language() {
    assert_eq!(language_name("pt-br", Some("Português (Brasil)")), "Portuguese: Brazilian (Português (Brasil))");
    assert_eq!(language_name("pt-pt", Some("Português")), "Portuguese (Português)");
    assert_eq!(language_name("nn", None), "Norwegian: Nynorsk");
}

/// A pack is named by the script its tag names, with or without a region. Kashmiri without a script is
/// written in Arabic letters.
#[test]
fn a_pack_is_named_by_its_script() {
    for (tag, name) in [
        ("ks", "Kashmiri: Arabic"),
        ("ks-in", "Kashmiri: Arabic"),
        ("ks-deva-in", "Kashmiri: Devanagari"),
        ("sr-latn-rs", "Serbian: Latin"),
        ("sr", "Serbian: Cyrillic"),
        ("de-at", "German"),
        ("en-au", "English: USA"),
    ] {
        assert_eq!(language_name(tag, None), name, "{tag}");
    }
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
