//! Concept to Vector panel (Window › Concept to Vector, Object › Concept to Vector…): vector
//! variations of the selected image or unexpanded Image Trace object, one for each ticked style,
//! compared side by side and inserted to the right of the image.
//!
//! The panel calls the built-in provider ([`offline::ID`]), whose styles are made with Image Trace
//! on this computer: its prompt field is disabled and it makes vector art only. Generate prepares
//! the request at once (`conceptVector.generate`'s checks) and runs the provider on a thread of its
//! own ([`ConceptRuns`]); a new Generate cancels the one running and starts once that run's
//! thread has ended, so one thread makes styles at a time. Results from another provider
//! are named as that provider names its styles. The results stay in this session
//! until Insert Selected puts the ticked ones in the document as one undo step
//! (`conceptVector.insert`). The web build has no thread for it, so it makes one part a frame
//! (the built-in provider: the image decoded, a style's color layers found, or one color layer
//! traced, or all of them for a style that stacks its layers), and Cancel takes effect before the
//! next part. Unit tests that set neither
//! `off_the_ui_thread` nor `by_frames` run the command at once.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use craft::behavior::Mixed;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Picture, PictureSize, Progress, Shade, Text};
use craft::ui::form::{Field, SliderField, SliderFieldLayout};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::text::TextField;
use egui::{Color32, Pos2, Rect, Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_doc::cancel::CancelToken;
use vectorcraft_engine::cmd::conceptvector::{ConceptRun, PartRun, provider_error};
use vectorcraft_engine::concept_vector::{MAX_STYLES, ProviderError, Variation, offline};

use crate::VectorcraftApp;
use crate::field_grid::halves;

pub const ID: &str = "conceptVector";

/// The UI command that opens the panel for the selected image.
pub const OPEN: &str = "ui.conceptVector";

/// The UI command of the panel's Generate: it makes the ticked styles of the selection.
pub const GENERATE: &str = "ui.conceptVector.generate";

/// The UI command of the panel's Cancel: it stops the styles being made.
pub const CANCEL: &str = "ui.conceptVector.cancel";

/// What the status bar says while styles are made, in English and without the ellipsis.
const LABEL: &str = tl_later!("Making the Concept to Vector styles");

/// The most points a preview draws; the points past them are left out of it.
const PREVIEW_POINTS: usize = 40_000;

/// A preview's height in points.
const PREVIEW_H: f32 = 110.0;

/// Pixels per point of a preview's painted image.
const PREVIEW_SCALE: f32 = 2.0;

/// The thinnest a preview draws a stroke, in points, so that thin lines still show.
const MIN_STROKE: f32 = 0.5;

/// The color a preview paints its paths over: the paper of the image's box, which the variations'
/// own colors are drawn on.
const PAPER: Color32 = Color32::WHITE;

/// What a run's thread hands back.
type Done = (ConceptRun, Result<Vec<Variation>, ProviderError>);

/// How a Generate runs.
enum Work {
    /// On a thread of its own, which hands back its results.
    Thread(Receiver<Done>),
    /// On the UI thread, one part a frame ([`ConceptRun::run_part`]), where no thread can run it.
    Frames(Box<ConceptRun>, PartRun),
    /// Waiting for the thread of a canceled run to end before it starts on a thread of its own, so
    /// that one thread makes styles at a time.
    Queued(Box<ConceptRun>),
}

/// A Generate running.
struct Running {
    token: CancelToken,
    /// Styles made and in all.
    steps: Arc<[AtomicU64; 2]>,
    work: Work,
}

/// One variation as the panel draws it: its fills and strokes painted into `image` in the order of
/// its paths.
struct Preview {
    style: String,
    label: String,
    aspect: f32,
    image: egui::ColorImage,
    /// The key the panel's picture stores `image` under: one for each job and style.
    key: u64,
    warnings: Vec<String>,
    /// Part of the variation is left out of `image` ([`PREVIEW_POINTS`]).
    cut: bool,
}

/// The job the panel shows.
struct Shown {
    job: u64,
    /// The document the job was made in ([`vectorcraft_engine::DocState::uid`]): the results show
    /// only while it is the active one.
    doc: u64,
    previews: Vec<Preview>,
    /// The styles ticked for Insert Selected.
    picked: Vec<String>,
}

/// The panel's settings and its run.
pub struct ConceptRuns {
    styles: Vec<String>,
    detail: u8,
    running: Option<Running>,
    /// The thread of a canceled run, until it ends.
    stopping: Option<Receiver<Done>>,
    shown: Option<Shown>,
    /// The provider Generate calls: the built-in one, or another in unit tests.
    pub(crate) provider: &'static str,
    /// Set by unit tests whose app makes styles off the UI thread.
    pub(crate) off_the_ui_thread: bool,
    /// Set by unit tests whose app makes styles one a frame, as the web build does.
    pub(crate) by_frames: bool,
}

impl Default for ConceptRuns {
    fn default() -> Self {
        Self {
            styles: offline::STYLES.iter().map(|s| s.id.to_string()).collect(),
            detail: 50,
            running: None,
            stopping: None,
            shown: None,
            provider: offline::ID,
            off_the_ui_thread: false,
            by_frames: false,
        }
    }
}

impl ConceptRuns {
    /// Is a Generate running?
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// The job the panel shows.
    pub fn job(&self) -> Option<u64> {
        self.shown.as_ref().map(|s| s.job)
    }
}

/// The params of `conceptVector.generate` for the panel's settings.
fn params(app: &VectorcraftApp) -> Value {
    json!({ "provider": app.concept_runs.provider, "styles": app.concept_runs.styles, "detail": app.concept_runs.detail })
}

/// Whether the panel can make styles of the selection; else why not.
pub fn eligible(app: &VectorcraftApp) -> Result<(), String> {
    let p = json!({ "provider": offline::ID, "styles": [offline::STYLES[0].id] });
    ConceptRun::prepare(&app.session, &p).map(|_| ()).map_err(|e| match e {
        vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
        e => e.to_string(),
    })
}

/// `ui.conceptVector`: opens the panel for the selection; an error when it has nothing to use.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    eligible(app)?;
    app.run("window.panel.activate", json!({ "panel": ID }))
}

