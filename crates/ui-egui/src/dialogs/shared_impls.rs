//! The app's records and functions as the dialogs and panels of `vectorcraft-ui-dialogs` reach them.

use vectorcraft_ui_dialogs::{HostCalls, HostRecords};

use crate::VectorcraftApp;

impl HostRecords for VectorcraftApp {
    fn canvas_artboard_thumbs_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::caches::ArtboardThumbsCache> {
        &mut self.canvas.artboard_thumbs
    }

    fn char_style_preview_mut(&mut self) -> &mut vectorcraft_ui_dialogs::char_style_options::Preview {
        &mut self.char_style_preview
    }

    fn para_style_preview_mut(&mut self) -> &mut vectorcraft_ui_dialogs::char_style_options::Preview {
        &mut self.para_style_preview
    }

    fn color_dialogs_balance_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::color_balance::Open> {
        &mut self.color_dialogs.balance
    }

    fn color_dialogs_saturate_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::saturate::Open> {
        &mut self.color_dialogs.saturate
    }

    fn effect_dialogs_halftone(&self) -> &Option<vectorcraft_ui_dialogs::halftone::Open> {
        &self.effect_dialogs.halftone
    }

    fn effect_dialogs_halftone_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::halftone::Open> {
        &mut self.effect_dialogs.halftone
    }

    fn flatten_dialog_open(&self) -> &Option<vectorcraft_ui_dialogs::flatten::Open> {
        &self.flatten_dialog.open
    }

    fn flatten_dialog_open_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::flatten::Open> {
        &mut self.flatten_dialog.open
    }

    fn object_dialogs_each(&self) -> &Option<vectorcraft_ui_dialogs::transform_each::Open> {
        &self.object_dialogs.each
    }

    fn object_dialogs_each_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::transform_each::Open> {
        &mut self.object_dialogs.each
    }

    fn object_dialogs_flare(&self) -> &Option<vectorcraft_ui_dialogs::flare_options::Open> {
        &self.object_dialogs.flare
    }

    fn object_dialogs_flare_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::flare_options::Open> {
        &mut self.object_dialogs.flare
    }

    fn object_dialogs_step(&self) -> &Option<vectorcraft_ui_dialogs::step_repeat::Open> {
        &self.object_dialogs.step
    }

    fn object_dialogs_step_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::step_repeat::Open> {
        &mut self.object_dialogs.step
    }

    fn object_dialogs_transform(&self) -> &Option<vectorcraft_ui_dialogs::transform::Open> {
        &self.object_dialogs.transform
    }

    fn object_dialogs_transform_mut(&mut self) -> &mut Option<vectorcraft_ui_dialogs::transform::Open> {
        &mut self.object_dialogs.transform
    }

    fn action_playback(&self) -> &vectorcraft_ui_dialogs::panels::actions::PlaybackOptions {
        &self.ui.action_playback
    }

    fn action_set(&self) -> &Option<String> {
        &self.ui.action_set
    }

    fn actions(&self) -> &craft::automation::actions::ActionList {
        &self.ui.actions
    }

    fn layers_panel(&self) -> &vectorcraft_ui_dialogs::panels::layers::PanelOptions {
        &self.ui.layers_panel
    }

    fn layers_panel_mut(&mut self) -> &mut vectorcraft_ui_dialogs::panels::layers::PanelOptions {
        &mut self.ui.layers_panel
    }

    fn layers_filter_mut(&mut self) -> &mut craft::layers::ui::filter::LayerFilter {
        &mut self.ui.layers_ui.filter
    }

    fn recording(&self) -> &Option<(usize, String, usize)> {
        &self.ui.recording
    }

    fn status_text_mut(&mut self) -> &mut String {
        &mut self.ui.status
    }

    fn svg_options_generation(&self) -> &u64 {
        &self.ui.svg_options_generation
    }

    fn snaps_to_glyph(&self) -> bool {
        self.ui.view.snap_to_glyph
    }

