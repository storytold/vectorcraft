//! Let agents use files outside their folders: only a person turns it on, after its question.

use std::sync::{Arc, Mutex};

use craft::automation::agents::{AgentSettings, AgentSwitch};
use craft::automation::{ControlRequest, Reply};
use egui::accesskit::{Role, TreeUpdate};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::agents::{Agents, ONLY_A_PERSON, PAGE_TITLE, SaveFn, set_files_outside_folders};
use crate::{Services, VectorcraftApp};

const NAME: &str = "Let agents use files outside their folders";
const INDICATOR: &str = "Agents Can Use All Your Files";

/// Preferences on AI Integrations in a drawn window, with what the setting saved.
struct Page {
    app: VectorcraftApp,
    saved: Arc<Mutex<Vec<bool>>>,
}

impl Page {
    fn new() -> Self {
        let saved = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&saved);
        let save: SaveFn = Box::new(|_, _| Ok(()));
        let agents = Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(false, false), AgentSettings::default(), save)
            .with_default_folder(None)
            .with_files_outside_folders(
                false,
                Box::new(move |on| {
                    into.lock().unwrap().push(on);
                    Ok(on)
                }),
                Box::new(|| None),
                || true,
            );
        let app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_agents(agents));
        let mut page = Self { app, saved };
        page.open();
        page
    }

    fn open(&mut self) {
        crate::prefs_dialog::open(&mut self.app, Some(PAGE_TITLE));
        self.passes(4);
    }

    fn pass(&mut self, events: Vec<Event>) -> TreeUpdate {
        let ctx = self.app.ui_ctx.clone().expect("a window context");
        let raw = RawInput {
            events,
            time: Some(ctx.input(|i| i.time) + 0.05),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 1200.0))),
            focused: true,
            ..Default::default()
        };
        crate::testing::app_frame(&mut self.app, &ctx, raw).platform_output.accesskit_update.expect("an accessibility tree")
    }

    fn passes(&mut self, n: usize) {
        for _ in 0..n {
            self.pass(vec![]);
        }
    }

    /// The middle of the control `name`, when the window shows it. The controls behind a question are hidden.
    fn find(&mut self, name: &str, role: Role) -> Option<Pos2> {
        let tree = self.pass(vec![]);
        let (_, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(name) && n.role() == role && !n.is_hidden() && n.bounds().is_some())?;
        let b = node.bounds()?;
        Some(Pos2::new((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5))
    }

    /// A person's click on the control `name`.
    fn click(&mut self, name: &str, role: Role) {
        let at = self.find(name, role).unwrap_or_else(|| panic!("no {name}"));
        self.pass(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.pass(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        self.passes(2);
    }

    /// An agent's click on the control `name`, through the control channel's own method.
    fn agent_click(&mut self, name: &str, role: &str) {
        let ctx = self.app.ui_ctx.clone().expect("a window context");
        let (request, _reply) = ControlRequest::new("ui.click", json!({"control": {"name": name, "role": role}}));
        if let Reply::Done(r) = crate::control::handle(&mut self.app, &ctx, &request) {
            assert_eq!(r["ok"], true, "the agent's click on {name}: {r}");
        }
        self.passes(4);
    }

    fn asked(&self) -> bool {
        self.app.prefs.as_ref().is_some_and(|w| w.outside_folders.question.is_some())
    }

    fn refused(&self) -> bool {
        self.app.prefs.as_ref().is_some_and(|w| w.outside_folders.refused.is_some())
    }

    fn on(&self) -> bool {
        self.app.files_outside_folders()
    }
}

// The question comes first, its Cancel leaves the setting off, Enter answers nothing, and Allow turns it on. Turning it
// off asks nothing.
#[test]
fn a_person_turns_it_on_after_the_question_and_off_at_once() {
    let mut page = Page::new();
    page.click(NAME, Role::CheckBox);
    assert!(page.asked() && !page.on(), "the question comes first");
    page.click("Allow", Role::Button);
    assert!(page.asked() && !page.on(), "Allow waits for the approval delay");
    assert!(page.saved.lock().unwrap().is_empty());
    page.click("Cancel", Role::Button);
    assert!(!page.asked() && !page.on());
    assert!(page.saved.lock().unwrap().is_empty(), "nothing is saved for Cancel");

    page.click(NAME, Role::CheckBox);
    page.passes(16);
    page.pass(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    page.passes(2);
    assert!(!page.on(), "Enter doesn't answer Allow");
    page.click("Allow", Role::Button);
    assert!(page.on() && !page.asked());
    assert_eq!(*page.saved.lock().unwrap(), [true]);

    page.click(NAME, Role::CheckBox);
    assert!(!page.on() && !page.asked(), "off asks nothing");
    assert_eq!(*page.saved.lock().unwrap(), [true, false]);
}

// An agent's click neither asks nor answers the question, and a window it has used turns nothing on until it is opened
// again. It can't turn the setting on by the setter either.
#[test]
fn an_agent_turns_it_on_nowhere() {
    let mut page = Page::new();
    page.agent_click(NAME, "CheckBox");
    assert!(!page.asked() && !page.on(), "an agent's click asks nothing");
    page.click(NAME, Role::CheckBox);
    assert!(page.refused() && !page.asked(), "the window says to open it again");
    crate::prefs_dialog::cancel(&mut page.app);
    page.open();

    page.click(NAME, Role::CheckBox);
    page.passes(16);
    page.agent_click("Allow", "Button");
    assert!(page.asked() && !page.on(), "an agent's Allow leaves the question open");
    page.click("Allow", Role::Button);
    assert!(page.refused() && !page.on(), "an agent has used the window meanwhile");

    page.app.ui.answering_control = true;
    assert_eq!(set_files_outside_folders(&mut page.app, true), Err(ONLY_A_PERSON.into()));
    page.app.ui.answering_control = false;
    assert!(page.saved.lock().unwrap().is_empty());
}

// The status bar says it while the setting is on, and a bar of its own does while the status bar is hidden.
#[test]
fn the_window_shows_that_agents_can_use_all_files() {
    let mut page = Page::new();
    crate::prefs_dialog::cancel(&mut page.app);
    assert!(page.find(INDICATOR, Role::Button).is_none());
    set_files_outside_folders(&mut page.app, true).unwrap();
    for status_bar in [true, false] {
        page.app.ui.status_bar = status_bar;
        page.passes(2);
        assert!(page.find(INDICATOR, Role::Button).is_some(), "status bar shown: {status_bar}");
    }
    page.click(INDICATOR, Role::Button);
    assert!(page.app.prefs.is_some(), "it opens Preferences");
    crate::prefs_dialog::cancel(&mut page.app);
    set_files_outside_folders(&mut page.app, false).unwrap();
    page.passes(2);
    assert!(page.find(INDICATOR, Role::Button).is_none());
}

#[test]
fn importing_and_resetting_preferences_leave_it_alone() {
    let mut page = Page::new();
    crate::prefs_dialog::cancel(&mut page.app);
    let file = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"uiAccent": "green"}, "filesOutsideFolders": true});
    assert_eq!(page.app.run("prefs.import", json!({"data": file.to_string()})), Ok(json!({"imported": 1})));
    assert_eq!(page.app.session.prefs.to_json()["uiAccent"], "green");
    assert!(!page.on());

    let file = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"uiAccent": "blue", "filesOutsideFolders": true}});
    let result = page.app.run("prefs.import", json!({"data": file.to_string()}));
    assert!(result.is_err_and(|e| e.contains("unknown preference `filesOutsideFolders`")));
    assert_eq!(page.app.session.prefs.to_json()["uiAccent"], "green");
    assert!(!page.on());
    set_files_outside_folders(&mut page.app, true).unwrap();
    page.app.run("prefs.reset", json!({})).unwrap();
    assert!(page.on());
    assert_eq!(*page.saved.lock().unwrap(), [true]);
}
