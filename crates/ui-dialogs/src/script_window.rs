//! A dialog a script builds with ScriptUI's `new Window("dialog")` and shows with `show()`
//! (kind `scriptWindow`). It draws the controls the running script's dialog holds, at the places
//! the engine laid them out, and gives the script each click and change.
//!
//! Its fields are `title` and, for `ui.dialog.set` and `ui.dialog.confirm`, `event` (`click`,
//! `change` or `close`), `control` (a control's index in the dialog's list of elements, or its
//! name or text) and `value` (an edit field's text, a slider's number, or a list's item index or
//! null). `ui.dialog.confirm` gives the script that event and leaves the dialog open, giving the
//! text still typed in its fields first when the event is a click or a close; an event the dialog
//! cannot take is an error. An edit field gives its text when it loses the keyboard focus, when
//! Enter is pressed in a one-line field, or before a click on another control or a close. Events
//! given in one frame reach the script one at a time, in order. Enter outside a field clicks the
//! default button, and Escape or `ui.dialog.cancel` clicks the cancel button, or closes the dialog
//! when it has none. Stop ends the run and puts back everything it did.
//!
//! The dialog lives on the window's dialog host. Its body has no app, so it keeps what the person
//! did and [`pump`] gives it to the run, and [`sync`] pushes the dialog the run waits at into it.

use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};

use craft::automation::protocol::Params;
use craft::behavior::{Selection, SelectionChange, keyed};
use craft::theme::{Rgba, Variant};
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{Bind, CollectionEvent, Entry, Props as _, RowHeight, Scroll, Show as _, ShowCollection as _, ShowContainer as _, clicked};
use craft::ui::dialog::{Dialog, DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id, whole_number};
use craft::ui::display::{Picture, PictureSize, Progress, Text};
use craft::ui::fonts::FontRef;
use craft::ui::layout_components::Stack;
use craft::ui::list::ThumbAspect;
use craft::ui::list::{List, ListRow};
use craft::ui::pickers::Select;
use craft::ui::primitives::{DataWidth, DocRun, DocText, PaintShape};
use craft::ui::runtime::env::Env;
use craft::ui::runtime::focus::Initial;
use craft::ui::runtime::keys::take_submit;
use craft::ui::runtime::overlay;
use craft::ui::sections::{DialogRole, FooterButton, GroupBox};
use craft::ui::style::DataColor;
use craft::ui::style::StyleCx;
use craft::ui::text::TextField;
use craft::ui::value_drag::Slider;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_engine::script::dialogs::{cut_to, shown_text};
use vectorcraft_engine::script::scriptui::{MAX_TEXT_BYTES, UiFont, UiGraphics, UiNode, UiPaint, UiShape, check_event, list_index};
use vectorcraft_engine::script::{ScriptUiDialog, UiEvent, UiKind, UiValue};

use super::script_run::with_host;
use crate::VectorcraftApp;

/// The dialog kind of a script's ScriptUI dialog.
pub const KIND: &str = "scriptWindow";

/// The error for a `control` that can't name a control.
const NO_CONTROL: &str = "`control` must be a control's index, name or text";

/// The most of the dialog's content shown at once; a larger dialog scrolls.
pub(crate) const MAX_SHOWN: egui::Vec2 = egui::vec2(960.0, 640.0);

/// The room the engine's layout adds around a list box's rows.
const LIST_PAD: f32 = 6.0;

/// How many rows `row` tall a list box `height` tall shows; it scrolls the rest, inside the
/// dialog's own scroll.
fn list_rows(height: f32, row: f32) -> u16 {
    let rows = ((height - LIST_PAD) / row).floor();
    if rows.is_finite() { rows.clamp(1.0, f32::from(u16::MAX)) as u16 } else { 1 }
}

/// An event the script has not had yet, with its control by its id ([`UiNode::id`]), which stays
/// with the control while a handler adds or removes controls before it.
#[derive(Clone, Debug, PartialEq)]
pub enum Queued {
    /// A click on the control with that id.
    Click(u64),
    /// A change, and for a list's, the list's items as the person saw them and how many times the
    /// script had replaced them.
    Change(u64, UiValue, Option<(Vec<String>, u64)>),
    /// The window was closed.
    Close,
    /// Escape or `ui.dialog.cancel` after other events or while a handler ran: the click on the
    /// cancel button of the dialog the run waits at when its turn comes, or its close box.
    Cancel,
}

impl Queued {
    /// The id of the control a change changes.
    fn changes(&self) -> Option<u64> {
        if let Queued::Change(id, ..) = self { Some(*id) } else { None }
    }
}

/// The ScriptUI dialog on the window's dialog host; at most one is open.
pub struct ScriptWindow {
    /// The dialog the run waits at, or while one of its handlers runs, the one it last waited at,
    /// with the values of the events given since and of those in `queue` in its controls. The
    /// controls take input meanwhile, which waits in `queue`, so a field keeps the keyboard focus
    /// while a handler pauses the run.
    window: ScriptUiDialog,
    /// The text typed in each edit field that the script has not had yet, by the field's id.
    drafts: BTreeMap<u64, String>,
    /// The queued texts the script refused, by their field's id, while later events still wait: the
    /// next click or close that finds the field taking its text again gives it first.
    refused: BTreeMap<u64, String>,
    /// The events the person gave that the script has not had yet; the script takes one each time
    /// it waits.
    queue: VecDeque<Queued>,
    /// The run took an event and has not waited at the dialog again yet.
    handling: bool,
    /// The event `ui.dialog.set` set: `event`, `control` and `value`.
    event: Option<String>,
    control: Option<Value>,
    value: Option<Value>,
    open: bool,
    /// Stop was clicked.
    stop: bool,
    /// Escape or the close box asked for the dialog's cancel.
    cancel: bool,
    /// An error for the status bar.
    status: Option<String>,
    /// The overlay layer the dialog's body was last drawn in.
    layer: Option<egui::Id>,
}

impl ScriptWindow {
    fn new(window: ScriptUiDialog) -> Self {
        ScriptWindow {
            window,
            drafts: BTreeMap::new(),
            refused: BTreeMap::new(),
            queue: VecDeque::new(),
            handling: false,
            event: None,
            control: None,
            value: None,
            open: true,
            stop: false,
            cancel: false,
            status: None,
            layer: None,
        }
    }

    /// Which `show()` of the run the dialog is for.
    pub(crate) fn shown(&self) -> u64 {
        self.window.shown
    }

    /// The text typed in edit field `i` that the script has not had yet.
    #[cfg(any(test, feature = "testing"))]
    pub fn typed(&self, i: usize) -> Option<&str> {
        self.window.nodes.get(i).and_then(|n| self.drafts.get(&n.id)).map(String::as_str)
    }

    /// The text edit field `i` shows.
    #[cfg(any(test, feature = "testing"))]
    pub fn shown_text(&self, i: usize) -> Option<String> {
        self.window.nodes.get(i).map(|n| self.drafts.get(&n.id).unwrap_or(&n.text).clone())
    }

