//! The interface's private steps, for its tests in the `vectorcraft-ui-egui-tests` crates. Each item here has the path and the
//! name of the private item it stands for, and only calls it. The tests in this crate use the items themselves.

use craft::color_ui::ui::SwatchesState;
use craft::menu::MenuBar;
use craft::ui::dialog::DialogId;
use craft::ui::runtime::commands::CommandStates;
use craft::ui::shell::WindowDialogs;

use crate::{UiState, VectorcraftApp};

impl VectorcraftApp {
    /// The context of the app's window, `None` before the first frame or [`windowed_in`](super::windowed_in) gave it one.
    pub fn ui_ctx(&self) -> &Option<egui::Context> {
        &self.ui_ctx
    }

    /// The same place, for a test that gives the app its window.
    pub fn ui_ctx_mut(&mut self) -> &mut Option<egui::Context> {
        &mut self.ui_ctx
    }

    /// How many commands the app ran, which the native menus watch.
    pub fn run_count(&self) -> u64 {
        self.run_count
    }

    /// The menu bar as it was last built.
    pub fn menu_bar(&self) -> &MenuBar {
        &self.menus.bar
    }

    /// The states of the menus' commands as they were last read.
    pub fn menu_states(&self) -> &CommandStates {
        &self.menus.states
    }

    /// How many times the menus' states were read again.
    pub fn menu_rebuilds(&self) -> u64 {
        self.menus.rebuilds
    }

    /// The ids of the open Color Pickers, the newest last.
    pub fn picker_ids(&self) -> Vec<DialogId> {
        self.color_dialogs.pickers.iter().map(|open| open.id).collect()
    }

    /// The id of the open command dialog.
    pub fn command_dialog_id(&self) -> Option<DialogId> {
        self.command_dialog.id()
    }

    /// The open command dialog's heading.
    pub fn command_dialog_label(&self) -> Option<&str> {
        self.command_dialog.label()
    }

    /// The id of the open effect dialog.
    pub fn effect_dialog_id(&self) -> Option<DialogId> {
        self.effect_dialogs.effect.as_ref().map(|open| open.id)
    }

    /// The files that Place has not placed yet.
    pub fn places_pending(&self) -> &[impl Sized] {
        &self.placing.pending
    }

    /// Sets whether Place reads its files on a worker, as it does in the window.
    pub fn set_place_off_the_ui_thread(&mut self, on: bool) {
        self.placing.off_the_ui_thread = on;
    }

    /// The id of the open Transform Each dialog.
    pub fn transform_each_id(&self) -> Option<DialogId> {
        self.object_dialogs.each.as_ref().map(|open| open.id)
    }

    /// The open dialog of a 3D effect.
    pub fn three_d_dialog(&self) -> Option<&impl Sized> {
        self.three_d_dialog.as_ref()
    }

    /// The page that the 3D and Materials panel shows.
    pub fn three_d_page_mut(&mut self) -> &mut String {
        &mut self.three_d.page
    }

    /// The document windows that the last frame drew, each with its place.
    pub fn pane_rects(&self) -> &Vec<(crate::doc_windows::views::Win, egui::Rect)> {
        &self.canvas.panes.last
    }

    /// Sets whether Retype searches on a worker, as it does in the window.
    pub fn set_retype_off_the_ui_thread(&mut self, on: bool) {
        self.retype_runs.off_the_ui_thread = on;
    }

    /// Whether a Retype search is running.
    pub fn retype_running(&self) -> bool {
        self.retype_runs.running.is_some()
    }

    /// Sets whether Image Trace runs on a worker, as it does in the window.
    pub fn set_trace_off_the_ui_thread(&mut self, on: bool) {
        self.trace_runs.off_the_ui_thread = on;
    }

    /// Drops the control channel, as the app does when its control server stops.
    pub fn drop_control_channel(&mut self) {
        self.channel = None;
    }

    /// Runs command `id` with the check of its parameters that a control request gets in every build. [`Self::run`] checks
    /// the keys of the app's own calls in debug builds only.
    pub fn run_as_request(&mut self, id: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
        crate::menus::check_request_params(&self.session, id, &params)?;
        self.run(id, params)
    }
}

