//! Live-effect plug-ins: a plug-in of kind `effect` rewrites one object's geometry each time it is
//! drawn, from its appearance stack (an `Effect` record with id `plugin.<plug-in id>`).
//!
//! The plug-in is given the geometry and, read only, the object's fills and strokes as a filter
//! sees them ([`Paints`]): an effect can draw as wide as the stroke it sits on, or tell its fills
//! apart, without asking for them again as parameters.
//!
//! An effect whose manifest declares `"paintOutput": true` returns painted pieces instead
//! ([`apply_painted`], [`crate::painted`]): each is drawn by itself with paints of its own.
//!
//! Besides geometry, or instead of it, an effect that returns geometry may return an [`Overlay`]:
//! lines the canvas shows above the artwork and nothing else draws. The canvas shows those of the
//! runs drawing made, from the cache ([`cached`]), and never runs a plug-in for them.
//!
//! Drawing evaluates effects often (every frame, hit tests, bounds), so results are cached by
//! plug-in installation, parameters, input geometry and paints: the plug-in runs again only when
//! one of them changes. Failures are cached too (the geometry is then drawn unchanged) and
//! reported by [`last_error`]. The swatches and patterns a painted result names are checked
//! against the document each time it is used. While a document is drawn on screen, its first view
//! shares a time budget and stages without a result are deferred ([`crate::deferred`]). The cache
//! starts over when it holds a few hundred results. Past overlays of a few million points in all,
//! it lets the oldest results with an overlay go and keeps the others ([`cache_generation`] tells
//! when it changes).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use craft_geom::{FillRule, PathData, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::open_fills::is_open_row;
use vectorcraft_doc::{Appearance, AppearanceItem, Document};

use crate::deferred::{Allowance, Reason, Stage};
use crate::gradients::GivenGradients;
use crate::objects::{declined, decode_value, output_geometry, paint_lists};
pub use crate::overlay::Overlay;
use crate::painted::{self, Piece, Scope};
use crate::{Error, Kind, Limits, Result, registry};

/// The effect id prefix of live-effect plug-ins: `plugin.<plug-in id>`.
pub const PREFIX: &str = crate::PREFIX;

/// Wall-clock budget of one live-effect run (drawing waits for it), in milliseconds.
pub const WALL_TIME_MS: u64 = 5_000;

/// Cached results kept before the cache starts over.
const CACHE_SIZE: usize = 512;
/// Anchors the cached inputs and results may hold together before the cache starts over (about
/// 50 MB). A plug-in can return far more than it was given, so a count of results alone let a few
/// hundred small inputs keep gigabytes. A result past a quarter of this isn't kept.
const CACHE_ANCHORS: usize = 1 << 20;

/// Overlay points the cached results hold in all: four overlays as large as one may be. Past them,
/// the oldest results with an overlay go, and results without one stay ([`Cache::keep`]).
const CACHE_POINTS: usize = 4 * crate::overlay::MAX_POINTS;

/// The plug-in id of effect id `id` (`plugin.<id>`).
pub fn plugin_id(effect_id: &str) -> Option<&str> {
    effect_id.strip_prefix(PREFIX)
}

/// The effect id of plug-in `id`.
pub fn effect_id(plugin_id: &str) -> String {
    format!("{PREFIX}{plugin_id}")
}

/// Does Safe Mode skip effect `effect_id` (a plug-in effect while Safe Mode is on)? Its object then
/// draws its geometry without it, and keeps the effect.
pub fn skipped(effect_id: &str) -> bool {
    plugin_id(effect_id).is_some() && crate::safe_mode::active()
}

/// An installed live-effect plug-in by its effect id.
pub fn installed(effect_id: &str) -> Option<std::sync::Arc<crate::Plugin>> {
    registry::get(plugin_id(effect_id)?).filter(|p| p.manifest().kind == Kind::Effect)
}

/// Is a live-effect plug-in installed? The answer stands until [`registry::revision`] changes.
pub fn any_installed() -> bool {
    registry::any(|p| p.manifest().kind == Kind::Effect)
}

/// What a live effect is given besides its geometry: the object's appearance and where in it the
/// effect sits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Paints<'a> {
    /// The object's fills and strokes (`None`: an object without, given as empty lists).
    pub appearance: Option<&'a Appearance>,
    /// The index in `appearance.items` of the fill or stroke whose own effects hold this one;
    /// `None`: one of the object's effects.
    pub item: Option<usize>,
    /// The object and the effect's place in its list, which a deferred stage is listed by
    /// ([`crate::deferred`]); `None`: not known, listed as object 0.
    pub at: Option<Stage>,
}

/// [`Paints`] as the plug-in is given them: the input object's `fills` and `strokes`, and
/// `_context.item`.
struct Given {
    fills: Vec<Value>,
    strokes: Vec<Value>,
    item: Value,
    /// The settings of the gradients of `fills` and `strokes`, which a painted result may return
    /// past the ranges it is checked against.
    gradients: GivenGradients,
}

impl Paints<'_> {
    /// What the plug-in is given: `item` is `"object"`, or `{"fill": i}` / `{"stroke": i}` with `i`
    /// counting the object's fills or strokes from the bottom.
    fn given(&self) -> Given {
        let Some(ap) = self.appearance else {
            return Given { fills: Vec::new(), strokes: Vec::new(), item: json!("object"), gradients: GivenGradients::default() };
        };
        let (fills, strokes) = paint_lists(ap);
        let at = self.item.and_then(|i| Some((ap.items.get(i)?, ap.items.get(..i)?)));
        let item = match at {
            Some((AppearanceItem::Fill(_), below)) => json!({"fill": below.iter().filter(|i| i.is_fill() && !is_open_row(i)).count()}),
            Some((AppearanceItem::Stroke(_), below)) => json!({"stroke": below.iter().filter(|i| !i.is_fill()).count()}),
            None => json!("object"),
        };
        Given { fills, strokes, item, gradients: GivenGradients::of(ap.items.iter().map(AppearanceItem::paint)) }
    }

    /// Where the effect sits: what the pieces of an effect that declares `paintOutput` may paint.
    fn scope(&self) -> Scope {
        match self.appearance.zip(self.item).and_then(|(ap, i)| ap.items.get(i)) {
            Some(AppearanceItem::Fill(_)) => Scope::Fill,
            Some(AppearanceItem::Stroke(_)) => Scope::Stroke,
            None => Scope::Object,
        }
    }
}

#[derive(PartialEq)]
struct Key {
    serial: u64,
    params: String,
    /// The paints and `_context.item`, as the plug-in is given them.
    paints: String,
    bounds: [u64; 4],
    rule: FillRule,
    path: PathData,
}

impl Key {
    /// The key of a run of `plugin` with its resolved `params` on `path` (whose reference box is
    /// `bounds`), given the paints `given`.
    fn of(plugin: &crate::Plugin, params: &Value, given: &Given, path: &PathData, (bounds, rule): (Rect, FillRule)) -> Self {
        Key {
            serial: plugin.serial(),
            params: params.to_string(),
            paints: json!([given.fills, given.strokes, given.item]).to_string(),
            bounds: [bounds.x0, bounds.y0, bounds.x1, bounds.y1].map(f64::to_bits),
            rule,
            path: path.clone(),
        }
    }

