use super::documents::refresh_repeaters;
use super::{Session, cmd, guard};

/// The count of plug-in changes now, as [`vectorcraft_doc::Document::plugins_evaluated`] keeps it:
/// the registry's revision plus 1, so 0 stays "not evaluated yet".
fn plugin_changes() -> u64 {
    vectorcraft_plugins::registry::revision().wrapping_add(1)
}

impl Session {
    /// Evaluates again what each open document's Repeaters store of their boundaries (the outline
    /// the copies fill and the backdrop sample) when a plug-in was installed or removed since, in
    /// this session or another of the process → whether some document still waits, so the app looks
    /// again. Only the Repeaters whose boundary draws a plug-in effect are evaluated. As
    /// [`Session::poll_fonts`], it is a change that is not an edit: no undo step, and a saved
    /// document stays saved. It waits for the same things, and a state that comes back later (Undo,
    /// Redo, a canceled preview) is evaluated once it is current. A document just opened is
    /// evaluated too: its file keeps what the plug-ins installed when it was saved gave. The app
    /// calls it as its frames go by, and every command calls it before it runs and once it has run
    /// ([`Session::execute`]).
    pub fn poll_plugin_art(&mut self) -> bool {
        let (active_changed, waits) = self.poll_plugin_art_quietly();
        if active_changed {
            self.notify_text_tool("text.relayout");
            self.after_command(None);
        }
        waits
    }

    /// [`Session::poll_plugin_art`] without telling the active tool → (whether the active document
    /// changed, whether some document still waits).
    pub(crate) fn poll_plugin_art_quietly(&mut self) -> (bool, bool) {
        let now = plugin_changes();
        if self.docs.iter().all(|st| st.doc.plugins_evaluated.get() == now) {
            return (false, false);
        }
        if self.depth > 0 || self.holds_interaction() || self.script_running() || self.plugin_calls_open() || self.tool_busy() {
            return (false, true);
        }
        let (mut active_changed, mut waits) = (false, false);
        for index in 0..self.docs.len() {
            if self.docs[index].interaction.is_some() {
                waits |= self.docs[index].doc.plugins_evaluated.get() != now;
                continue;
            }
            active_changed |= self.evaluate_plugin_art(index) && self.active == Some(index);
        }
        (active_changed, waits)
    }

    /// After a batch ran command `id`, evaluates every open document at once, the one the batch holds
    /// an interaction on included, so that its next steps read the Repeaters as the installed
    /// plug-ins give them. Only a step that can install or remove a plug-in, or bring back an earlier
    /// state, leaves something to evaluate.
    pub(super) fn evaluate_plugin_art_after_step(&mut self, id: &str) {
        if !id.starts_with("plugin.") && !matches!(id, "edit.undo" | "edit.redo") {
            return;
        }
        for index in 0..self.docs.len() {
            self.evaluate_plugin_art(index);
        }
    }

    /// Evaluates what the Repeaters of open document `index` store of their boundaries when the
    /// plug-ins changed since it was last evaluated → whether the document changed.
    pub(super) fn evaluate_plugin_art(&mut self, index: usize) -> bool {
        // Read before evaluating: a plug-in installed meanwhile is followed by the next call.
        let now = plugin_changes();
        let Some(st) = self.docs.get(index).filter(|st| st.doc.plugins_evaluated.get() != now) else { return false };
        if !cmd::repeater::holds_repeater(&st.doc) {
            st.doc.plugins_evaluated.set(now);
            return false;
        }
        // A document in the back is laid out in its own composite fonts, lent for the refresh.
        let back_fonts = (self.active != Some(index)).then(|| st.doc.composite_fonts.clone());
        let lent = back_fonts.as_ref().map(|fonts| vectorcraft_text::FontDb::global().lend_document_composite_fonts(fonts));
        let Some(st) = self.docs.get_mut(index) else { return false };
        let kept = st.doc.clone();
        let changed = match guard::catch_panic(|| refresh_repeaters(st, cmd::repeater::RenderInputs::Plugins)) {
            Ok(Ok(changed)) => changed,
            Ok(Err(e)) => {
                log::warn!("Repeaters keep their previous boundaries after a plug-in change: {e}");
                false
            }
            // A panic (a bug) leaves the document as it was, counted as evaluated so that it is not
            // tried again until the plug-ins next change.
            Err(_) => {
                st.doc = kept.clone();
                true
            }
        };
        // A batch that has not edited the document goes on from the evaluated one, so it records no
        // undo step for it.
        if let Some(it) = st.interaction.as_mut().filter(|it| std::sync::Arc::ptr_eq(&it.doc, &kept)) {
            it.doc = st.doc.clone();
        }
        st.revision += u64::from(changed);
        st.doc.plugins_evaluated.set(now);
        drop(lent);
        changed
    }
}