/// Makes the ticked styles of the selection: off the UI thread where it can; on the web, one part
/// a frame; else (unit tests, `VECTORCRAFT_SYNC_OPEN`) at once.
pub fn generate(app: &mut VectorcraftApp) -> Result<(), String> {
    let p = params(app);
    let frames = cfg!(target_arch = "wasm32") || app.concept_runs.by_frames;
    if !(frames || app.concept_runs.off_the_ui_thread || crate::opening::available()) {
        let v = app.run("conceptVector.generate", p)?;
        show_job(app, &v);
        return Ok(());
    }
    let run = ConceptRun::prepare(&app.session, &p).map_err(|e| e.to_string())?;
    cancel(app);
    let token = CancelToken::new();
    let steps = Arc::new([AtomicU64::new(0), AtomicU64::new(run.style_count() as u64)]);
    let work = if frames {
        Work::Frames(Box::new(run), PartRun::default())
    } else if worker_ended(&mut app.concept_runs) {
        spawn(run, &token, &steps)?
    } else {
        Work::Queued(Box::new(run))
    };
    app.concept_runs.running = Some(Running { token, steps, work });
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    app.status(running_status());
    Ok(())
}

/// The status bar's line while styles are made, in English.
fn running_status() -> String {
    format!("{LABEL}…")
}

/// Takes the line of a Generate off the status bar.
fn clear_running_status(app: &mut VectorcraftApp) {
    if app.ui.status == running_status() {
        app.ui.status.clear();
    }
}

