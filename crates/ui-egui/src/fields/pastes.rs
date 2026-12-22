//! A paste key into a text field or the type being edited, after a Copy or Cut whose formats are not on the system
//! clipboard. The paste event brings the text the clipboard held, and the runtime hands it to the focused part before
//! the app's pass, so the event is checked here first.

use std::sync::Arc;

use craft::behavior::EditCommand;
use craft::ui::runtime::focus;
use egui::{Context, Event, Id, RawInput};

use crate::VectorcraftApp;

/// The latest Copy or Cut, when its formats could not be written, for [`FailedCopyPastes`], which runs without the app.
#[derive(Clone)]
struct FailedCopy {
    /// The copy's number.
    copied: u64,
    /// The clipboard's text when the write failed.
    held: Arc<[u8]>,
    /// The copy's text, empty when it has none.
    text: Arc<str>,
}

impl FailedCopy {
    fn id() -> Id {
        Id::unique("vectorcraft.clipboard.failed-copy")
    }

    /// Keeps `app`'s failed Copy or Cut for the input hooks of this frame. One that left no text on the clipboard needs
    /// none: text that a paste event brings is another app's copy.
    fn publish(app: &VectorcraftApp, ctx: &Context) {
        let copy = app.unwritten_copy_unchecked().and_then(|copy| Some((copy.copied, copy.held?, copy.text)));
        ctx.data_mut(|data| match copy {
            None => data.remove::<Self>(Self::id()),
            Some((copied, ..)) if data.get_temp::<Self>(Self::id()).is_some_and(|kept| kept.copied == copied) => {}
            Some((copied, held, text)) => {
                data.insert_temp(Self::id(), Self { copied, held: held.into(), text: text.unwrap_or_default().into() });
            }
        });
    }
}

/// The number of the failed copy that a paste of other text replaced, from [`FailedCopyPastes`] to the app.
#[derive(Clone, Copy, Default)]
struct ReplacedCopy(u64);

/// How many pastes of the main window's input have the text the app gave them, from [`VectorcraftApp::check_text_pastes`]
/// to [`FailedCopyPastes`], which leaves them as they are.
#[derive(Clone, Copy, Default)]
struct CheckedPastes(usize);

/// Gives the pastes the app does not see in [`VectorcraftApp::raw_input`] the text of a failed Copy or Cut: those the
/// Windows host reads on a worker and adds to the input later, and those in an OS window other than the main one.
struct FailedCopyPastes;

impl egui::Plugin for FailedCopyPastes {
    fn debug_name(&self) -> &'static str {
        "VectorCraft pastes after a failed copy"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        let CheckedPastes(mut checked) = ctx.data_mut(|data| data.remove_temp(FailedCopy::id())).unwrap_or_default();
        // The focus of another window can't be read here. Only a framework part reads a paste event's text there.
        let reads_text = input.viewport_id != ctx.viewport_id() || field_has_keys(ctx);
        // Text copied in a field since the app's last input replaces the failed copy
        // ([`VectorcraftApp::drop_formats_after_direct_editor_copy`]).
        let copied_since = || ctx.data(|data| data.get_temp::<bool>(Id::unique("clipboard.editor-copy-published"))).unwrap_or(false);
        if !reads_text || !input.events.iter().any(has_text) || copied_since() {
            return;
        }
        let Some(copy) = ctx.data(|data| data.get_temp::<FailedCopy>(FailedCopy::id())) else { return };
        for event in input.events.iter_mut().filter(|event| has_text(event)) {
            let Event::Paste(text) = event else { continue };
            if checked > 0 && **text == *copy.text {
                checked -= 1;
                continue;
            }
            if !is_held(text, &copy.held) {
                // Another app's copy: the app drops the failed one before the next input.
                ctx.data_mut(|data| {
                    data.remove::<FailedCopy>(FailedCopy::id());
                    data.insert_temp(FailedCopy::id(), ReplacedCopy(copy.copied));
                });
                return;
            }
            copy.text.as_ref().clone_into(text);
        }
    }
}

/// Whether `event` is a paste with text. One without is a paste too: the part or the app reads the clipboard for it.
fn has_text(event: &Event) -> bool {
    matches!(event, Event::Paste(text) if !text.is_empty())
}

/// Whether a paste event's `text` is the clipboard's text `held`. The hosts turn the line ends of a paste event's text
/// from CRLF to LF.
fn is_held(text: &str, held: &[u8]) -> bool {
    text.as_bytes() == held || std::str::from_utf8(held).is_ok_and(|held| held.replace("\r\n", "\n") == text)
}

impl VectorcraftApp {
    /// Installs the plugin that gives a paste the text of a Copy or Cut whose formats could not be written, where
    /// [`Self::raw_input`] does not see the paste. The host calls it after it installs a plugin that adds paste events
    /// and before it installs Craft's input router.
    pub fn install_failed_copy_pastes(ctx: &Context) {
        ctx.add_plugin(FailedCopyPastes);
    }

