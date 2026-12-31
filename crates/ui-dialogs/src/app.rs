//! What a dialog asks of the app that shows it.

mod calls;
mod hooks;
mod records;

use craft::color_ui::ui::PickerSwatches;
use craft::ui::shell::WindowDialogs;
use craft_geom::Rect;
use serde_json::Value;
use vectorcraft_engine::Session;

pub use calls::HostCalls;
pub use hooks::{HostHooks, ThenPath, ThenPicked};
pub use records::HostRecords;

use crate::host::{HeldHost, Record, window_dialogs};
use crate::{guide_grid, indexed_color, live_paint_gaps, option_form, simplify_slider, tool_options};
use crate::{indexed_color, live_paint_gaps, option_form, repeater_options, simplify_slider, tool_options};

/// The app as the dialogs of this crate see it. `vectorcraft-ui-egui` implements it for its app.
pub trait HostApp: HeldHost + HostCalls + HostHooks + HostRecords {
    /// The engine session: the open documents, the preferences and the tools.
    fn session(&self) -> &Session;

    /// The engine session, to change.
    fn session_mut(&mut self) -> &mut Session;

    /// What the dialogs of this crate keep between frames.
    fn open_dialogs(&self) -> &OpenDialogs;

    /// What the dialogs of this crate keep between frames, to change.
    fn open_dialogs_mut(&mut self) -> &mut OpenDialogs;

    /// Sets ruler guide visibility and returns its previous value.
    fn set_guides_visible(&mut self, visible: bool) -> bool;

    /// Runs command `id`, a UI command or an engine one, as a menu or a shortcut does.
    fn run(&mut self, id: &str, params: Value) -> Result<Value, String>;

    /// Shows a transient status message. Dialogs call [`status`](trait.HostApp.html#method.status), which takes any text.
    fn set_status(&mut self, text: String);

    /// Begins the interaction a dialog previews on. Typing in progress is kept as its own undo step first.
    fn begin_interaction(&mut self, label: &str) -> Result<(), String>;

    /// Keeps typing in progress as one undo step and ends the Type tool's typing session.
    fn keep_typing(&mut self) -> Result<(), String>;

    /// Previews `cmd` with the artboard that was active when the command's dialog opened.
    fn preview_on_opening_artboard(&mut self, cmd: &str, params: &Value) -> vectorcraft_engine::Result<Value>;

    /// Runs `cmd` with the artboard that was active when the command's dialog opened.
    fn run_on_opening_artboard(&mut self, cmd: &str, params: Value) -> Result<Value, String>;

    /// Shows the warnings of `cmd`'s `answer`, or the notice of the plug-in it ran, in the status bar.
    fn show_answer(&mut self, cmd: &str, answer: &Value);

    /// Shows the status message `text`, followed by the list of `warnings` in a command's `answer`.
    fn status_with_warnings(&mut self, text: String, answer: &Value);

    /// Runs `cmd`, which returns a file's bytes, and saves them to a file the user picks. `name` is the file name suggested;
    /// the answer holds the `path` written.
    fn save_command_output(&mut self, cmd: &str, name: &str, params: Value) -> Result<Value, String>;

    /// Tells the user `message` with a `detail` line, both in the UI language, in a dialog they close.
    fn tell(&mut self, message: &str, detail: &str);

    /// Opens a link in the browser.
    fn open_url(&mut self, url: &str);

    /// Refuses UI command `id`, which hands something to another app, when automation sent it.
    fn refuse_automation(&self, id: &str) -> Result<(), String>;

    /// The selection's visual bounds where the canvas shows it, square to the page.
    fn selection_bounds(&mut self) -> Option<Rect>;

    /// The canvas of the window that shows the active document, for a dialog that previews on it.
    fn preview_canvas(&self) -> Option<egui::Id>;

    /// The document's swatches as the Color Picker lists them.
    fn picker_swatches(&self) -> PickerSwatches;

    /// Opens Simplify's dialog at `tolerance`, for the strip's More Options button.
    fn open_simplify_options(&mut self, tolerance: f64);

    /// Keeps the record of a dialog this crate opened, in place of an earlier one of the same dialog.
    fn hold_shared(&mut self, record: Record<dyn HostApp>);
}

impl dyn HostApp {
    /// Shows a transient status message.
    pub fn status(&mut self, text: impl Into<String>) {
        self.set_status(text.into());
    }

    /// The dialog host of the window, `None` before the first frame gave the app its context.
    pub fn dialogs(&self) -> Option<WindowDialogs> {
        self.ui_ctx().as_ref().map(window_dialogs)
    }
}

/// What the dialogs of this crate keep between frames.
#[derive(Default)]
pub struct OpenDialogs {
    /// The Simplify or Smooth strip on the canvas.
    pub strip: Option<simplify_slider::Strip>,
    /// The open Indexed Color dialog's live preview.
    pub indexed: Option<indexed_color::Open>,
    /// The open Guide Grid dialog's live preview.
    pub guide_grid: Option<guide_grid::Open>,
    /// The open Gap Options dialog's live preview.
    pub gaps: Option<live_paint_gaps::Open>,
    /// The open Repeat Options dialog of a Repeater.
    pub repeater: Option<repeater_options::Open>,
    /// The pending color pick of a tool option in the Properties panel.
    pub tool_color: Option<option_form::ToolColorPick>,
    /// The preferences that switches of the tools' dialogs follow.
    pub kept: tool_options::KeptPreferences,
}