/// Starts `run` on a thread of its own, which stops once `token` is canceled and counts the styles
/// made in `steps`.
fn spawn(run: ConceptRun, token: &CancelToken, steps: &Arc<[AtomicU64; 2]>) -> Result<Work, String> {
    let (tx, done) = channel();
    let stop = token.clone();
    let counts = Arc::clone(steps);
    std::thread::Builder::new()
        .name("vectorcraft-concept".into())
        .spawn(move || {
            let [done_now, total_now] = &*counts;
            let report = |done: u64, total: u64| {
                done_now.store(done, Ordering::Relaxed);
                total_now.store(total, Ordering::Relaxed);
                !stop.is_cancelled()
            };
            let made = run.run(&report);
            // The app may have quit, or the run was canceled: nothing to hand it to.
            let _ = tx.send((run, made));
        })
        .map_err(|e| e.to_string())?;
    Ok(Work::Thread(done))
}

/// Whether no canceled run's thread is still going: it has handed back its results, which are
/// dropped, or ended.
fn worker_ended(runs: &mut ConceptRuns) -> bool {
    let ended = runs.stopping.as_ref().is_none_or(|rx| !matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    if ended {
        runs.stopping = None;
    }
    ended
}

/// Cancel: the run stops at its next check (on the web, before its next part), and its results
/// are dropped. A run on a thread is kept track of until its thread ends, and the next Generate
/// waits for that.
pub fn cancel(app: &mut VectorcraftApp) {
    if let Some(r) = app.concept_runs.running.take() {
        r.token.cancel();
        if let Work::Thread(rx) = r.work {
            app.concept_runs.stopping = Some(rx);
        }
        clear_running_status(app);
    }
}

/// `ui.conceptVector.generate`, the panel's Generate: makes the ticked styles of the selection
/// with the panel's Detail → `{running: true}` while they are made off the UI thread (or one part
/// a frame on the web), else `{running: false, job}` with the job shown.
pub fn generate_run(app: &mut VectorcraftApp) -> Result<Value, String> {
    generate(app)?;
    Ok(if app.concept_runs.busy() { json!({ "running": true }) } else { json!({ "running": false, "job": app.concept_runs.job() }) })
}

/// `ui.conceptVector.cancel`, the panel's Cancel: stops the styles being made, and says so in the
/// status bar → `{canceled: 0 or 1}`.
pub fn cancel_run(app: &mut VectorcraftApp) -> Value {
    if !app.concept_runs.busy() {
        return json!({ "canceled": 0 });
    }
    cancel(app);
    app.status(vectorcraft_engine::EngineError::Cancelled.to_string());
    json!({ "canceled": 1 })
}

/// Each frame: makes the next part of a run made one part a frame, and keeps a finished run's
/// results as a job and shows it. Not while a dialog or an interaction is open, as
/// [`crate::trace_runs::poll`].
pub fn poll(app: &mut VectorcraftApp) {
    if app.asking_dialog_open() || app.session.in_interaction() {
        return;
    }
    // A run waiting for a canceled run's thread starts once that thread has ended.
    if matches!(app.concept_runs.running.as_ref().map(|r| &r.work), Some(Work::Queued(_))) {
        if !worker_ended(&mut app.concept_runs) {
            return;
        }
        let Some(Running { token, steps, work: Work::Queued(run) }) = app.concept_runs.running.take() else { return };
        match spawn(*run, &token, &steps) {
            Ok(work) => app.concept_runs.running = Some(Running { token, steps, work }),
            Err(e) => app.status(e),
        }
        return;
    }
    let Some(r) = app.concept_runs.running.as_mut() else { return };
    let ended = match &mut r.work {
        Work::Thread(_) | Work::Queued(_) => None,
        Work::Frames(run, made) => {
            let stop = r.token.clone();
            match run.run_part(made, &|_, _| !stop.is_cancelled()) {
                Ok(false) => {
                    r.steps[0].store(made.styles_done() as u64, Ordering::Relaxed);
                    if let Some(ctx) = &app.ui_ctx {
                        ctx.request_repaint();
                    }
                    return;
                }
                Ok(true) => Some(Ok(())),
                Err(e) => Some(Err(e)),
            }
        }
    };
    let received = match (&ended, &r.work) {
        (None, Work::Thread(rx)) => match rx.try_recv() {
            Ok(done) => Some(done),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        },
        _ => None,
    };
    let Some(r) = app.concept_runs.running.take() else { return };
    let done = match (ended, r.work) {
        (Some(end), Work::Frames(run, made)) => Some((*run, end.map(|()| made.made()))),
        _ => received,
    };
    finish(app, &r.token, done);
}

/// Keeps a run's results `done` as a job and shows it; else why there are none, in the status bar.
/// Nothing when `token` was canceled.
fn finish(app: &mut VectorcraftApp, token: &CancelToken, done: Option<Done>) {
    clear_running_status(app);
    if token.is_cancelled() {
        return;
    }
    match done {
        // Nothing is kept or shown when the run's document has closed.
        Some((run, Ok(made))) => {
            if let Some(v) = run.finish(&mut app.session, made) {
                show_job(app, &v);
            }
        }
        Some((_, Err(e))) => app.status(provider_error(e).to_string()),
        None => app.status("Concept to Vector stopped: its thread ended without results (please report this bug)"),
    }
}

/// Shows the variations of `job` (a job as `conceptVector.generate` returns it), every one ticked,
/// each named as the job names its style: by the name its provider gives the style.
fn show_job(app: &mut VectorcraftApp, job: &Value) {
    let Some(id) = job["job"].as_u64() else { return };
    let Some(doc) = app.session.concept_job_doc(id) else { return };
    let Some(made_in) = app.session.concept_job_cms(id) else { return };
    let Some((variations, (w, h))) = app.session.concept_variations(id) else { return };
    let listed = job["variations"].as_array().map(Vec::as_slice).unwrap_or_default();
    let label_of = |style: &str| listed.iter().find(|v| v["style"] == style).and_then(|v| v["label"].as_str());
    let previews: Vec<Preview> = variations
        .iter()
        .map(|v| {
            let label = label_of(&v.style).map_or_else(|| v.style.clone(), str::to_string);
            let drawn = cms::with_active(Arc::clone(&made_in), || preview(v, label, (w, h)));
            Preview { key: preview_key(id, &v.style), ..drawn }
        })
        .collect();
    let picked = previews.iter().map(|p| p.style.clone()).collect();
    app.concept_runs.shown = Some(Shown { job: id, doc, previews, picked });
}

/// The key a preview of `style` in job `job` is stored under as a picture.
fn preview_key(job: u64, style: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ("concept-vector", job, style).hash(&mut h);
    h.finish()
}

/// A preview's width in points, `height` high, for an image `aspect` wide per unit high.
fn preview_width(aspect: f32, height: f32) -> f32 {
    (height * aspect).clamp(height * 0.4, height * 2.5)
}

/// The box an image `aspect` wide per unit high takes inside `inner`: as large as fits, centered,
/// so a preview whose width [`preview_width`] clamps keeps the image's proportions.
fn art_rect(inner: Rect, aspect: f32) -> Rect {
    let size = vec2(inner.width().min(inner.height() * aspect), inner.height().min(inner.width() / aspect));
    Rect::from_center_size(inner.center(), size)
}

/// The size in pixels of the fills of a preview of an image `aspect` wide per unit high: its
/// [`art_rect`] inside the 4 pt margin, at [`PREVIEW_SCALE`].
fn image_size(aspect: f32) -> [usize; 2] {
    let inner = Rect::from_min_size(Pos2::ZERO, vec2(preview_width(aspect, PREVIEW_H), PREVIEW_H)).shrink(4.0);
    let art = art_rect(inner, aspect);
    let px = |pt: f32| (pt * PREVIEW_SCALE).round().max(1.0) as usize;
    [px(art.width()), px(art.height())]
}

/// Paints `rings` (polylines in 0..1 of the image's box, each closed, nonzero winding) in `color`
/// over `img`, antialiased with four samples a pixel high.
fn fill_rings(img: &mut egui::ColorImage, rings: &[Vec<Pos2>], color: Color32) {
    const SUB: usize = 4;
    let [w, h] = img.size;
    let (sx, sy) = (w as f32, h as f32);
    let mut edges: Vec<(f32, f32, f32, f32)> = vec![];
    for ring in rings {
        for (a, b) in ring.iter().zip(ring.iter().skip(1).chain(ring.first())) {
            edges.push((a.x * sx, a.y * sy, b.x * sx, b.y * sy));
        }
    }
    let top = edges.iter().map(|e| e.1.min(e.3)).fold(f32::INFINITY, f32::min);
    let bottom = edges.iter().map(|e| e.1.max(e.3)).fold(f32::NEG_INFINITY, f32::max);
    let left = edges.iter().map(|e| e.0.min(e.2)).fold(f32::INFINITY, f32::min);
    let right = edges.iter().map(|e| e.0.max(e.2)).fold(f32::NEG_INFINITY, f32::max);
    if !(top.is_finite() && bottom.is_finite() && left.is_finite() && right.is_finite()) {
        return;
    }
    let (y0, y1) = (top.floor().clamp(0.0, sy) as usize, bottom.ceil().clamp(0.0, sy) as usize);
    // Only the columns the rings reach: `cover[i]` is column `c0 + i`.
    let (c0, c1) = (left.floor().clamp(0.0, sx) as usize, right.ceil().clamp(0.0, sx) as usize);
    let mut cover = vec![0f32; c1.saturating_sub(c0)];
    let mut xs: Vec<(f32, i32)> = vec![];
    // Each sample row looks only at the edges that reach it: the edges in order of their tops are
    // taken in as the rows reach them, and dropped once the rows pass their bottoms.
    edges.sort_by(|a, b| a.1.min(a.3).total_cmp(&b.1.min(b.3)));
    let (mut next, mut active) = (0, Vec::<(f32, f32, f32, f32)>::new());
    for row in y0..y1 {
        cover.fill(0.0);
        for k in 0..SUB {
            let y = row as f32 + (k as f32 + 0.5) / SUB as f32;
            while let Some(&e) = edges.get(next).filter(|e| e.1.min(e.3) <= y) {
                active.push(e);
                next += 1;
            }
            active.retain(|e| e.1.max(e.3) > y);
            xs.clear();
            for &(x0, ya, x1, yb) in &active {
                if (ya <= y) != (yb <= y) {
                    xs.push((x0 + (y - ya) / (yb - ya) * (x1 - x0), if yb > ya { 1 } else { -1 }));
                }
            }
            xs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut wind = 0;
            for pair in xs.windows(2) {
                wind += pair[0].1;
                let (a, b) = (pair[0].0.max(0.0), pair[1].0.min(sx));
                if wind == 0 || b <= a {
                    continue;
                }
                let (start, end) = ((a.floor() as usize).saturating_sub(c0), (b.ceil() as usize).min(c1).saturating_sub(c0));
                for (i, c) in cover.iter_mut().enumerate().take(end).skip(start) {
                    let px = (c0 + i) as f32;
                    *c += (b.min(px + 1.0) - a.max(px)).max(0.0) / SUB as f32;
                }
            }
        }
        for (i, c) in cover.iter().enumerate().filter(|(_, c)| **c > 0.0) {
            let px = c0 + i;
            let a = c.min(1.0);
            let mix = |s: u8, t: u8| (f32::from(t) * a + f32::from(s) * (1.0 - a)).round() as u8;
            if let Some(d) = img.pixels.get_mut(row * w + px) {
                *d = Color32::from_rgb(mix(d.r(), color.r()), mix(d.g(), color.g()), mix(d.b(), color.b()));
            }
        }
    }
}

/// Paints `rings` (polylines in 0..1 of the image's box) stroked `width` pixels wide in `color`
/// over `img`: each segment as a rectangle, with a disc at each point for round joins and caps
/// once the stroke is wide enough for them to show. With `square_caps`, an open line has no disc
/// at its ends, and its end segments reach half the width past them.
fn stroke_rings(img: &mut egui::ColorImage, rings: &[Vec<Pos2>], width: f32, color: Color32, square_caps: bool) {
    let (sx, sy) = (img.size[0] as f32, img.size[1] as f32);
    let r = width / 2.0;
    let unit = |p: Pos2| Pos2::new(p.x / sx, p.y / sy);
    for ring in rings {
        let pts: Vec<Pos2> = ring.iter().map(|q| Pos2::new(q.x * sx, q.y * sy)).collect();
        let last = pts.len().saturating_sub(1);
        let square = square_caps && pts.len() > 1 && pts.first() != pts.last();
        for (k, a) in pts.iter().enumerate() {
            if r > 0.75 && !(square && (k == 0 || k == last)) {
                let disc: Vec<Pos2> = (0..8)
                    .map(|i| {
                        let t = i as f32 * std::f32::consts::TAU / 8.0;
                        unit(*a + vec2(t.cos(), t.sin()) * r)
                    })
                    .collect();
                fill_rings(img, &[disc], color);
            }
            let Some(b) = pts.get(k + 1) else { continue };
            let d = *b - *a;
            let len = d.length();
            if len > 0.0 {
                let n = vec2(-d.y, d.x) * (r / len);
                let along = d * (r / len);
                let a = if square && k == 0 { *a - along } else { *a };
                let b = if square && k + 1 == last { *b + along } else { *b };
                fill_rings(img, &[vec![unit(a + n), unit(b + n), unit(b - n), unit(a - n)]], color);
            }
        }
    }
}

/// `path`'s elements, made as they are taken, so that taking the first few of a long path does
/// not convert the rest.
fn elements(path: &craft_geom::PathData) -> impl Iterator<Item = craft_geom::PathEl> + '_ {
    use craft_geom::PathEl;
    path.subpaths.iter().filter_map(|sp| sp.anchors.first().map(|first| (sp, first.p))).flat_map(|(sp, start)| {
        let segments = (0..sp.segment_count()).map(move |i| {
            let c = sp.segment(i);
            if sp.segment_is_line(i) { PathEl::LineTo(c.p3) } else { PathEl::CurveTo(c.p1, c.p2, c.p3) }
        });
        std::iter::once(PathEl::MoveTo(start)).chain(segments).chain(sp.closed.then_some(PathEl::ClosePath))
    })
}