impl UiState {
    /// The stop that is picked in the Tabs panel.
    pub fn tabs_stop(&self) -> usize {
        self.tabs_panel.stop
    }

    /// Picks a stop in the Tabs panel.
    pub fn set_tabs_stop(&mut self, stop: usize) {
        self.tabs_panel.stop = stop;
    }

    /// The state of the Swatches panel's rows.
    pub fn swatches_state(&self) -> &SwatchesState {
        &self.swatches_panel.state
    }

    /// The same state, for a test that selects rows.
    pub fn swatches_state_mut(&mut self) -> &mut SwatchesState {
        &mut self.swatches_panel.state
    }
}

/// The app's own private methods under their names. A test in another crate brings the trait in; in this crate the
/// methods themselves are called.
pub trait AppSteps {
    fn any_dialog_open(&self) -> bool;
    fn begin_interaction(&mut self, label: &str) -> Result<(), String>;
    fn canvas_area(&mut self, ui: &mut egui::Ui);
    fn dialog_has_keys(&self) -> bool;
    fn dialogs(&self) -> Option<WindowDialogs>;
    fn drain_inbox(&mut self);
    fn poll_input(&mut self, ctx: &egui::Context);
    fn ruler_origin(&self) -> craft_geom::Point;
    fn run_control(&mut self, ctx: &egui::Context);
    fn ui_scaling(&self) -> f32;
    fn written_clipboard_text(&mut self) -> Option<String>;
}

impl AppSteps for VectorcraftApp {
    fn any_dialog_open(&self) -> bool {
        self.any_dialog_open()
    }

    fn begin_interaction(&mut self, label: &str) -> Result<(), String> {
        self.begin_interaction(label)
    }

    fn canvas_area(&mut self, ui: &mut egui::Ui) {
        self.canvas_area(ui);
    }

    fn dialog_has_keys(&self) -> bool {
        self.dialog_has_keys()
    }

    fn dialogs(&self) -> Option<WindowDialogs> {
        self.dialogs()
    }

    fn drain_inbox(&mut self) {
        self.drain_inbox();
    }

    fn poll_input(&mut self, ctx: &egui::Context) {
        self.poll_input(ctx);
    }

    fn ruler_origin(&self) -> craft_geom::Point {
        self.ruler_origin()
    }

    fn run_control(&mut self, ctx: &egui::Context) {
        self.run_control(ctx);
    }

    fn ui_scaling(&self) -> f32 {
        self.ui_scaling()
    }

    fn written_clipboard_text(&mut self) -> Option<String> {
        self.written_clipboard_text()
    }
}

pub mod app {
    pub fn root_env(prefs: &vectorcraft_engine::Prefs, native_ppp: f32, print: Option<f64>) -> craft::ui::runtime::env::RootEnv {
        crate::app::root_env(prefs, native_ppp, print)
    }
}

pub mod application_frame {
    pub const FRAME: &str = crate::application_frame::FRAME;

    pub fn run(app: &mut crate::VectorcraftApp, id: &str, p: &serde_json::Value) -> Result<serde_json::Value, String> {
        crate::application_frame::run(app, id, p)
    }
}

pub mod background {
    pub use crate::background::ON_WAIT;
}

pub mod canvas {
    pub fn canvas_id(win: crate::doc_windows::views::Win) -> egui::Id {
        crate::canvas::canvas_id(win)
    }

    pub fn show(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui) {
        crate::canvas::show(app, ui);
    }

    pub mod rulers {
        pub fn guide(app: &mut crate::VectorcraftApp, ui: &egui::Ui, drag: &craft::ui::canvas::GuideDrag) {
            crate::canvas::rulers::guide(app, ui, drag);
        }
    }

    pub mod tool_adapter {
        pub const MAX_HELD_SECS: f64 = crate::canvas::tool_adapter::MAX_HELD_SECS;
    }

    pub mod value_box {
        pub fn cells(overlays: &[vectorcraft_tools::Overlay]) -> Option<&[vectorcraft_tools::value_box::ValueCell]> {
            crate::canvas::value_box::cells(overlays)
        }
    }
}

pub mod chrome {
    pub mod status_bar {
        pub fn test_readout_region(app: &mut crate::VectorcraftApp, tag: &str) {
            crate::chrome::status_bar::test_readout_region(app, tag);
        }
    }
}

