//! A shortcut recorded in the Keyboard Shortcuts dialog, pressed after the dialog closes.

use craft::keymap::Overrides;
use egui::accesskit::{Node, Role};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use serde_json::json;

use crate::keymap::{command_of, stored_key};
use crate::{UiState, VectorcraftApp, shortcut_editor, workspaces};

const SEARCH: &str = "help.commandPalette";

/// The app in a window large enough for the whole dialog.
struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
}

impl Window {
    fn new(app: VectorcraftApp) -> Self {
        let app = crate::testing::windowed(app);
        let ctx = app.ui_ctx.clone().unwrap();
        let mut window = Window { app, ctx };
        window.idle();
        window
    }

    /// A new app that starts with the saved state `ui`, as the app starts with its settings.
    fn start(ui: UiState) -> Self {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui = ui;
        shortcut_editor::use_active_set(&mut app);
        Window::new(app)
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<Node> {
        let time = self.ctx.input(|i| i.time) + 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
            focused: true,
            time: Some(time),
            events,
            ..Default::default()
        };
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, raw);
        out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
    }

    /// Three frames without input; the nodes of the last.
    fn idle(&mut self) -> Vec<Node> {
        self.frame(vec![]);
        self.frame(vec![]);
        self.frame(vec![])
    }

    /// Clicks the dialog's button `name`, else the first whose name starts with it.
    fn click(&mut self, name: &str) {
        let nodes = self.idle();
        let dialog = nodes.iter().find(|n| n.role() == Role::Dialog).and_then(Node::bounds).expect("the dialog is open");
        let inside = |b: &egui::accesskit::Rect| b.x0 >= dialog.x0 && b.x1 <= dialog.x1 && b.y0 >= dialog.y0 && b.y1 <= dialog.y1;
        let named = nodes.iter().filter(|n| n.role() == Role::Button && n.label().is_some_and(|label| label.starts_with(name)));
        let shown = named.filter_map(|n| Some((n.label() != Some(name), n.bounds().filter(inside)?)));
        let (_, b) = shown.min_by_key(|(other, _)| *other).unwrap_or_else(|| panic!("the dialog has the button {name}"));
        self.click_in(b);
    }

    /// Picks the shortcut set `name` in the dialog's list of sets.
    fn pick_set(&mut self, name: &str) {
        self.click_control(Role::ComboBox, "Set");
        self.click_control(Role::ListBoxOption, name);
        self.idle();
        assert_eq!(self.active_set(), name);
    }

    /// Clicks the window's first control of `role` whose name starts with `label`.
    fn click_control(&mut self, role: Role, label: &str) {
        let nodes = self.idle();
        let found = nodes.iter().find(|n| n.role() == role && n.label().is_some_and(|l| l.starts_with(label)));
        let b = found.and_then(Node::bounds).unwrap_or_else(|| {
            let all: Vec<_> = nodes.iter().filter(|n| n.role() == role).map(Node::label).collect();
            panic!("the window shows the {role:?} {label}: {all:?}")
        });
        self.click_in(b);
    }

    /// The name of the shortcut set in use.
    fn active_set(&self) -> &str {
        self.app.ui.shortcut_sets.active_name(&shortcut_editor::BUILTINS)
    }

    /// Clicks the middle of `b`.
    fn click_in(&mut self, b: egui::accesskit::Rect) {
        let pos = Pos2::new(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for event in [Event::PointerMoved(pos), button(true), button(false)] {
            self.frame(vec![event]);
        }
    }

    /// Shift and the key at `physical`, which types a question mark on the layout.
    fn question_mark(&mut self, physical: Key) {
        let modifiers = Modifiers::SHIFT;
        let key = |pressed| Event::Key { key: Key::Questionmark, physical_key: Some(physical), pressed, repeat: false, modifiers };
        self.frame(vec![Event::ModifiersChanged(modifiers)]);
        self.frame(vec![key(true), Event::Text("?".into())]);
        self.frame(vec![key(false), Event::ModifiersChanged(Modifiers::NONE)]);
    }

    /// Assigns the key at `physical` to Search Commands in the dialog.
    fn assign_search(&mut self, physical: Key) {
        self.app.shortcuts_dialog.as_mut().unwrap().state.select(&command_of(SEARCH));
        self.click("New shortcut:");
        self.question_mark(physical);
        self.click("Assign");
        self.idle();
    }

    /// Closes the dialog and waits until it is gone.
    fn close(&mut self, close: Close) {
        match close {
            Close::Ok => self.click("OK"),
            Close::Cancel => self.click("Cancel"),
            Close::Escape => self.escape(),
            Close::Button => self.click("Close"),
        }
        self.idle();
        assert!(self.app.shortcuts_dialog.is_none(), "{close:?}: the dialog closes");
    }

    fn escape(&mut self) {
        let key = |pressed| Event::Key { key: Key::Escape, physical_key: Some(Key::Escape), pressed, repeat: false, modifiers: Modifiers::NONE };
        self.frame(vec![key(true)]);
        self.frame(vec![key(false)]);
    }

    /// Whether the key opens Search Commands, which is closed again.
    fn opens_search(&mut self, physical: Key) -> bool {
        self.idle();
        self.question_mark(physical);
        std::mem::take(&mut self.app.ui.palette_open)
    }

    /// The shortcuts set for Search Commands.
    fn set_shortcuts(&self) -> Option<Vec<String>> {
        self.app.shortcut_overrides.get(&stored_key(SEARCH)).map(<[String]>::to_vec)
    }
}