    /// Types `text` in edit field `i`, as the person does before the field loses the focus.
    #[cfg(any(test, feature = "testing"))]
    pub fn type_text(&mut self, i: usize, text: &str) {
        if let Some(n) = self.window.nodes.get(i) {
            self.drafts.insert(n.id, text.to_string());
        }
    }

    /// The events the script has not had yet.
    #[cfg(any(test, feature = "testing"))]
    pub fn queued(&self) -> &VecDeque<Queued> {
        &self.queue
    }

    /// Adds `event` after the events the script has not had yet. A button's click right after a
    /// click on it that still waits is dropped, so pressing a button again while a handler runs
    /// does not repeat its own handler once per press, and a change right after a waiting change of
    /// the same control takes its place.
    pub fn queue(&mut self, event: &UiEvent) {
        let Some(q) = queued(&self.window, event) else { return };
        let button = |i: &usize| self.window.nodes.get(*i).is_some_and(|n| n.kind == UiKind::Button);
        match (event, self.queue.back_mut()) {
            (UiEvent::Click(i), Some(last)) if *last == q && button(i) => {}
            (UiEvent::Change(..), Some(last)) if last.changes().is_some() && last.changes() == q.changes() => *last = q,
            _ => self.queue.push_back(q),
        }
        self.window.show_event(event);
    }

    /// The dialog the run waits at now (`None` while one of its handlers runs). A typed text whose
    /// field the dialog no longer has is dropped.
    fn sync(&mut self, waiting: Option<ScriptUiDialog>) {
        if let Some(w) = waiting {
            self.window = w;
            self.handling = false;
            keep_fields(&self.window, &mut self.drafts);
            self.show_queued();
        }
    }

    /// The run took `event` in the dialog `w` it waited at: the control shows the event's value
    /// while its handler runs.
    fn given(&mut self, w: &ScriptUiDialog, event: &UiEvent) {
        self.window = w.clone();
        self.window.show_event(event);
        self.handling = true;
        self.show_queued();
    }

    /// Whether a handler may still change a field before the script takes the text typed in it now:
    /// one runs, or an event waits. The text a field shows may then not be the one the script has.
    fn unsettled(&self) -> bool {
        self.handling || !self.queue.is_empty()
    }

    /// Shows the values of the queued events in their controls.
    fn show_queued(&mut self) {
        for q in self.queue.iter().filter(|q| !matches!(q, Queued::Cancel)) {
            if let Some(event) = resolved(&self.window, q.clone()) {
                self.window.show_event(&event);
            }
        }
    }

    /// Before a click or a close, gives the script the text typed in each edit field that has not
    /// left the field yet ([`commit_texts`]).
    pub fn commit_drafts(&mut self, w: &ScriptUiDialog, events: &mut Vec<UiEvent>) -> Result<(), String> {
        let unsettled = self.unsettled();
        commit_texts(w, &mut self.drafts, events, unsettled)
    }

    /// Takes out of `events` each text an edit field gave as it lost the focus that the script
    /// would refuse ([`keep_refused`]). → the error of the last one.
    pub fn keep_refused_texts(&mut self, events: &mut Vec<UiEvent>) -> Option<String> {
        keep_refused(&self.window, &mut self.drafts, events)
    }

    /// The next queued event the dialog `w` can still take, with its control's index in `w` now, and
    /// whether it is the dialog's cancel ([`Queued::Cancel`]). An event whose control or list items
    /// a handler removed since it was given is dropped.
    fn next_event(&mut self, w: &ScriptUiDialog) -> Option<(UiEvent, bool)> {
        while let Some(next) = self.queue.pop_front() {
            let cancel = next == Queued::Cancel;
            if let Some(event) = resolved(w, next) {
                return Some((event, cancel));
            }
        }
        None
    }

    /// The queued event `event`, after the texts typed before it that the script refused and whose
    /// fields the dialog `w` takes them in now. A text typed in such a field since stays there.
    fn with_refused(&mut self, w: &ScriptUiDialog, event: UiEvent) -> Vec<UiEvent> {
        if let UiEvent::Change(i, _) = &event
            && let Some(n) = w.nodes.get(*i)
        {
            // A later text of the field takes the refused one's place.
            self.refused.remove(&n.id);
        }
        let mut events = vec![event];
        if matches!(events[0], UiEvent::Click(_) | UiEvent::Close) {
            let before = self.refused.clone();
            // A text that is still refused stays in its field, and the event goes on without it.
            // The run waits at `w`, so a text its field has already is left out unless another
            // text goes before it.
            let _ = commit_texts(w, &mut self.refused, &mut events, false);
            self.drafts.retain(|id, text| self.refused.contains_key(id) || before.get(id) != Some(text));
        }
        events
    }

    /// The events the person gave in this pass, after the ones before them: the typed texts the
    /// script would refuse go back in their fields, and a click gives the typed texts first, or
    /// waits while one of them is refused.
    pub fn take_events(&mut self, mut events: Vec<UiEvent>) {
        if let Some(e) = self.keep_refused_texts(&mut events) {
            self.status = Some(e);
        }
        if events.iter().any(|e| matches!(e, UiEvent::Click(_))) {
            let w = self.window.clone();
            if let Err(e) = self.commit_drafts(&w, &mut events) {
                // A refused text stays in its field, and the click waits for the person to fix it.
                events.retain(|e| !matches!(e, UiEvent::Click(_)));
                self.status = Some(e);
            }
        }
        for e in &events {
            self.queue(e);
        }
    }

    /// Escape or the close box while other events wait or a handler runs: the cancel goes last,
    /// after the texts typed in the fields so far. One right after a cancel that still waits is
    /// dropped. A typed text the script would refuse is an error, and nothing is queued.
    fn queue_cancel(&mut self) -> Result<(), String> {
        let mut events = vec![UiEvent::Close];
        let w = self.window.clone();
        self.commit_drafts(&w, &mut events)?;
        for e in events.iter().filter(|e| matches!(e, UiEvent::Change(..))) {
            self.queue(e);
        }
        if self.queue.back() != Some(&Queued::Cancel) {
            self.queue.push_back(Queued::Cancel);
        }
        Ok(())
    }
}

/// Drops each typed text in `drafts` whose edit field the dialog `w` no longer has.
pub fn keep_fields(w: &ScriptUiDialog, drafts: &mut BTreeMap<u64, String>) {
    let fields: Vec<u64> = w.nodes.iter().skip(1).filter(|n| n.kind == UiKind::EditText).map(|n| n.id).collect();
    drafts.retain(|id, _| fields.contains(id));
}