    fn hash64(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.serial, &self.params, &self.paints, self.bounds, self.rule).hash(&mut h);
        for sp in &self.path.subpaths {
            sp.closed.hash(&mut h);
            for a in &sp.anchors {
                for p in [a.p, a.h_in, a.h_out] {
                    (p.x.to_bits(), p.y.to_bits()).hash(&mut h);
                }
            }
        }
        h.finish()
    }
}

/// What one run of a live effect gave: geometry and the overlay shown with it, or the painted
/// pieces of an effect that declares `paintOutput` ([`crate::painted`]).
#[derive(Clone, Debug, PartialEq)]
enum Out {
    Path { path: PathData, overlay: Option<Arc<Overlay>> },
    Pieces(Arc<Vec<Piece>>),
}

impl Out {
    /// The geometry: the path, or every piece's path in order.
    fn geometry(&self) -> PathData {
        match self {
            Out::Path { path, .. } => path.clone(),
            Out::Pieces(pieces) => PathData::new(pieces.iter().flat_map(|p| p.path.subpaths.iter().cloned()).collect()),
        }
    }

    /// The points of its overlay ([`CACHE_POINTS`]).
    fn points(&self) -> usize {
        match self {
            Out::Path { overlay: Some(o), .. } => o.points(),
            _ => 0,
        }
    }
}

/// What drawing made of an object's geometry with a live effect, as the cache keeps it
/// ([`cached`]): its geometry, and the overlay the effect showed with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ran {
    pub path: PathData,
    pub overlay: Option<Arc<Overlay>>,
}

#[derive(Default)]
struct Cache {
    /// Each result, or why the run gave none ([`Reason::Timeout`] or [`Reason::Failed`]), and
    /// when it was kept ([`Cache::kept`]).
    entries: HashMap<u64, (Key, std::result::Result<Out, Reason>, u64)>,
    /// The anchors of the entries' inputs and results ([`CACHE_ANCHORS`]).
    anchors: usize,
    /// The points of the entries' overlays ([`CACHE_POINTS`]).
    points: usize,
    /// Counts the entries kept: the oldest overlays go first.
    kept: u64,
}

impl Cache {
    /// The entry of `key` (whose hash is `h`).
    fn get(&self, h: u64, key: &Key) -> Option<std::result::Result<Out, Reason>> {
        self.entries.get(&h).filter(|(k, ..)| k == key).map(|(_, out, _)| out.clone())
    }