pub mod closed_docs {
    pub const LAST: &str = crate::closed_docs::LAST;
}

pub mod dialogs {
    pub use vectorcraft_ui_dialogs::simplify_slider;
    pub use vectorcraft_ui_dialogs::smooth_slider;

    pub mod brush_options {
        pub fn json<'a>(d: &'a craft::ui::patterns::form_dialogs::DialogFields, key: &str) -> Option<&'a serde_json::Value> {
            crate::dialogs::brush_options::json(d, key)
        }
    }

    pub mod color_picker {
        pub fn pump(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
            crate::dialogs::color_picker::pump(app, ctx);
        }
    }

    /// Inspect open messages and confirmation dialogs.
    pub mod confirm {
        /// The message open now, if one is: its message and detail.
        pub fn open_message(app: &crate::VectorcraftApp) -> Option<(String, String)> {
            crate::dialogs::confirm::open_message(app)
        }

        /// The OK or Cancel confirmation open now, if one is: its message and detail as shown, and the command OK runs.
        pub fn open_question(app: &crate::VectorcraftApp) -> Option<(String, String, String)> {
            crate::dialogs::confirm::open_question(app)
        }

        /// The files the question about replacing files names, while it is open.
        pub fn open_replace_files(app: &crate::VectorcraftApp) -> Option<Vec<String>> {
            crate::dialogs::confirm::open_replace_files(app)
        }

        /// The text under the question about replacing files as shown, while it is open.
        pub fn open_replace_note(app: &crate::VectorcraftApp) -> Option<String> {
            crate::dialogs::confirm::open_replace_note(app)
        }
    }

    pub mod document_setup {
        pub const KIND: &str = crate::dialogs::document_setup::KIND;

        pub fn json_map(fields: &craft::ui::patterns::form_dialogs::DialogFields) -> serde_json::Map<String, serde_json::Value> {
            crate::dialogs::document_setup::json_map(fields)
        }
    }

    pub mod effect {
        pub use crate::dialogs::effect::open;
    }

    pub mod effect_gallery {
        pub const KEY: &str = crate::dialogs::effect_gallery::KEY;
    }

    pub mod export_for_screens {
        pub use crate::dialogs::export_for_screens::{Exports, KIND, params};
    }

    pub mod host {
        pub use vectorcraft_ui_dialogs::host::window_dialogs;

        pub fn pump(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
            crate::dialogs::host::pump(app, ctx);
        }

        pub fn top_dialog(app: &crate::VectorcraftApp) -> Option<craft::ui::dialog::DialogId> {
            crate::dialogs::host::top_dialog(app)
        }
    }

    pub mod justification {
        pub use vectorcraft_ui_dialogs::host::PreviewsOn;
    }

    pub mod package {
        pub fn confirm(
            app: &mut crate::VectorcraftApp,
            fields: &craft::ui::patterns::form_dialogs::DialogFields,
        ) -> Result<serde_json::Value, String> {
            crate::dialogs::package::confirm(app, fields)
        }
    }

    pub mod rearrange_artboards {
        pub const CMD: &str = crate::dialogs::rearrange_artboards::CMD;
    }

    pub mod relink {
        pub const KEY: &str = crate::dialogs::relink::KEY;
    }

    /// Repeat Options for a Repeater.
    pub mod repeater_options {
        /// The dialog's key in the window's dialogs.
        pub const KEY: &str = crate::dialogs::repeater_options::KEY;

        /// The reason Resize Changes Copy Count gives for a Repeater that has a template.
        pub const RESIZE_COUNT_TEMPLATE_NOTE: &str = vectorcraft_ui_dialogs::panels::repeater::RESIZE_COUNT_TEMPLATE_NOTE;

        /// Opens the dialog on the first selected Repeater.
        pub fn open(app: &mut crate::VectorcraftApp) -> Result<(), String> {
            crate::dialogs::repeater_options::open(app)
        }
    }

    pub mod save_for_web {
        pub mod output_settings {
            pub const KIND: &str = crate::dialogs::save_for_web::output_settings::KIND;
        }
    }

    pub mod save_options {
        pub use crate::dialogs::save_options::KIND;
    }

    pub mod save_pdf {
        pub const SAVE_SUMMARY: &str = crate::dialogs::save_pdf::SAVE_SUMMARY;
    }

    pub mod svg_options {
        pub use crate::dialogs::svg_options::Mode;

        pub fn open_with(app: &mut crate::VectorcraftApp, mode: crate::dialogs::svg_options::Mode, path: Option<&str>, selection: bool) {
            crate::dialogs::svg_options::open_with(app, mode, path, selection);
        }
    }

    pub mod swatch_conflict {
        pub fn id(app: &crate::VectorcraftApp) -> Option<craft::ui::dialog::DialogId> {
            crate::dialogs::swatch_conflict::id(app)
        }
    }

    pub mod three_d {
        pub fn open(
            app: &mut crate::VectorcraftApp,
            p: &serde_json::Value,
            effects: Option<crate::dialogs::effect::ReadEffects>,
        ) -> Result<serde_json::Value, String> {
            crate::dialogs::three_d::open(app, p, effects)
        }

        pub fn with_fields<R>(
            app: &mut crate::VectorcraftApp,
            f: impl FnOnce(&mut craft::ui::patterns::form_dialogs::HostedParamDialog) -> R,
        ) -> Option<R> {
            crate::dialogs::three_d::with_fields(app, f)
        }
    }

    pub mod transform_each {
        pub const EACH_KEY: craft::ui::runtime::memory::SaveKey = vectorcraft_ui_dialogs::transform_each::testing::EACH_KEY;

        pub fn open(app: &mut crate::VectorcraftApp) {
            crate::dialogs::transform_each::open(app);
        }

        pub fn pump(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
            crate::dialogs::transform_each::pump(app, ctx);
        }
    }
}