/// Before a click or a close, gives the script the text typed in each edit field of `w` that has
/// not left the field yet (`drafts`), so the handler of a button that closes the dialog, or
/// `onClose`, reads it. A disabled or hidden field keeps its text for later. Each text is checked
/// as the script in `w` would check it first; when one is refused, every field keeps its text,
/// `events` stays as it was and the error is returned. While a handler may still change a field
/// before the script takes its text (`unsettled`, or another change goes before it), a text is given
/// even when it matches the field's.
pub fn commit_texts(w: &ScriptUiDialog, drafts: &mut BTreeMap<u64, String>, events: &mut Vec<UiEvent>, unsettled: bool) -> Result<(), String> {
    let unsettled = unsettled || events.iter().any(|e| matches!(e, UiEvent::Change(..)));
    let mut given = Vec::new();
    let mut changes = Vec::new();
    for (i, n) in w.nodes.iter().enumerate() {
        if n.kind != UiKind::EditText
            || n.readonly
            || !n.enabled
            || !n.visible
            || events.iter().any(|e| matches!(e, UiEvent::Change(c, _) if *c == i))
        {
            continue;
        }
        if let Some(text) = drafts.get(&n.id) {
            if *text != n.text || unsettled || !changes.is_empty() {
                changes.push(check_event(w, UiEvent::Change(i, UiValue::Text(text.clone())))?);
            }
            given.push(n.id);
        }
    }
    for id in given {
        drafts.remove(&id);
    }
    // The events of one pass are listed in the order of the controls, not the order the person
    // gave them, so each change goes before the clicks and the close, and a handler that closes
    // the dialog reads it.
    let closing = |e: &UiEvent| matches!(e, UiEvent::Click(_) | UiEvent::Close);
    events.sort_by_key(closing);
    let at = events.iter().position(closing).unwrap_or(events.len());
    events.splice(at..at, changes);
    Ok(())
}

/// Takes out of `events` each text an edit field of `w` gave as it lost the focus that the script
/// would refuse, and puts it back in its field (`drafts`), so the person can fix it. → the error of
/// the last one.
pub fn keep_refused(w: &ScriptUiDialog, drafts: &mut BTreeMap<u64, String>, events: &mut Vec<UiEvent>) -> Option<String> {
    let mut refused = None;
    events.retain(|e| {
        let UiEvent::Change(i, UiValue::Text(text)) = e else { return true };
        match check_event(w, e.clone()) {
            Ok(_) => true,
            Err(error) => {
                if let Some(n) = w.nodes.get(*i) {
                    drafts.insert(n.id, text.clone());
                }
                refused = Some(error);
                false
            }
        }
    });
    refused
}

/// `event` in the dialog `w`, with its control by its id.
pub fn queued(w: &ScriptUiDialog, event: &UiEvent) -> Option<Queued> {
    let id = |i: usize| w.nodes.get(i).map(|n| n.id);
    Some(match event {
        UiEvent::Click(i) => Queued::Click(id(*i)?),
        UiEvent::Change(i, v) => {
            let items = matches!(v, UiValue::Index(_)).then(|| w.nodes.get(*i).map(|n| (n.items.clone(), n.items_revision))).flatten();
            Queued::Change(id(*i)?, v.clone(), items)
        }
        UiEvent::Close => Queued::Close,
    })
}

/// The queued event `q` in the dialog `w`, with `control` the index its control has in `w` now.
/// `None` when `w` no longer has the control, or for a list's change, when the list's items are no
/// longer those the person chose from: other texts, or the same texts added again.
pub fn resolved(w: &ScriptUiDialog, q: Queued) -> Option<UiEvent> {
    match q {
        Queued::Click(id) => Some(UiEvent::Click(index_of(w, id)?)),
        Queued::Change(id, v, items) => {
            let i = index_of(w, id)?;
            if items.is_some_and(|(items, revision)| items != w.nodes[i].items || revision != w.nodes[i].items_revision) {
                return None;
            }
            Some(UiEvent::Change(i, v))
        }
        Queued::Close => Some(UiEvent::Close),
        Queued::Cancel => Some(cancel_event(w)),
    }
}

/// The dialog `w`'s cancel: a click on its cancel button, or its close box when it has none or the
/// button cannot be clicked.
fn cancel_event(w: &ScriptUiDialog) -> UiEvent {
    w.cancel_element.map(UiEvent::Click).filter(|e| check_event(w, e.clone()).is_ok()).unwrap_or(UiEvent::Close)
}

/// The index of the control whose id ([`UiNode::id`]) is `id` in the dialog `w`, if it has one.
fn index_of(w: &ScriptUiDialog, id: u64) -> Option<usize> {
    w.nodes.iter().position(|n| n.id == id).filter(|i| *i > 0)
}

impl StackDialog for ScriptWindow {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id(KIND)
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut Ui, stack: &DialogStack) -> Option<DialogResult<()>> {
        let top = stack.is_top(self.id());
        let heading = heading(&self.window);
        let buttons = [FooterButton::new(tl!("Stop"), DialogRole::Other).stays_open(true)];
        let unsettled = self.unsettled();
        let ScriptWindow { window, drafts, open, .. } = self;
        let (window, drafts) = (&*window, &*drafts);
        // The dialog opens with the focus on its default button, so Enter clicks it until the
        // person moves the focus into a field; without one that can be clicked, on its first control.
        let focus_default = window.default_element.and_then(|i| window.nodes.get(i)).is_some_and(|n| n.visible && n.enabled);
        let initial = if focus_default { Initial::Default } else { Initial::First };
        let dialog = Dialog::new(heading).buttons(buttons).initial_focus(initial).opened(Bind::bound(open));
        // The body can run twice in a pass (measure, then paint), so it only reports what the
        // person did; the dialog applies the last run's report after the container.
        let shown = dialog.show(ui, |ui, _| controls(ui, window, drafts, unsettled, true));
        let pass = shown.inner.unwrap_or_default();
        if pass.layer.is_some() {
            self.layer = pass.layer;
        }
        for (id, draft) in pass.drafts {
            match draft {
                Some(text) => self.drafts.insert(id, text),
                None => self.drafts.remove(&id),
            };
        }
        let (mut events, typing) = (pass.events, pass.typing);
        // An Enter the focused control left untaken (a slider, a check box, a button) is the
        // dialog's, unless a question is open over it or a field has the focus.
        let submit = top && !typing && take_submit(ui.ctx());
        if shown.output.picked == Some(0) {
            self.stop = true;
            return None;
        }
        // Escape and the close box click the cancel button: the dialog stays open until the script
        // closes it.
        if shown.output.closed.is_some() {
            self.open = true;
            self.cancel = true;
            return None;
        }
        // Enter in a field belongs to the field; with the focus on any other control, it clicks the
        // default button.
        if events.is_empty() && submit {
            events.extend(self.window.default_element.map(UiEvent::Click));
        }
        if !events.is_empty() {
            self.take_events(events);
        }
        None
    }

    fn json_fields(&self) -> Option<Value> {
        Some(json!({
            "title": self.window.title(),
            "event": self.event,
            "control": self.control,
            "value": self.value,
        }))
    }

    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        match field {
            "event" => {
                let event = match &value {
                    Value::Null => None,
                    Value::String(e) if matches!(e.as_str(), "click" | "change" | "close") => Some(e.clone()),
                    _ => return Err("`event` must be click, change or close".into()),
                };
                self.event = event;
            }
            "control" => {
                self.control = match value {
                    Value::Null => None,
                    Value::String(_) => Some(value),
                    _ => Some(json!(whole_number::<usize>(&value).ok_or(NO_CONTROL)?)),
                };
            }
            "value" => self.value = Some(value),
            "title" => return Err(FieldRefusal::ReadOnly.message(field)),
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        Ok(())
    }
}

