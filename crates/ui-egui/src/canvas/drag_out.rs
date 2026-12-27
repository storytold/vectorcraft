//! Art dragged out of the app's windows into another app. A Selection move that has carried its art off the canvas
//! ([`super::drops`]) and stays outside every window of the app for [`OUTSIDE`] seconds becomes a drag of the system,
//! which offers the formats a Copy of the art writes. The move is given up: the document, its undo history and the
//! clipboard stay as they were.

use std::sync::{Arc, Mutex, PoisonError};

use craft::behavior::{Buttons, CancelReason};
use craft::platform::clipboard::{ClipCopy, CopyPart};
use craft::platform::drag_out::{DragEnd, DragError, DragOut};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::runtime::{drag, pointer};
use egui::{Context, Pos2, ViewportId};

use super::VectorcraftApp;
use super::drops::CarriedArt;
use crate::sysclip::{CopyNotes, copied_with_notes, copy_parts};

/// How long, in seconds, the pointer stays outside the app's windows before the system takes the drag. A drag to
/// another document's window crosses the desktop between them in less.
pub(crate) const OUTSIDE: f64 = 0.2;

/// What the canvas knows of a drag into another app.
#[derive(Default)]
pub(crate) struct DragOutState {
    /// The press on the canvas was the user's own and has not become a drag of the system. Injected input starts none.
    by_hand: bool,
    /// The window the press was in.
    window: ViewportId,
    /// When the pointer left the app's windows.
    outside_since: Option<f64>,
    /// The drag the system runs.
    running: Option<Running>,
}

/// A drag the system runs.
struct Running {
    /// How it ended, once it has.
    end: Arc<Mutex<Option<DragEnd>>>,
    /// What the formats made so far note.
    notes: Arc<Mutex<CopyNotes>>,
}

impl DragOutState {
    /// Notes the press the canvas gets in this pass.
    pub(crate) fn press(&mut self, ctx: &Context) {
        self.by_hand = !WindowHost::of(ctx).injected_pass();
        self.window = ctx.viewport_id();
        self.outside_since = None;
    }
}

/// Hands the art of a running move to the system once the pointer has left the app's windows, and shows the notes of
/// a drag that ended with a drop.
pub(super) fn follow(app: &mut VectorcraftApp, ctx: &Context) {
    finish(app);
    if WindowHost::of(ctx).injected_pass() {
        app.canvas.drag_out.by_hand = false;
    }
    let art = drag::active::<CarriedArt>(ctx)
        .filter(|_| app.services.drag_out.is_some() && app.canvas.drag_out.by_hand && app.canvas.drag_out.running.is_none())
        .filter(|_| pointer::held_in_any_window(ctx).contains(Buttons::PRIMARY) && outside(app, ctx));
    let Some(art) = art else {
        app.canvas.drag_out.outside_since = None;
        return;
    };
    let now = ctx.input(|i| i.time);
    let left = OUTSIDE - (now - *app.canvas.drag_out.outside_since.get_or_insert(now));
    if left > 0.0 {
        // A pointer held still sends no event.
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        return;
    }
    app.canvas.drag_out.outside_since = None;
    app.canvas.drag_out.by_hand = false;
    start(app, ctx, &art);
}

/// Whether the pointer is known to be outside every window of the app. The main window's middle that shows the
/// desktop, while Application Frame is off, is outside.
fn outside(app: &VectorcraftApp, ctx: &Context) -> bool {
    let host = WindowHost::of(ctx);
    // A window system that tells no window places leaves the pointer's place unknown too.
    let (Some(at), Some(_)) = (host.desktop_pointer(), host.facts(app.canvas.drag_out.window)) else { return false };
    let open = |window: &ViewportId| *window == ViewportId::ROOT && host.facts(*window).is_some_and(|main| shows_desktop(app, main.inner.min, at));
    host.viewports_at(at).iter().all(open)
}

/// Whether the main window, whose content starts at `corner`, leaves the desktop point `at` to what is behind it.
pub(crate) fn shows_desktop(app: &VectorcraftApp, corner: Pos2, at: Pos2) -> bool {
    !app.pointer_area().takes(at - corner.to_vec2())
}

/// Gives the move up and starts the system's drag of `art`. An art whose document has changed since the move began
/// starts none.
fn start(app: &mut VectorcraftApp, ctx: &Context, art: &CarriedArt) {
    if app.session.in_interaction() && app.session.active().is_some_and(|st| st.uid == art.document) {
        let _ = app.session.cancel_interaction();
    }
    let started = snapshot(app, art).map(|(drag, running, work)| {
        let window = app.canvas.drag_out.window;
        let (end, wake) = (Arc::clone(&running.end), ctx.clone());
        let drag = drag.on_end(move |how| {
            *end.lock().unwrap_or_else(PoisonError::into_inner) = Some(how);
            // The end comes outside a frame.
            wake.request_repaint_of(ViewportId::ROOT);
            wake.request_repaint_of(window);
        });
        let source = app.services.drag_out.as_mut().ok_or(DragError::NotSupported)?;
        source(ctx, window, drag)?;
        make_on_worker(work, &running.end);
        Ok(running)
    });
    // The system takes the release, so the canvas's press ends here.
    drag::cancel(ctx, CancelReason::Blur);
    app.canvas.carry_target = None;
    match started {
        Some(Ok(running)) => app.canvas.drag_out.running = Some(running),
        // The button went up on the way.
        None | Some(Err(DragError::NoPress)) => {}
        Some(Err(error)) => app.status(format!("Couldn't drag to another app: {error}")),
    }
}

