//! The ScriptUI palettes a script shows with `new Window("palette")` in a named engine
//! ([`vectorcraft_engine::script::palettes`]): each shown palette is a modeless dialog on the
//! window's dialog host (kind `scriptPalette`) that stays open after the run, with the controls the
//! engine laid out. A click, a change or the close box waits in the session's line and runs as a
//! script run of its own once no run is going ([`crate::script_runs::poll`]), unless a run of the
//! palette's engine calls `update()` in its own code first and handles it inside that run; the
//! palette stays usable while a run goes on, and its events wait for it. A palette does not take
//! the keyboard focus when it opens or changes. An edit field's text is given when it loses the
//! focus, at Enter in a one-line field, or before a click or a close; a text the script would
//! refuse, or that the full line refuses, stays in its field with the error in the status bar, and
//! the click or close after it is not given.
//!
//! The dialog's body has no app, so it keeps what the person did, and [`show`] follows the
//! session's palettes into the host each frame and puts the events in line.

use std::collections::BTreeMap;

use craft::ui::contract::{Bind, ShowContainer as _};
use craft::ui::dialog::{Dialog, DialogHost, DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::runtime::focus::Initial;
use egui::Ui;
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_engine::script::{ScriptPalette, ScriptUiDialog, UiEvent, UiValue};

use crate::VectorcraftApp;
use crate::dialogs::script_run::with_host;
use crate::dialogs::script_window::{self, Queued};

/// The dialog kind of a ScriptUI palette.
pub const KIND: &str = "scriptPalette";

/// The dialog id of the palette `id` ([`ScriptPalette::id`]).
pub(crate) fn palette_id(id: u64) -> DialogId {
    dialog_id((KIND, id))
}

/// The palette that the dialog `id` of `host` draws, and how many times its script had shown it then: the session's
/// palette may have been shown anew since the dialog last followed it.
pub(crate) fn drawn(host: &DialogHost, id: DialogId) -> Option<(u64, u64)> {
    host.get_by_id::<PaletteWindow>(id).map(|w| (w.palette.id, w.palette.shows))
}

/// One batch of given events: its pass's scope, its own scope, the events, and the typed texts as
/// they were in its pass, each with its typing scope.
type Given = (ScopeHandle, ScopeHandle, Vec<Queued>, BTreeMap<u64, (String, ScopeHandle)>);

/// A shown palette on the window's dialog host.
pub(crate) struct PaletteWindow {
    /// The palette as the session has it, from the last frame.
    palette: ScriptPalette,
    /// The text typed in each edit field that the script has not had yet, by the field's id.
    drafts: BTreeMap<u64, String>,
    /// Each draft's typing scope, narrowed by every pass that edits the text.
    draft_scopes: BTreeMap<u64, ScopeHandle>,
    /// The events the person gave since the app last took them, each with its control by its id,
    /// and a list's change with the items the person saw, so a run that changes the palette before
    /// the app takes them leaves each with its own control. Each batch also keeps the typed texts as
    /// they were in its pass, so a click or close gives only the texts typed before it.
    given: Vec<Given>,
    /// The text each edit field gave the script, by the field's id, while its change waits: the
    /// field shows it until no change of that field waits, even while the palette's field holds the
    /// same text, since a run before the change may set the field to another one.
    pending: BTreeMap<u64, String>,
    /// Whether a run may still change a field before the script takes the text typed in it now
    /// ([`vectorcraft_engine::Session::script_palette_unsettled`]).
    unsettled: bool,
    open: bool,
}

impl PaletteWindow {
    fn new(palette: ScriptPalette) -> Self {
        PaletteWindow {
            palette,
            drafts: BTreeMap::new(),
            draft_scopes: BTreeMap::new(),
            given: Vec::new(),
            pending: BTreeMap::new(),
            unsettled: false,
            open: true,
        }
    }

    /// The palette as the session has it now. A typed text whose field the palette no longer has is
    /// dropped, and so is a given text once its change no longer waits in the session (`waiting`:
    /// [`vectorcraft_engine::Session::script_palette_changes_waiting`]).
    fn sync(&mut self, palette: ScriptPalette, waiting: &[(u64, u64)], unsettled: bool) {
        self.palette = palette;
        self.unsettled = unsettled;
        script_window::keep_fields(&self.palette.dialog, &mut self.drafts);
        let (nodes, palette, given) = (&self.palette.dialog.nodes, self.palette.id, !self.given.is_empty());
        self.pending.retain(|id, _| (given || waiting.contains(&(palette, *id))) && nodes.iter().any(|n| n.id == *id));
    }

    /// Draws the palette's controls in `ui` and takes what the person did, as its body does.
    #[cfg(test)]
    pub(crate) fn paint(&mut self, ui: &mut Ui) {
        let pass = script_window::controls(ui, &shown_dialog(&self.palette.dialog, &self.pending), &self.drafts, self.unsettled, false);
        self.take_pass(pass.drafts.into_iter().collect(), pass.events);
    }

    /// The text edit field `i` shows.
    #[cfg(test)]
    pub(crate) fn shown_text(&self, i: usize) -> Option<String> {
        let id = self.palette.dialog.nodes.get(i)?.id;
        self.drafts.get(&id).cloned().or_else(|| shown_dialog(&self.palette.dialog, &self.pending).nodes.get(i).map(|n| n.text.clone()))
    }

    /// The text typed in edit field `i` that the script has not had yet.
    #[cfg(test)]
    pub(crate) fn typed(&self, i: usize) -> Option<&str> {
        self.palette.dialog.nodes.get(i).and_then(|n| self.drafts.get(&n.id)).map(String::as_str)
    }

    /// Types `text` in edit field `i`, as the person does before the field loses the focus.
    #[cfg(test)]
    pub(crate) fn type_text(&mut self, i: usize, text: &str) {
        if let Some(n) = self.palette.dialog.nodes.get(i) {
            self.take_pass(vec![(n.id, Some(text.to_string()))], Vec::new());
        }
    }

    /// Gives the text typed in edit field `i` as `text`, as the field does at Enter or when it loses
    /// the focus.
    #[cfg(test)]
    pub(crate) fn commit_text(&mut self, i: usize, text: &str) {
        let committed = shown_dialog(&self.palette.dialog, &self.pending)
            .nodes
            .get(i)
            .map(|n| (n.id, script_window::text_change(i, n, text.to_string(), self.unsettled)));
        if let Some((id, event)) = committed {
            self.take_pass(vec![(id, None)], event.into_iter().collect());
        }
    }

    /// Takes one pass's typed texts (by field index) and events, as the palette's body reports them.
    #[cfg(test)]
    pub(crate) fn pass(&mut self, drafts: &[(usize, Option<&str>)], events: Vec<UiEvent>) {
        let drafts = drafts.iter().filter_map(|(i, t)| self.palette.dialog.nodes.get(*i).map(|n| (n.id, t.map(str::to_string)))).collect();
        self.take_pass(drafts, events);
    }

    /// Gives `event`, as the person does in the palette.
    #[cfg(test)]
    pub(crate) fn give(&mut self, event: UiEvent) {
        self.record(std::slice::from_ref(&event), &BTreeMap::new());
    }

    /// Takes what the person did in one pass: the typed texts (`None` for a field whose text was
    /// given or dropped) and the events. A typed text keeps the scope of each pass that edited it,
    /// narrowed to what all of them allow, and a text the field gives goes in line in that scope.
    fn take_pass(&mut self, drafts: Vec<(u64, Option<String>)>, events: Vec<UiEvent>) {
        let mut committed = BTreeMap::new();
        for (id, draft) in drafts {
            match draft {
                Some(text) => {
                    // A pass that leaves the text as it was leaves its scope as it was too.
                    let edited = self.drafts.get(&id) != Some(&text);
                    let scope = match self.draft_scopes.remove(&id) {
                        Some(typed) if edited => typed.within_current(),
                        Some(typed) => typed,
                        None => ScopeHandle::capture_now(),
                    };
                    self.draft_scopes.insert(id, scope);
                    self.drafts.insert(id, text);
                }
                None => {
                    if let Some(typed) = self.draft_scopes.remove(&id) {
                        committed.insert(id, typed);
                    }
                    self.drafts.remove(&id);
                }
            }
        }
        for e in &events {
            if let UiEvent::Change(i, UiValue::Text(text)) = e
                && let Some(n) = self.palette.dialog.nodes.get(*i)
            {
                self.pending.insert(n.id, text.clone());
            }
        }
        self.record(&events, &committed);
    }

    /// Puts `events` in line in the scope of the calling thread, except that a field's change takes
    /// the scope its text was typed in (`committed`), narrowed to this one. Every click or close
    /// in the pass also takes what all of those text scopes allow.
    fn record(&mut self, events: &[UiEvent], committed: &BTreeMap<u64, ScopeHandle>) {
        let here = ScopeHandle::capture_now();
        let given: Vec<ScopeHandle> = events
            .iter()
            .filter_map(|e| match e {
                UiEvent::Change(i, UiValue::Text(_)) => self.palette.dialog.nodes.get(*i).and_then(|n| committed.get(&n.id)),
                _ => None,
            })
            .map(|t| t.clone().within_current())
            .collect();
        let mut events: Vec<_> = events.iter().collect();
        events.sort_by_key(|e| matches!(e, UiEvent::Click(_) | UiEvent::Close));
        let mut batches: Vec<(ScopeHandle, Vec<Queued>)> = Vec::new();
        for e in events {
            let Some(q) = script_window::queued(&self.palette.dialog, e) else { continue };
            let typed = match e {
                UiEvent::Change(i, UiValue::Text(_)) => self.palette.dialog.nodes.get(*i).and_then(|n| committed.get(&n.id)),
                _ => None,
            };
            let mut scope = typed.map_or_else(|| here.clone(), |t| t.clone().within_current());
            if matches!(e, UiEvent::Click(_) | UiEvent::Close) {
                for t in &given {
                    scope = t.clone().run(|| scope.within_current());
                }
            }
            match batches.last_mut() {
                Some((last, list)) if last.same(&scope) => list.push(q),
                _ => batches.push((scope, vec![q])),
            }
        }
        let seen: BTreeMap<u64, (String, ScopeHandle)> =
            self.drafts.iter().filter_map(|(id, text)| self.draft_scopes.get(id).map(|s| (*id, (text.clone(), s.clone())))).collect();
        self.given.extend(batches.into_iter().map(|(scope, events)| (here.clone(), scope, events, seen.clone())));
    }
}

impl StackDialog for PaletteWindow {
    type Result = ();

    fn id(&self) -> DialogId {
        palette_id(self.palette.id)
    }

    fn instance(&self) -> Option<DialogId> {
        Some(self.id())
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn modeless(&self) -> bool {
        true
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let heading = script_window::heading(&self.palette.dialog);
        let unsettled = self.unsettled;
        let PaletteWindow { palette, drafts, pending, open, .. } = self;
        let dialog = shown_dialog(&palette.dialog, pending);
        let drafts_now = &*drafts;
        // The body can run twice in a pass (measure, then paint), so the last run's report is
        // applied after the container.
        let shown = Dialog::new(heading)
            .modeless()
            .initial_focus(Initial::Keep)
            .opened(Bind::bound(open))
            .show(ui, |ui, _| script_window::controls(ui, &dialog, drafts_now, unsettled, false));
        let pass = shown.inner.unwrap_or_default();
        let mut events = pass.events;
        // The close box gives the script the close; the palette stays open until the script closes
        // it.
        if shown.output.closed.is_some() {
            self.open = true;
            events.push(UiEvent::Close);
        }
        self.take_pass(pass.drafts.into_iter().collect(), events);
        None
    }
}

/// The controls of `dialog` as the fields show them: a given text whose change waits (`pending`)
/// stands in for its field's text.
fn shown_dialog<'a>(dialog: &'a ScriptUiDialog, pending: &BTreeMap<u64, String>) -> std::borrow::Cow<'a, ScriptUiDialog> {
    if pending.is_empty() {
        return std::borrow::Cow::Borrowed(dialog);
    }
    let mut dialog = dialog.clone();
    for n in &mut dialog.nodes {
        if let Some(text) = pending.get(&n.id) {
            n.text.clone_from(text);
        }
    }
    std::borrow::Cow::Owned(dialog)
}