    fn snaps_to_pixel(&self) -> bool {
        self.ui.view.snap_to_pixel
    }
}

impl HostCalls for VectorcraftApp {
    fn confirm_ask(&mut self, message: &str, detail: &str, command: &str, params: serde_json::Value) {
        crate::dialogs::confirm::ask(self, message, detail, command, params)
    }

    fn confirm_tell(&mut self, message: &str, detail: &str) {
        crate::dialogs::confirm::tell(self, message, detail)
    }

    fn confirm_tell_over(&mut self, parent: craft::ui::dialog::DialogId, message: &str, detail: &str) {
        crate::dialogs::confirm::tell_over(self, parent, message, detail)
    }

    fn png_options_defaults(&self, f: &vectorcraft_engine::cmd::fileio::Format) -> serde_json::Map<String, serde_json::Value> {
        crate::dialogs::png_options::defaults(self, f)
    }

    fn save_pdf_open_preset(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        crate::dialogs::save_pdf::open_preset(self, params)
    }

    fn script_run_busy(&self) -> bool {
        crate::dialogs::script_run::busy(self)
    }

    fn three_d_editing_current_drawing(&self) -> bool {
        crate::dialogs::three_d::editing_current_drawing(self)
    }

    fn three_d_gizmo_shown(&self) -> bool {
        crate::dialogs::three_d::gizmo_shown(self)
    }

    fn doc_windows_views_current(&self) -> Option<vectorcraft_ui_dialogs::doc_windows::views::Win> {
        crate::doc_windows::views::current(self)
    }

    fn io_export_export_screen_meshes(&mut self, params: serde_json::Value) -> Result<serde_json::Value, String> {
        crate::io::export::export_screen_meshes(self, params)
    }

    fn io_open_import_presets(&mut self, import: &str, what: &str, p: serde_json::Value) -> Result<serde_json::Value, String> {
        crate::io::import_presets(self, import, what, p)
    }

    fn io_save_is_web(&self) -> bool {
        crate::io::save::is_web(self)
    }

    fn menus_state_enabled(&self, id: &str) -> bool {
        crate::menus::enabled(self, id)
    }

    fn panels_actions_edits_new_set(&mut self, name: &str) -> Result<(), String> {
        crate::panels::actions::edits::new_set(self, name)
    }

    fn panels_actions_edits_rename_set(&mut self, set: &str, name: &str) -> Result<(), String> {
        crate::panels::actions::edits::rename_set(self, set, name)
    }

    fn panels_actions_edits_take_answers(&mut self) {
        crate::panels::actions::edits::take_answers(self)
    }

    fn panels_artboards_picked(&self, n: usize) -> Vec<usize> {
        crate::panels::artboards::picked(self, n)
    }

    fn panels_asset_export_write_assets(
        &mut self,
        meshes: Option<serde_json::Value>,
        pictures: Option<vectorcraft_ui_dialogs::io::export::PictureExport>,
    ) -> Result<(), String> {
        crate::panels::asset_export::write_assets(self, meshes, pictures)
    }

    fn panels_character_end_typing(&mut self) {
        crate::panels::character::end_typing(self)
    }

    fn panels_repeater_selected_template(&self) -> Option<u64> {
        crate::panels::repeater::selected_template(self)
    }

    fn panels_transform_on_canvas(&self, params: serde_json::Value) -> serde_json::Value {
        crate::panels::transform::on_canvas(self, params)
    }

    fn prefs_dialog_moved_set(&mut self, key: &str, on: bool) -> Result<serde_json::Value, String> {
        crate::prefs_dialog::moved::set(self, key, on)
    }

    fn prefs_dialog_save(&mut self, values: serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        crate::prefs_dialog::save(self, values)
    }

    fn smart_guides_on(&self) -> bool {
        self.ui.view.smart_guides
    }

    fn replay(&mut self, id: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
        self.replay(id, params)
    }
}