pub mod doc_windows {
    pub fn show(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui) {
        crate::doc_windows::show(app, ui);
    }

    pub mod views {
        pub fn current(app: &crate::VectorcraftApp) -> Option<crate::doc_windows::views::Win> {
            crate::doc_windows::current(app)
        }

        pub fn view(app: &crate::VectorcraftApp, win: crate::doc_windows::views::Win) -> Option<&crate::state::View> {
            crate::doc_windows::view(app, win)
        }

        pub type Win = crate::doc_windows::views::Win;
    }
}

pub mod dock {
    pub fn panel_body(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui, id: &str) {
        crate::dock::panel_body(app, ui, id);
    }

    pub mod counts {
        pub fn runs() -> u64 {
            crate::dock::counts::runs()
        }
    }
}

pub mod menus {
    pub const PLACEHOLDER: &str = crate::menus::PLACEHOLDER;

    pub mod model {
        pub fn refresh(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
            crate::menus::model::refresh(app, ctx);
        }
    }
}

pub mod opening {
    pub fn wait_read(app: &mut crate::VectorcraftApp) {
        crate::opening::wait_read(app);
    }
}

pub mod paint_preview {
    pub use crate::paint_preview::gradient_chip_colors;
}

pub mod panel_docking {
    pub const PANEL_MIN_WIDTH: f32 = crate::panel_docking::PANEL_MIN_WIDTH;

    pub fn apply(
        app: &mut crate::VectorcraftApp,
        ctx: Option<&egui::Context>,
        actions: Vec<craft::behavior::dock::Action<String>>,
    ) -> Result<Vec<String>, String> {
        crate::panel_docking::apply(app, ctx, actions)
    }

    pub fn command(app: &mut crate::VectorcraftApp, id: &str, params: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
        crate::panel_docking::command(app, id, params)
    }

    pub fn layout_of(ui: &crate::state::UiState) -> &craft::behavior::dock::Layout<String> {
        crate::panel_docking::layout_of(ui)
    }

    pub fn run(
        app: &mut crate::VectorcraftApp,
        actions: Vec<craft::behavior::dock::Action<String>>,
        reveal: Option<String>,
    ) -> Result<serde_json::Value, String> {
        crate::panel_docking::run(app, actions, reveal)
    }

    pub fn showing(ui: &crate::state::UiState, panel: &str) -> bool {
        crate::panel_docking::showing(ui, panel)
    }

    pub fn visible(app: &crate::VectorcraftApp, panel: &str) -> bool {
        crate::panel_docking::visible(app, panel)
    }