/// Follows the session's shown palettes into the dialog host: opens a palette that shows, updates
/// one that changed and closes one that was hidden or closed. Then puts the events the person gave
/// each palette in line.
pub fn show(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let shown: Vec<ScriptPalette> = app.session.script_palettes().iter().filter(|p| p.visible).cloned().collect();
    // A new palette waits while the run shows a modal dialog, whose handlers may pause the run, or
    // waits at a file dialog or a growth prompt, which stays the top dialog and takes its answers.
    let s = &app.session;
    let modal = s.script_window_showing().is_some() || s.script_dialog().is_some() || s.script_picker().is_some() || s.script_waiting();
    let waiting = s.script_palette_changes_waiting();
    let unsettled: Vec<u64> = shown.iter().map(|p| p.id).filter(|id| s.script_palette_unsettled(*id)).collect();
    // A palette that closed because it panicked opens again once its script shows it anew, also when the script hid and
    // showed it in one run.
    app.caught.closed.retain(|id, shows| shown.iter().any(|p| p.id == *id && p.shows == *shows));
    let failed = app.caught.closed.clone();
    let taken = with_host(app, |host, ctx| {
        let ids: Vec<DialogId> = shown.iter().map(|p| palette_id(p.id)).collect();
        for d in host.open_dialogs() {
            if d.key.as_deref() == Some(KIND) && !ids.contains(&d.id) {
                host.cancel_by_id(ctx, d.id);
                let _ = host.take_by_id::<PaletteWindow>(d.id);
            }
        }
        let mut taken = Vec::new();
        for p in &shown {
            match host.get_mut_by_id::<PaletteWindow>(palette_id(p.id)) {
                Some(w) => {
                    w.sync(p.clone(), &waiting, unsettled.contains(&p.id));
                    taken.push((p.id, std::mem::take(&mut w.drafts), std::mem::take(&mut w.draft_scopes), std::mem::take(&mut w.given)));
                }
                None if !modal && !failed.contains_key(&p.id) => {
                    host.open(PaletteWindow::new(p.clone()));
                }
                None => {}
            }
        }
        taken
    })
    .unwrap_or_default();
    for (id, mut drafts, mut draft_scopes, given) in taken {
        let Some(p) = shown.iter().find(|p| p.id == id) else { continue };
        // Each event goes to its control as the palette is now; one whose control is gone, or whose
        // list's items changed since the person chose, is dropped.
        let mut change_refused = false;
        // Texts whose change went in line, typed ones a click or close gave included: the field
        // shows each until its change no longer waits.
        let mut accepted = BTreeMap::new();
        for (pass_scope, scope, given, seen) in given {
            let mut events: Vec<UiEvent> = given.into_iter().filter_map(|q| script_window::resolved(&p.dialog, q)).collect();
            // Only the texts typed by this batch's pass are given with its click or close; a text
            // typed in a later pass stays in its field. A text this frame already gave is not given
            // again.
            let seen: BTreeMap<u64, (String, ScopeHandle)> =
                seen.into_iter().filter(|(field, (text, _))| accepted.get(field) != Some(text)).collect();
            let mut at_pass: BTreeMap<u64, String> = seen.iter().map(|(field, (text, _))| (*field, text.clone())).collect();
            // Each text keeps the scope it had when it was typed, even when a later pass gave it.
            let at_scopes: BTreeMap<u64, ScopeHandle> = seen.into_iter().map(|(field, (_, s))| (field, s)).collect();
            script_window::keep_fields(&p.dialog, &mut at_pass);
            // A field's change carrying a text this frame already gave is not given a second time.
            events.retain(|e| match e {
                UiEvent::Change(i, UiValue::Text(text)) => p.dialog.nodes.get(*i).is_none_or(|n| accepted.get(&n.id) != Some(text)),
                _ => true,
            });
            let before = at_pass.clone();
            let (batch, refused) = drafted(app, p, &mut at_pass, &mut events, &scope, &pass_scope, &at_scopes);
            // A refused text keeps every later click and close out of line too.
            change_refused |= refused;
            // A text the click or close took leaves its field unless a later one was typed there.
            for (field, text) in &before {
                if !at_pass.contains_key(field) && drafts.get(field) == Some(text) {
                    drafts.remove(field);
                }
            }
            // A text refused in this batch goes back in its field unless a later one was typed there.
            for (field, text) in at_pass {
                if before.get(&field) != Some(&text) {
                    drafts.entry(field).or_insert(text);
                }
            }
            for (event_scope, event) in batch {
                event_scope.run(|| give(app, ctx, p, &mut drafts, vec![event], &mut change_refused, &mut accepted));
            }
            // A text that went back in its field without a scope of its own takes this one.
            for field in drafts.keys() {
                draft_scopes.entry(*field).or_insert_with(|| scope.clone());
            }
        }
        draft_scopes.retain(|field, _| drafts.contains_key(field));
        with_host(app, |host, _| {
            if let Some(w) = host.get_mut_by_id::<PaletteWindow>(palette_id(id)) {
                // A refused text goes back in its field as typed, so the field does not show it as
                // given.
                w.pending.extend(accepted);
                w.pending.retain(|field, _| !drafts.contains_key(field));
                w.drafts = drafts;
                w.draft_scopes = draft_scopes;
            }
        });
    }
    // The events put in line above may change a field of any palette of their engine before the next
    // pass gives its text.
    let s = &app.session;
    let unsettled: Vec<u64> = shown.iter().map(|p| p.id).filter(|id| s.script_palette_unsettled(*id)).collect();
    if !unsettled.is_empty() {
        with_host(app, |host, _| {
            for id in unsettled {
                if let Some(w) = host.get_mut_by_id::<PaletteWindow>(palette_id(id)) {
                    w.unsettled = true;
                }
            }
        });
    }
}