/// The heading of the ScriptUI window `w`: its title, or "Script Alert" without one.
pub fn heading(w: &ScriptUiDialog) -> String {
    match w.title() {
        "" => tl!("Script Alert").to_string(),
        title => shown_text(title, false),
    }
}

/// Draws the visible controls of the ScriptUI window `w` at the places the engine laid them out,
/// with the text typed in its edit fields (`drafts`). `unsettled` is [`commit_texts`]'s, and
/// `escape_cancels` is whether Escape cancels the window, as it does a dialog but not a palette.
pub fn controls(ui: &mut Ui, w: &ScriptUiDialog, drafts: &BTreeMap<u64, String>, unsettled: bool, escape_cancels: bool) -> Pass {
    let (width, height) = w.size();
    let size = egui::vec2(width.max(1.0), height.max(1.0));
    let mut pass = Pass { layer: overlay::drawing_parent(ui.ctx()), ..Pass::default() };
    ui.scope(|ui| {
        ui.set_max_size(MAX_SHOWN);
        Stack::new().scroll(Scroll::both()).show(ui, |ui, _| {
            let origin = ui.cursor().min;
            ui.set_min_size(size);
            let area = egui::Rect::from_min_size(origin, size);
            let graphics = w.nodes.first().and_then(|n| n.graphics.as_deref());
            let drawing = graphics.and_then(|g| g.drawing.as_ref()).filter(|d| d.error.is_none());
            let shapes = drawing.map_or(&[][..], |d| d.shapes.as_slice());
            let (below, above) = shapes.split_at(drawing.and_then(|d| d.control_at).unwrap_or(shapes.len()).min(shapes.len()));
            let fill = theme_fill(ui);
            paint_drawing(ui, area, graphics.and_then(|g| g.background(true)), below, fill);
            // Each container comes before the controls it holds.
            let mut containers: Vec<Option<egui::Id>> = vec![None; w.nodes.len()];
            for (i, n) in w.nodes.iter().enumerate().skip(1) {
                if !n.visible {
                    continue;
                }
                let parent = containers.get(n.parent).copied().flatten();
                let place = Place { origin, enabled: n.enabled, default: w.default_element == Some(i), parent, unsettled, escape_cancels };
                let shown = control(ui, drafts, &place, (i, n, &prompt_of(w, i)));
                if let Some(slot) = containers.get_mut(i) {
                    *slot = shown.container;
                }
                pass.typing |= shown.typing;
                pass.events.extend(shown.event);
                pass.drafts.extend(shown.draft.map(|d| (n.id, d)));
            }
            paint_drawing(ui, area, None, above, fill);
        });
    });
    pass
}

/// Where a control is drawn: from `origin`, enabled or not, whether it is the default button, the
/// accessibility node of the group or panel that holds it, whether a handler may still change an
/// edit field before the script takes its text, and whether Escape cancels the window.
struct Place {
    origin: egui::Pos2,
    enabled: bool,
    default: bool,
    parent: Option<egui::Id>,
    unsettled: bool,
    escape_cancels: bool,
}

/// What drawing a control gave: the event it gives, whether an edit field has the keyboard focus,
/// a group's or a panel's accessibility node, and an edit field's typed text to keep (`Some`) or
/// forget (`None`).
#[derive(Default)]
struct Shown {
    event: Option<UiEvent>,
    typing: bool,
    container: Option<egui::Id>,
    draft: Option<Option<String>>,
}

/// What one run of the dialog's body gave: the events, whether an edit field has the keyboard
/// focus, the typed texts to keep or forget, by field id, and the overlay layer it was drawn in.
#[derive(Default)]
pub struct Pass {
    /// What the person did.
    pub events: Vec<UiEvent>,
    typing: bool,
    /// The typed texts to keep (`Some`) or forget, by field id.
    pub drafts: Vec<(u64, Option<String>)>,
    layer: Option<egui::Id>,
}

/// The text of the visible static text just before control `i` in its container: the visible
/// prompt of an edit field, a list box or a drop-down list, which screen readers call one without a
/// name by. A static text whose `onDraw` drew in place of its own look gives the strings it drew,
/// if any. Empty when there is none.
pub fn prompt_of(w: &ScriptUiDialog, i: usize) -> Cow<'_, str> {
    let Some(parent) = w.nodes.get(i).map(|n| n.parent) else { return Cow::Borrowed("") };
    match w.nodes[..i].iter().skip(1).rev().find(|n| n.parent == parent && n.visible) {
        Some(n) if n.kind == UiKind::StaticText => match n.graphics.as_deref().filter(|g| !g.shows_control()) {
            Some(g) => drawn_strings(g.drawing.as_ref().map_or(&[][..], |d| d.shapes.as_slice())).map_or(Cow::Borrowed(""), Cow::Owned),
            None => Cow::Borrowed(n.text.as_str()),
        },
        _ => Cow::Borrowed(""),
    }
}

/// The strings `shapes` draw, joined with spaces; `None` when they draw none.
fn drawn_strings(shapes: &[UiShape]) -> Option<String> {
    let drawn: Vec<&str> = shapes
        .iter()
        .filter_map(|s| match s {
            UiShape::Text { text, .. } => Some(text.trim()),
            _ => None,
        })
        .filter(|t| !t.is_empty())
        .collect();
    (!drawn.is_empty()).then(|| drawn.join(" "))
}

/// The color `paint` paints with; a theme color paints with `theme`.
fn color_of(paint: &UiPaint, theme: egui::Color32) -> egui::Color32 {
    match paint {
        UiPaint::Solid(rgba) => {
            let [r, g, b, a] = rgba.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
            egui::Color32::from_rgba_unmultiplied(r, g, b, a)
        }
        UiPaint::Theme(_) => theme,
    }
}

/// What a theme brush paints with: the panel color of the interface theme.
fn theme_fill(ui: &Ui) -> egui::Color32 {
    let env = Env::of(ui);
    StyleCx::of_env(ui.ctx(), &env).color(env.tokens.color.surface.panel).egui()
}

/// Paints `background` over `rect` and then `shapes`, whose places are from `rect`'s top left
/// corner. A theme brush paints with `fill` and a theme pen with the text color.
fn paint_drawing(ui: &mut Ui, rect: egui::Rect, background: Option<&UiPaint>, shapes: &[UiShape], fill: egui::Color32) {
    if rect.width() < 1.0 || rect.height() < 1.0 || (background.is_none() && shapes.is_empty()) {
        return;
    }
    let aspect = ThumbAspect::new(rect.width().round().min(f32::from(u16::MAX)) as u16, rect.height().round().min(f32::from(u16::MAX)) as u16);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        // Decorative: screen readers read the control the drawing belongs to.
        Picture::painter("", aspect, move |cx, area| {
            let at = |p: &[f32; 2]| area.min + egui::vec2(p[0], p[1]);
            let ink = cx.ink();
            cx.with_draw(|draw| {
                if let Some(b) = background {
                    draw.data_fill(&PaintShape::Rect(area, egui::CornerRadius::ZERO), DataColor::new(color_of(b, fill)));
                }
                for shape in shapes {
                    match shape {
                        UiShape::Fill { paint, pieces } => {
                            let pieces: Vec<Vec<egui::Pos2>> = pieces.iter().map(|p| p.iter().map(at).collect()).collect();
                            draw.data_fill_tiled(&pieces, DataColor::new(color_of(paint, fill)));
                        }
                        UiShape::Stroke { paint, width, figures } => {
                            let color = DataColor::new(color_of(paint, ink));
                            for (points, closed) in figures {
                                let points: Vec<egui::Pos2> = points.iter().map(at).collect();
                                let shape = if *closed && points.len() > 2 { PaintShape::Polygon(points) } else { PaintShape::Path(points) };
                                draw.stroke(&shape, DataWidth::points(*width), color);
                            }
                        }
                        UiShape::Text { paint, text, at: place, font } => {
                            let mut run = DocRun::new(text.as_str(), FontRef::proportional(), font.size, DataColor::new(color_of(paint, ink)));
                            if font.bold {
                                run = run.bold();
                            }
                            if font.italic {
                                run = run.italic();
                            }
                            let runs = [run];
                            let place = at(place);
                            draw.doc(egui::Rect::from_min_max(place, area.max.max(place)), &DocText::new(&runs));
                        }
                    }
                }
            });
        })
        .extent(PictureSize::Fill)
        .show(ui);
    });
}