/// `els` until no point is `left` to take, checked as each element is taken; a closing element
/// still closes its ring.
fn within_budget<'a>(
    els: impl Iterator<Item = craft_geom::PathEl> + 'a,
    left: &'a std::cell::Cell<usize>,
) -> impl Iterator<Item = craft_geom::PathEl> + 'a {
    els.take_while(move |el| left.get() > 0 || matches!(el, craft_geom::PathEl::ClosePath))
}

/// How many elements [`elements`] makes of `path`.
fn element_count(path: &craft_geom::PathData) -> usize {
    path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).map(|sp| 1 + sp.segment_count() + usize::from(sp.closed)).sum()
}

/// Variation `v` of an image `size` pixels big: its paths painted in order, each path's fill and
/// then its stroke, stopping after [`PREVIEW_POINTS`] points in all, and whether that left part of
/// it out ([`Preview::cut`]). Working RGB colors ([`Variation::working_rgb`]) are shown through the
/// active color settings.
fn preview(v: &Variation, label: String, size: (u32, u32)) -> Preview {
    let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    let aspect = (w / h) as f32;
    let mut image = egui::ColorImage::filled(image_size(aspect), PAPER);
    let left = std::cell::Cell::new(PREVIEW_POINTS);
    let at = |q: craft_geom::Point| Pos2::new((q.x / w) as f32, (q.y / h) as f32);
    let working = v.working_rgb.then(cms::active);
    let rgb = |c: [u8; 3]| {
        let [r, g, b] = working.as_ref().map_or(c, |cms| {
            let shown = cms.rgb_to_srgb(c.map(|v| f32::from(v) / 255.0));
            shown.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
        });
        Color32::from_rgb(r, g, b)
    };
    let cut = std::cell::Cell::new(false);
    for p in &v.paths {
        if left.get() == 0 {
            cut.set(true);
            break;
        }
        let mut rings: Vec<Vec<Pos2>> = vec![];
        let mut ring: Vec<Pos2> = vec![];
        let taken = std::cell::Cell::new(0usize);
        // Counted after `within_budget`, so the element it stops at is not counted as drawn.
        let els = within_budget(elements(&p.path), &left).inspect(|_| taken.set(taken.get() + 1));
        // `flatten` takes an element only after the points of the one before, and makes a bounded
        // number of each curve, so the elements past the points left are neither made nor flattened.
        craft_geom::flatten(els, (w.max(h) / 400.0).max(0.25), |el| {
            let q = match el {
                craft_geom::PathEl::MoveTo(q) => {
                    if ring.len() > 1 {
                        rings.push(std::mem::take(&mut ring));
                    }
                    ring.clear();
                    q
                }
                craft_geom::PathEl::LineTo(q) => q,
                craft_geom::PathEl::ClosePath => {
                    if let Some(first) = ring.first().copied() {
                        ring.push(first);
                    }
                    if ring.len() > 1 {
                        rings.push(std::mem::take(&mut ring));
                    }
                    ring.clear();
                    return;
                }
                _ => return,
            };
            if left.get() > 0 {
                left.set(left.get() - 1);
                ring.push(at(q));
            } else {
                cut.set(true);
            }
        });
        if taken.get() < element_count(&p.path) {
            cut.set(true);
        }
        if ring.len() > 1 {
            rings.push(ring);
        }
        if let Some(c) = p.fill {
            fill_rings(&mut image, &rings, rgb(c));
        }
        if let Some((c, width)) = p.stroke {
            // To scale with the image, and at least MIN_STROKE points.
            let px = ((width / w) as f32 * image.size[0] as f32).max(MIN_STROKE * PREVIEW_SCALE);
            stroke_rings(&mut image, &rings, px, rgb(c), p.square_caps);
        }
    }
    Preview { style: v.style.clone(), label, aspect, image, key: 0, warnings: v.warnings.clone(), cut: cut.get() }
}