/// Commits drafts in dialog order, each under its typing and committing scopes. Every draft is
/// validated before any is removed. A refused draft keeps the click or close out of line. → the
/// events with their scopes, and whether a text was refused.
fn drafted(
    app: &mut VectorcraftApp,
    p: &ScriptPalette,
    drafts: &mut BTreeMap<u64, String>,
    events: &mut Vec<UiEvent>,
    scope: &ScopeHandle,
    pass_scope: &ScopeHandle,
    draft_scopes: &BTreeMap<u64, ScopeHandle>,
) -> (Vec<(ScopeHandle, UiEvent)>, bool) {
    let w = &p.dialog;
    let mut refused = false;
    if let Some(e) = script_window::keep_refused(w, drafts, events) {
        app.status(e);
        refused = true;
    }
    let closing = |e: &UiEvent| matches!(e, UiEvent::Click(_) | UiEvent::Close);
    let mut changes = Vec::new();
    if events.iter().any(closing) {
        changes.extend(events.iter().filter(|e| !closing(e)).cloned());
        let existing = changes.len();
        // A draft that matches its field's text still goes in line while a run or a waiting event may
        // change the field first, so the click reads the draft.
        let unsettled = app.session.script_palette_unsettled(p.id);
        match script_window::commit_texts(w, drafts, &mut changes, unsettled) {
            Ok(()) => {
                drop(changes.drain(..existing));
            }
            Err(e) => {
                changes.clear();
                events.retain(|e| !closing(e));
                app.status(e);
                refused = true;
            }
        }
    }
    let mut closing_scope = scope.clone();
    let changes: Vec<_> = changes
        .into_iter()
        .map(|event| {
            let typed = match &event {
                UiEvent::Change(i, _) => w.nodes.get(*i).and_then(|n| draft_scopes.get(&n.id)),
                _ => None,
            };
            let narrowed = pass_scope.clone().run(|| typed.map_or_else(|| pass_scope.clone(), |t| t.clone().within_current()));
            closing_scope = narrowed.clone().run(|| closing_scope.clone().within_current());
            (narrowed, event)
        })
        .collect();
    events.sort_by_key(closing);
    let at = events.iter().position(closing).unwrap_or(events.len());
    let mut given: Vec<_> = events.drain(..at).map(|e| (scope.clone(), e)).collect();
    given.extend(changes);
    given.extend(events.drain(..).map(|e| (closing_scope.clone(), e)));
    (given, refused)
}