    /// Keeps `out` under `key` (whose hash is `h`), an entry of `size` units ([`weight`]), in place
    /// of what the key held. The cache first starts over when it holds [`CACHE_SIZE`] entries or
    /// `out` would take their units past [`CACHE_ANCHORS`]. When `out`'s overlay would take their
    /// points past `max_points`, the oldest entries with an overlay go until it fits: a large
    /// overlay doesn't make every other effect run again.
    fn keep(&mut self, h: u64, key: Key, out: std::result::Result<Out, Reason>, size: usize, max_points: usize) {
        let points = out.as_ref().map_or(0, Out::points);
        self.remove(h);
        if self.entries.len() >= CACHE_SIZE || self.anchors + size > CACHE_ANCHORS {
            *self = Cache { kept: self.kept, ..Cache::default() };
        }
        if self.points.saturating_add(points) > max_points {
            let mut shown: Vec<(u64, u64)> = self
                .entries
                .iter()
                .filter(|(_, (_, out, _))| out.as_ref().is_ok_and(|o| o.points() > 0))
                .map(|(&h, (.., kept))| (*kept, h))
                .collect();
            shown.sort_unstable();
            for (_, h) in shown {
                if self.points.saturating_add(points) <= max_points {
                    break;
                }
                self.remove(h);
            }
        }
        self.kept += 1;
        self.entries.insert(h, (key, out, self.kept));
        self.anchors += size;
        self.points = self.points.saturating_add(points);
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    /// Lets the entry under hash `h` go, with its units and points.
    fn remove(&mut self, h: u64) {
        if let Some((old, old_out, _)) = self.entries.remove(&h) {
            self.anchors = self.anchors.saturating_sub(weight(&old, old_out.as_ref().ok()));
            self.points = self.points.saturating_sub(old_out.as_ref().map_or(0, Out::points));
        }
    }
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Counts the entries the cache has kept ([`cache_generation`]).
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Changes whenever the cache keeps a result, or starts over: what [`cached`] didn't find may be
/// there now.
pub fn cache_generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Cache units a path takes: its anchors, and one for each subpath's own allocation.
fn anchors(p: &PathData) -> usize {
    p.subpaths.iter().map(|sp| sp.anchors.len() + 1).sum()
}

/// Cache units an entry takes: its input and result paths, the serialized parameters and paints its
/// key owns (one unit per [`CACHE_ANCHORS`]'s 50 bytes an anchor stands for), and one for each
/// paint, gradient stop and freeform point a painted result holds.
fn weight(key: &Key, out: Option<&Out>) -> usize {
    let out = match out {
        None => 0,
        Some(Out::Path { path, .. }) => anchors(path),
        Some(Out::Pieces(pieces)) => pieces.iter().map(|p| anchors(&p.path) + 1).sum::<usize>() + painted::paint_count(pieces),
    };
    anchors(&key.path) + out + (key.params.len() + key.paints.len()) / 50 + 1
}
static ERRORS: Mutex<Option<HashMap<String, Failures>>> = Mutex::new(None);

/// The errors recorded for a live-effect plug-in, one for each kind of outcome that can clear it.
#[derive(Default)]
struct Failures {
    /// From a run of the plug-in.
    run: Option<String>,
    /// From checking the swatches and patterns a painted result names against the document.
    references: Option<String>,
    /// Was the latest failure a refused reference?
    references_latest: bool,
}

/// Which of a plug-in's [`Failures`] an outcome replaces.
#[derive(Clone, Copy)]
enum Origin {
    Run,
    References,
}

/// Where an installation ([`crate::Plugin::serial`]) stands as a live effect in this process.
enum Runs {
    /// Its first run is in progress, or a run that started while a guarded run was in progress:
    /// how many of them are running, whether one has finished (wasn't cancelled), and the launch
    /// marker's entry naming the plug-in until none is running.
    Guarded { running: usize, finished: bool, loading: crate::safe_mode::Loading },
    /// A guarded run finished and none is running: later runs aren't guarded.
    Done,
}

static RUNS: Mutex<Option<HashMap<u64, Runs>>> = Mutex::new(None);

/// A run of `plugin` starts → is it guarded (the launch marker names the plug-in while it runs)?
/// The first run in this process is, and so is every run that starts while a guarded one is still
/// running. Give a guarded run to [`end_run`] when it ends.
fn begin_run(plugin: &crate::Plugin) -> bool {
    let mut runs = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let runs = runs.get_or_insert_with(HashMap::new);
    match runs.get_mut(&plugin.serial()) {
        Some(Runs::Done) => false,
        Some(Runs::Guarded { running, .. }) => {
            *running += 1;
            true
        }
        None => {
            let loading = crate::safe_mode::loading(&crate::safe_mode::Item::of(plugin));
            runs.insert(plugin.serial(), Runs::Guarded { running: 1, finished: false, loading });
            true
        }
    }
}

/// A guarded run of installation `serial` ended; `cancelled`: a drawing stopped it (an export
/// stopped half way), which says nothing about the plug-in. When it was the last guarded run still
/// running, the launch marker stops naming the plug-in, and when none of the guarded runs finished,
/// the next run is guarded as the first.
fn end_run(serial: u64, cancelled: bool) {
    let mut runs = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(runs) = runs.as_mut() else { return };
    let Some(Runs::Guarded { running, finished, .. }) = runs.get_mut(&serial) else { return };
    *running = running.saturating_sub(1);
    *finished |= !cancelled;
    if *running > 0 {
        return;
    }
    let ended = if *finished { runs.insert(serial, Runs::Done) } else { runs.remove(&serial) };
    if let Some(Runs::Guarded { loading, .. }) = ended {
        crate::safe_mode::loaded(loading);
    }
}

/// The last error of live-effect plug-in `id`: the latest failure that still stands. A run that
/// succeeds clears a failed run's error, and a reference check that passes clears a refused
/// reference's.
pub fn last_error(id: &str) -> Option<String> {
    let errors = ERRORS.lock().unwrap_or_else(|e| e.into_inner());
    let failures = errors.as_ref()?.get(id)?;
    let (latest, other) = if failures.references_latest { (&failures.references, &failures.run) } else { (&failures.run, &failures.references) };
    latest.clone().or_else(|| other.clone())
}

/// Records how a run of plug-in `id`, or a check of what its result names, went: a failure as that
/// origin's error (a painted effect's named after the plug-in, [`painted::named`]), a success
/// clearing that origin's error. A run of an effect that paints nothing clears a refused
/// reference's error too.
fn note(id: &str, plugin: &crate::Plugin, origin: Origin, r: std::result::Result<(), &Error>) {
    let message = r.err().map(|e| if plugin.manifest().paint_output { painted::named(&plugin.manifest().name, e) } else { e.to_string() });
    let mut errors = ERRORS.lock().unwrap_or_else(|e| e.into_inner());
    let errors = errors.get_or_insert_with(HashMap::new);
    let failures = errors.entry(id.to_string()).or_default();
    if message.is_some() {
        failures.references_latest = matches!(origin, Origin::References);
    }
    match origin {
        Origin::Run => {
            failures.run = message;
            // Nothing checks the references of an effect that paints nothing, such as one that
            // replaced a painted effect under this id.
            if !plugin.manifest().paint_output {
                failures.references = None;
            }
        }
        Origin::References => failures.references = message,
    }
    if failures.run.is_none() && failures.references.is_none() {
        errors.remove(id);
    }
}

/// Does live-effect plug-in `id` return painted pieces (its manifest declares `paintOutput`)?
pub fn paints_output(id: &str) -> bool {
    registry::get(id).is_some_and(|p| p.manifest().kind == Kind::Effect && p.manifest().paint_output)
}

/// Does live-effect plug-in `id` give the painted pieces it returns an opacity, a blending mode and
/// effects of their own (its manifest declares `appearanceOutput`)?
pub fn returns_looks(id: &str) -> bool {
    registry::get(id).is_some_and(|p| p.manifest().kind == Kind::Effect && p.manifest().appearance_output)
}

/// Runs live-effect plug-in `id` on `path` (whose reference box is `bounds`), of an object painted
/// with `paints`: the new geometry, or `None` when the plug-in isn't installed, isn't an effect,
/// fails, or Safe Mode is on (the caller then keeps the geometry, and the object keeps its effect).
/// For an effect that returns painted pieces, the geometry is every piece's path in order, and
/// `None` when the swatches and patterns they name are refused as [`apply_painted`] refuses them.
pub fn apply(id: &str, params: &Value, path: &PathData, bounds: Rect, rule: FillRule, paints: Paints, doc: Option<&Document>) -> Option<PathData> {
    let at = paints.at;
    let (plugin, out) = evaluate(id, params, path, bounds, rule, paints)?;
    if let Out::Pieces(pieces) = &out {
        references_found(id, &plugin, pieces, doc, at)?;
    }
    Some(out.geometry())
}

/// Does live-effect plug-in `id` return, from the run [`apply`] makes of these inputs, pieces that
/// name a swatch or pattern, so that [`apply`] refuses them without a document? `false` when the run
/// fails.
pub fn needs_document(id: &str, params: &Value, path: &PathData, bounds: Rect, rule: FillRule, paints: Paints) -> bool {
    matches!(evaluate(id, params, path, bounds, rule, paints), Some((_, Out::Pieces(pieces))) if painted::check_references(&pieces, None).is_err())
}

/// Runs live-effect plug-in `id`, which declares `paintOutput`, as [`apply`] does: its painted
/// pieces, each to draw by itself in order with the paints it gives ([`painted::appearance`],
/// [`painted::items`]). Every swatch and pattern the pieces name must be in `doc`; without a
/// document, pieces that name one are refused ([`painted::check_references`]). A paint linked to a
/// global swatch has that swatch's current color, and a gradient stop with process plates the color
/// of its mix. `None` when the plug-in isn't installed, doesn't declare `paintOutput`, fails, or Safe
/// Mode is on; the caller then draws its input unchanged, and [`last_error`] says why a run failed (a
/// refusal for want of a document is not recorded).
pub fn apply_painted(
    id: &str,
    params: &Value,
    path: &PathData,
    bounds: Rect,
    rule: FillRule,
    paints: Paints,
    doc: Option<&Document>,
) -> Option<Arc<Vec<Piece>>> {
    let at = paints.at;
    let (plugin, out) = evaluate(id, params, path, bounds, rule, paints)?;
    let Out::Pieces(pieces) = out else { return None };
    references_found(id, &plugin, &pieces, doc, at)?;
    Some(match doc {
        Some(d) => painted::with_swatch_colors(pieces, d, paints.appearance),
        None => pieces,
    })
}

/// `Some` when every swatch and pattern `pieces` name is in `doc` ([`painted::check_references`]),
/// recording the outcome for [`last_error`] when there is a document. The document's swatches and
/// patterns can change while a result stays cached, so each use checks them. Inside a document's
/// view, a refusal defers stage `at` as failed.
fn references_found(id: &str, plugin: &crate::Plugin, pieces: &[Piece], doc: Option<&Document>, at: Option<Stage>) -> Option<()> {
    let checked = painted::check_references(pieces, doc);
    if doc.is_some() {
        note(id, plugin, Origin::References, checked.as_ref().map(|_| ()));
        if checked.is_err()
            && let Some(v) = crate::deferred::current()
        {
            v.defer(at.unwrap_or_default(), id, Reason::Failed, 0);
        }
    }
    checked.ok()
}

/// Runs plug-in `id` as [`apply`] says, or takes its result from the cache: the plug-in and what
/// it gave. The launch marker names the plug-in during its first run in this process, and until
/// every run that started while it ran has ended too ([`crate::safe_mode::loading`]).
///
/// Inside a document's view ([`crate::deferred`]), a stage without a result is recorded as
/// deferred with the reason, and one with a result is no longer deferred. During the view's
/// budget a run takes at most what is left of it, none starts once it is spent, and a result
/// that comes back after it ran out is not used; neither is cached or reported by
/// [`last_error`]. After the first view, a stage deferred with the same input is not run again.
fn evaluate(id: &str, params: &Value, path: &PathData, bounds: Rect, rule: FillRule, paints: Paints) -> Option<(Arc<crate::Plugin>, Out)> {
    let view = crate::deferred::current();
    let stage = paints.at.unwrap_or_default();
    if let Some(v) = &view {
        v.visit(stage);
    }
    let defer = |reason, key| {
        if let Some(v) = &view {
            v.defer(stage, id, reason, key);
        }
    };
    if crate::safe_mode::active() {
        defer(Reason::SafeMode, 0);
        return None;
    }
    let Some(plugin) = registry::get(id).filter(|p| p.manifest().kind == Kind::Effect) else {
        defer(Reason::Missing, 0);
        return None;
    };
    let Ok(resolved) = plugin.manifest().resolve_params(params) else {
        defer(Reason::Failed, 0);
        return None;
    };
    let resolved = Value::Object(resolved);
    let given = paints.given();
    let key = Key::of(&plugin, &resolved, &given, path, (bounds, rule));
    let h = key.hash64();
    match lookup(h, &key) {
        // A result from the cache counts as a run that gave it.
        Some(Ok(o)) => {
            if let Some(v) = &view {
                v.ran(stage, h);
            }
            return Some((plugin, o));
        }
        // A refresh runs a stage that failed again.
        Some(Err(reason)) if !view.as_ref().is_some_and(|v| v.retries(stage, h)) => {
            defer(reason, h);
            return None;
        }
        _ => {}
    }
    let allowance = match &view {
        Some(v) if v.holds(stage, h) => return None,
        Some(v) => v.allowance(),
        None => Allowance::Unlimited,
    };
    let per_call_ms = WALL_TIME_MS;
    #[cfg(any(test, feature = "test-steady"))]
    let per_call_ms = per_call_ms.max(crate::steady::EFFECT_WALL_TIME_MS);
    let (wall_time_ms, until) = match allowance {
        Allowance::Unlimited => (per_call_ms, None),
        Allowance::Until { ms, until } => {
            #[cfg(any(test, feature = "test-steady"))]
            let ms = view.as_ref().map_or(ms, |v| v.steady_ms(ms));
            (ms.min(per_call_ms), Some(until))
        }
        Allowance::Spent => {
            defer(Reason::Budget, h);
            return None;
        }
    };
    let scope = paints.scope();
    let guarded = begin_run(&plugin);
    let r = run(&plugin, resolved, path, (bounds, rule), given, scope, wall_time_ms);
    let cancelled = matches!(r, Err(Error::Cancelled));
    if guarded {
        end_run(plugin.serial(), cancelled);
    }
    // A drawing that was cancelled says nothing about the plug-in: the next drawing runs it again.
    if cancelled {
        return None;
    }
    let timed_out = matches!(&r, Err(Error::Limit(l)) if l == crate::host::TIME_BUDGET);
    // A run the budget cut short, or whose result came after the budget ran out, says nothing
    // about the plug-in either: the stage waits for a later run.
    let late = until.is_some_and(|u| view.as_ref().is_some_and(|v| v.passed(u)));
    if (timed_out && wall_time_ms < per_call_ms) || late {
        defer(Reason::Budget, h);
        return None;
    }
    note(id, &plugin, Origin::Run, r.as_ref().map(|_| ()));
    let out = r.map_err(|_| if timed_out { Reason::Timeout } else { Reason::Failed });
    match &out {
        Ok(_) => {
            if let Some(v) = &view {
                v.ran(stage, h);
            }
            crate::deferred::resolved(h);
        }
        Err(reason) => defer(*reason, h),
    }
    let size = weight(&key, out.as_ref().ok());
    if size > CACHE_ANCHORS / 4 {
        return out.ok().map(|o| (plugin, o));
    }
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Cache::default).keep(h, key, out.clone(), size, CACHE_POINTS);
    out.ok().map(|o| (plugin, o))
}

/// The cache's entry of `key` (whose hash is `h`).
fn lookup(h: u64, key: &Key) -> Option<std::result::Result<Out, Reason>> {
    CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref()?.get(h, key)
}

/// What drawing made of `path` with live-effect plug-in `id` (the run [`apply`] used), from the
/// cache alone: this never runs the plug-in, and leaves a document view's deferred stages
/// ([`crate::deferred`]) as they are. One that isn't installed, isn't an effect, refuses `params`,
/// failed or is skipped in Safe Mode leaves the geometry as it is and shows nothing, and a painted
/// effect's result gives its pieces' geometry and shows nothing. `None` when it hasn't run on these
/// inputs, or the cache has let the result go since.
pub fn cached(id: &str, params: &Value, path: &PathData, bounds: Rect, rule: FillRule, paints: Paints) -> Option<Ran> {
    let unchanged = || Ran { path: path.clone(), overlay: None };
    if crate::safe_mode::active() {
        return Some(unchanged());
    }
    let Some(plugin) = registry::get(id).filter(|p| p.manifest().kind == Kind::Effect) else { return Some(unchanged()) };
    let Ok(resolved) = plugin.manifest().resolve_params(params) else { return Some(unchanged()) };
    let key = Key::of(&plugin, &Value::Object(resolved), &paints.given(), path, (bounds, rule));
    Some(match lookup(key.hash64(), &key)? {
        Ok(Out::Path { path, overlay }) => Ran { path, overlay },
        Ok(pieces) => Ran { path: pieces.geometry(), overlay: None },
        Err(_) => unchanged(),
    })
}

/// One run of `plugin` on `path` (reference box and fill rule `(bounds, rule)`), with the object's
/// paints as `given`, stopped after `wall_time_ms`: geometry, or for an effect that declares
/// `paintOutput` its pieces, checked for an effect in `scope`.
fn run(
    plugin: &crate::Plugin,
    mut params: Value,
    path: &PathData,
    (bounds, rule): (Rect, FillRule),
    given: Given,
    scope: Scope,
    wall_time_ms: u64,
) -> Result<Out> {
    let b = json!([bounds.x0, bounds.y0, bounds.x1, bounds.y1]);
    params["_context"] = json!({"mode": "effect", "bounds": b, "item": given.item});
    let rule_name = match rule {
        FillRule::NonZero => "nonzero",
        FillRule::EvenOdd => "evenodd",
    };
    let input =
        json!({"objects": [{"type": "path", "path": path, "fillRule": rule_name, "bounds": b, "fills": given.fills, "strokes": given.strokes}]});
    let (input, params) = (serde_json::to_vec(&input), serde_json::to_vec(&params));
    let (Ok(input), Ok(params)) = (input, params) else { return Err(Error::Params("can't encode the input".into())) };
    let limits = Limits { wall_time_ms, ..plugin.limits().clone() };
    #[cfg(test)]
    tests::RUNS_STARTED.with(|n| n.set(n.get() + 1));
    let output = plugin.run_limited(&input, &params, &limits)?;
    if plugin.manifest().paint_output {
        let looks = plugin.manifest().appearance_output.then(painted::effect_check);
        return Ok(Out::Pieces(Arc::new(painted::decode_with(&output, scope, rule, looks, &given.gradients)?)));
    }
    read(&output, path, plugin.manifest().api)
}

/// The output of a live effect at API level `api`: `{"objects": [...], "overlay"?: …}`, or an
/// overlay alone, which leaves the geometry (`input`) as it is ([`Overlay::from_output`]).
fn read(bytes: &[u8], input: &PathData, api: u32) -> Result<Out> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| Error::Output(format!("not JSON: {e}")))?;
    if let Some(e) = declined(&v) {
        return Err(e);
    }
    let overlay = Overlay::from_output(&v, api)?.map(Arc::new);
    let path = match (v.get("objects").filter(|o| !o.is_null()), &overlay) {
        (None, Some(_)) => input.clone(),
        _ => output_geometry(decode_value(&v)?),
    };
    Ok(Out::Path { path, overlay })
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, SubPath};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{FillLayer, StrokeLayer};

    use super::*;
    use crate::steady::{EFFECT_WALL_TIME_MS, OPENING_BUDGET_MS, with_time_passed};

    thread_local! {
        /// How many plug-in runs this thread started ([`run`]).
        pub(super) static RUNS_STARTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Fills and strokes come in paint order, and the item an effect sits on is counted among the
    /// fills or among the strokes.
    #[test]
    fn the_paints_and_the_item_given() {
        let fill = |c| AppearanceItem::Fill(FillLayer::new(Paint::solid(c)));
        let stroke = |w| AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), w));
        let ap = Appearance { items: vec![fill(Color::WHITE), stroke(2.0), fill(Color::BLACK), stroke(5.0)], ..Appearance::default() };
        let given = |item| Paints { appearance: Some(&ap), item, at: None }.given();
        let g = given(None);
        assert_eq!((g.fills.len(), g.strokes.len(), &g.item), (2, 2, &json!("object")));
        assert_eq!(g.strokes.iter().map(|s| s["width"].clone()).collect::<Vec<_>>(), [json!(2.0), json!(5.0)]);
        assert_eq!(g.fills[0], serde_json::to_value(Paint::solid(Color::WHITE)).unwrap());
        assert_eq!(given(Some(3)).item, json!({"stroke": 1}));
        assert_eq!(given(Some(2)).item, json!({"fill": 1}));
        assert_eq!(given(Some(0)).item, json!({"fill": 0}));
        assert_eq!(given(Some(9)).item, json!("object"), "no such item");
        let none = Paints::default().given();
        assert_eq!((none.fills, none.strokes, none.item), (vec![], vec![], json!("object")));
    }

    /// A result taken from the cache passes its reference check without clearing the error of a
    /// failed run, and the next run that succeeds clears that error.
    #[test]
    fn a_passed_reference_check_keeps_a_failed_run_s_error() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.lasterror";
        let manifest = format!(r#"{{"id":"{ID}","name":"Test","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
        // Traps on a long input.
        let first = "(if (i32.gt_u (local.get $il) (i32.const 4096)) (then unreachable))";
        let src = crate::wat::with_imports(&manifest, "", first, r#"{"objects":[]}"#);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let doc = Document::new(100.0, 100.0);
        let line = |n: usize| PathData::single(SubPath::polyline(&(0..n).map(|i| Point::new(i as f64, 0.0)).collect::<Vec<_>>(), false));
        let draw =
            |path: &PathData| apply_painted(ID, &json!({}), path, Rect::new(0.0, 0.0, 1.0, 1.0), FillRule::NonZero, Paints::default(), Some(&doc));
        let short = line(2);
        assert!(draw(&short).is_some());
        assert_eq!(last_error(ID), None);
        assert!(draw(&line(1000)).is_none());
        let failed = last_error(ID).unwrap();
        assert!(draw(&short).is_some(), "from the cache");
        assert_eq!(last_error(ID), Some(failed));
        assert!(draw(&line(3)).is_some(), "a new run");
        assert_eq!(last_error(ID), None);
        registry::remove(ID);
    }

    /// With a refused reference and a failed run both standing, the latest of the two is reported.
    #[test]
    fn the_latest_of_a_refused_reference_and_a_failed_run_is_reported() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.latesterror";
        let manifest = format!(r#"{{"id":"{ID}","name":"Test","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
        let mut fill = serde_json::to_value(Paint::solid(Color::WHITE)).unwrap();
        fill["swatch"] = json!("Missing");
        let square = PathData::single(SubPath::polyline(&[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)].map(|(x, y)| Point::new(x, y)), true));
        let output = json!({"objects": [{"path": square, "fills": [fill]}]}).to_string();
        // Traps on a long input.
        let first = "(if (i32.gt_u (local.get $il) (i32.const 4096)) (then unreachable))";
        let src = crate::wat::with_imports(&manifest, "", first, &output);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let doc = Document::new(100.0, 100.0);
        let line = |n: usize| PathData::single(SubPath::polyline(&(0..n).map(|i| Point::new(i as f64, 0.0)).collect::<Vec<_>>(), false));
        let draw =
            |path: &PathData| apply_painted(ID, &json!({}), path, Rect::new(0.0, 0.0, 1.0, 1.0), FillRule::NonZero, Paints::default(), Some(&doc));
        let short = line(2);
        assert!(draw(&short).is_none());
        assert!(last_error(ID).unwrap().contains("swatch"));
        assert!(draw(&line(1000)).is_none());
        assert!(last_error(ID).unwrap().contains("trapped"));
        assert!(draw(&short).is_none(), "from the cache, refused again");
        assert!(last_error(ID).unwrap().contains("swatch"));
        // Inside a document's view, the refused stage is deferred as failed, also from the cache.
        let view = crate::deferred::Deferrals::with_clock(Arc::new(|| Some(0)));
        let at = Stage { object: 3, effect: 1, item: None };
        let in_view = || {
            view.view(|| {
                apply_painted(
                    ID,
                    &json!({}),
                    &short,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                    FillRule::NonZero,
                    Paints { at: Some(at), ..Paints::default() },
                    Some(&doc),
                )
            })
        };
        assert!(in_view().is_none());
        let listed = || view.list().iter().map(|d| (d.stage, d.reason)).collect::<Vec<_>>();
        assert_eq!(listed(), [(at, Reason::Failed)]);
        view.first_view_done();
        assert!(in_view().is_none());
        assert_eq!(listed(), [(at, Reason::Failed)], "a later drawing leaves it listed");
        registry::remove(ID);
    }

    /// A painted effect may return a gradient whose aspect is past the range it could set, where the
    /// object it is given has that aspect; without it the result is refused and names the field.
    #[test]
    fn a_painted_effect_returns_the_out_of_range_aspect_it_was_given() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.givenaspect";
        let manifest = format!(r#"{{"id":"{ID}","name":"Test","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
        let mut flat = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        flat.gradient.kind = vectorcraft_color::GradientKind::Radial;
        flat.geom = Some(vectorcraft_color::GradientGeom { start: Point::ZERO, end: Point::new(9.0, 0.0), aspect: 0.0001, focal: None });
        let flat = Paint::Gradient(Box::new(flat));
        let square = PathData::single(SubPath::polyline(&[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)].map(|(x, y)| Point::new(x, y)), true));
        let output = json!({"objects": [{"path": square, "fills": [flat]}]}).to_string();
        let src = crate::wat::with_imports(&manifest, "", "", &output);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let doc = Document::new(100.0, 100.0);
        let draw = |fill: Paint| {
            let ap = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(fill))], ..Appearance::default() };
            let paints = Paints { appearance: Some(&ap), ..Paints::default() };
            apply_painted(ID, &json!({}), &square, Rect::new(0.0, 0.0, 9.0, 9.0), FillRule::NonZero, paints, Some(&doc)).is_some()
        };
        assert!(draw(flat.clone()), "{:?}", last_error(ID));
        assert!(!draw(Paint::solid(Color::WHITE)));
        assert!(last_error(ID).unwrap().contains("fills[0].geom.aspect"));
        registry::remove(ID);
    }

    /// A cached result whose gradient stop prints `plates` beside a spot swatch is refused once that
    /// swatch is no longer a spot swatch, and used again when it is one again.
    #[test]
    fn cached_painted_plates_refuse_after_spot_becomes_process() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.spotplates";
        let manifest = format!(r#"{{"id":"{ID}","name":"Test","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
        let gray = json!({"model": "gray", "k": 0});
        let stops = json!([{"offset": 0, "color": gray}, {"offset": 1, "color": gray, "swatch": "Ink", "plates": [0.1, 0.2, 0.3, 0.4]}]);
        let fill = json!({"type": "gradient", "gradient": {"kind": "Linear", "stops": stops}});
        let square = PathData::single(SubPath::polyline(&[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)].map(|(x, y)| Point::new(x, y)), true));
        let output = json!({"objects": [{"path": square, "fills": [fill]}]}).to_string();
        let src = crate::wat::with_imports(&manifest, "", "", &output);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let with_ink = |spot: bool| {
            let mut doc = Document::new(100.0, 100.0);
            doc.swatches.push(vectorcraft_color::Swatch {
                name: "Ink".into(),
                paint: Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)),
                global: true,
                spot,
            });
            doc
        };
        let (spot, process) = (with_ink(true), with_ink(false));
        let path = line(2);
        let draw =
            |doc: &Document| apply_painted(ID, &json!({}), &path, Rect::new(0.0, 0.0, 1.0, 1.0), FillRule::NonZero, Paints::default(), Some(doc));
        assert!(draw(&spot).is_some());
        assert_eq!(last_error(ID), None);
        assert!(draw(&process).is_none(), "from the cache, refused");
        let e = last_error(ID).unwrap();
        assert!(e.contains("objects[0].fills[0].gradient.stops[1].plates: `plates` requires a stop linked to a spot swatch"), "{e}");
        assert!(draw(&spot).is_some(), "from the cache, used again");
        registry::remove(ID);
    }

    /// A clock that reads `step` milliseconds later each time it is read.
    fn stepping(step: u64) -> crate::deferred::Clock {
        let t = Arc::new(std::sync::atomic::AtomicU64::new(0));
        Arc::new(move || Some(t.fetch_add(step, std::sync::atomic::Ordering::Relaxed)))
    }

    /// A line of `n` points: a distinct input for each `n`.
    fn line(n: usize) -> PathData {
        PathData::single(SubPath::polyline(&(0..n).map(|i| Point::new(i as f64, 0.0)).collect::<Vec<_>>(), false))
    }

    /// Plug-in `id` drawn on `path` as effect `effect` of object 1: whether it gave a result.
    fn drawn(id: &str, path: &PathData, effect: usize) -> bool {
        let at = Some(Stage { object: 1, effect, item: None });
        apply(id, &json!({}), path, Rect::new(0.0, 0.0, 1.0, 1.0), FillRule::NonZero, Paints { at, ..Paints::default() }, None).is_some()
    }

    /// The effects of a first view share its budget: once it is spent no run starts, and a result
    /// that comes back after it ran out is not used. Later drawings leave the deferred stages
    /// deferred; a drawing outside the view (an export) runs them, and the view then uses the
    /// result.
    #[test]
    fn the_first_view_shares_the_budget_and_defers_the_rest() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.budget";
        let src = crate::wat::returning(&crate::wat::manifest(ID, "effect", "{}"), r#"{"objects":[]}"#);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        // Each run takes 900 ms by this clock (it is read before and after each run).
        let view = crate::deferred::Deferrals::with_clock(stepping(450));
        let ran = view.view(|| (0..4).map(|i| drawn(ID, &line(i + 2), i)).collect::<Vec<_>>());
        assert_eq!(ran, [true, true, false, false], "the third result comes back at 2,250 ms, the fourth doesn't start");
        let listed = view.list().iter().map(|d| (d.stage.effect, d.reason, d.plugin.clone())).collect::<Vec<_>>();
        assert_eq!(listed, [(2, Reason::Budget, ID.to_string()), (3, Reason::Budget, ID.to_string())]);
        view.first_view_done();
        assert_eq!(view.take_report(), Some(2));
        assert!(!view.view(|| drawn(ID, &line(4), 2)), "a later drawing leaves it deferred");
        assert!(view.view(|| drawn(ID, &line(9), 3)), "an edit to its input runs it");
        assert_eq!(view.list().len(), 1);
        assert!(drawn(ID, &line(4), 2), "outside the view it runs");
        assert_eq!(view.list().len(), 1, "until the view draws it again");
        assert!(view.view(|| drawn(ID, &line(9), 2)), "an edit to an input whose result is cached");
        assert!(view.list().is_empty(), "the record of the input it no longer has goes");
        assert!(view.view(|| drawn(ID, &line(4), 2)), "from the cache");
        assert!(view.list().is_empty());
        registry::remove(ID);
    }

    /// A stage that fails, or whose plug-in is missing, is deferred with that reason, from a run or
    /// from the cache; a failure is cached and reported as before.
    #[test]
    fn failed_and_missing_stages_are_deferred_with_their_reason() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.deferfailed";
        // Runs to its instruction budget: 100,000 instructions, not the default 50 million and 4,000
        // per byte of input.
        let src = crate::wat::spinning(&crate::wat::manifest(ID, "effect", "{}"), 1_000_000_000, r#"{"objects":[]}"#);
        let limits = Limits { fuel_base: 100_000, fuel_per_byte: 0, ..Limits::default() };
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), limits).unwrap()).unwrap();
        let view = crate::deferred::Deferrals::with_clock(stepping(1));
        assert!(!view.view(|| drawn(ID, &line(2), 0)));
        let e = last_error(ID).unwrap_or_default();
        assert!(e.contains("instruction budget"), "{e}");
        assert!(!view.view(|| drawn("test.effect.notinstalled", &line(2), 1)));
        let reasons = |v: &crate::deferred::Deferrals| v.list().iter().map(|d| d.reason).collect::<Vec<_>>();
        assert_eq!(reasons(&view), [Reason::Failed, Reason::Missing]);
        let other = crate::deferred::Deferrals::with_clock(stepping(1));
        assert!(!other.view(|| drawn(ID, &line(2), 0)));
        assert_eq!(reasons(&other), [Reason::Failed], "from the cache, in another document");
        // A refresh runs a stage whose failure is cached again, once, and later drawings take the
        // failure from the cache.
        other.first_view_done();
        let runs = || RUNS_STARTED.with(std::cell::Cell::get);
        let before = runs();
        let counts = other.refresh(None, |_| {
            other.view(|| (drawn(ID, &line(2), 0), drawn(ID, &line(2), 0)));
            vec![]
        });
        assert_eq!((counts.failed, runs() - before), (1, 1));
        assert!(!other.view(|| drawn(ID, &line(2), 0)));
        assert_eq!((reasons(&other), runs() - before), (vec![Reason::Failed], 1));
        registry::remove(ID);
    }

    /// A run the budget cuts short is deferred for want of time: it is not cached, and the plug-in
    /// reports no error.
    #[test]
    fn a_run_the_budget_cuts_short_is_deferred_for_time() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.cutshort";
        let src = crate::wat::returning(&crate::wat::manifest(ID, "effect", "{}"), r#"{"objects":[]}"#);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        // The first run starts the budget at 0 ms and ends at 1,999: the next have 1 ms left on this
        // clock, for which a test build gives them longer on the real one.
        let reads = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let clock: crate::deferred::Clock =
            Arc::new(move || Some(if reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 { 0 } else { 1_999 }));
        let view = crate::deferred::Deferrals::with_clock(clock);
        assert!(view.view(|| drawn(ID, &line(2), 0)));
        let after = |ms: u64, n: usize, effect: usize| with_time_passed(ms, || view.view(|| drawn(ID, &line(n), effect)));
        assert!(after(OPENING_BUDGET_MS / 2, 3, 1), "a run on a loaded machine still finishes");
        assert!(!after(OPENING_BUDGET_MS - 1_000, 4, 2), "a run gets what is left of the budget, not all of it");
        assert_eq!(view.list().iter().map(|d| (d.stage.effect, d.reason)).collect::<Vec<_>>(), [(2, Reason::Budget)]);
        assert_eq!(last_error(ID), None);
        assert!(drawn(ID, &line(4), 2), "not cached: outside the view it runs to the end");
        registry::remove(ID);
    }

    /// In a test build a live effect that takes a minute, far longer than the app gives it, still
    /// gives its result, so a loaded machine doesn't end the runs of other tests. It still ends with
    /// its per-call limit once the longer time has passed.
    #[test]
    fn a_test_build_gives_an_effect_time_on_a_loaded_machine() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.slow";
        let src = crate::wat::returning(&crate::wat::manifest(ID, "effect", "{}"), r#"{"objects":[]}"#);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let view = crate::deferred::Deferrals::with_clock(stepping(1));
        view.first_view_done();
        let after = |ms: u64, n: usize, effect: usize| with_time_passed(ms, || view.view(|| drawn(ID, &line(n), effect)));
        assert!(after(EFFECT_WALL_TIME_MS / 2, 2, 0));
        assert_eq!(last_error(ID), None);
        assert!(!after(EFFECT_WALL_TIME_MS, 3, 1));
        assert_eq!(view.list().iter().map(|d| (d.stage.effect, d.reason)).collect::<Vec<_>>(), [(1, Reason::Timeout)]);
        assert!(last_error(ID).is_some_and(|e| e.contains(crate::TIME_BUDGET)));
        registry::remove(ID);
    }

    /// A first run that is cancelled leaves the next run to be the first: the launch marker names
    /// the plug-in during that one.
    #[test]
    fn a_cancelled_first_run_leaves_the_next_run_first() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        let src = crate::wat::spinning(&crate::wat::manifest("test.effect.cancelled", "effect", "{}"), 1_000_000_000, r#"{"objects":[]}"#);
        let plugin = registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let ran_first =
            || RUNS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|r| matches!(r.get(&plugin.serial()), Some(Runs::Done)));
        let draw = || {
            apply(
                "test.effect.cancelled",
                &json!({}),
                &PathData::default(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
                FillRule::NonZero,
                Paints::default(),
                None,
            )
        };
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        assert_eq!(vectorcraft_doc::cancel::scope(&token, None, draw), None);
        assert!(!ran_first(), "the cancelled run doesn't count as the first");
        // Runs to its instruction budget and fails: that run was the first.
        assert_eq!(draw(), None);
        assert!(ran_first());
        registry::remove("test.effect.cancelled");
    }

    #[test]
    fn cancelled_returned_texture_check_leaves_same_input_retryable() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        use vectorcraft_doc::cancel::{self, CancelToken};
        thread_local! {
            static CANCEL_CHECK: std::cell::RefCell<Option<CancelToken>> = const { std::cell::RefCell::new(None) };
        }
        // The host would decode this texture. Interrupt deterministically inside
        // its check, after the WASM run has returned, not while it is executing.
        fn texture_check(e: &vectorcraft_doc::Effect, _: bool, _: &std::cell::Cell<usize>) -> crate::Result<()> {
            if e.params["textureImage"] != "test-cancel-returned-texture" {
                return Err(Error::Output("this host takes no other effects here".into()));
            }
            CANCEL_CHECK.with(|pending| {
                if let Some(token) = pending.borrow_mut().take() {
                    token.cancel();
                }
            });
            cancel::check().map_err(|_| Error::Cancelled)
        }
        painted::set_effect_check(texture_check);
        const ID: &str = "test.effect.cancelledtexture";
        let manifest = format!(
            r#"{{"id":"{ID}","name":"Test","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
        );
        let square = PathData::single(SubPath::polyline(&[Point::ZERO, Point::new(9., 0.), Point::new(9., 9.)], true));
        let output = json!({"objects": [{"path": square, "effects": [{"id": "distort.glass",
            "params": {"textureImage": "test-cancel-returned-texture"}}]}]})
        .to_string();
        let src = crate::wat::with_imports(&manifest, "", "", &output);
        registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let doc = Document::new(100., 100.);
        let draw = || apply_painted(ID, &json!({}), &square, Rect::new(0., 0., 9., 9.), FillRule::NonZero, Paints::default(), Some(&doc));
        let runs = RUNS_STARTED.with(std::cell::Cell::get);
        let token = CancelToken::new();
        CANCEL_CHECK.with(|pending| *pending.borrow_mut() = Some(token.clone()));
        assert!(cancel::scope(&token, None, draw).is_none());
        assert!(token.is_cancelled(), "cancelled inside the returned effect check");
        assert_eq!(last_error(ID), None);
        assert_eq!(RUNS_STARTED.with(std::cell::Cell::get), runs + 1);
        assert!(draw().is_some(), "same inputs rerun after cancellation");
        assert_eq!(RUNS_STARTED.with(std::cell::Cell::get), runs + 2);
        assert_eq!(last_error(ID), None);
        registry::remove(ID);
    }

    /// Two runs overlap during a plug-in's first run in this process: when the first ends while the
    /// second is still running, the launch marker keeps naming the plug-in until the second ends.
    #[test]
    fn the_marker_stays_while_an_overlapping_run_is_running() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        let dir = std::env::temp_dir().join(format!("vc-effect-overlap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crate::safe_mode::begin_launch(&dir), []);
        let marker = || {
            let files = std::fs::read_dir(&dir).unwrap().filter_map(|e| Some(e.ok()?.path()));
            let json = files.filter(|p| p.extension().is_some_and(|x| x == "json")).collect::<Vec<_>>();
            assert_eq!(json.len(), 1, "one marker for this launch");
            crate::safe_mode::parse_marker(&std::fs::read(&json[0]).unwrap())
        };
        let src = crate::wat::returning(&crate::wat::manifest("test.effect.overlap", "effect", "{}"), r#"{"objects":[]}"#);
        let plugin = registry::install(crate::Plugin::load(&wat::parse_str(&src).unwrap(), Limits::default()).unwrap()).unwrap();
        let named = vec![crate::safe_mode::Item::of(&plugin)];
        assert_eq!(marker(), []);

        assert!(begin_run(&plugin), "the first run is guarded");
        assert!(begin_run(&plugin), "a run that starts while the first is running is guarded");
        assert_eq!(marker(), named);
        end_run(plugin.serial(), false);
        assert_eq!(marker(), named, "the second run is still running");
        // A third run starts before the second ends, and the second is cancelled.
        assert!(begin_run(&plugin));
        end_run(plugin.serial(), true);
        assert_eq!(marker(), named, "the third run is still running");
        end_run(plugin.serial(), false);
        assert_eq!(marker(), [], "no run is running");
        assert!(!begin_run(&plugin), "later runs aren't guarded");
        assert_eq!(marker(), []);

        crate::safe_mode::end_launch();
        crate::safe_mode::forget_previous();
        registry::remove("test.effect.overlap");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The key of a test entry, told apart by `serial`.
    fn cache_key(serial: u64) -> Key {
        Key { serial, params: String::new(), paints: String::new(), bounds: [0; 4], rule: FillRule::NonZero, path: PathData::default() }
    }

    /// A result that shows an overlay of `points` points (none for 0).
    fn showing(points: usize) -> std::result::Result<Out, Reason> {
        let line = crate::overlay::Line { color: [0; 4], width: 0.0, points: vec![[0.0, 0.0]; points] };
        let overlay = (points > 0).then(|| Arc::new(Overlay { lines: vec![line] }));
        Ok(Out::Path { path: PathData::default(), overlay })
    }

    /// The cached overlays hold at most so many points: a result whose overlay would take them
    /// further lets the oldest overlays go, a result kept again under its key gives back the points
    /// of the one it replaces, and each result kept changes the generation.
    #[test]
    fn the_cache_holds_overlays_of_so_many_points() {
        let mut cache = Cache::default();
        cache.keep(1, cache_key(1), showing(60), 1, 100);
        cache.keep(2, cache_key(2), showing(30), 1, 100);
        assert_eq!((cache.entries.len(), cache.points), (2, 90));
        cache.keep(3, cache_key(3), showing(20), 1, 100);
        assert_eq!((cache.entries.len(), cache.points), (2, 50), "past 100 points the oldest overlay goes");
        assert!(cache.get(1, &cache_key(1)).is_none() && cache.get(2, &cache_key(2)).is_some() && cache.get(3, &cache_key(3)).is_some());
        cache.keep(3, cache_key(3), showing(5), 1, 100);
        assert_eq!((cache.entries.len(), cache.points), (2, 35), "the same key kept again");
        let before = cache_generation();
        cache.keep(4, cache_key(4), Err(Reason::Failed), 1, 100);
        assert_eq!(cache.points, 35, "a failed run holds no points");
        assert!(cache_generation() > before);
    }

    /// Results as large as an overlay may be, one more than the cache holds, let only the oldest
    /// overlays go: results without an overlay stay, so their effects don't run again on every
    /// frame (#3807's review).
    #[test]
    fn the_largest_overlays_let_only_overlays_go() {
        let mut cache = Cache::default();
        cache.keep(0, cache_key(0), showing(0), 1, CACHE_POINTS);
        let fit = CACHE_POINTS / crate::overlay::MAX_POINTS;
        let last = fit as u64 + 1;
        for i in 1..=last {
            cache.keep(i, cache_key(i), showing(crate::overlay::MAX_POINTS), 1, CACHE_POINTS);
        }
        assert!(cache.get(0, &cache_key(0)).is_some(), "the result without an overlay stays");
        assert!(cache.get(1, &cache_key(1)).is_none(), "the oldest overlay went");
        let newer: Vec<u64> = (2..=last).collect();
        assert!(!newer.is_empty(), "more than one overlay of the largest size fits");
        assert!(newer.iter().all(|&i| cache.get(i, &cache_key(i)).is_some()), "the newer ones stay");
        assert!(cache.points <= CACHE_POINTS);
    }

    /// Looking an effect's result up for the canvas leaves a document view as it is: it runs no
    /// plug-in, and defers no stage, not even one whose plug-in is missing.
    #[test]
    fn a_cached_lookup_runs_nothing_and_defers_nothing() {
        let _lock = crate::safe_mode::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::safe_mode::set_active(None);
        const ID: &str = "test.effect.cachedlookup";
        let manifest = format!(r#"{{"id":"{ID}","name":"Test","version":"1","kind":"effect","params":{{}}}}"#);
        registry::install_bytes(&wat::parse_str(crate::wat::returning(&manifest, r#"{"objects":[]}"#)).unwrap()).unwrap();
        let view = crate::deferred::Deferrals::with_clock(Arc::new(|| Some(0)));
        let at = Stage { object: 3, effect: 0, item: None };
        let path = line(4);
        let b = path.bounds().unwrap_or_default();
        let runs = RUNS_STARTED.with(std::cell::Cell::get);
        let looked = view.view(|| {
            [ID, "test.effect.cachedlookup.missing"]
                .map(|id| cached(id, &json!({}), &path, b, FillRule::NonZero, Paints { at: Some(at), ..Paints::default() }).map(|r| r.path))
        });
        assert_eq!(looked, [None, Some(path.clone())], "not run yet; a missing plug-in leaves the geometry");
        assert_eq!(RUNS_STARTED.with(std::cell::Cell::get), runs, "no run");
        assert!(view.list().is_empty(), "nothing deferred");
        registry::remove(ID);
    }
}