/// Draws control `i` (`n`, with the prompt [`prompt_of`] gives) at its place, with the background
/// and drawing of its `graphics` object: what its `onDraw` drew before `drawOSControl()` goes
/// under the control's own look and the rest over it. A button, check box, radio button, static
/// text or panel whose `onDraw` did not draw its own look shows only the drawing; screen readers
/// still read it, and a button, check box or radio button still takes clicks and the keyboard
/// focus. The other controls always show their own look.
fn control(ui: &mut Ui, drafts: &BTreeMap<u64, String>, place: &Place, (i, n, prompt): (usize, &UiNode, &str)) -> Shown {
    let rect = egui::Rect::from_min_size(place.origin + egui::vec2(n.rect.x, n.rect.y), egui::vec2(n.rect.w, n.rect.h));
    let mut shown = Shown::default();
    let enabled = place.enabled;
    let salt = (KIND, n.id);
    let graphics = n.graphics.as_deref();
    let drawing = graphics.and_then(|g| g.drawing.as_ref()).filter(|d| d.error.is_none());
    let shapes = drawing.map_or(&[][..], |d| d.shapes.as_slice());
    let (below, above) = shapes.split_at(drawing.and_then(|d| d.control_at).unwrap_or(shapes.len()).min(shapes.len()));
    let replaceable = matches!(n.kind, UiKind::Button | UiKind::CheckBox | UiKind::RadioButton | UiKind::StaticText | UiKind::Panel);
    let own_look = graphics.is_none_or(UiGraphics::shows_control) || !replaceable;
    let fill = theme_fill(ui);
    let background = graphics.and_then(|g| g.background(enabled));
    let face = background.filter(|b| own_look && n.kind == UiKind::Button && matches!(b, UiPaint::Solid(_)));
    paint_drawing(ui, rect, background.filter(|_| face.is_none()), below, fill);
    // A control in a group or a panel is that container's child in the accessibility tree.
    let builder = egui::UiBuilder::new().id_salt(n.id).max_rect(rect);
    let builder = match place.parent {
        Some(parent) => builder.accessibility_parent(parent),
        None => builder,
    };
    ui.scope_builder(builder, |ui| match n.kind {
        _ if !own_look => {
            let response = drawn_control(ui, rect, (n, prompt), shapes, enabled);
            if n.kind == UiKind::Panel {
                shown.container = Some(response.id);
            } else if enabled && response.clicked() {
                shown.event = Some(UiEvent::Click(i));
            }
        }
        UiKind::Dialog => {}
        UiKind::Group => shown.container = Some(group(ui, rect, n, enabled)),
        UiKind::Panel => shown.container = Some(panel(ui, rect, n, enabled)),
        UiKind::StaticText => {
            if let Some(g) = graphics.filter(|g| g.foreground(enabled).is_some() || g.font != UiFont::default()) {
                let env = Env::of(ui);
                let theme = StyleCx::of_env(ui.ctx(), &env).color(env.tokens.color.text.normal).egui();
                let ink = g.foreground(enabled).map_or(theme, |p| color_of(p, theme));
                let mut run = DocRun::new(n.text.as_str(), FontRef::proportional(), g.font.size, DataColor::new(ink));
                if g.font.bold {
                    run = run.bold();
                }
                if g.font.italic {
                    run = run.italic();
                }
                Text::spans(&[run]).show_at(ui, rect);
            } else {
                Text::new(n.text.clone()).show_at(ui, rect);
            }
        }
        UiKind::Button => {
            let mut button = Button::new(n.text.clone()).id_salt(salt).enabled(enabled);
            if place.default {
                button = button.variant(Variant::PRIMARY).default_stop();
            }
            if let Some(UiPaint::Solid(rgba)) = face {
                button = button.tint(Rgba(rgba.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)));
            }
            if clicked(&button.show_at(ui, rect)) {
                shown.event = Some(UiEvent::Click(i));
            }
        }
        UiKind::CheckBox => {
            // A check box is shown in the flow of its place, which draws its text after the box.
            let out = Checkbox::new(Bind::given(n.checked)).label(n.text.clone()).id_salt(salt).enabled(enabled).show(ui);
            if out.events.committed().is_some() {
                shown.event = Some(UiEvent::Click(i));
            }
        }
        UiKind::RadioButton => {
            let mut picked = false;
            let out = RadioGroup::new(n.text.clone(), Bind::given(n.checked)).id_salt(salt).enabled(enabled).show_at(ui, rect, |ui, _| {
                picked = clicked(&Radio::new(true).label(n.text.clone()).enabled(enabled).show(ui));
            });
            if picked || out.events.committed().is_some() {
                shown.event = Some(UiEvent::Click(i));
            }
        }
        UiKind::EditText => shown = edit(ui, rect, drafts, place, (i, n, prompt)),
        UiKind::DropDownList => {
            let entries: Vec<Entry<Option<usize>>> = n.items.iter().enumerate().map(|(k, item)| Entry::new(Some(k), item.clone())).collect();
            let out = Select::new(list_name(n, prompt), Bind::given(n.selection), &entries).id_salt(salt).enabled(enabled).show_at(ui, rect);
            if let Some(k) = out.events.committed().copied().filter(|k| *k != n.selection) {
                shown.event = Some(UiEvent::Change(i, UiValue::Index(k)));
            }
        }
        UiKind::ListBox => {
            let keys: Vec<usize> = (0..n.items.len()).collect();
            let source = keyed(&keys, |k: &usize| *k);
            let selection = n.selection.map(Selection::single).unwrap_or_default();
            // Screen readers read the box as a list box, by its name or the static text before
            // it, with the selected item as its value. The box has no opener to keep the keyboard
            // focus, so a press on a row gives it the focus and the arrow keys go on from that row.
            // The rows it shows are as many as fit in its height at the height the list draws them.
            let row = RowHeight::Control.of(&StyleCx::of_env(ui.ctx(), &Env::of(ui)));
            let out = List::<usize>::options(list_name(n, prompt))
                .focus_on_press(true)
                .id_salt(salt)
                .enabled(enabled)
                .max_rows(list_rows(n.rect.h, row))
                .selection(Bind::given(selection))
                .show_items(ui, &source, &mut |k, _| ListRow::new(n.items.get(*k).cloned().unwrap_or_default()));
            // A click activates a row; the arrow keys and typed letters select one.
            for event in out.events {
                let picked = match event {
                    CollectionEvent::Activate(k) => Some(k),
                    CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } => keys.last().copied(),
                    _ => None,
                };
                if let Some(k) = picked.filter(|k| n.selection != Some(*k)) {
                    shown.event = Some(UiEvent::Change(i, UiValue::Index(Some(k))));
                }
            }
        }
        UiKind::Slider => {
            let out = Slider::new(Bind::given(n.value), n.min..=n.max)
                .label(screen_reader_name(n, prompt))
                .id_salt(salt)
                .enabled(enabled)
                .show_at(ui, rect);
            if let Some(v) = out.events.committed().copied().filter(|v| *v != n.value) {
                shown.event = Some(UiEvent::Change(i, UiValue::Number(v)));
            }
        }
        UiKind::ProgressBar => {
            Progress::new(n.fraction()).label(screen_reader_name(n, prompt)).id_salt(salt).show_at(ui, rect);
        }
    });
    paint_drawing(ui, rect, None, above, fill);
    shown
}