/// Puts the events the person gave the palette `p` in line, or shows why one was refused. A
/// refused text goes back in its field (`drafts`), and once a change is refused, the clicks and
/// closes after it are not given, so no handler runs without the change before it.
fn give(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    p: &ScriptPalette,
    drafts: &mut BTreeMap<u64, String>,
    events: Vec<UiEvent>,
    change_refused: &mut bool,
    accepted: &mut BTreeMap<u64, String>,
) {
    for e in events {
        if *change_refused && matches!(e, UiEvent::Click(_) | UiEvent::Close) {
            continue;
        }
        let change = match &e {
            UiEvent::Change(i, value) => Some((*i, if let UiValue::Text(t) = value { Some(t.clone()) } else { None })),
            _ => None,
        };
        match app.session.script_palette_event(p.id, e) {
            // The next frame starts its run.
            Ok(_) => {
                if let Some((i, Some(text))) = &change
                    && let Some(n) = p.dialog.nodes.get(*i)
                    && drafts.get(&n.id) == Some(text)
                {
                    drafts.remove(&n.id);
                }
                if let Some((i, Some(text))) = change
                    && let Some(n) = p.dialog.nodes.get(i)
                {
                    accepted.insert(n.id, text);
                }
                ctx.request_repaint();
            }
            Err(error) => {
                if let Some((i, text)) = change {
                    // A text typed after the refused one stays in the field.
                    if let Some((n, text)) = p.dialog.nodes.get(i).zip(text) {
                        drafts.entry(n.id).or_insert(text);
                    }
                    *change_refused = true;
                }
                app.status(error);
            }
        }
    }
}