/// Insert Selected: the ticked variations go to the right of the image, as one undo step.
pub fn insert(app: &mut VectorcraftApp) -> Result<Value, String> {
    let Some(shown) = &app.concept_runs.shown else { return Err("`job` must be a job number from conceptVector.generate".into()) };
    let p = json!({ "job": shown.job, "variations": shown.picked });
    app.run("conceptVector.insert", p)
}

/// A style's name as shown: translated as Image Trace's preset of that name where the catalog has
/// one (the Outline style is not the Outline view), as any other string else.
fn style_name(label: &str) -> &str {
    crate::i18n::tr_ctx(crate::i18n::current(), "imageTrace", label)
}

/// Draws preview `p` as a large thumbnail at the image's proportions, named for a screen reader by
/// its style.
fn draw_preview(ui: &mut Ui, p: &Preview) {
    let image = || p.image.clone();
    Picture::new(style_name(&p.label).to_string(), p.key, image)
        .aspect(ThumbAspect::from_ratio(p.aspect))
        .extent(PictureSize::Thumb(ThumbSize::Large))
        .show(ui);
}

/// The panel: the provider's note, a check box for each style (at most [`MAX_STYLES`] ticked),
/// Detail, the prompt field the built-in provider leaves disabled, then Generate (`ui.conceptVector.generate`)
/// or, while styles are made, their progress and Cancel (`ui.conceptVector.cancel`), and the results.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    Text::new(tl!("Offline Image Trace styles, made on this computer")).shade(Shade::Muted).show(ui);
    let ready = eligible(app);
    let count = app.concept_runs.styles.len();
    Field::new(tl!("Styles")).show(ui, |ui, _| {
        Text::new(format!("{count} / {MAX_STYLES}")).show(ui);
    });
    let mut toggled = None;
    halves(ui, "concept-styles", |ui| {
        for s in &offline::STYLES {
            let on = app.concept_runs.styles.iter().any(|id| id == s.id);
            let allowed = on || count < MAX_STYLES;
            let picked = Checkbox::new(Bind::given(on)).label(style_name(s.label)).id_salt(("concept-style", s.id)).enabled(allowed).show(ui);
            if let Some(next) = picked.value().copied().filter(|next| *next != on) {
                toggled = Some((s.id, next));
            }
        }
    });
    if let Some((id, on)) = toggled {
        let styles = &mut app.concept_runs.styles;
        styles.retain(|s| s != id);
        if on {
            styles.push(id.to_string());
            // In the provider's order.
            styles.sort_by_key(|s| offline::STYLES.iter().position(|st| st.id == s));
        }
    }
    let detail = f64::from(app.concept_runs.detail);
    let edited = Field::new(tl!("Detail"))
        .show(ui, |ui, _| {
            SliderField::new(tl!("Detail"), Bind::given(detail), 0.0..=100.0).layout(SliderFieldLayout::Inline).step(1.0).show(ui).value().copied()
        })
        .inner
        .flatten();
    if let Some(v) = edited.filter(|v| *v != detail) {
        app.concept_runs.detail = v.round().clamp(0.0, 100.0) as u8;
    }
    TextField::new(tl!("Offline styles do not use prompts"), Bind::given(Mixed::Same(String::new())))
        .placeholder(tl!("Offline styles do not use prompts"))
        .enabled(false)
        .show(ui);
    if let Some(r) = &app.concept_runs.running {
        let (done, total) = (r.steps[0].load(Ordering::Relaxed), r.steps[1].load(Ordering::Relaxed));
        let frac = if total > 0 { done.min(total) as f32 / total as f32 } else { 0.0 };
        Progress::new(frac).label(tl!("Making the Concept to Vector styles")).show(ui);
        if Button::new(tl!("Cancel")).show(ui).clicked()
            && let Err(e) = app.run(CANCEL, json!({}))
        {
            app.status(e);
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    } else {
        let can = ready.is_ok() && count > 0;
        if Button::new(tl!("Generate")).enabled(can).show(ui).clicked()
            && let Err(e) = app.run(GENERATE, json!({}))
        {
            app.status(e);
        }
    }
    if let Err(why) = &ready {
        Text::new(crate::i18n::msg(why).to_string()).shade(Shade::Muted).show(ui);
    }
    show_results(app, ui);
}