    pub fn window_viewport(app: &crate::VectorcraftApp, panel: &str) -> Option<egui::ViewportId> {
        crate::panel_docking::window_viewport(app, panel)
    }
}

pub mod panel_drag {
    pub use crate::panel_drag::PanelDrag;
}

pub mod panels {
    pub fn active_paint(app: &crate::VectorcraftApp) -> vectorcraft_color::Paint {
        crate::panels::active_paint(app)
    }

    pub fn current_paints(app: &crate::VectorcraftApp) -> (vectorcraft_color::Paint, vectorcraft_color::Paint) {
        crate::panels::current_paints(app)
    }

    pub fn current_stroke(app: &crate::VectorcraftApp) -> Option<vectorcraft_doc::StrokeLayer> {
        crate::panels::current_stroke(app)
    }

    /// A panel's live edit, let go.
    pub fn released_live_run(app: &mut crate::VectorcraftApp, label: &str, cmd: &str, params: serde_json::Value) -> Result<(), String> {
        crate::panels::try_live_run(app, label, cmd, params, crate::panels::Live::Released)
    }

    pub fn swatch_paint_params(p: &vectorcraft_color::Paint) -> serde_json::Value {
        crate::panels::swatch_paint_params(p)
    }

    pub mod actions {
        pub mod model {
            pub use crate::panels::actions::model::flat;
            pub use crate::panels::actions::model::members;
            pub use crate::panels::actions::model::set_name;
        }
    }

    pub mod appearance {
        pub fn first_subject(app: &crate::VectorcraftApp) -> Option<std::sync::Arc<vectorcraft_doc::Node>> {
            crate::panels::appearance::first_subject(app)
        }
    }

    pub mod artboards {
        pub fn picked(app: &crate::VectorcraftApp, n: usize) -> Vec<usize> {
            crate::panels::artboards::picked(app, n)
        }

        pub fn run(app: &mut crate::VectorcraftApp, id: &str, params: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
            crate::panels::artboards::run(app, id, params)
        }

        pub fn select(app: &mut crate::VectorcraftApp, i: usize) {
            crate::panels::artboards::select(app, i);
        }

        pub fn selected(app: &crate::VectorcraftApp, n: usize) -> usize {
            crate::panels::artboards::selected(app, n)
        }
    }

    pub mod asset_export {
        pub fn export(app: &mut crate::VectorcraftApp, ids: Vec<u64>) {
            crate::panels::asset_export::export(app, ids);
        }
    }

    pub mod character {
        pub fn intercept_text_command(app: &mut crate::VectorcraftApp, id: &str) -> Option<Result<serde_json::Value, String>> {
            crate::panels::character::intercept_text_command(app, id)
        }

        pub fn shared_leading(app: &crate::VectorcraftApp) -> Option<f64> {
            crate::panels::character::shared_leading(app)
        }

        pub fn text_editing(app: &crate::VectorcraftApp) -> Option<(vectorcraft_doc::NodeId, usize, usize)> {
            crate::panels::character::text_editing(app)
        }
    }

    pub mod color_wheel {
        pub fn display_hsb(cms: &vectorcraft_color::cms::Cms, c: &vectorcraft_color::Color) -> [f32; 3] {
            crate::panels::color_wheel::display_hsb(cms, c)
        }

        pub fn run(app: &mut crate::VectorcraftApp, id: &str, params: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
            crate::panels::color_wheel::run(app, id, params)
        }
    }

    pub mod gradient {
        pub fn apply_location(app: &mut crate::VectorcraftApp, events: &craft::behavior::EditEvents<Option<f64>>, is_grad: bool) {
            crate::panels::gradient::apply_location(app, events, is_grad);
        }

        pub fn current(app: &crate::VectorcraftApp) -> Option<vectorcraft_color::GradientPaint> {
            crate::panels::gradient::current(app)
        }

        pub fn end_lost_location_scrub(app: &mut crate::VectorcraftApp) -> bool {
            crate::panels::gradient::end_lost_location_scrub(app)
        }

        pub fn percent(v: f32) -> f64 {
            crate::panels::gradient::percent(v)
        }
    }

    pub mod layers {
        pub mod controls {
            pub fn run(app: &mut crate::VectorcraftApp, id: &str, params: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
                crate::panels::layers::run(app, id, params)
            }
        }