/// The place of a control `n` that its `onDraw` draws in its own look, with the `shapes` it drew.
/// Screen readers read it as the control it is, by the strings the drawing shows, or else by its
/// text, or else, for a button, check box or radio button, by [`screen_reader_name`]. A button,
/// check box or radio button also takes clicks and the keyboard focus.
fn drawn_control(ui: &mut Ui, rect: egui::Rect, (n, prompt): (&UiNode, &str), shapes: &[UiShape], enabled: bool) -> egui::Response {
    let clickable = matches!(n.kind, UiKind::Button | UiKind::CheckBox | UiKind::RadioButton);
    let sense = if enabled && clickable { egui::Sense::click() } else { egui::Sense::hover() };
    let r = ui.interact(rect, ui.scope_id().with("drawn"), sense);
    let name = if let Some(drawn) = drawn_strings(shapes) {
        drawn
    } else if n.text.is_empty() && clickable {
        screen_reader_name(n, prompt)
    } else {
        n.text.clone()
    };
    r.widget_info(|| match n.kind {
        UiKind::CheckBox => egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, n.checked, &name),
        UiKind::RadioButton => egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, n.checked, &name),
        UiKind::StaticText => egui::WidgetInfo::labeled(egui::Role::Label, enabled, &name),
        UiKind::Panel => egui::WidgetInfo::labeled(egui::Role::Group, enabled, &name),
        _ => egui::WidgetInfo::labeled(egui::Role::Button, enabled, &name),
    });
    if r.has_focus() {
        let ring = StyleCx::of_env(ui.ctx(), &Env::of(ui)).focus_look().stroke;
        ui.painter().rect_stroke(rect, 2.0, ring, egui::StrokeKind::Outside);
    }
    r
}

/// A panel: a group box titled by its text over the panel's place; screen readers read it as a
/// group, disabled when the panel is. → the id of its node in the accessibility tree.
fn panel(ui: &mut Ui, rect: egui::Rect, n: &UiNode, enabled: bool) -> egui::Id {
    let shown = GroupBox::new(n.text.clone(), None).id_salt((KIND, n.id)).enabled(enabled).show_at(ui, rect, |_, _| ());
    shown.output.response.id
}

/// A group, which draws nothing; screen readers read it as a group called by the name the script
/// gave it, disabled when the group is.
/// → the id of its node in the accessibility tree.
fn group(ui: &mut Ui, rect: egui::Rect, n: &UiNode, enabled: bool) -> egui::Id {
    let (enabled, name) = (enabled && ui.is_enabled(), n.name.clone());
    let r = ui.interact(rect, ui.scope_id().with("group"), egui::Sense::hover());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, enabled, &name));
    r.id
}

/// The name screen readers call a list box or a drop-down list `n` by: the visible static text
/// just before it, or else the name the script gave it, or else "Value".
fn list_name(n: &UiNode, prompt: &str) -> String {
    match (prompt, n.name.as_str()) {
        ("", "") => tl!("Value").to_string(),
        ("", name) => name.to_string(),
        (prompt, _) => prompt.to_string(),
    }
}

/// The name screen readers call a control with no visible label of its own (an edit field, a
/// slider or a progress bar) by: the visible static text just before it in its container, or else
/// the name the script gave it, or else a slider's or progress bar's text, or else "Text" for an
/// edit field and "Value" for the others.
pub fn screen_reader_name(n: &UiNode, prompt: &str) -> String {
    let name = if !prompt.is_empty() {
        prompt
    } else if !n.name.is_empty() || n.kind == UiKind::EditText {
        &n.name
    } else {
        &n.text
    };
    match name {
        "" if n.kind == UiKind::EditText => tl!("Text").to_string(),
        "" => tl!("Value").to_string(),
        name => name.to_string(),
    }
}

/// The most characters an edit field takes while it is typed: twice the longest text a script
/// accepts, so that a text that is too long can still be typed, refused and shortened.
pub const DRAFT_CHARS: usize = 2 * MAX_TEXT_BYTES;

/// The change an edit field `n` at index `i` gives when its text `text` is committed: none for a
/// read-only field, or for the field's own text unless a handler may still change the field first
/// (`unsettled`).
pub fn text_change(i: usize, n: &UiNode, text: String, unsettled: bool) -> Option<UiEvent> {
    (!n.readonly && (text != n.text || unsettled)).then_some(UiEvent::Change(i, UiValue::Text(text)))
}

/// An edit field: its text is kept in the dialog while it is typed and given to the script when
/// the field loses the focus, or at Enter in a one-line field.
fn edit(ui: &mut Ui, rect: egui::Rect, drafts: &BTreeMap<u64, String>, place: &Place, (i, n, prompt): (usize, &UiNode, &str)) -> Shown {
    let mut text = drafts.get(&n.id).cloned().unwrap_or_else(|| n.text.clone());
    let mut field = TextField::new(screen_reader_name(n, prompt), Bind::bound(&mut text))
        .limit(DRAFT_CHARS)
        .id_salt((KIND, n.id))
        .enabled(place.enabled)
        .read_only(n.readonly);
    if n.multiline {
        field = field.lines(3);
    }
    let out = field.show_at(ui, rect);
    let focused = out.response.has_focus();
    // Escape puts the text from before the typing back in the field. In a dialog it is also the
    // cancel, which gives the script the typed text, so that text stays the draft.
    if out.escaped {
        let draft = (!place.escape_cancels).then(|| (text != n.text).then_some(text));
        return Shown { event: None, typing: focused, container: None, draft };
    }
    let unsettled = place.unsettled;
    // Only a text the person typed counts, so a field that is merely left gives nothing.
    let typed = unsettled && (drafts.contains_key(&n.id) || out.events.value().is_some());
    let mut draft = (out.events.value().is_some() || text != n.text || typed).then(|| Some(text.clone()));
    // The focus is on the field's text part, so the text part's focus loss is the one that counts.
    let committed = out.submitted || out.events.committed().is_some() || out.text_lost_focus;
    if committed && let Some(event) = text_change(i, n, text.clone(), typed) {
        return Shown { event: Some(event), typing: true, container: None, draft: Some(None) };
    }
    // A text the script refused stays in the field until the person changes it.
    if !focused && text == n.text && !typed {
        draft = Some(None);
    }
    Shown { event: None, typing: focused || committed, container: None, draft }
}

