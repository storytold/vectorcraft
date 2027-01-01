//! The palettes of a session and the runs of their events. What a palette is, and the line of
//! waiting events, are in [`vectorcraft_script::palettes`].

use serde_json::{Map, Value};
pub use vectorcraft_script::palettes::*;

use super::scriptui::UiEvent;
use crate::{EngineError, Result, Session};

impl Session {
    /// The palettes the named engines' runs showed and have not closed, shown or hidden, in the
    /// order they were first shown.
    pub fn script_palettes(&self) -> &[ScriptPalette] {
        &self.script_palettes.list
    }

    /// How many palette events wait for a run.
    pub fn script_palette_events_waiting(&self) -> usize {
        self.script_palettes.waiting.len()
    }

    /// The number of the last palette event put in line, which an event added, or merged into a
    /// waiting one, changes.
    pub fn script_palette_last_ticket(&self) -> u64 {
        self.script_palettes.last_ticket
    }

    /// The changes that wait for a run, as (palette id, the id of the control they change).
    pub fn script_palette_changes_waiting(&self) -> Vec<(u64, u64)> {
        self.script_palettes
            .waiting
            .iter()
            .filter(|q| matches!(q.event, UiEvent::Change(..)))
            .filter_map(|q| q.element.map(|e| (q.palette, e)))
            .collect()
    }

    /// Whether a handler or a run may change the controls of the palette `id` before an event given
    /// to it now runs: a run of its engine, or one that called its engine, goes on, an event waits for a palette of its engine, or a
    /// startup script waits to start, whose engine is not known yet.
    pub fn script_palette_unsettled(&self, id: u64) -> bool {
        let list = &self.script_palettes.list;
        let Some(palette) = list.iter().find(|p| p.id == id) else { return false };
        !self.script_queue.is_empty()
            || self.run_uses_engine(&palette.engine)
            || self.script_palettes.waiting.iter().any(|q| list.iter().any(|p| p.id == q.palette && p.engine == palette.engine))
    }

    /// Whether [`Session::script_palette_start`] can start a waiting event's run now: an event
    /// waits, no run is going, no plug-in run holds the documents ([`Session::plugin_calls_open`]),
    /// and no undo group is open, which a run cannot start in, nor a drag in a document other than
    /// the active one. A drag in the active document is not counted, since starting the run settles
    /// it. While the installed fonts are still being read, an event waits for them when an open
    /// document has type ([`Session::awaits_fonts`]), which its handler may measure.
    pub fn script_palette_can_start(&self) -> bool {
        !self.script_palettes.waiting.is_empty()
            && !self.script_running()
            && !self.plugin_calls_open()
            && !self.palette_run_blocked()
            && !self.awaits_fonts()
    }

    /// Whether an open edit keeps a palette event's run from starting: an undo group, the
    /// session's or a document's, or a drag in a document other than the active one (starting the
    /// run settles a drag in the active one).
    pub(crate) fn palette_run_blocked(&self) -> bool {
        let active = self.active().map(|d| d.uid);
        self.undo_group_open() || self.docs.iter().any(|d| d.interaction.is_some() && Some(d.uid) != active)
    }

    /// Whether an undo group is open, the session's or a document's, which a run cannot start in.
    pub(crate) fn undo_group_open(&self) -> bool {
        self.explicit_undo_group.is_some() || self.docs.iter().any(|d| d.undo_group.is_some())
    }

    /// Puts `event` for the shown palette `id` in line, to run in its engine once no run is going
    /// ([`Session::script_palette_start`]). → an error when there is no such shown palette, it
    /// cannot take the event ([`scriptui::check_event`]), or [`MAX_WAITING`] events already wait.
    pub fn script_palette_event(&mut self, id: u64, event: UiEvent) -> std::result::Result<Waiting, String> {
        self.script_palettes.wait(id, event)
    }

