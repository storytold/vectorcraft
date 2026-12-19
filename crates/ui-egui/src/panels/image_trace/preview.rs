//! Render-only Image Trace for the selected plain image.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use serde_json::Value;
use vectorcraft_doc::cancel::CancelToken;
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_engine::cmd::{TraceRun, Traced, image_trace_target};

use super::ObjectKey;
use crate::VectorcraftApp;

/// Wait for changes to settle before decoding/tracing, including where tracing is synchronous.
const SETTLE_SECS: f64 = 0.18;

#[derive(PartialEq, Eq)]
struct Source {
    object: ObjectKey,
    revision: u64,
    presets: u64,
}

impl Source {
    fn current(app: &VectorcraftApp) -> Option<Self> {
        let st = app.session.active()?;
        let id = image_trace_target(&app.session, &Value::Null).ok()?;
        matches!(st.doc.node(id)?.kind, NodeKind::Image(_)).then(|| Self {
            object: (st.uid, st.reverts, id),
            revision: st.revision,
            presets: app.session.trace_presets_revision(),
        })
    }
}

struct Request {
    source: Source,
    params: Value,
    begin_at: Option<f64>,
}

struct Pending {
    generation: u64,
    cancel: CancelToken,
    result: Receiver<(TraceRun, Option<Traced>)>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Artwork {
    doc: Arc<Document>,
    run: TraceRun,
    traced: Traced,
}

#[derive(Default)]
pub(crate) struct Preview {
    generation: u64,
    request: Option<Request>,
    pending: Option<Pending>,
    artwork: Option<Artwork>,
    /// The eye button temporarily hides the preview without changing its render result.
    pub(crate) holding_source: bool,
}

impl Preview {
    fn clear(&mut self) -> bool {
        if let Some(pending) = &self.pending {
            pending.cancel.cancel();
        }
        self.artwork = None;
        self.holding_source = false;
        self.request.take().is_some()
    }