/// The comparison strip of the job shown, with a tick on each and Insert Selected, while the
/// document it was made in is the active one. Nothing, and the job is no longer shown, once the
/// session has dropped it (its document closed).
fn show_results(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.concept_runs.job().is_some_and(|job| app.session.concept_variations(job).is_none()) {
        app.concept_runs.shown = None;
    }
    let active = app.session.active().map(|d| d.uid);
    let Some(Shown { previews, picked, doc, .. }) = &mut app.concept_runs.shown else { return };
    if active != Some(*doc) {
        return;
    }
    Divider::horizontal().show(ui);
    let mut toggled = None;
    Row::new().wrap(true).show(ui, |ui, _| {
        for p in previews.iter() {
            Stack::new().id_salt(("concept-result", &p.style)).show(ui, |ui, _| {
                draw_preview(ui, p);
                let on = picked.contains(&p.style);
                let out = Checkbox::new(Bind::given(on)).label(style_name(&p.label).to_string()).id_salt(("concept-pick", &p.style)).show(ui);
                if let Some(next) = out.value().copied().filter(|next| *next != on) {
                    toggled = Some((p.style.clone(), next));
                }
                if p.cut {
                    Text::new(tl!("The preview leaves out part of this style")).shade(Shade::Muted).show(ui);
                }
                for w in &p.warnings {
                    Text::new(w.clone()).shade(Shade::Muted).show(ui);
                }
            });
        }
    });
    if let Some((style, on)) = toggled {
        picked.retain(|s| *s != style);
        if on {
            picked.push(style);
        }
    }
    let any = !picked.is_empty();
    if Button::new(tl!("Insert Selected")).enabled(any).show(ui).clicked()
        && let Err(e) = insert(app)
    {
        app.status(e);
    }
}

#[cfg(test)]
mod tests;
