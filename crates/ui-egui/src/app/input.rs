use craft::ui::runtime::commands::{FirePhase, Fired, take_leading_key_fired};
use craft::ui::runtime::frame::discard_pass;

use super::{VectorcraftApp, menus, shortcuts};

/// Whether the pass that ran `fired` runs again to show what it did ([`VectorcraftApp::run_key_fired_in_pass`]), with
/// `tool_changed` telling whether the active tool changed while it ran. A press runs a command. A tool key's release or
/// repeat shows again only when it chose another tool (the release that ends a hold). The release of a key that inverted
/// a setting puts the setting back. Any other release runs nothing, and a repeat often runs nothing, so what a repeat did
/// shows in the next frame, as before.
fn shows_again(fired: &Fired, tool_changed: bool) -> bool {
    match fired.phase {
        FirePhase::Press => true,
        FirePhase::Release if fired.command.id == shortcuts::switches::WHILE_HELD => true,
        _ => fired.command.id.starts_with("tool:") && tool_changed,
    }
}

impl VectorcraftApp {
    /// Late in each pass of the main window, after its UI and its own keys (Escape): the app commands the keys of
    /// this pass fired, and no component took, run now in the order they fired, as [`Self::frame_input`] would run
    /// them before the next frame. When one has something to show ([`shows_again`]), the pass is discarded, so egui
    /// runs it again with what they did. Commands fired by a menu, a button or the palette, the keys of a floating
    /// document's OS window, and keys that hit only disabled commands still run in the next [`Self::frame_input`].
    pub(super) fn run_key_fired_in_pass(&mut self, ctx: &egui::Context) {
        self.run_keys_fired(ctx, take_leading_key_fired(ctx));
    }

    /// Runs `commands`, which keys of the running pass fired, and has egui run the pass again when one has something
    /// to show ([`shows_again`]).
    pub(crate) fn run_keys_fired(&mut self, ctx: &egui::Context, commands: impl IntoIterator<Item = Fired>) {
        let mut ran = false;
        for fired in commands {
            let tool = self.session.tool_id().to_owned();
            shortcuts::run_fired(self, ctx, &fired);
            ran |= shows_again(&fired, self.session.tool_id() != tool);
        }
        if ran {
            discard_pass(ctx, "app commands ran");
            // The next frame publishes the command states they changed.
            ctx.request_repaint();
        }
    }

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
    /// intents of their own pass, so a second pass of a frame applies none of the first's. The keys the Layers panel
    /// holds after a click in its rows run first.
    pub(super) fn window_keys(&mut self, ctx: &egui::Context) {
        crate::panels::layers::keys(self, ctx);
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