    /// Starts the run of the oldest waiting palette event, when no run is going. → `None` when a
    /// run is going or no event waits; otherwise the run's name, or the error that ended it before
    /// it began. An open edit that cannot be settled gives its error, and the events keep waiting.
    /// The handler reads type laid out in the fonts now ([`Session::finish_fonts`]), also in the first
    /// frame after the installed fonts were read.
    pub fn script_palette_start(&mut self) -> Option<Result<String>> {
        if self.script_running() {
            return None;
        }
        // Events that can no longer run do not settle the open edit.
        self.script_palettes.drop_stale();
        if self.script_palettes.waiting.is_empty() {
            return None;
        }
        // An event waits while a drag or an undo group is open, which a run cannot start in, and while
        // a plug-in run holds the documents.
        if let Err(e) = self.settle_for_script().and_then(|()| self.finish_fonts()) {
            return Some(Err(e));
        }
        let (palette, mut queued) = self.script_palettes.take_next()?;
        self.script_palettes.started_ticket = Some(queued.ticket);
        queued.grants = Some(palette.grants.clone());
        let title = palette.dialog.title();
        let name = if title.is_empty() { "palette".to_string() } else { super::dialogs::cut_to(title, super::dialogs::MAX_TITLE_BYTES).to_string() };
        let locale = super::dollar::ui_locale(self.ui_language.as_deref().unwrap_or(&self.prefs.interface_language));
        let actions = self.script_palettes.actions.iter().find(|(id, _)| *id == palette.id).map(|(_, a)| a.clone()).unwrap_or_default();
        let request = super::Request {
            name,
            name_given: true,
            file: palette.file.clone(),
            checked_real: None,
            source: handler_source(&palette.engine),
            args: Map::new(),
            fuel: super::DEFAULT_FUEL,
            locale,
            answers: Vec::new(),
            module: false,
            actions,
        };
        // The run takes the scope of the request that gave the event, within the scope in force now.
        let scope = queued.scope.clone().within_current();
        // The palette shows the event's value while its handler waits; the run gives the palette's
        // controls again at `update()` and as it ends.
        if let Some(p) = self.script_palettes.find(palette.id, &palette.engine) {
            p.dialog.show_event(&queued.event);
        }
        self.script_palettes.starting = Some(queued);
        let r = scope.run(|| self.script_start(request));
        self.script_palettes.starting = None;
        if r.is_err()
            && let Some(p) = self.script_palettes.find(palette.id, &palette.engine)
        {
            p.dialog = palette.dialog;
        }
        Some(r)
    }

    /// Closes the palettes whose engine the session no longer keeps.
    pub(crate) fn keep_engines_palettes(&mut self) {
        let names: Vec<String> = self.script_engines().into_iter().map(|(name, ..)| name).collect();
        self.script_palettes.keep_engines(|e| names.iter().any(|n| n == e));
    }

    /// `script.palette.event` with no run going and nobody to ask: runs the waiting events in turn,
    /// in their order in line. → the report of the event just given, wherever it waited, or an
    /// error when it was dropped without a run. An event whose run could not begin, for example
    /// because the recovery copies could not be saved, ends this, and the events after it keep
    /// waiting: with its error, or with the given event's result when that one has run. An open
    /// edit that cannot be settled ends this with its error, and the given event no longer waits.
    pub(crate) fn script_palette_run_waiting(&mut self) -> Result<Value> {
        let want = self.script_palettes.last_ticket;
        let mut mine = None;
        loop {
            if !self.script_running() {
                self.script_palettes.drop_stale();
            }
            if !self.script_running()
                && !self.script_palettes.waiting.is_empty()
                && let Err(e) = self.settle_for_script()
            {
                // A caller that gives the event again then does not give it twice.
                self.script_palettes.waiting.retain(|q| q.ticket != want);
                return mine.unwrap_or(Err(e));
            }
            let Some(started) = self.script_palette_start() else { break };
            // A later event whose run cannot begin leaves the given event's result as it is.
            if let Err(e) = started {
                return mine.unwrap_or(Err(e));
            }
            self.script_palettes.taken_inline = Some(Vec::new());
            let r = self.script_run_to_end();
            // A run of the same engine can take the event while it runs (`update()`): its report
            // is then the event's.
            let inline = self.script_palettes.taken_inline.take().is_some_and(|t| t.contains(&want));
            if mine.is_none() && (self.script_palettes.started_ticket == Some(want) || inline) {
                mine = Some(r);
            }
        }
        mine.unwrap_or_else(|| {
            Err(EngineError::Other("the script palette event was dropped without a run: its palette or control can no longer take it".into()))
        })
    }
}