/// Runs `f` on palette `id`'s dialog; `None` when it is not open.
#[cfg(test)]
pub(crate) fn with_palette<R>(app: &VectorcraftApp, id: u64, f: impl FnOnce(&mut PaletteWindow) -> R) -> Option<R> {
    with_host(app, |host, _| host.get_mut_by_id::<PaletteWindow>(palette_id(id)).map(f)).flatten()
}

/// Whether a waiting palette event's run can start now ([`vectorcraft_engine::Session::script_palette_can_start`]):
/// it also waits while the last run's print jobs wait to be approved or canceled, and after a start
/// that failed until the person's next input or a change of the edit state ([`clear_failed_start`]),
/// and asks for no frame meanwhile.
pub(crate) fn can_start(app: &VectorcraftApp) -> bool {
    app.ui.palette_start_failed.is_none_or(|at| at != edit_state(app))
        && app.session.script_palette_can_start()
        && !crate::script_runs::waiting_for_print(app)
}

/// What a failed start may depend on: the documents, whether each has changes, an open drag or
/// undo group, the active one, and the palette events in line.
fn edit_state(app: &VectorcraftApp) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    for d in app.session.documents() {
        (d.uid, d.is_dirty(), d.interaction.is_some(), d.undo_group.is_some()).hash(&mut h);
    }
    app.session.active().map(|d| d.uid).hash(&mut h);
    app.session.script_copy_first.hash(&mut h);
    app.session.prefs.recovery_off_for_complex.hash(&mut h);
    app.session.prefs.recovery_folder.hash(&mut h);
    app.session.script_palette_events_waiting().hash(&mut h);
    app.session.script_palette_last_ticket().hash(&mut h);
    h.finish()
}