/// How the dialog closes.
#[derive(Clone, Copy, Debug)]
enum Close {
    Ok,
    Cancel,
    Escape,
    Button,
}

/// #16859: a second shortcut that the dialog records for Search Commands runs it as soon as OK has closed the dialog, on a
/// US and on a German keyboard. Closing another way takes the shortcut back, unless Save has kept it. After every way to
/// close, the window has the shortcuts that the app loads at the next start.
#[test]
fn a_shortcut_added_in_the_dialog_runs_once_the_dialog_closes() {
    let ways = [
        (false, Close::Ok),
        (false, Close::Cancel),
        (false, Close::Escape),
        (false, Close::Button),
        (true, Close::Cancel),
        (true, Close::Escape),
        (true, Close::Button),
    ];
    // A set of the user's own, which Save writes to without asking for a name.
    let mut own = Overrides::new();
    assert!(own.insert(stored_key("view.grid"), vec!["F8".to_owned()]));
    let mut ui = UiState::default();
    ui.shortcut_sets.save_as("Mine", own, &shortcut_editor::BUILTINS).unwrap();
    for (layout, physical) in [("US", Key::Slash), ("German", Key::Minus)] {
        for (saved, close) in ways {
            let case = format!("{layout}, saved {saved}, {close:?}");
            let mut w = Window::start(ui.clone());
            assert!(!w.opens_search(physical), "{case}: the key runs nothing before");
            let before = w.set_shortcuts();
            w.app.run("edit.keyboardShortcuts", json!({})).unwrap();
            w.idle();
            w.assign_search(physical);
            assert_ne!(w.set_shortcuts(), before, "{case}: the shortcut is assigned");
            if saved {
                w.click("Save");
            }
            w.close(close);
            let runs = w.opens_search(physical);
            assert_eq!(runs, saved || matches!(close, Close::Ok), "{case}: whether the key runs Search Commands");
            let mut again = Window::start(serde_json::from_value(serde_json::to_value(&w.app.ui).unwrap()).unwrap());
            assert_eq!(w.set_shortcuts(), again.set_shortcuts(), "{case}: the shortcuts of the next start");
            assert_eq!(runs, again.opens_search(physical), "{case}: the key at the next start");
        }
    }
}