/// The drag of `art` as it was before the move, with the formats a Copy of it writes under the preferences, and what
/// makes them ahead once the drag runs.
fn snapshot(app: &VectorcraftApp, art: &CarriedArt) -> Option<(DragOut, Running, Vec<MakeAhead>)> {
    let session = &app.session;
    session.documents().iter().find(|st| st.uid == art.document && st.same_content(&art.before))?;
    let clip = Arc::new(session.drag_clip(art.document, &art.ids).ok()?);
    let notes = CopyNotes::of(&clip);
    let parts = copy_parts(&clip, session.prefs.copy_as_svg, session.prefs.copy_as_pdf, session.clipboard_metafile, &notes);
    let (parts, work) = made_ahead(parts);
    Some((DragOut::new(ClipCopy::new(parts)), Running { end: Arc::default(), notes }, work))
}

/// Makes one format of a drag before it is asked for.
type MakeAhead = Box<dyn FnOnce() + Send>;

/// A format of a drag.
enum Made {
    /// Neither made nor asked for.
    Not,
    /// Made before it was asked for; `None` when the art has none.
    Ahead(Option<Vec<u8>>),
    /// Asked for: the drag holds the bytes itself.
    Given,
}

/// `parts` with what makes each [`CopyPart::Later`] ahead. A request for one that is being made waits for it, and one
/// that is asked for first is not made again. A format whose making panics gives nothing.
fn made_ahead(parts: Vec<CopyPart>) -> (Vec<CopyPart>, Vec<MakeAhead>) {
    let mut work: Vec<MakeAhead> = vec![];
    let parts = parts.into_iter().map(|part| match part {
        CopyPart::Later { mime, render } => {
            let made = Arc::new(Mutex::new(Made::Not));
            let make = move || vectorcraft_engine::guard::catch_panic(|| render()).ok().flatten();
            let (ahead, make_ahead) = (Arc::clone(&made), make.clone());
            work.push(Box::new(move || {
                let mut made = ahead.lock().unwrap_or_else(PoisonError::into_inner);
                if matches!(*made, Made::Not) {
                    *made = Made::Ahead(make_ahead());
                }
            }));
            CopyPart::later(mime, move || {
                let mut made = made.lock().unwrap_or_else(PoisonError::into_inner);
                match std::mem::replace(&mut *made, Made::Given) {
                    Made::Ahead(data) => data,
                    Made::Not | Made::Given => make(),
                }
            })
        }
        now => now,
    });
    (parts.collect(), work)
}

/// Runs `work` on a worker until the drag ends as canceled. Without the worker (it can't start), the formats are made
/// on request.
fn make_on_worker(work: Vec<MakeAhead>, end: &Arc<Mutex<Option<DragEnd>>>) {
    let end = Arc::clone(end);
    let _ = std::thread::Builder::new().name("vectorcraft-drag-out".into()).stack_size(8 << 20).spawn(move || {
        let canceled = || *end.lock().unwrap_or_else(PoisonError::into_inner) == Some(DragEnd::Canceled);
        work.into_iter().take_while(|_| !canceled()).for_each(|make| make());
    });
}

/// Takes the end of the system's drag; after a drop, the status bar shows the notes of its formats.
fn finish(app: &mut VectorcraftApp) {
    let running = &mut app.canvas.drag_out.running;
    let ended = running.as_ref().and_then(|running| *running.end.lock().unwrap_or_else(PoisonError::into_inner));
    let Some(how) = ended else { return };
    let notes = running.take().map(|running| CopyNotes::take(&running.notes)).unwrap_or_default();
    if let (DragEnd::Dropped, Some(first)) = (how, notes.first()) {
        let status = copied_with_notes(false, notes.len(), first);
        crate::io::show_with_notes(app, status, notes);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A format is made once, whether it is asked for before or after its turn, and one whose making panics gives
    /// nothing and leaves the others.
    #[test]
    fn a_dragged_format_is_made_once() {
        for asked_first in [false, true] {
            let made = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&made);
            let parts = vec![
                CopyPart::later("broken/format", || -> Option<Vec<u8>> { panic!("no such art") }),
                CopyPart::later("art/format", move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    Some(b"art".to_vec())
                }),
            ];
            let (parts, work) = made_ahead(parts);
            let ask = || parts.iter().map(|part| if let CopyPart::Later { render, .. } = part { render() } else { None }).collect::<Vec<_>>();
            let early = asked_first.then(ask);
            work.into_iter().for_each(|make| make());
            let data = early.unwrap_or_else(ask);
            assert_eq!(data, [None, Some(b"art".to_vec())], "asked first: {asked_first}");
            assert_eq!(made.load(Ordering::SeqCst), 1, "asked first: {asked_first}");
        }
    }

    /// The notes of a drag's formats show after a drop, and not after a canceled drag.
    #[test]
    fn the_notes_of_a_dropped_drag_show_in_the_status_bar() {
        for (how, shown) in [(DragEnd::Dropped, true), (DragEnd::Canceled, false)] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            let notes = Arc::new(Mutex::new(CopyNotes::with(vec!["an image is missing".into()])));
            app.canvas.drag_out.running = Some(Running { end: Arc::new(Mutex::new(Some(how))), notes });
            let before = app.ui.status.clone();
            finish(&mut app);
            let expected = if shown { copied_with_notes(false, 1, "an image is missing") } else { before };
            assert_eq!(app.ui.status, expected, "{how:?}");
            assert!(app.canvas.drag_out.running.is_none(), "{how:?}: another drag can start");
        }
    }
}
