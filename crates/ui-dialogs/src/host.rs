//! Held dialogs: a dialog on the window's host whose OK runs a callback of the app, which can keep the dialog open.

use std::sync::atomic::{AtomicU64, Ordering};

use craft::ui::dialog::{DialogId, DialogResult, HoldsOk};
use craft::ui::patterns::form_dialogs::ParamDialog;
use craft::ui::runtime::env::WindowKey;
use craft::ui::shell::WindowDialogs;

use crate::VectorcraftApp;

/// The main window's dialog host.
pub fn window_dialogs(ctx: &egui::Context) -> WindowDialogs {
    WindowDialogs::of(ctx, &WindowKey::main())
}

/// A number naming egui context `ctx`, the same every call and different from every other
/// context's.
pub fn context_tag(ctx: &egui::Context) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = egui::Id::unique("vectorcraft-context-tag");
    if let Some(tag) = ctx.data(|d| d.get_temp::<u64>(id)) {
        return tag;
    }
    ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// What the app keeps of its held dialogs, without the type of their callbacks.
pub trait HeldHost {
    /// The egui context the app draws in, `None` before the first frame.
    fn ui_ctx(&self) -> Option<egui::Context>;

    /// Whether the app has a record of dialog `id`. The record a drain belongs to is out of the list while it runs.
    fn reopened(&self, id: DialogId) -> bool;

    /// Cancels the held dialogs opened in another egui context than the app's current one.
    fn retire_other_contexts(&mut self);

    /// What dialog `id` shows when the app refuses its OK: the reason `why`, which is in English, in the interface
    /// language. A control request that waits for this OK is answered with `why` itself.
    fn refusal(&mut self, id: DialogId, why: String) -> String;
}

/// An app that keeps a [`Record`] for each held dialog, whose callbacks take the app as `Self`.
pub trait Holds: HeldHost {
    /// Keeps `record`, in place of an earlier one of the same dialog.
    fn hold(&mut self, record: Record<Self>);
}

impl Holds for VectorcraftApp {
    fn hold(&mut self, record: Record<Self>) {
        self.hold_shared(record);
    }
}

/// What a held dialog's open adds to [`open_held_with`].
pub struct HeldOptions<A: ?Sized = VectorcraftApp> {
    /// The dialog this one opens over; it closes with its parent.
    pub parent: Option<DialogId>,
    /// Runs when the dialog is cancelled (a live preview's rollback).
    pub cancel: Option<Cancel<A>>,
}

impl<A: ?Sized> Default for HeldOptions<A> {
    fn default() -> Self {
        Self { parent: None, cancel: None }
    }
}

/// Rolls back what a held dialog did, when it is cancelled.
pub type Cancel<A = VectorcraftApp> = Box<dyn FnOnce(&mut A)>;

/// What a held dialog's OK runs with its answer; an `Err` keeps the dialog open with the reason under its rows
/// ([`HeldHost::refusal`]).
pub type HeldOk<T, A = VectorcraftApp> = Box<dyn FnMut(&mut A, &T) -> Result<(), String>>;

/// Runs one held dialog's pass; `Some(cancelled)` once the dialog is gone.
pub type Drain<A> = Box<dyn FnMut(&mut A) -> Option<bool>>;

/// A held dialog of the app.
pub struct Record<A: ?Sized> {
    /// The dialog.
    pub id: DialogId,
    /// The egui context whose dialog host shows the dialog ([`context_tag`]).
    pub context: u64,
    /// The dialog's pass, once a frame.
    pub drain: Drain<A>,
    /// What cancelling the dialog runs.
    pub cancel: Option<Cancel<A>>,
}

fn drain<A: Holds + ?Sized + 'static, D: HoldsOk>(
    id: DialogId,
    serial: u64,
    mut ok: impl FnMut(&mut A, &D::Answer) -> Result<(), String> + 'static,
) -> Drain<A> {
    Box::new(move |app| {
        // Without a window nothing can answer: the dialog counts as cancelled so its rollback runs.
        let Some(host) = app.ui_ctx().as_ref().map(window_dialogs) else { return Some(true) };
        match host.with(|h| h.open_serial(id)) {
            None => return host.with(|h| h.take_by_id::<D>(id)).map(|r| matches!(r, DialogResult::Cancel)),
            Some(open) if open != serial => return Some(false),
            Some(_) => {}
        }
        if let Some(answer) = host.with(|h| h.get_mut_by_id::<D>(id).and_then(D::take_ok)) {
            // The host's lock is released while `ok` runs: it may open dialogs.
            let verdict = ok(app, &answer);
            // A callback can reopen the same key. Its old verdict cannot answer that opening.
            if app.reopened(id) {
                return Some(false);
            }
            let verdict = verdict.map_err(|why| app.refusal(id, why).into());
            host.with(|h| {
                if h.open_serial(id) == Some(serial)
                    && let Some(d) = h.get_mut_by_id::<D>(id)
                {
                    d.answer_ok(verdict);
                }
            });
        }
        // A replace-by-open can leave the retired opening's Cancel under the same dialog ID.
        // A live opening has no final result for this record yet.
        None
    })
}

/// Opens `dialog` holding its OK: OK runs `ok`, and an `Err` keeps the dialog open with the reason under its
/// rows. `None` without a window.
pub fn open_held<A: Holds + ?Sized + 'static, D: HoldsOk>(
    app: &mut A,
    dialog: D,
    ok: impl FnMut(&mut A, &D::Answer) -> Result<(), String> + 'static,
) -> Option<DialogId> {
    open_held_with(app, dialog, ok, HeldOptions::default())
}

/// [`open_held`] with a parent and a cancel hook.
pub fn open_held_with<A: Holds + ?Sized + 'static, D: HoldsOk>(
    app: &mut A,
    dialog: D,
    ok: impl FnMut(&mut A, &D::Answer) -> Result<(), String> + 'static,
    options: HeldOptions<A>,
) -> Option<DialogId> {
    app.retire_other_contexts();
    let ctx = app.ui_ctx()?;
    let host = window_dialogs(&ctx);
    let dialog = dialog.held_ok();
    let (id, serial) = host.with(|h| {
        let id = match options.parent {
            Some(parent) => h.open_child(dialog, parent),
            None => h.open(dialog),
        };
        h.open_serial(id).map(|serial| (id, serial))
    })?;
    app.hold(Record { id, context: context_tag(&ctx), drain: drain::<A, D>(id, serial, ok), cancel: options.cancel });
    Some(id)
}

/// The canvas of the window that shows the active document, for a dialog that previews on it.
pub(crate) fn preview_canvas(app: &VectorcraftApp) -> Option<egui::Id> {
    app.preview_canvas()
}

/// A parameter dialog's Preview box over a document canvas.
pub trait PreviewsOn {
    /// Shows the Preview box when `on`, and then registers `canvas` (the canvas the dialog previews on): the modal layer
    /// leaves that canvas open to the wheel, which still moves the view.
    fn previews_on(self, on: bool, canvas: Option<egui::Id>) -> Self;
}

impl PreviewsOn for ParamDialog<'_> {
    fn previews_on(self, on: bool, canvas: Option<egui::Id>) -> Self {
        let dialog = self.previews(on);
        match canvas.filter(|_| on) {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    }
}