/// The event in the dialog's fields, for the dialog `w`.
fn event_of(w: &ScriptUiDialog, d: &ScriptWindow) -> Result<UiEvent, String> {
    // A close names no control, so a `control` left from an earlier event does not stop it.
    if d.event.as_deref() == Some("close") {
        return Ok(UiEvent::Close);
    }
    let control = match &d.control {
        Some(n @ Value::Number(_)) => whole_number(n).ok_or(NO_CONTROL)?,
        Some(Value::String(s)) => w.find(s).ok_or_else(|| format!("the dialog has no control named {}", cut_to(s, 64)))?,
        _ => 0,
    };
    let list = w.nodes.get(control).is_some_and(|n| matches!(n.kind, UiKind::DropDownList | UiKind::ListBox));
    match (d.event.as_deref(), &d.value) {
        (Some("click"), _) => Ok(UiEvent::Click(control)),
        (Some("change"), Some(Value::String(t))) => Ok(UiEvent::Change(control, UiValue::Text(t.clone()))),
        (Some("change"), Some(Value::Number(v))) if list => match list_index(v) {
            Some(k) => Ok(UiEvent::Change(control, UiValue::Index(Some(k)))),
            None => Err("a list's `value` must be an item index or null".into()),
        },
        (Some("change"), Some(Value::Number(v))) => Ok(UiEvent::Change(control, UiValue::Number(v.as_f64().unwrap_or(f64::NAN)))),
        (Some("change"), Some(Value::Null) | None) if list => Ok(UiEvent::Change(control, UiValue::Index(None))),
        (Some("change"), _) => Err("a change's `value` must be a string, a number or null".into()),
        _ => Err("`event` must be click, change or close".into()),
    }
}

/// Runs `f` on the open ScriptUI dialog; `None` when none is open.
pub fn with_window<R>(app: &VectorcraftApp, f: impl FnOnce(&mut ScriptWindow) -> R) -> Option<R> {
    with_host(app, |host, _| host.get_mut::<ScriptWindow>().map(f)).flatten()
}

/// Whether the ScriptUI dialog is open and no other dialog is open over it.
pub fn is_top(app: &VectorcraftApp) -> bool {
    with_host(app, |host, _| host.get::<ScriptWindow>().is_some_and(|d| host.stack().is_top(d.id()))).unwrap_or(false)
}

/// Whether the ScriptUI dialog is the top dialog and no popup or modal layer, its own drop-down
/// lists' included, is open over it.
pub fn uncovered(app: &VectorcraftApp) -> bool {
    let Some(layer) = with_window(app, |d| d.layer) else { return false };
    let top = app.ui_ctx().as_ref().and_then(overlay::top);
    is_top(app) && top.is_none_or(|top| Some(top) == layer)
}

/// Opens, keeps or closes the ScriptUI dialog as the run's `show()` stands: it opens when a
/// `show()` waits, follows the dialog while the run waits at it (its heading follows a title a
/// handler changed), stays open while one of its handlers runs and closes when `show()` ends. A
/// dialog the script showed after closing the one that is open replaces it.
pub fn sync(app: &mut VectorcraftApp) {
    let Some(showing) = app.session().script_window_showing() else {
        super::script_run::forget::<ScriptWindow>(app);
        return;
    };
    let open_for = with_window(app, |d| d.shown());
    if open_for.is_some_and(|shown| shown != showing.shown) {
        super::script_run::forget::<ScriptWindow>(app);
    }
    let waiting = app.session().script_window();
    if open_for == Some(showing.shown) {
        with_window(app, |d| d.sync(waiting));
    } else if let Some(w) = waiting
        && !super::script_run::busy(app)
    {
        with_host(app, |host, _| host.open(ScriptWindow::new(w)));
    }
}

/// Takes what the person did in the dialog, once per frame, and gives the run its next event while
/// it waits at the dialog.
pub fn pump(app: &mut VectorcraftApp) {
    let Some((stop, cancel_asked, status)) = with_window(app, |d| (std::mem::take(&mut d.stop), std::mem::take(&mut d.cancel), d.status.take()))
    else {
        return;
    };
    if let Some(e) = status {
        app.status(e);
    }
    if stop {
        app.session_mut().script_request_stop();
        super::script_run::forget::<ScriptWindow>(app);
        return;
    }
    if cancel_asked && let Err(e) = cancel(app) {
        app.status(e);
    }
    // Events wait in the queue while another dialog, such as the quit question, is open over it.
    if !is_top(app) {
        return;
    }
    let Some(w) = app.session().script_window() else { return };
    // A question open over the dialog keeps its queued events until the dialog is on top again.
    if with_window(app, |d| d.shown()) != Some(w.shown) || !is_top(app) {
        return;
    }
    if let Some((event, cancel)) = with_window(app, |d| d.next_event(&w)).flatten() {
        // A typed text the script refuses (an earlier handler disabled its field, say) goes back
        // in its field, so the person does not have to type it again.
        let typed = match &event {
            UiEvent::Change(i, UiValue::Text(t)) => w.nodes.get(*i).map(|n| (n.id, t.clone())),
            _ => None,
        };
        // The texts that go before a click or a close stay in their fields when it is refused.
        let (texts, events) = with_window(app, |d| ((d.refused.clone(), d.drafts.clone()), d.with_refused(&w, event))).unwrap_or_default();
        let checked = events.into_iter().map(|event| check_event(&w, event)).collect::<Result<Vec<_>, _>>();
        match checked.and_then(|events| give(app, &w, events, cancel)) {
            // The event lets the run go on, which the app idles for while it waits: the next frame
            // takes the run's next slice.
            Ok(()) => {
                if let Some(ctx) = &app.ui_ctx() {
                    ctx.request_repaint();
                }
            }
            Err(e) => {
                with_window(app, |d| {
                    (d.refused, d.drafts) = texts;
                    if let Some((id, text)) = typed {
                        // A text typed in the field since stays, and one that already left the field
                        // waits as a later change, which takes this one's place.
                        d.refused.insert(id, text.clone());
                        if !d.queue.iter().any(|q| q.changes() == Some(id)) {
                            d.drafts.entry(id).or_insert(text);
                        }
                    }
                });
                app.status(e);
                // The next frame gives the run the next queued event.
                if let Some(ctx) = &app.ui_ctx() {
                    ctx.request_repaint();
                }
            }
        }
        // With no event left after it, a refused text is one still typed in its field.
        with_window(app, |d| {
            if d.queue.is_empty() {
                d.refused.clear();
            }
        });
    }
}