    fn matches_source(&self, app: &VectorcraftApp) -> bool {
        app.ui.image_trace_preview && self.request.as_ref().is_some_and(|request| Source::current(app).as_ref() == Some(&request.source))
    }
}

fn repaint(ctx: &egui::Context) {
    ctx.request_repaint();
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

fn visible_artwork(app: &VectorcraftApp) -> Option<&Artwork> {
    let artwork = app.trace_preview.artwork.as_ref()?;
    (crate::panel_docking::visible(app, "imageTrace") && app.trace_preview.matches_source(app)).then_some(artwork)
}

/// A finished preview can be compared with its source even while the eye button hides it.
pub(super) fn can_compare_source(app: &VectorcraftApp) -> bool {
    visible_artwork(app).is_some()
}

pub(crate) fn picture(app: &VectorcraftApp) -> Option<(Arc<Document>, u64)> {
    if app.trace_preview.holding_source {
        return None;
    }
    let artwork = visible_artwork(app)?;
    Some((artwork.doc.clone(), app.trace_preview.generation))
}

/// Drop stale artwork immediately when the dock hides or closes the panel. The same check in
/// `picture` covers input and layout changes that precede the live canvas.
pub(crate) fn after_dock(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if (!crate::panel_docking::visible(app, "imageTrace") || !app.trace_preview.matches_source(app)) && app.trace_preview.clear() {
        repaint(ctx);
    }
    poll(app, ctx);
}

/// Called only by a visible, interactive panel pass. A new input cancels the current worker;
/// the next one waits for its result channel to close.
pub(super) fn update(app: &mut VectorcraftApp, ctx: &egui::Context, params: Option<Value>) {
    let proposed = params.and_then(|params| {
        let source = Source::current(app)?;
        let (doc, _, target) = source.object;
        (!crate::trace_runs::running_for(app, doc, target)).then_some((source, params))
    });
    let Some((source, params)) = proposed else {
        if app.trace_preview.clear() {
            repaint(ctx);
        }
        return;
    };
    let now = ctx.input(|i| i.time);
    let preview = &mut app.trace_preview;
    if !preview.request.as_ref().is_some_and(|r| r.source == source && r.params == params) {
        if redraw_for_view(preview, &app.session, &source, &params) {
            repaint(ctx);
            return;
        }
        let replaced = preview.clear();
        preview.generation = preview.generation.wrapping_add(1);
        preview.request = Some(Request { source, params, begin_at: Some(now + SETTLE_SECS) });
        if replaced {
            repaint(ctx);
        }
    }
    let Some(request) = preview.request.as_mut() else { return };
    let Some(begin_at) = request.begin_at else { return };
    if now < begin_at {
        ctx.request_repaint_after(Duration::from_secs_f64(begin_at - now));
    } else if preview.pending.is_none() && !ctx.input(|i| i.pointer.primary_down()) {
        request.begin_at = None;
        if let Ok(run) = TraceRun::prepare(&app.session, "imageTrace.make", &request.params) {
            start(app, ctx, run);
        }
    }
}

/// View changes describe how to draw the same paths. Keep the computed result and retain
/// the new command params so Trace applies it using the view shown here.
fn redraw_for_view(preview: &mut Preview, session: &vectorcraft_engine::Session, source: &Source, params: &Value) -> bool {
    let (Some(request), Some(artwork)) = (&mut preview.request, &mut preview.artwork) else { return false };
    if &request.source != source {
        return false;
    }
    let (Some(mut revised), Some(view)) = (request.params.as_object().cloned(), params.get("view")) else { return false };
    revised.insert("view".into(), view.clone());
    if params.as_object() != Some(&revised) {
        return false;
    }
    let Ok(run) = TraceRun::prepare(session, "imageTrace.make", params) else { return false };
    let Ok(doc) = run.preview_document(session, &artwork.traced) else { return false };
    artwork.doc = Arc::new(doc);
    artwork.run = run;
    request.params = params.clone();
    preview.generation = preview.generation.wrapping_add(1);
    true
}

pub(crate) fn cancel_for(app: &mut VectorcraftApp, doc: u64, target: NodeId) {
    let same_object = app.trace_preview.request.as_ref().is_some_and(|r| {
        let (uid, _, id) = r.source.object;
        uid == doc && id == target
    });
    if same_object
        && app.trace_preview.clear()
        && let Some(ctx) = &app.ui_ctx
    {
        repaint(ctx);
    }
}

fn compute(run: &TraceRun, cancel: &CancelToken) -> Option<Traced> {
    vectorcraft_engine::guard::catch_panic(|| run.run(&|_, _| !cancel.is_cancelled())).ok().and_then(Result::ok)
}

fn start(app: &mut VectorcraftApp, ctx: &egui::Context, run: TraceRun) {
    let generation = app.trace_preview.generation;
    let cancel = CancelToken::new();
    if !crate::trace_runs::available(app) {
        let traced = compute(&run, &cancel);
        finish(app, ctx, generation, run, traced);
        return;
    }
    let stop = cancel.clone();
    let (send, result) = channel();
    let wake = ctx.clone();
    if std::thread::Builder::new()
        .name("vectorcraft-trace-preview".into())
        .spawn(move || {
            let traced = compute(&run, &stop);
            let _ = send.send((run, traced));
            repaint(&wake);
        })
        .is_ok()
    {
        app.trace_preview.pending = Some(Pending { generation, cancel, result });
    }
}

fn poll(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(pending) = app.trace_preview.pending.as_ref() else { return };
    let done = match pending.result.try_recv() {
        Ok(done) => Some(done),
        Err(TryRecvError::Disconnected) => None,
        Err(TryRecvError::Empty) => return,
    };
    let generation = pending.generation;
    let cancelled = pending.cancel.is_cancelled();
    app.trace_preview.pending = None;
    if let Some((run, traced)) = done.filter(|_| !cancelled) {
        finish(app, ctx, generation, run, traced);
    }
    if app.trace_preview.request.as_ref().is_some_and(|r| r.begin_at.is_some()) {
        repaint(ctx);
    }
}

fn finish(app: &mut VectorcraftApp, ctx: &egui::Context, generation: u64, run: TraceRun, traced: Option<Traced>) {
    if generation != app.trace_preview.generation || !app.trace_preview.matches_source(app) {
        return;
    }
    let Some(traced) = traced else { return };
    if let Ok(doc) = run.preview_document(&app.session, &traced) {
        app.trace_preview.artwork = Some(Artwork { doc: Arc::new(doc), run, traced });
        repaint(ctx);
    }
}

/// Reuse an exact completed preview when Trace is clicked. This is the ordinary edit, so
/// the same selection, note and undo behavior apply.
pub(super) fn commit(app: &mut VectorcraftApp, params: &Value) -> Option<Result<Value, String>> {
    let matches = app.trace_preview.matches_source(app)
        && app.trace_preview.request.as_ref().is_some_and(|r| &r.params == params)
        && app.trace_preview.artwork.as_ref().is_some_and(|artwork| artwork.run.current(&app.session));
    let artwork = app.trace_preview.artwork.take();
    app.trace_preview.clear();
    let artwork = artwork.filter(|_| matches)?;
    artwork.traced.hand_in(&mut app.session);
    Some(app.run(artwork.run.command(), artwork.run.params().clone()))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{place_png, traced_app};
    use super::*;
    use serde_json::json;

    fn request(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, params: &Value) {
        let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| update(app, ui.ctx(), Some(params.clone())));
        out.textures_delta.clear();
    }

    #[test]
    fn switching_images_discards_a_preview_result_that_arrives_late() {
        let mut app = traced_app();
        app.run("imageTrace.release", json!({})).unwrap();
        let first = Source::current(&app).unwrap().object.2;
        let other = image::RgbaImage::from_fn(20, 20, |_, y| image::Rgba(if y < 10 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
        place_png(&mut app, "other.png", other);
        let second = Source::current(&app).unwrap().object.2;
        assert_ne!(first, second);
        app.run("select.set", json!({"ids": [first.0]})).unwrap();

        let ctx = crate::testing::ui_context();
        let params = json!({"preset": "Default"});
        request(&mut app, &ctx, 0.0, &params);
        let old_generation = app.trace_preview.generation;
        let old_run = TraceRun::prepare(&app.session, "imageTrace.make", &params).unwrap();
        let old_traced = old_run.run(&|_, _| true).unwrap();
        let (send_old, result) = channel();
        let stop = CancelToken::new();
        app.trace_preview.pending = Some(Pending { generation: old_generation, cancel: stop.clone(), result });

        app.run("select.set", json!({"ids": [second.0]})).unwrap();
        request(&mut app, &ctx, 1.0, &params);
        request(&mut app, &ctx, 2.0, &params);
        assert!(stop.is_cancelled());
        assert_ne!(app.trace_preview.generation, old_generation);
        assert_eq!(app.trace_preview.pending.as_ref().unwrap().generation, old_generation);
        assert!(app.trace_preview.artwork.is_none(), "replacement waits for the worker to drain");

        assert!(send_old.send((old_run, Some(old_traced))).is_ok());
        poll(&mut app, &ctx);
        assert!(app.trace_preview.pending.is_none());
        assert!(app.trace_preview.artwork.is_none(), "the late result cannot paint the newly selected image");

        let before = app.session.active().unwrap().doc.clone();
        request(&mut app, &ctx, 3.0, &params);
        let shown = app.trace_preview.artwork.as_ref().expect("the replacement can start after the old result");
        assert_eq!(shown.run.target(), second);
        assert!(Arc::ptr_eq(&before, &app.session.active().unwrap().doc));
    }

    #[test]
    fn changing_the_preview_view_reuses_the_trace_and_commits_the_new_view() {
        let mut app = traced_app();
        app.run("imageTrace.release", json!({})).unwrap();
        let source = Source::current(&app).unwrap().object.2;
        let undo = app.session.active().unwrap().history.undo.len();
        let ctx = crate::testing::ui_context();
        let params = json!({"preset": "Default", "view": "tracingResult"});
        request(&mut app, &ctx, 0.0, &params);
        request(&mut app, &ctx, 1.0, &params);
        assert!(app.trace_preview.artwork.is_some());
        let generation = app.trace_preview.generation;

        // If a View change triggers a new trace, it now starts a background job.
        app.trace_runs.off_the_ui_thread = true;
        let params = json!({"preset": "Default", "view": "outlines"});
        request(&mut app, &ctx, 2.0, &params);
        request(&mut app, &ctx, 3.0, &params);
        assert!(app.trace_preview.pending.is_none());
        assert_ne!(app.trace_preview.generation, generation);
        let preview = app.trace_preview.artwork.as_ref().expect("the finished trace is still available").doc.clone();
        let result = commit(&mut app, &params).unwrap().unwrap();
        let group = NodeId(result["id"].as_u64().unwrap());
        let st = app.session.active().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        assert_eq!(st.doc.node(group), preview.node(group));
        assert_eq!(st.doc.node(group).unwrap().trace_view(), vectorcraft_doc::TraceView::Outlines);
        app.run("edit.undo", json!({})).unwrap();
        assert!(matches!(app.session.active().unwrap().doc.node(source).unwrap().kind, NodeKind::Image(_)));
    }
}