        pub mod hand_over {
            pub fn keys(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
                crate::panels::layers::keys(app, ctx);
            }
        }
    }

    pub mod libraries {
        pub fn own_value(color: &vectorcraft_color::Color) -> String {
            crate::panels::libraries::own_value(color)
        }
    }

    pub mod library_panel {
        pub fn tab_label(app: &crate::VectorcraftApp, panel: &str) -> Option<String> {
            crate::panels::library_panel::tab_label(app, panel)
        }
    }

    pub mod pattern_options {
        pub fn repeat_fields(app: &crate::VectorcraftApp) -> Option<(Vec<vectorcraft_doc::NodeId>, serde_json::Value)> {
            crate::panels::pattern_options::repeat_fields(app)
        }
    }

    pub mod plugin_panel {
        pub fn show(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui, panel: &str) {
            crate::panels::plugin_panel::show(app, ui, panel);
        }
    }

    pub mod preflight {
        pub fn reason(code: &str) -> &str {
            crate::panels::preflight::reason(code)
        }
    }

    pub mod properties {
        pub mod quick_actions {
            pub use crate::panels::properties::quick_actions::LIST;
        }

        pub mod tool_section {
            pub fn commit_tool_draft(app: &mut crate::VectorcraftApp) {
                crate::panels::properties::commit_tool_draft(app);
            }
        }
    }

    pub mod repeater {
        pub fn selected(app: &mut crate::VectorcraftApp) -> Option<serde_json::Value> {
            crate::panels::repeater::selected(app)
        }
    }

    pub mod svg_interactivity {
        pub fn caption(label: &'static str) -> &'static str {
            crate::panels::svg_interactivity::caption(label)
        }
    }

    pub mod swatches {
        pub fn selected(app: &crate::VectorcraftApp) -> Vec<String> {
            crate::panels::swatches::selected(app)
        }
    }

    pub mod three_d {
        pub fn set_type(app: &mut crate::VectorcraftApp, kind: &str) -> Result<(), String> {
            crate::panels::three_d::set_type(app, kind)
        }

        pub mod raster {
            pub const KIND: &str = crate::panels::three_d::raster::KIND;
        }
    }
}

pub mod placing {
    pub fn wait(app: &mut crate::VectorcraftApp) {
        crate::placing::wait(app);
    }
}

pub mod prefs_dialog {
    pub fn fields(app: &crate::VectorcraftApp) -> Option<serde_json::Map<String, serde_json::Value>> {
        crate::prefs_dialog::fields(app)
    }

    pub fn is_open(app: &crate::VectorcraftApp) -> bool {
        crate::prefs_dialog::is_open(app)
    }

    pub fn set_field(app: &mut crate::VectorcraftApp, key: &str, value: serde_json::Value) -> Result<(), String> {
        crate::prefs_dialog::set_field(app, key, value)
    }
}

pub mod retype_runs {
    pub fn wait(app: &mut crate::VectorcraftApp) {
        crate::retype_runs::wait(app);
    }
}

pub mod scripts_menu {
    pub fn finish() {
        crate::scripts_menu::finish();
    }
}

pub mod shortcut_editor {
    pub fn parse_chord(text: &str) -> Result<craft::keymap::Chord, String> {
        crate::shortcut_editor::parse_chord(text)
    }
}

pub mod shortcuts {
    pub fn escape(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
        crate::shortcuts::escape(app, ctx);
    }

    pub fn run_fired(app: &mut crate::VectorcraftApp, ctx: &egui::Context, fired: &craft::ui::runtime::commands::Fired) {
        crate::shortcuts::run_fired(app, ctx, fired);
    }

    pub mod held_tool {
        pub fn release(app: &mut crate::VectorcraftApp, ctx: &egui::Context, fired: &craft::ui::runtime::commands::Fired) {
            crate::shortcuts::held_tool::release(app, ctx, fired);
        }
    }
}

pub mod toolbar {
    pub fn slots(app: &crate::VectorcraftApp) -> Vec<(Option<&'static str>, Vec<&'static str>)> {
        crate::toolbar::slots(app)
    }
}

pub mod unsaved {
    pub fn pump(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
        crate::unsaved::pump(app, ctx);
    }
}