/// What happens while the dialog is open.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// Picks a set in the list of sets.
    Pick(&'static str),
    /// Assigns a shortcut in the set shown and presses Save.
    Save,
    /// Imports a set, which the dialog then shows.
    Import,
    /// Renames the set shown.
    Rename,
    /// Runs the command that switches to a workspace.
    Switch(&'static str),
}

/// The state of an app with the shared shortcut set "Shared" and the sets "Other" and "Third". The workspace "Missing"
/// names the deleted set "Gone", the workspaces "Own" and "Twin" name "Other", and Essentials, the current one, follows
/// the shared set.
fn workspace_sets() -> UiState {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    for name in ["Gone", "Other", "Third", "Shared"] {
        app.ui.shortcut_sets.save_as(name, Overrides::new(), &shortcut_editor::BUILTINS).unwrap();
    }
    app.ui.shortcut_sets.select("Shared", &shortcut_editor::BUILTINS).unwrap();
    shortcut_editor::use_active_set(&mut app);
    for (workspace, set) in [("Missing", "Gone"), ("Own", "Other"), ("Twin", "Other")] {
        workspaces::save_as(&mut app.ui, workspace).unwrap();
        app.run("window.workspace.setOptions", json!({"shortcutSet": set})).unwrap();
        workspaces::switch(&mut app, workspaces::ESSENTIALS).unwrap();
    }
    app.ui.shortcut_sets.delete("Gone", &shortcut_editor::BUILTINS).unwrap();
    app.ui
}

/// Opens the dialog in `workspace` of a new app that starts with `ui` ([`workspace_sets`]), takes `steps`, and closes it.
fn close_after(ui: &UiState, workspace: &str, steps: &[Step], close: Close) -> Window {
    let mut w = Window::start(ui.clone());
    workspaces::switch(&mut w.app, workspace).unwrap();
    w.app.run("edit.keyboardShortcuts", json!({})).unwrap();
    w.idle();
    for step in steps {
        match *step {
            Step::Pick(set) => w.pick_set(set),
            Step::Save => {
                w.assign_search(Key::Slash);
                w.click("Save");
            }
            Step::Import => {
                let text = w.app.ui.shortcut_sets.export("Third", &shortcut_editor::BUILTINS).unwrap();
                let before = w.active_set().to_owned();
                w.app.shortcuts_dialog.as_mut().unwrap().pending_import = Some(text);
                w.idle();
                assert_ne!(w.active_set(), before, "the dialog shows the imported set");
            }
            Step::Rename => {
                let before = w.active_set().to_owned();
                w.click("Rename…");
                w.click_control(Role::TextInput, "Name");
                w.frame(vec![Event::Text("New".into())]);
                w.click("Rename");
                w.idle();
                let names = w.app.ui.shortcut_sets.names(&shortcut_editor::BUILTINS);
                assert!(!names.contains(&before) && names.len() == 5, "{before} has another name: {names:?}");
            }
            Step::Switch(to) => {
                w.app.run("window.workspace", json!({"name": to})).unwrap();
                w.idle();
            }
        }
    }
    w.close(close);
    w
}

/// Closing Keyboard Shortcuts with Cancel, Escape or the close button keeps the shortcut set that the workspace named
/// when the dialog opened or at the last Save, a missing one and its report too. OK keeps the set picked.
#[test]
fn cancel_keeps_the_shortcut_set_a_workspace_names() {
    use Step::{Import, Pick, Rename, Save, Switch};
    let missing = json!("Gone");
    let cases: &[(&str, &[Step], Close, &str, &str)] = &[
        ("Missing", &[Pick("Other")], Close::Cancel, "Shared", "Gone"),
        ("Missing", &[Pick("Other")], Close::Escape, "Shared", "Gone"),
        ("Missing", &[Pick("Other")], Close::Button, "Shared", "Gone"),
        ("Missing", &[Pick("Other")], Close::Ok, "Other", "Other"),
        ("Missing", &[Pick("Other"), Pick("Shared")], Close::Ok, "Shared", "Shared"),
        ("Missing", &[Import], Close::Cancel, "Shared", "Gone"),
        // Cancel after Save goes back to the Save, also when it changes no set.
        ("Missing", &[Save, Pick("Other")], Close::Cancel, "Shared", "Gone"),
        ("Missing", &[Save, Pick("Other")], Close::Escape, "Shared", "Gone"),
        ("Missing", &[Save, Pick("Other")], Close::Button, "Shared", "Gone"),
        ("Missing", &[Save, Pick("Other")], Close::Ok, "Other", "Other"),
        ("Missing", &[Save, Pick("Other"), Pick("Shared")], Close::Cancel, "Shared", "Gone"),
        ("Missing", &[Save, Pick("Other"), Pick("Shared")], Close::Ok, "Shared", "Shared"),
        ("Missing", &[Pick("Other"), Save, Pick("Third")], Close::Escape, "Other", "Other"),
        // A set the workspace has stays its own when Cancel removes a set added in the dialog.
        ("Own", &[Import], Close::Cancel, "Other", "Other"),
        // The workspace that became current meanwhile keeps the set it names.
        ("Missing", &[Pick("Third"), Switch("Own")], Close::Cancel, "Other", "Other"),
        ("Missing", &[Switch("Own"), Pick("Third")], Close::Cancel, "Other", "Other"),
        // A workspace left and current again goes back to the name from before the pick.
        ("Missing", &[Pick("Third"), Switch("Own"), Switch("Missing")], Close::Cancel, "Shared", "Gone"),
        ("Missing", &[Pick("Third"), Switch("Own"), Switch("Missing")], Close::Ok, "Third", "Third"),
        ("Missing", &[Pick("Third"), Switch("Own"), Save, Switch("Missing")], Close::Cancel, "Third", "Third"),
        // Every workspace that uses a renamed set gets the old name back.
        ("Own", &[Rename, Switch("Twin")], Close::Cancel, "Other", "Other"),
        ("Own", &[Rename, Import], Close::Cancel, "Other", "Other"),
    ];
    let ui = workspace_sets();
    for &(workspace, steps, close, active, named) in cases {
        let case = format!("{workspace}, {steps:?}, {close:?}");
        let mut w = close_after(&ui, workspace, steps, close);
        assert_eq!(w.active_set(), active, "{case}: the set in use");
        let list = w.app.run("window.workspace.list", json!({})).unwrap();
        assert_eq!(list["options"], json!({"shortcutSet": named}), "{case}: the set the workspace names");
        assert_eq!(list.get("missingShortcutSet"), (named == "Gone").then_some(&missing), "{case}: the report");
        workspaces::switch(&mut w.app, "Twin").unwrap();
        assert_eq!(w.active_set(), "Other", "{case}: the set of another workspace");
    }
}

/// A switch to a workspace that follows the shared shortcut set waits for Keyboard Shortcuts to close. A set picked in
/// the dialog meanwhile becomes the shared one with OK, and Cancel leaves the shared one as it was.
#[test]
fn a_set_picked_while_a_switch_waits_becomes_the_shared_one() {
    use Step::{Pick, Save, Switch};
    let switch = Switch(workspaces::ESSENTIALS);
    let cases: &[(&[Step], Close, &str)] = &[
        (&[switch, Pick("Third")], Close::Ok, "Third"),
        (&[switch, Pick("Third")], Close::Cancel, "Shared"),
        (&[switch, Pick("Third")], Close::Escape, "Shared"),
        (&[switch, Pick("Third")], Close::Button, "Shared"),
        (&[switch, Pick("Third"), Save, Pick("Other")], Close::Cancel, "Third"),
        (&[switch], Close::Ok, "Shared"),
        // Picked for the workspace that was left.
        (&[Pick("Third"), switch], Close::Ok, "Shared"),
    ];
    let ui = workspace_sets();
    for &(steps, close, shared) in cases {
        let case = format!("{steps:?}, {close:?}");
        let mut w = close_after(&ui, "Own", steps, close);
        assert_eq!(w.active_set(), shared, "{case}: the shared set");
        assert_eq!(w.app.ui.workspace_options.shortcut_set, None, "{case}: Essentials follows it");
        assert_eq!(*w.app.shortcut_overrides, *w.app.ui.shortcut_sets.active_overrides(&shortcut_editor::BUILTINS), "{case}: its shortcuts");
        workspaces::switch(&mut w.app, "Missing").unwrap();
        workspaces::switch(&mut w.app, workspaces::ESSENTIALS).unwrap();
        assert_eq!(w.active_set(), shared, "{case}: the shared set after another workspace");
    }
}