/// Lets a waiting palette event whose start failed try again once the frame carries input, which
/// may have changed the edit that kept it from starting.
pub(crate) fn clear_failed_start(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.ui.palette_start_failed.is_some() && ctx.input(|i| !i.events.is_empty()) {
        app.ui.palette_start_failed = None;
    }
}

/// Starts the run of the oldest waiting palette event when no run is going. → whether one started.
/// A run that could not begin shows its own error: the last report is an earlier run's. The run
/// lists the printers it may print to ([`crate::print::script_printers`]), gets the workspaces it
/// may change ([`crate::workspaces::for_script`]) and reads the Swatches panel's selection, as
/// `script.run` does.
pub(crate) fn start_next(app: &mut VectorcraftApp) -> bool {
    if !can_start(app) {
        return false;
    }
    crate::panels::swatches::remember_selection(app);
    app.session.script_printers = crate::print::script_printers(app);
    app.session.script_workspaces = Some(crate::workspaces::for_script(&app.ui));
    let started = app.session.script_palette_start();
    app.session.script_printers = None;
    app.session.script_workspaces = None;
    match started {
        None => false,
        Some(Ok(_)) => true,
        Some(Err(e)) => {
            app.ui.palette_start_failed = Some(edit_state(app));
            app.status(e.to_string());
            false
        }
    }
}
