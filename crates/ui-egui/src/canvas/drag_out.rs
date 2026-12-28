//! Art dragged out of the app's windows into another app. A Selection move that has carried its art off the canvas
//! ([`super::drops`]) and stays outside every window of the app for [`OUTSIDE`] seconds becomes a drag of the system,
//! which offers the formats a Copy of the art writes. The move is given up: the document, its undo history and the
//! clipboard stay as they were.

use std::sync::atomic::{AtomicBool, Ordering};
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
#[derive(Default)]
struct Running {
    /// How it ended, once it has.
    end: Arc<Mutex<Option<DragEnd>>>,
    /// The worker is still making formats, which can go on after a drop.
    making: Arc<AtomicBool>,
    /// What the formats made so far note.
    notes: Arc<Mutex<CopyNotes>>,
    /// The status bar's message in the last pass before the drag ended, with
    /// [`crate::state::UiState::status_sets`] then: the notes replace no later message.
    status: Option<(String, u64)>,
}

impl Running {
    /// How the drag ended; `None` while it goes on.
    fn ended(&self) -> Option<DragEnd> {
        *self.end.lock().unwrap_or_else(PoisonError::into_inner)
    }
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
    let free = app.canvas.drag_out.running.as_ref().is_none_or(|running| running.ended().is_some());
    let art = drag::active::<CarriedArt>(ctx)
        .filter(|_| free && app.services.drag_out.is_some() && app.canvas.drag_out.by_hand)
        .filter(|_| pointer::held_in_any_window(ctx).contains(Buttons::PRIMARY) && outside(app, ctx))
        .filter(|art| !moves_patterns_only(app, art));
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

/// Whether the move that carries `art` moves the patterns in it and leaves the objects in place.
fn moves_patterns_only(app: &VectorcraftApp, art: &CarriedArt) -> bool {
    let source = app.session.active().filter(|st| st.uid == art.document);
    let preview = source.and_then(|st| st.interaction.as_ref()?.preview.as_ref());
    preview.is_some_and(|(_, params)| params["objects"] == false)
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
        // The end of the drag and of the worker come outside a frame.
        let wake = |ctx: Context| {
            move || {
                ctx.request_repaint_of(ViewportId::ROOT);
                ctx.request_repaint_of(window);
            }
        };
        let (end, woken) = (Arc::clone(&running.end), wake(ctx.clone()));
        let drag = drag.on_end(move |how| {
            *end.lock().unwrap_or_else(PoisonError::into_inner) = Some(how);
            woken();
        });
        let source = app.services.drag_out.as_mut().ok_or(DragError::NotSupported)?;
        source(ctx, window, drag)?;
        make_on_worker(work, &running, wake(ctx.clone()));
        Ok(running)
    });
    // The system takes the release, so the canvas's press ends here.
    drag::cancel(ctx, CancelReason::Blur);
    app.canvas.carry_target = None;
    match started {
        Some(Ok(mut running)) => {
            running.status = Some((app.ui.status.clone(), app.ui.status_sets));
            app.canvas.drag_out.running = Some(running);
        }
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
    Some((DragOut::new(ClipCopy::new(parts)), Running { notes, ..Running::default() }, work))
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

/// Runs `work` on a worker until `running` ends as canceled, then calls `done`. Without the worker (it can't start),
/// the formats are made on request.
fn make_on_worker(work: Vec<MakeAhead>, running: &Running, done: impl FnOnce() + Send + 'static) {
    running.making.store(true, Ordering::Release);
    let (end, making) = (Arc::clone(&running.end), Arc::clone(&running.making));
    let worker = std::thread::Builder::new().name("vectorcraft-drag-out".into()).stack_size(8 << 20);
    let started = worker.spawn(move || {
        let canceled = || *end.lock().unwrap_or_else(PoisonError::into_inner) == Some(DragEnd::Canceled);
        work.into_iter().take_while(|_| !canceled()).for_each(|make| make());
        making.store(false, Ordering::Release);
        done();
    });
    if started.is_err() {
        running.making.store(false, Ordering::Release);
    }
}

/// Takes the end of the system's drag; after a drop, the status bar shows the notes of its formats once they are made,
/// unless it was set since. The notes of a drop are left out when the next drag starts before they are complete.
fn finish(app: &mut VectorcraftApp) {
    let Some(running) = &mut app.canvas.drag_out.running else { return };
    let shown = (app.ui.status.clone(), app.ui.status_sets);
    let Some(how) = running.ended() else {
        running.status = Some(shown);
        return;
    };
    let kept = running.status.get_or_insert_with(|| shown.clone()) != &shown;
    if how != DragEnd::Canceled && running.making.load(Ordering::Acquire) {
        return;
    }
    let notes = CopyNotes::take(&running.notes);
    app.canvas.drag_out.running = None;
    if let (DragEnd::Dropped, false, Some(first)) = (how, kept, notes.first()) {
        let status = copied_with_notes(false, notes.len(), first);
        crate::io::show_with_notes(app, status, notes);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    // Clippy's test exemption doesn't cover a `cfg(all(test, …))` module's helpers.
    #![allow(clippy::unwrap_used)]

    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::channel;

    use craft::platform::drag_out::{DragSource as _, MemoryDragSource};
    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::cmd::clipboard::{PDF, SVG};

    use super::*;

    /// The window a stand-in drag starts from.
    struct NoWindow;

    impl raw_window_handle::HasWindowHandle for NoWindow {
        fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::NotSupported)
        }
    }

    /// The app with one square, and the square as a move carries it.
    fn carried_square() -> (VectorcraftApp, CarriedArt) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let st = app.session.active().unwrap();
        let art = CarriedArt {
            document: st.uid,
            ids: st.selection.objects.clone(),
            grab: craft_geom::Point::new(20.0, 20.0),
            revision: st.revision,
            before: st.doc.clone(),
        };
        (app, art)
    }

    /// A drag offers the SVG and the PDF only while the preferences have a Copy offer them.
    #[test]
    fn a_drag_offers_the_formats_the_preferences_choose() {
        let (mut app, art) = carried_square();
        for (svg, pdf) in [(true, true), (false, true), (true, false)] {
            (app.session.prefs.copy_as_svg, app.session.prefs.copy_as_pdf) = (svg, pdf);
            let (drag, ..) = snapshot(&app, &art).unwrap();
            let mut system = MemoryDragSource::default();
            system.start(&NoWindow, drag).unwrap();
            let formats = system.formats();
            assert_eq!(formats.iter().any(|mime| mime == SVG), svg, "{formats:?}");
            assert_eq!(formats.iter().any(|mime| mime == PDF), pdf, "{formats:?}");
        }
    }

    /// Art whose document was edited or closed since the move began is not dragged out.
    #[test]
    fn art_of_a_changed_document_is_not_dragged() {
        let (mut app, art) = carried_square();
        assert!(snapshot(&app, &art).is_some());
        app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 50, "height": 50})).unwrap();
        assert!(snapshot(&app, &art).is_none(), "the document was edited");
        let (_, elsewhere) = carried_square();
        let closed = CarriedArt { document: u64::MAX, ..elsewhere };
        assert!(snapshot(&app, &closed).is_none(), "the document is not open");
    }

    /// A move of the patterns alone takes no object out of the app.
    #[test]
    fn a_move_of_patterns_alone_is_told_from_a_move_of_the_objects() {
        for objects in [true, false] {
            let (mut app, art) = carried_square();
            app.session.begin_interaction("Move").unwrap();
            let params = json!({"matrix": [1, 0, 0, 1, 5, 5], "objects": objects, "patterns": true});
            app.session.preview("object.transform", &params).unwrap();
            assert_eq!(moves_patterns_only(&app, &art), !objects, "objects {objects}");
        }
    }

    /// The worker makes the formats of a drag that goes on and none of a canceled one, and tells when it is done.
    #[test]
    fn the_worker_stops_for_a_canceled_drag() {
        for (end, count) in [(None, 1), (Some(DragEnd::Dropped), 1), (Some(DragEnd::Canceled), 0)] {
            let running = Running { end: Arc::new(Mutex::new(end)), ..Running::default() };
            let made = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&made);
            let work: Vec<MakeAhead> = vec![Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            })];
            let (done, wait) = channel();
            make_on_worker(work, &running, move || done.send(()).unwrap());
            wait.recv().unwrap();
            assert_eq!(made.load(Ordering::SeqCst), count, "{end:?}");
            assert!(!running.making.load(Ordering::SeqCst), "{end:?}");
        }
    }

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

    /// The notes of a drag's formats show after a drop, once the last format is made, and not after a canceled drag or
    /// over a message set since the drop.
    #[test]
    fn the_notes_of_a_dropped_drag_show_in_the_status_bar() {
        for (how, later, shown) in [(DragEnd::Dropped, false, true), (DragEnd::Dropped, true, false), (DragEnd::Canceled, false, false)] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            let (notes, making) = (Arc::new(Mutex::new(CopyNotes::default())), Arc::new(AtomicBool::new(true)));
            let running = Running { making: Arc::clone(&making), notes: Arc::clone(&notes), ..Running::default() };
            let end = Arc::clone(&running.end);
            app.canvas.drag_out.running = Some(running);
            finish(&mut app);
            *end.lock().unwrap() = Some(how);
            // Another part of the app can set the status before the canvas sees the end.
            if later {
                app.status("Saved");
            }
            let before = app.ui.status.clone();
            finish(&mut app);
            assert_eq!(app.ui.status, before, "{how:?}: the worker is still making formats");
            *notes.lock().unwrap() = CopyNotes::with(vec!["an image is missing".into()]);
            making.store(false, Ordering::SeqCst);
            finish(&mut app);
            let expected = if shown { copied_with_notes(false, 1, "an image is missing") } else { before };
            assert_eq!(app.ui.status, expected, "{how:?}");
            assert!(app.canvas.drag_out.running.is_none(), "{how:?}: another drag can start");
        }
    }
}
