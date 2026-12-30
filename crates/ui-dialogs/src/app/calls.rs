//! What the dialogs and panels of this crate have the app do.

/// The app's own functions that the dialogs and panels call.
pub trait HostCalls {
    /// Ask `message` (with an optional `detail` line), both in the UI language; OK runs `command`
    /// with `params`.
    fn confirm_ask(&mut self, message: &str, detail: &str, command: &str, params: serde_json::Value);

    /// Tell the user `message` (with an optional `detail` line), both in the UI language, in a dialog
    /// they close. While another dialog is open (the message comes from work in the background) it
    /// waits its turn instead of replacing it: neither what the user was doing there nor the message
    /// is lost.
    fn confirm_tell(&mut self, message: &str, detail: &str);

    /// [`Self::confirm_tell`] over the open dialog `parent`, at once: the message shows above it, and `parent` shows
    /// again when the message closes.
    fn confirm_tell_over(&mut self, parent: craft::ui::dialog::DialogId, message: &str, detail: &str);

    /// The options raster format `f` starts with (after the resolution): the document's background
    /// (New Document → Background Contents; JPEG has no alpha), anti-aliasing and the format's own.
    fn png_options_defaults(&self, f: &vectorcraft_engine::cmd::fileio::Format) -> serde_json::Map<String, serde_json::Value>;

    /// Open the preset editor on the saved preset `name`, or on a new preset starting from `preset`
    /// (default: the app default).
    fn save_pdf_open_preset(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String>;

    /// Whether an open dialog, open popup, or queued dialog blocks a script from opening its dialog.
    /// Script palettes (`script_palettes`) and panel flyouts (`VectorcraftApp::dialog_has_keys`) can stay open.
    fn script_run_busy(&self) -> bool;

    /// Whether the active canvas should give its selection marks to the 3D dialog.
    fn three_d_editing_current_drawing(&self) -> bool;

    /// Whether the artboard shows the rotation and light gizmos.
    fn three_d_gizmo_shown(&self) -> bool;

    /// The current window: the current document's shown view.
    fn doc_windows_views_current(&self) -> Option<crate::doc_windows::views::Win>;

    /// Export for Screens' export of 3D assets alone into a folder (`params` of `assets.export3D`, with `openLocation`). Once
    /// the files are written, after the exports and saves started before it, the document remembers the folder and Open Location.
    fn io_export_export_screen_meshes(&mut self, params: serde_json::Value) -> Result<serde_json::Value, String>;

    /// Run presets command `import` with `p` (the file) and say in the status bar which presets
    /// (`what`) it added → its result.
    fn io_open_import_presets(&mut self, import: &str, what: &str, p: serde_json::Value) -> Result<serde_json::Value, String>;

    /// The web saves by downloading: no save panel, no folders.
    fn io_save_is_web(&self) -> bool;

    /// Can command `id` run now? An engine command asks the engine, a UI command the app's state;
    /// none that would act on text an input method is still composing.
    fn menus_state_enabled(&self, id: &str) -> bool;

    /// Makes the set named `name`, empty, and selects it. A name that is empty or taken, or one that would
    /// give the set a file Load Actions… refuses (`model::name_keeps_set_loadable`), is an error.
    fn panels_actions_edits_new_set(&mut self, name: &str) -> Result<(), String>;

    /// Renames the set `set` to `name`; a selection, a collapse, the current set and an open dialog keep
    /// the set. A name that would give the set a file Load Actions… refuses, counting the steps the
    /// recording in progress adds to it (`model::name_keeps_set_loadable`), is an error, and then
    /// nothing is renamed.
    fn panels_actions_edits_rename_set(&mut self, set: &str, name: &str) -> Result<(), String>;

    /// Runs the command an answered question confirms. Called once per frame by the dialogs pump; a second
    /// pass in the frame finds no answer, as taking removes it. A cancel changes nothing.
    fn panels_actions_edits_take_answers(&mut self);

    /// The selected artboards (of `n`): while the Artboard tool is in use, those it has selected
    /// (Shift-click, #1139), else the active one.
    fn panels_artboards_picked(&self, n: usize) -> Vec<usize>;

    /// Runs `assets.export3D` with `meshes`, then the `pictures` command with its params. With both, they
    /// are one export: the files there that either would replace are asked about at once, before the first
    /// is written; on the web, neither downloads when the other fails.
    fn panels_asset_export_write_assets(
        &mut self,
        meshes: Option<serde_json::Value>,
        pictures: Option<crate::io::export::PictureExport>,
    ) -> Result<(), String>;

    /// Close the Type tool's typing session (one undo step) before another command edits the text.
    /// Typing that isn't in the document yet is applied first; when it can't be kept, the error
    /// shows and the session goes on.
    fn panels_character_end_typing(&mut self);

    /// `selected_template` of the app.
    fn panels_repeater_selected_template(&self) -> Option<u64>;

    /// `params` of a transform of the selection by the box the canvas and the panels show, with `drawn` set when a blend
    /// draws a selected object away from where it is stored. A preview runs on the document and the selection its
    /// interaction began with, so those decide.
    fn panels_transform_on_canvas(&self, params: serde_json::Value) -> serde_json::Value;

    /// Sets preference `key` from its control, as `prefs.set` does, and has the host write the preferences file now, as OK
    /// in the Preferences window does.
    fn prefs_dialog_moved_set(&mut self, key: &str, on: bool) -> Result<serde_json::Value, String>;

    /// Sets the preferences in `values` together, as `prefs.set` does, and has the host write the preferences file now. The
    /// open Preferences window shows them. With no values it does nothing.
    fn prefs_dialog_save(&mut self, values: serde_json::Map<String, serde_json::Value>) -> Result<(), String>;

    /// Whether View › Smart Guides is on.
    fn smart_guides_on(&self) -> bool;

    /// Runs `id` as a step that an action plays.
    fn replay(&mut self, id: &str, params: serde_json::Value) -> Result<serde_json::Value, String>;
}
