use super::{VectorcraftApp, menus, shortcuts};

impl VectorcraftApp {
    /// Each pass, before the UI: the Copy or Cut the last pass left to labels that copied nothing,
    /// the rich clipboard formats a paste into a text field must find written, the clicks of the
    /// native menu bar, and a Copy or Cut this pass leaves to the labels. egui gives a frame's
    /// events to its first pass only, so a second pass of the frame finds no new paste or click
    /// and repeats nothing.
    pub(super) fn handle_input(&mut self, ctx: &egui::Context) {
        if self.session.has_lent_selection_override()
            && (!self.session.prefs.keep_drawing_tool_during_selection_hold
                || ctx.input(|input| !input.focused || !input.modifiers.command || input.events.iter().any(shortcuts::selection_hold_ended)))
        {
            self.session.clear_lent_selection_override();
            self.canvas.hover_cursor = None;
        }
        crate::canvas::value_box::settle_focus(self, ctx);
        #[cfg(any(windows, test))]
        if let Some((raw, modifiers)) =
            ctx.data_mut(|data| data.remove_temp::<(egui::RawInput, egui::Modifiers)>(egui::Id::unique("vectorcraft.value-box.routed")))
        {
            crate::canvas::value_box::note_keys(self, ctx, &raw, modifiers);
        }
        shortcuts::run_left_by_labels(self, ctx);
        self.write_formats_before_text_input(ctx);
        menus::native::run(self, ctx);
        // A Copy taken by the native menu is published in this same pass: an idle web host may
        // have no further frame to run it in.
        self.flush_clipboard_out();
        shortcuts::leave_to_labels(self, ctx);
    }

    /// Each pass, last in the UI: the window's keys that no component took. Escape ends one thing
    /// (a gesture, a mode, the screen mode), unless the menu bar is open or has the keys, where it
    /// only counts as the first of two Escapes that reset a rotated view; then a
    /// tool held by its key goes back once what deferred its return has ended. Both read only the
    /// intents of their own pass, so a second pass of a frame applies none of the first's.
    pub(super) fn window_keys(&mut self, ctx: &egui::Context) {
        // PLAN: assumed `craft::menu::bar::{is_open, is_focused}(&egui::Context) -> bool` (menus-w6's request names them; the framework tree has neither yet).
        if !craft::menu::bar::is_open(ctx) && !craft::menu::bar::is_focused(ctx) {
            shortcuts::escape(self, ctx);
        } else {
            shortcuts::menu_bar_escape(self, ctx);
        }
        shortcuts::follow_holds(self, ctx);
        shortcuts::settings_on_a_mac(self, ctx);
    }
}