/// Gives the run the first of `events` in the dialog `w` it waits at. The others wait, before the
/// events already queued, for the run's next waits. The text still typed in a field stays there.
/// With `cancel`, the last event is the dialog's cancel: when texts go before it, it waits as
/// [`Queued::Cancel`], so it clicks the cancel button of the dialog their handlers leave, or its
/// close box.
fn give(app: &mut VectorcraftApp, w: &ScriptUiDialog, events: Vec<UiEvent>, cancel: bool) -> Result<(), String> {
    let mut events = events.into_iter();
    let Some(first) = events.next() else { return Ok(()) };
    app.session_mut().script_window_answer(first.clone())?;
    let mut later: Vec<Queued> = events.filter_map(|e| queued(w, &e)).collect();
    if cancel && let Some(last) = later.last_mut() {
        *last = Queued::Cancel;
    }
    with_window(app, |d| {
        for q in later.into_iter().rev() {
            d.queue.push_front(q);
        }
        d.given(w, &first);
    });
    Ok(())
}

/// [`give`] for events that start with the texts taken out of the dialog's fields: when the run
/// does not take the first one, the fields get back `drafts`, the texts they had.
fn give_or_keep(
    app: &mut VectorcraftApp,
    w: &ScriptUiDialog,
    events: Vec<UiEvent>,
    cancel: bool,
    drafts: BTreeMap<u64, String>,
) -> Result<(), String> {
    let given = give(app, w, events, cancel);
    if given.is_err() {
        with_window(app, |d| d.drafts = drafts);
    }
    given
}

/// `ui.dialog.confirm`: gives the running script the event in the dialog's fields. The dialog stays
/// open for the script's next wait; an event it cannot take is an error.
pub fn confirm(app: &mut VectorcraftApp) -> Result<Value, String> {
    let Some(w) = app.session().script_window() else { return Err("no script dialog waits".into()) };
    let event = with_window(app, |d| event_of(&w, d)).ok_or("no script dialog waits")??;
    let mut events = vec![check_event(&w, event)?];
    let drafts = with_window(app, |d| d.drafts.clone()).unwrap_or_default();
    // The typed texts go before a click or a close.
    if matches!(events[0], UiEvent::Click(_) | UiEvent::Close) {
        with_window(app, |d| d.commit_drafts(&w, &mut events)).unwrap_or(Ok(()))?;
    }
    if with_window(app, |d| d.queue.is_empty()).unwrap_or(true) {
        give_or_keep(app, &w, events, false, drafts)?;
    } else {
        // Events the script has not had yet come first, and these go after them.
        let later: Vec<Queued> = events.iter().filter_map(|e| queued(&w, e)).collect();
        with_window(app, |d| d.queue.extend(later));
        app.session_mut().script_answer_queued();
    }
    with_window(app, |d| (d.event, d.control, d.value) = (None, None, None));
    Ok(Value::Null)
}

/// Escape or `ui.dialog.cancel`: a click on the cancel button, or the close box when the dialog
/// has none or it cannot be clicked, after the text still typed in its fields. Events the script
/// has not had yet go after the ones before them. A typed text the script would refuse is an
/// error, and the dialog is left as it was. While a handler runs, the texts and the cancel wait for
/// the dialog the run waits at next.
pub fn cancel(app: &mut VectorcraftApp) -> Result<(), String> {
    let waiting = app.session().script_window().filter(|_| with_window(app, |d| d.queue.is_empty()).unwrap_or(true));
    let Some(w) = waiting else {
        with_window(app, ScriptWindow::queue_cancel).unwrap_or_else(|| Err("no script dialog waits".into()))?;
        app.session_mut().script_answer_queued();
        return Ok(());
    };
    let mut events = vec![cancel_event(&w)];
    let drafts = with_window(app, |d| d.drafts.clone()).unwrap_or_default();
    with_window(app, |d| d.commit_drafts(&w, &mut events)).unwrap_or(Ok(()))?;
    give_or_keep(app, &w, events, true, drafts)
}

/// `ui.dialog.set`, `ui.dialog.confirm` and `ui.dialog.cancel` (`method`, with `params` naming the
/// dialog) when they name the ScriptUI dialog; `None` for any other dialog. `ui.dialog.set` sets
/// the fields as the host does, then answers with its `action`.
pub fn dialog_method(app: &mut VectorcraftApp, method: &str, params: &Value) -> Option<Result<Value, String>> {
    let ours = with_host(app, |host, _| craft::automation::dialogs::dialog_id(host, params).is_ok_and(|id| id == dialog_id(KIND)))?;
    if !ours {
        return None;
    }
    // The parameters each method takes, checked before anything is set or given.
    let keys: &[&str] = if method == "ui.dialog.set" { &["dialog", "field", "value", "fields", "action"] } else { &["dialog"] };
    if let Err(e) = Params(params).only(None, keys) {
        return Some(Err(e));
    }
    let mut params = params.clone();
    let action = if method == "ui.dialog.set" { params.as_object_mut().and_then(|o| o.remove("action")) } else { None };
    let answer = match (method, action.as_ref().map(Value::as_str)) {
        ("ui.dialog.confirm", _) | (_, Some(Some("confirm"))) => Some(true),
        ("ui.dialog.cancel", _) | (_, Some(Some("cancel"))) => Some(false),
        (_, None) => None,
        (_, Some(_)) => return Some(Err("`action` must be confirm or cancel".into())),
    };
    // A dialog open over it, such as the quit question, takes its answer first, for OK and Cancel alike.
    if answer.is_some() && with_host(app, |host, _| host.stack().has_child(dialog_id(KIND))).unwrap_or(false) {
        return Some(Err(if answer == Some(true) {
            "the dialog refuses OK while a dialog open over it waits for its answer".into()
        } else {
            "the dialog refuses Cancel while a dialog open over it waits for its answer".into()
        }));
    }
    // A set without an action sets a field, which the host's setter asks for when none is given.
    if method == "ui.dialog.set" && (answer.is_none() || params.as_object().is_some_and(|o| o.keys().any(|k| k != "dialog"))) {
        let set = with_host(app, |host, ctx| craft::automation::dialogs::dialog_method(host, ctx, method, &params)).flatten();
        if let Some(Err(e)) = set {
            return Some(Err(e));
        }
    }
    // A set answers with the dialog it set, `{id, parent, key, fields}`, as the other dialogs' sets do.
    let set = (method == "ui.dialog.set").then(|| {
        with_host(app, |host, _| {
            let id = dialog_id(KIND).value().to_string();
            craft::automation::dialogs::inspect(host).as_array().and_then(|open| open.iter().find(|d| d["id"] == id.as_str()).cloned())
        })
        .flatten()
        .unwrap_or(Value::Null)
    });
    let result = match answer {
        Some(true) => confirm(app),
        Some(false) => cancel(app).map(|()| Value::Null),
        None => return Some(Ok(set.unwrap_or(Value::Null))),
    };
    // A set with an `action` replies `{dialog, result}`: the dialog as the set left it, and the answer's result.
    Some(match (set, result) {
        (Some(dialog), Ok(result)) => Ok(json!({ "dialog": dialog, "result": result })),
        (_, result) => result,
    })
}