    /// Before the keys read a window's input: each paste event in `raw` for a framework text field or the type being
    /// edited brings the text [`Self::pasted_text`] gives. One that pastes nothing stays as a paste without text.
    pub(crate) fn check_text_pastes(&mut self, ctx: &Context, raw: &mut RawInput) {
        self.drop_formats_after_direct_editor_copy(ctx);
        if let Some(ReplacedCopy(copied)) = ctx.data_mut(|data| data.remove_temp(FailedCopy::id())) {
            self.forget_unwritten_copy(copied);
        }
        if raw.events.iter().any(has_text) && field_has_keys(ctx) {
            for event in raw.events.iter_mut().filter(|event| has_text(event)) {
                if let Event::Paste(text) = event {
                    let pasted = self.pasted_text(std::mem::take(text));
                    *text = self.text_or_paste_error(pasted).unwrap_or_default();
                }
            }
            let checked = raw.events.iter().filter(|event| has_text(event)).count();
            ctx.data_mut(|data| data.insert_temp(FailedCopy::id(), CheckedPastes(checked)));
        }
        self.drop_replaced_copy();
        FailedCopy::publish(self, ctx);
    }

    /// The text a paste event that brought `delivered` pastes. While a Copy or Cut is writing its formats, the
    /// clipboard's text once they are written. After one whose formats could not be written, that copy's text while the
    /// clipboard still holds the text it held then, or an error while another app holds the clipboard open
    /// ([`Self::event_paste_text`]). Other text is another app's copy: it drops the failed one.
    fn pasted_text(&mut self, delivered: String) -> Result<Option<String>, String> {
        if self.clipboard_publishing.is_pending() {
            return self.field_paste_text();
        }
        let held = self.unwritten_copy_unchecked().and_then(|copy| copy.held).filter(|held| is_held(&delivered, held));
        // With the clipboard's own line ends, which the check compares.
        let compared = held.map_or_else(|| delivered.clone(), |held| String::from_utf8_lossy(held).into_owned());
        let unchanged = held.is_some();
        self.event_paste_text(Some(compared))?;
        // Another app can copy the same text between the check of the change counter and the read.
        self.drop_replaced_copy();
        let Some(copy) = self.unwritten_copy_unchecked() else { return Ok(Some(delivered)) };
        if unchanged {
            return Ok(copy.text.map(str::to_owned));
        }
        let copied = copy.copied;
        self.forget_unwritten_copy(copied);
        Ok(Some(delivered))
    }
}

/// Whether a framework part that takes pasted text has the keys: a text field, or the editor of the Type tool. An egui
/// text field reads its paste from egui's input, which [`VectorcraftApp::write_formats_before_text_input`] checks.
fn field_has_keys(ctx: &Context) -> bool {
    focus::focused_rec(ctx).is_some_and(|rec| rec.stop.keys.edits.contains(EditCommand::Paste))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texts that pastes of `delivered` in an OS window of a panel paste, after a Copy of "Copied" that failed while
    /// the clipboard held "Old".
    fn in_another_window(ctx: &Context, delivered: &[&str]) -> Vec<Event> {
        let mut raw = RawInput { viewport_id: egui::ViewportId::from_hash_of("panel"), ..Default::default() };
        raw.events.extend(delivered.iter().map(|text| Event::Paste((*text).into())));
        egui::Plugin::input_hook(&mut FailedCopyPastes, ctx, &mut raw);
        raw.events
    }

    fn after_a_failed_copy() -> Context {
        let ctx = Context::default();
        ctx.data_mut(|data| data.insert_temp(FailedCopy::id(), FailedCopy { copied: 1, held: (*b"Old").into(), text: "Copied".into() }));
        ctx
    }

    #[test]
    fn a_paste_in_another_window_takes_a_failed_copy() {
        let ctx = after_a_failed_copy();
        assert_eq!(in_another_window(&ctx, &["Old", "Old"]), ["Copied", "Copied"].map(|text| Event::Paste(text.into())));
        // Other text is another app's copy, so the older text is a copy made after it.
        assert_eq!(in_another_window(&ctx, &["New"]), [Event::Paste("New".into())]);
        assert_eq!(in_another_window(&ctx, &["Old"]), [Event::Paste("Old".into())]);
    }

    #[test]
    fn a_paste_in_another_window_compares_lines_without_their_line_ends() {
        let ctx = Context::default();
        let copy = FailedCopy { copied: 1, held: (*b"Two\r\nlines").into(), text: "Copied".into() };
        ctx.data_mut(|data| data.insert_temp(FailedCopy::id(), copy));
        assert_eq!(in_another_window(&ctx, &["Two\nlines"]), [Event::Paste("Copied".into())]);
    }

    #[test]
    fn a_paste_in_another_window_takes_text_copied_in_a_field_since() {
        let ctx = after_a_failed_copy();
        crate::sysclip::editor_copy_published(&ctx);
        assert_eq!(in_another_window(&ctx, &["Old"]), [Event::Paste("Old".into())]);
    }
}
