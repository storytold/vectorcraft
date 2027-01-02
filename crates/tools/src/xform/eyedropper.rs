//! Eyedropper tool (I).
//!
//! Click an object: copy its attributes (what Eyedropper Options pick up and apply) to the
//! selection and the paint defaults (`appearance.copyFrom`). Type gives the attributes of the
//! character clicked, also to the rest of the same type. Alt-click: the selection's attributes
//! onto the clicked object (`reverse`); Shift+Alt-click: add the clicked object's appearance to the
//! selection's (`append`). Shift-click: sample only the colour under the cursor into the active
//! fill/stroke (`paint.sampleColor`; in a CMYK document an RGB color is stored as CMYK): a
//! gradient's color at that point (in a CMYK document, its expanded stops' inks mixed as the canvas draws
//! them), a pattern's tile art there (after the pattern's transform), a
//! gradient mesh's interpolated patch color, or the art a blend or an envelope draws there (a
//! blend's steps, an envelope's distorted contents). Clicking an image samples its pixels
//! (averaged over the options' raster sample size; a CMYK image gives its ink amounts). Clicking a
//! placed document (a linked PDF page) samples the color its art shows there, the pixels of an
//! image on the page included.
//!
//! A click that hits no visible art samples the artboard's paper color, as the canvas draws it,
//! when it is inside an artboard (`paint.sampleColor`). That includes a gap inside a layer's
//! bounding box and a transparent part of an image or a placed document (unless a fill, a stroke or
//! a live effect of it or of its container may paint there). A click between the shapes of a symbol
//! instance's art copies the instance's attributes, and a Shift-click there samples the paper
//! through the gap under the same conditions (the instance's own fill only stains its art). A gap in
//! a path's pattern works the same way, unless the path has a live effect or a brush draws a stroke
//! of it. Template layers that View > Hide Template hides leave such gaps too. A drop
//! shadow outside its object, or brush art away from its stroke, is not hit, so the paper under it
//! is sampled. An armed pick (a gradient stop, say) still waits for an object, Alt has nothing to
//! paint onto, picked mesh points keep their fills, and no paper is sampled on the transparency
//! grid, outside every artboard, while a pattern is edited or while an opacity mask is shown alone.
//!
//! With a gradient mesh selected, a click on one of its points gives that point the current solid
//! fill color, and a click inside one of its patches gives it to the patch's four points
//! (`object.mesh.setPointColor`).
//!
//! The Gradient panel's eyedropper sets the `stop` option (the tool to return to): the next click
//! samples the colour under the cursor into the selected gradient stop (`paint.sampleColor
//! {stop}`) and switches back to that tool. Armed for a stop of the gradient a tool paints with
//! (the Live Paint Bucket's, the Shape Builder's fill), a click once its stop is no longer
//! selected ends the pick without sampling and switches back to that tool.
//!
//! The eyedropper of a Fill or Stroke popover sets the `paint` option (the tool to return to): the next
//! click on art samples the color under the cursor into the active fill or stroke (`paint.sampleColor`),
//! also with Shift or Alt held, and switches back to that tool. While the Color Mixer view edits a
//! gradient stop or a freeform point, the popover's eyedropper sets `stop` or `freeformPoint` instead.
//!
//! Gradient mesh points picked with the Mesh tool, Direct Selection or the Lasso before switching
//! to the Eyedropper stay picked (its `meshPoints` option), and go back to one of those tools
//! switched to next. While a selected, editable mesh has picked points, a click or Shift-click on an image or
//! other art samples the color under the cursor into those points alone (`paint.sampleColor
//! {stroke: false, ids}` with those meshes, which recolors the points through `paint.setFill`).
//!
//! A press let go outside the app's window samples the color on the screen there
//! ([`Tool::samples_screen`]): it goes where a Shift-click's sample goes, and nothing else of the
//! art under the press is copied. An armed pick acts on the press and samples the document only.
//!
//! Brush Options' Key Color eyedropper sets `brushKeyColor` and `stop`: the next click samples into
//! the open dialog (`brushKeyColor` UI request) and switches back.
//!
//! Escape ends an armed pick without sampling and switches back to that tool. With no pick
//! armed, Escape is left to the application.
//!
//! Image Trace's Ignore Color eyedropper passes its bound document point to the panel, which
//! samples the original image pixels and ends the pick only when a color is accepted. A miss
//! stays armed; this tool changes neither paint nor selection.
//!
//! The object a click at the pointer would act on, with the keys held, is the tool's hover object
//! ([`Tool::hover_object`]), which Smart Guides › Object Highlighting outlines.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::hit::fill_contains;
use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Cms};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::hit::{HitKind, HitOptions, hit_test, hit_test_visible, hit_test_visible_skipping, own_effects_reshape, painted_stroke_hit};
use vectorcraft_doc::placed_document as placed;
use vectorcraft_doc::{ColorMode, Document, ImageBlob, ImageObjectSample, Node, NodeId, NodeKind, PlacedDocument};
use vectorcraft_effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};

use super::paint_owner;
use crate::meshedit::MeshPointSelection;
use crate::params::color_json;
use crate::{Action, Cursor, DrawingSelection, HoverTarget, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

#[derive(Default)]
pub struct EyedropperTool {
    /// Sampling for the selected gradient stop: the tool to switch back to afterwards.
    stop: Option<String>,
    /// Sampling for the selected freeform point: the tool to switch back to afterwards.
    point: Option<String>,
    /// Sampling one color for the active fill or stroke: the tool to switch back to afterwards.
    paint: Option<String>,
    /// The Type tool's highlighted range while sampling, including its selection overlay.
    text_selection: crate::text::TypeTool,
    /// Brush Options › Key Color (Hue Shift): sample into the dialog, then [`Self::stop`].
    brush_key_color: bool,
    /// Image Trace > Ignore Color: the panel's opaque document/object/revision binding.
    image_trace_ignore_color: Option<Value>,
    /// The gradient mesh points the tool switched from had picked, each a mesh and a point index.
    mesh_points: MeshPointSelection,
    /// The points `meshPoints` was given, in its order; those in [`Self::mesh_points`] are still picked.
    given_mesh_points: Vec<(NodeId, usize)>,
    /// Were those points picked together with the selection? Held for the tool chosen next.
    mesh_points_join_selection: bool,
    /// A click where no art shows does nothing ([`Self::art_only`]).
    art_only: bool,
}

/// The point of each of `points` that a selected, editable gradient mesh in `cx` has.
fn live_points<'a>(cx: &'a ToolContext, points: &'a MeshPointSelection) -> impl Iterator<Item = (NodeId, Point)> + 'a {
    let editable = cx.doc.editable();
    points.iter().filter(move |(id, _)| cx.selection.contains(*id) && editable(*id)).filter_map(|(id, index)| {
        let Some(NodeKind::Mesh(m)) = cx.doc.node(*id).map(|n| &n.kind) else { return None };
        Some((*id, m.points.get(*index)?.p))
    })
}

/// The selected, editable gradient meshes in `cx` with one of `points` picked, in range, each once.
fn picked_meshes(cx: &ToolContext, points: &MeshPointSelection) -> Vec<NodeId> {
    let mut ids: Vec<NodeId> = vec![];
    // The point set is ordered by mesh ID, so its live points form contiguous runs.
    for (id, _) in live_points(cx, points) {
        if ids.last() != Some(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Where `paint.sampleColor` puts a color: on the picked points of `meshes`, or with none on the active fill or stroke.
fn sample_target(meshes: &[NodeId]) -> Value {
    if meshes.is_empty() {
        return json!({});
    }
    let ids: Vec<u64> = meshes.iter().map(|id| id.0).collect();
    json!({ "stroke": false, "ids": ids })
}

/// The colour of `paint` at `p` (gradients are sampled along their vector, radial ones honouring
/// their aspect ratio). With `inks`, the color settings of a CMYK document, a gradient gives the
/// colour its ink planes draw there: its expanded stops separated into CMYK inks through `inks` and mixed
/// linearly as inks ([`vectorcraft_color::Gradient::in_inks`]): a CMYK color, or a gray one between
/// gray stops. Expansion and separation both use `inks`. Without, its stops are mixed as display colors.
pub fn paint_color_at(paint: &Paint, bounds: Option<craft_geom::Rect>, p: Point, inks: Option<&Cms>) -> Option<Color> {
    match paint {
        Paint::Solid { color, .. } => Some(*color),
        Paint::Gradient(g) => {
            let geom = g.geom.or_else(|| bounds.map(|b| g.resolve(b)))?;
            let t = g.gradient.spread_param(geom.param_at(g.gradient.kind, p)).clamp(0.0, 1.0) as f32;
            let Some(cms) = inks else { return Some(g.gradient.sample(t).0) };
            let intent = cms.settings().intent;
            // Expansion creates display colors, so it must use the same document profiles as
            // separation, even when another document owns the active context.
            let inked = cms::with_active(Arc::new(cms.clone()), || g.gradient.in_inks(|c| cms.to_cmyk(c, intent)));
            Some(inked.as_ref().unwrap_or(&g.gradient).sample_keep_model(t).0)
        }
        _ => None,
    }
}

/// The color settings `doc` draws its ink planes through when it is a CMYK document: its assigned
/// profiles in place of the working spaces. `None` for an RGB document, which draws display colors.
pub(super) fn doc_inks(doc: &Document) -> Option<Arc<Cms>> {
    let profiles = &doc.color_profiles;
    (doc.color_mode == ColorMode::Cmyk).then(|| cms::for_document(profiles.rgb.as_deref(), profiles.cmyk.as_deref()))
}

/// Scratch levels for art inside patterns, symbols and placed documents. A placement uses two
/// levels; at its limit it samples its preview. Other art nested deeper gives no color.
const MAX_NESTING: usize = 16;

/// The gray the canvas fills with for a pattern the document lacks, and for one nested too deep whose
/// art gives no color.
const MISSING_PATTERN: [u8; 3] = [128, 128, 128];

/// Most tiles of one pattern a sample looks at, front to back, for art that paints the point. When
/// more tiles reach the point, the sample gives no color.
const MAX_TILES: usize = 1_000;

/// Most work one sample does, in objects looked at: each hit test after the first in the sampled
/// document, and each one in the art of a tile or instance, counts the objects of the document it
/// tests and of the symbols, each pattern tile or symbol instance
/// sampled counts the objects of its art, and every hundred tile positions checked, or points of a
/// mesh's patches looked at, count one.
/// Art inside art multiplies them; a sample that would need more gives no color.
const MAX_WORK: usize = 1_000_000;

/// One color sample: the document, the hit options, the raster sample size and the work left.
struct Sampler<'a> {
    doc: &'a Document,
    placed: &'a dyn Fn(&Document, &PlacedDocument) -> Option<Arc<placed::ReadDocument>>,
    opts: HitOptions,
    raster_sample: u32,
    /// The objects in the art of the document's symbols, which a hit test may measure.
    symbol_nodes: usize,
    work: usize,
    /// Only the sample's initial root hit test receives the one-unit charge.
    initial_hit: bool,
    /// The work ran out: the sample gives no color.
    exhausted: bool,
    /// There wasn't enough memory for the inks of a CMYK image: the sample gives no color. Holds the
    /// work that was left then.
    no_memory: Option<usize>,
    /// Artwork was encountered whose coverage could not be established.
    coverage_unknown: bool,
    /// Coverage of the last color returned by nested art sampling.
    alpha: f32,
    /// How many patterns the art being sampled is inside.
    patterns: u32,
}

impl Sampler<'_> {
    /// Count `n` units of work, or `None` when that is more than is left.
    fn spend(&mut self, n: usize) -> Option<()> {
        match self.work.checked_sub(n) {
            Some(left) => {
                self.work = left;
                Some(())
            }
            None => {
                self.work = 0;
                self.exhausted = true;
                None
            }
        }
    }

    fn require_coverage<T>(&mut self, value: Option<T>) -> Option<T> {
        self.coverage_unknown |= value.is_none();
        value
    }
}

/// The Eyedropper's hit options: a click inside a fill or among characters samples it too,
/// whatever Object and Type Object Selection by Path Only say. Hidden template layers do not supply color.
fn sample_options(cx: &ToolContext) -> HitOptions {
    HitOptions { path_only: false, type_path_only: false, hide_templates: cx.hide_templates, ..cx.hit_options() }
}

/// The visible object under `p`, using the Eyedropper's source selection rules.
pub(crate) fn sample_source(cx: &ToolContext, p: Point) -> Option<(vectorcraft_doc::NodeId, HitKind)> {
    #[cfg(test)]
    SOURCE_TESTS.with(|n| n.set(n.get() + 1));
    let h = hit_test_visible(cx.doc, p, sample_options(cx))?;
    Some((paint_owner(cx.doc, h.leaf), h.kind))
}

/// The status of a click that sampled nothing because of [`PointSample::NoMemory`].
pub(crate) const NO_MEMORY: &str = "No color was sampled: there isn't enough memory for the CMYK image's inks";

/// What `acts` does with the visible color under `p`: nothing where nothing shows, and only the
/// status [`NO_MEMORY`] without the memory for the inks of a CMYK image there. The color includes
/// image pixels, pattern tiles, mesh colors, intermediate gradient colors, the steps a blend draws
/// and an envelope's distorted contents.
pub(crate) fn sample_into(cx: &ToolContext, p: Point, acts: impl FnOnce(Color) -> Vec<Action>) -> Vec<Action> {
    match sample_under(cx, p, true, MAX_WORK) {
        PointSample::Color(color, _) => acts(color),
        PointSample::Empty | PointSample::Unavailable => vec![],
        PointSample::NoMemory => vec![Action::Status(NO_MEMORY.into())],
    }
}

#[cfg(test)]
fn sample_color_at(cx: &ToolContext, p: Point) -> Option<Color> {
    sample_at(cx, p, true).map(|(c, _)| c)
}

/// Opacity-mask luminance after compositing solid painted items and children. `None` means the
/// bounded sampler could not establish coverage, so callers keep the conservative margin hit.
/// Template layers in the mask's art count only while the view shows them, as on the canvas.
pub(crate) fn sample_mask_value(cx: &ToolContext, mask: &vectorcraft_doc::OpacityMask, p: Point) -> Option<f32> {
    fn composite(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, p: Point) -> Option<(f32, f32)> {
        s.spend(1)?;
        if !n.visible || n.opacity <= 0.0 {
            return Some((0.0, 0.0));
        }
        if n.extras().mask.is_some() || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            return None;
        }
        // Knockout children erase earlier siblings before compositing. Source-over
        // cannot establish their coverage, including inside nested mask containers.
        if n.knocks_out(false) {
            return None;
        }
        // Sampling effects, brush art or non-normal blends as plain paint could
        // prove a false hole. Retain the broad-phase hit when their coverage is uncertain.
        if !n.appearance.effects.is_empty() || n.blend != vectorcraft_color::BlendMode::Normal {
            return None;
        }
        if n.children().is_some() && n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()) {
            return None;
        }
        let mut out = (0.0, 0.0);
        let over = |out: &mut (f32, f32), (l, a): (f32, f32)| {
            *out = (l + out.0 * (1.0 - a), a + out.1 * (1.0 - a));
        };
        let contents = n.appearance.contents_at();
        for i in 0..=n.appearance.items.len() {
            if i == contents
                && let Some(children) = n.children()
            {
                if n.clips() {
                    return None;
                }
                let hide_templates = s.opts.hide_templates;
                for child in children.iter().filter(|c| !c.hidden_by_view(hide_templates, false)) {
                    over(&mut out, composite(s, levels, child, p)?);
                }
            }
            let Some(item) = n.appearance.items.get(i) else {
                continue;
            };
            if !item.visible() || item.opacity() <= 0.0 || item.paint().is_none() {
                continue;
            }
            if !item.effects().is_empty() || item.blend() != vectorcraft_color::BlendMode::Normal || !matches!(item.paint(), Paint::Solid { .. }) {
                return None;
            }
            if matches!(item, vectorcraft_doc::AppearanceItem::Stroke(stroke) if stroke.brush.is_some()) {
                return None;
            }
            let mut part = n.clone();
            part.appearance.items = vec![item.clone()];
            if let Some(children) = part.children_mut() {
                children.clear();
            }
            if let Some(c) = live_color_at(s, levels, &part, false, p) {
                let l = c.to_rgb().into_iter().zip(vectorcraft_color::blend::MASK_LUM).map(|(c, w)| c * w).sum::<f32>();
                let a = item.opacity();
                over(&mut out, (l * a, a));
            }
            if s.exhausted {
                return None;
            }
        }
        Some((out.0 * n.opacity, out.1 * n.opacity))
    }
    let drawn = cx.doc.with_open_fills_hidden();
    let art = &*cx.doc.with_open_fills_hidden_in(&mask.art);
    let (doc, opts) = (&*drawn, HitOptions { tol: 0.0, ..sample_options(cx) });
    // The sampler thread otherwise cannot see the caller's scoped stroke trimming setting.
    let trim = trims_inner_lobes();
    let run = || {
        let mut s = Sampler {
            doc,
            placed: &|_, _| None,
            opts,
            raster_sample: 1,
            symbol_nodes: doc.symbols.iter().map(|s| s.art.count()).sum(),
            work: MAX_WORK,
            initial_hit: false,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        let mut levels = (0..MAX_NESTING).map(|_| None).collect::<Vec<_>>();
        let (l, a) = composite(&mut s, &mut levels, art, p)?;
        let value = l + if mask.clip { 0.0 } else { 1.0 - a };
        Some(if mask.invert { 1.0 - value } else { value })
    };
    vectorcraft_doc::depth::with_deep_stack(|| with_trim_inner_lobes(trim, run))
}

#[cfg(test)]
fn sample_at(cx: &ToolContext, p: Point, read_files: bool) -> Option<(Color, NodeId)> {
    sample_under(cx, p, read_files, MAX_WORK).color()
}

#[cfg(test)]
fn sample_with_work(cx: &ToolContext, p: Point, read_files: bool, work: usize) -> Option<(Color, NodeId)> {
    sample_under(cx, p, read_files, work).color()
}

#[cfg_attr(test, derive(Debug, PartialEq))]
enum PointSample {
    Color(Color, NodeId),
    Empty,
    Unavailable,
    /// The sample reached a CMYK image there isn't enough memory for the inks of.
    NoMemory,
}

#[cfg(test)]
impl PointSample {
    fn color(self) -> Option<(Color, NodeId)> {
        match self {
            Self::Color(color, source) => Some((color, source)),
            Self::Empty | Self::Unavailable | Self::NoMemory => None,
        }
    }
}

/// The color [`sample_into`] samples with the object of the document that gives it: the object hit, the
/// blend or envelope whose art is sampled, or an object below them that was passed over to.
/// Each sample records newly reached placed documents. Resolve them and sample again within one
/// shared work budget, using cached art on hover or reading linked files on a click.
/// Failed lookups are retained within their source document and effective read mode.
fn sample_under(cx: &ToolContext, p: Point, read_files: bool, mut work: usize) -> PointSample {
    // The colors on the canvas, where Don't Fill Open Paths hides some fills.
    let drawn = cx.doc.with_open_fills_hidden();
    let (doc, opts, raster_sample) = (&*drawn, sample_options(cx), cx.raster_sample);
    // The sampler thread otherwise cannot see the caller's scoped stroke trimming setting.
    let trim = trims_inner_lobes();
    // Reads retain their source documents for the entire sample, keeping these identities stable.
    type Lookup = (usize, bool, String, String);
    let sample = |reads: &HashMap<Lookup, Option<Arc<placed::ReadDocument>>>, work, initial_hit| {
        let run = || {
            let unread = std::cell::RefCell::new(HashMap::new());
            let placed = |file: &Document, pd: &PlacedDocument| {
                let root = std::ptr::eq(file, doc);
                let key = (std::ptr::from_ref(file) as usize, read_files && root, pd.key.clone(), pd.link.path.clone());
                let read = reads.get(&key).cloned().flatten();
                if !reads.contains_key(&key) && file.images.contains_key(&pd.key) {
                    unread.borrow_mut().entry(key).or_insert_with(|| (pd.clone(), file.images.get(&pd.key).cloned(), root));
                }
                read
            };
            let symbol_nodes = doc.symbols.iter().map(|s| s.art.count()).sum();
            let mut s = Sampler {
                doc,
                placed: &placed,
                opts,
                raster_sample,
                symbol_nodes,
                work,
                initial_hit,
                exhausted: false,
                no_memory: None,
                coverage_unknown: false,
                alpha: 1.0,
                patterns: 0,
            };
            let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
            let c = color_under(&mut s, doc, &mut levels, p, opts).map(|(c, id)| {
                if s.alpha >= 1.0 {
                    return (c, id);
                }
                let paper = if doc.color_mode == ColorMode::Cmyk { Color::cmyk(0.0, 0.0, 0.0, 0.0) } else { Color::WHITE };
                (mix_sample(doc_inks(doc).as_deref(), (paper, 1.0), (c, s.alpha)).0, id)
            });
            let (left, exhausted) = (s.no_memory.unwrap_or(s.work), s.exhausted);
            let result = match c.filter(|_| !s.exhausted) {
                _ if s.no_memory.is_some() => PointSample::NoMemory,
                Some((c, id)) => PointSample::Color(c, id),
                None if !s.exhausted && !s.coverage_unknown => PointSample::Empty,
                None => PointSample::Unavailable,
            };
            (result, unread.into_inner(), left, exhausted)
        };
        vectorcraft_doc::depth::with_deep_stack(|| with_trim_inner_lobes(trim, run))
    };
    let mut reads = HashMap::new();
    let mut initial_hit = true;
    // Whether the pass before found a CMYK image there isn't enough memory for.
    let mut refused = false;
    loop {
        let (mut color, unread, left, exhausted) = sample(&reads, work, initial_hit);
        initial_hit = false;
        work = left;
        // A replay that runs out of work doesn't tell whether a file read since covers that image.
        if refused && exhausted {
            color = PointSample::NoMemory;
        }
        refused = matches!(color, PointSample::NoMemory);
        if unread.is_empty() {
            return color;
        }
        // Resolve every newly reached placement on the calling thread, where file permissions
        // are in force. Nested placements retain cached-only sampling, including on a click.
        let mut pending: Vec<_> = unread.into_iter().collect();
        // Root loads populate the cache before nested cached-only lookups in this batch.
        pending.sort_by_key(|(_, (_, _, root))| !*root);
        let mut resolved = false;
        let mut loaded = HashSet::new();
        for (key, (pd, blob, root)) in pending {
            let Some(remaining) = work.checked_sub(1) else {
                return if refused { color } else { PointSample::Unavailable };
            };
            work = remaining;
            let read = blob.and_then(|blob| {
                let bytes = if read_files && root { placed::full_bytes(&pd, &blob)? } else { placed::full_bytes_cached(&pd, &blob)? };
                if read_files && root { placed::read(&pd, &bytes) } else { placed::read_cached_same_file(&pd, &bytes) }
            });
            resolved |= read.is_some();
            if read.is_some() && read_files && root {
                loaded.insert(pd.key.clone());
            }
            reads.insert(key, read);
        }
        // A root reached in a later pass can satisfy an earlier nested miss. Retry only
        // matching file keys, retaining the source document and cached-only read mode.
        reads.retain(|(_, root_read, file_key, _), read| *root_read || read.is_some() || !loaded.contains(file_key));
        if !resolved {
            return color;
        }
    }
}

/// The color the front-most object of `doc` hit at `p` with `opts` shows there, and that object. Where a stroke
/// gives no color at `p` (a gap between its pattern's tiles), the object's own fill there does;
/// an object that gives none at all is passed over for the ones below it. A hit on a blend or an
/// envelope, on an object it holds, or on a live object that its own geometry effects reshape
/// ([`drawn_live`]) samples the art it draws ([`live_color_at`]), and where that art leaves `p` empty
/// the whole live object is passed over. `levels` holds the
/// scratch documents for art inside art, one for each level deeper.
fn color_under(s: &mut Sampler, doc: &Document, levels: &mut [Option<Document>], p: Point, opts: HitOptions) -> Option<(Color, NodeId)> {
    let mut opts = opts;
    let mut passed: HashSet<NodeId> = HashSet::new();
    let mut front = Vec::new();
    let mut size = None;
    // The clipping paths sampled on a stroke, with the object that each clips the members of.
    let mut clips: Vec<(NodeId, NodeId)> = Vec::new();
    loop {
        // Only the initial root test is the one a click makes anyway. Replays and tests
        // inside art may visit every object again and measure the symbols' art.
        let cost = if s.initial_hit && std::ptr::eq(doc, s.doc) {
            s.initial_hit = false;
            1
        } else {
            *size.get_or_insert_with(|| s.symbol_nodes + doc.layers.iter().map(|l| l.count()).sum::<usize>())
        };
        s.spend(cost)?;
        #[cfg(test)]
        VISITED.with(|v| v.set(v.get() + s.symbol_nodes + doc.layers.iter().map(|l| l.count()).sum::<usize>()));
        let hit = hit_test_visible_skipping(doc, p, opts, &|id| passed.contains(&id));
        // Past the art that a clipping path clips comes the path's own fill, drawn behind that art.
        while let Some((clip, _)) = clips.pop_if(|(_, holder)| !hit.as_ref().is_some_and(|h| h.ancestry.contains(holder))) {
            let Some(fill) = doc.node(clip).and_then(|n| n.clip_paint().fill) else { continue };
            if let Some((c, alpha)) = clip_part_sample(s, levels, &fill, HitKind::Fill, p) {
                if alpha >= 1.0 {
                    s.alpha = 1.0;
                    return composite_sample(s, &front, Some((c, clip)));
                }
                if alpha > 0.0 {
                    front.push((c, alpha, clip));
                }
            }
        }
        let Some(h) = hit else {
            return composite_sample(s, &front, None);
        };
        let live = drawn_live(s, doc, &h.ancestry, opts);
        // Only the first source uses selection tolerance. Backdrops must paint the point,
        // even when the source was chosen in Outline view or on an outline-only layer.
        opts = HitOptions { tol: 0.0, outline: false, ignore_layer_preview: true, ..opts };
        if let Some((live, reshaped)) = live {
            s.alpha = 1.0;
            if let Some(c) = live_color_at(s, levels, live, reshaped, p) {
                if s.alpha >= 1.0 {
                    return composite_sample(s, &front, Some((c, live.id)));
                }
                if s.alpha > 0.0 {
                    front.push((c, s.alpha, live.id));
                }
            } else {
                s.coverage_unknown = true;
            }
            if !passed.insert(live.id) {
                return None;
            }
            continue;
        }
        let id = paint_owner(doc, h.leaf);
        let n = doc.node(id)?;
        let paints = |id: &NodeId| doc.node(*id).is_some_and(paints_besides_contents);
        let on_stroke = h.kind == HitKind::Stroke;
        // A clipping path's strokes are drawn over the art it clips, and its fill behind that art.
        if on_stroke
            && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && let Some(holder) = h.ancestry.iter().position(|a| *a == id).and_then(|i| h.ancestry.get(i.checked_sub(1)?))
            && doc.node(*holder).and_then(|g| g.clipping_path()).is_some_and(|c| c.id == id)
        {
            clips.push((id, *holder));
            passed.insert(id);
            let sample = n.clip_paint().stroke.and_then(|strokes| clip_part_sample(s, levels, &strokes, HitKind::Stroke, p));
            match sample {
                Some((c, alpha)) if alpha >= 1.0 => {
                    s.alpha = 1.0;
                    return composite_sample(s, &front, Some((c, id)));
                }
                Some((c, alpha)) if alpha > 0.0 => front.push((c, alpha, id)),
                // The paint of its containers is not sampled.
                _ if h.ancestry.iter().any(|a| *a != id && *a != h.leaf && paints(a)) => s.coverage_unknown = true,
                _ => {}
            }
            continue;
        }
        if let Some((c, alpha)) = path_paint_sample(s, levels, n, h.kind, p) {
            if alpha >= 1.0 {
                s.alpha = 1.0;
                return composite_sample(s, &front, Some((c, id)));
            }
            if alpha > 0.0 {
                front.push((c, alpha, id));
            } else if n.opacity > 0.0 && paints_past_sample(n) || h.ancestry.iter().any(|a| *a != id && *a != h.leaf && paints(a)) {
                // The path is sampled with its geometry effects, but not all it draws is, and the
                // paint of its containers is not sampled.
                s.coverage_unknown = true;
            }
            passed.insert(id);
            continue;
        }
        s.alpha = 1.0;
        let mut color = node_color_at(s, levels, n, on_stroke, p);
        if color.is_none() && on_stroke && fill_covers(n, p) {
            s.alpha = 1.0;
            color = node_color_at(s, levels, n, false, p);
        }
        if let Some(c) = color {
            if s.alpha >= 1.0 {
                return composite_sample(s, &front, Some((c, id)));
            }
            if s.alpha > 0.0 {
                front.push((c, s.alpha, id));
            }
            passed.insert(id);
            continue;
        }
        // Image, placement and symbol sampling report art they can't establish separately. Other
        // kinds can miss for reasons other than transparency, including an unsupported paint. The
        // fills, strokes and live effects of such an object or a container that holds one are not
        // sampled and may paint there. An instance in perspective is sampled flat, so its misses
        // say nothing about what it draws.
        if !reports_empty(n) || n.projection().is_some() || paints_besides_contents(n) || h.ancestry.iter().any(paints) {
            s.coverage_unknown = true;
        }
        if !passed.insert(id) {
            return None;
        }
    }
}

/// The color and opacity at `p` of `part`, the fills or the strokes of a clipping path
/// ([`Node::clip_paint`]), as `kind` says. `None` where they don't cover `p`, and where they could
/// not be sampled, which sets [`Sampler::coverage_unknown`].
fn clip_part_sample(s: &mut Sampler, levels: &mut [Option<Document>], part: &Node, kind: HitKind, p: Point) -> Option<(Color, f32)> {
    let sample = effected_paint_sample(s, levels, part, p).map(|(color, alpha)| (color.unwrap_or(Color::BLACK), alpha));
    if sample.is_none() && kind == HitKind::Fill && !fill_covers(part, p) {
        return None;
    }
    let sample = sample.or_else(|| path_paint_sample(s, levels, part, kind, p)).or_else(|| {
        s.alpha = 1.0;
        let color = node_color_at(s, levels, part, kind == HitKind::Stroke, p)?;
        Some((color, s.alpha))
    });
    // Effects other than geometry effects are not sampled and may paint where the paint is empty.
    let paints = |effect: &vectorcraft_doc::Effect| !vectorcraft_effects::is_geometry_only(&effect.id);
    let effect_may_paint = |alpha: f32| alpha <= 0.0 && part.opacity > 0.0 && has_live_effect(part, paints);
    s.coverage_unknown |= sample.is_none_or(|(_, alpha)| effect_may_paint(alpha));
    sample
}

/// The color and opacity at `p` of path or compound path `n` where geometry effects, its own or
/// those of its fills and strokes, draw it: no color and an opacity of 0 where that art leaves the
/// point empty. `None` without such effects.
fn effected_paint_sample(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, p: Point) -> Option<(Option<Color>, f32)> {
    if !vectorcraft_effects::has_geometry(&n.appearance.effects)
        && !n.appearance.items.iter().any(|item| item.visible() && vectorcraft_effects::has_geometry(item.effects()))
    {
        return None;
    }
    s.spend(n.count())?;
    let mut art = path_paint_art(s.doc, n)?;
    s.spend(art.count())?;
    // Apply object opacity once after composing its paints.
    art.opacity = 1.0;
    s.alpha = 1.0;
    let color = art_color_at(s, levels, [art], p);
    let alpha = color.map_or(0.0, |_| s.alpha * n.opacity.clamp(0.0, 1.0));
    Some((color, alpha))
}

/// Does sampling `n` tell a point its contents leave empty from one it can't establish?
fn reports_empty(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_) | NodeKind::SymbolInstance { .. })
}

/// Has `n`, or a fill or stroke that it draws, a visible live effect that `counts`? A symbol
/// instance passes the effects of a visible fill or stroke on to its art even without a paint.
fn has_live_effect(n: &Node, counts: impl Fn(&vectorcraft_doc::Effect) -> bool) -> bool {
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let any = |effects: &[vectorcraft_doc::Effect]| effects.iter().any(|effect| effect.visible && counts(effect));
    any(&n.appearance.effects)
        || n.appearance
            .items
            .iter()
            .any(|item| item.visible() && item.opacity() > 0.0 && (instance || !item.paint().is_none()) && any(item.effects()))
}

/// Can path `n` paint where [`path_paint_sample`] gives no color: has it a live effect that does more
/// than change its outline, a stroke that a brush draws, or a Transform effect that also scales its
/// strokes or moves its patterns?
fn paints_past_sample(n: &Node) -> bool {
    let moves_paint = |effects: &[vectorcraft_doc::Effect]| {
        effects.iter().any(|effect| {
            effect.visible
                && effect.id == "distort.transform"
                && ["patterns", "strokes"].iter().any(|key| vectorcraft_effects::flag(&effect.params, key, false))
        })
    };
    has_live_effect(n, |effect| !vectorcraft_effects::is_geometry_only(&effect.id))
        || moves_paint(&n.appearance.effects)
        || n.appearance.items.iter().any(|item| {
            let brushed = matches!(item, vectorcraft_doc::AppearanceItem::Stroke(stroke) if stroke.brush.is_some());
            item.visible() && item.opacity() > 0.0 && !item.paint().is_none() && (brushed || moves_paint(item.effects()))
        })
}

/// Can the appearance of `n` paint where its contents are empty: has it a visible fill or stroke,
/// or a visible live effect (a drop shadow)? A symbol instance's fill without effects only stains
/// its art, so it paints nothing where the art is empty.
fn paints_besides_contents(n: &Node) -> bool {
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    has_live_effect(n, |_| true)
        || n.appearance.items.iter().any(|item| item.visible() && item.opacity() > 0.0 && !item.paint().is_none() && !(instance && item.is_fill()))
}

/// Path paint opacity is composited for both native and placed art. Each layer retains
/// its specialized solid, gradient or pattern sampling.
fn path_paint_sample(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, kind: HitKind, p: Point) -> Option<(Color, f32)> {
    let fill_none = n.proxy_paint_only(false, None).is_none_or(Paint::is_none);
    let stroke = kind == HitKind::Stroke || fill_none;
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || n.extras().colorize.is_some() {
        return None;
    }
    // A fill or stroke with a geometry effect of its own is drawn away from the object's path, so
    // which paint shows at the point takes the art, whatever the opacity.
    let own_geometry =
        kind != HitKind::Outline && n.appearance.items.iter().any(|item| item.visible() && vectorcraft_effects::has_geometry(item.effects()));
    // Nested pattern art can leave partial coverage even when its paint is opaque.
    let opaque = n.opacity >= 1.0
        && n.appearance.items.iter().all(|it| !it.visible() || (it.opacity() >= 1.0 && !matches!(it.paint(), Paint::Pattern { .. })));
    if opaque && !own_geometry {
        return None;
    }
    if kind != HitKind::Outline
        && let Some((color, alpha)) = effected_paint_sample(s, levels, n, p)
    {
        if opaque && color.is_none() {
            // A hit beside the art, within the click's tolerance: the object's own paint.
            return None;
        }
        return Some((color.unwrap_or(Color::BLACK), alpha));
    }
    let inks = doc_inks(s.doc);
    let mut sample = (Color::BLACK, 0.0);
    let fill_hit = kind == HitKind::Outline || fill_covers(n, p);
    let visible_strokes = n.appearance.items.iter().filter(|it| !it.is_fill() && it.visible()).count();
    let stroke_geometry = if stroke && visible_strokes > 1 {
        match &n.kind {
            NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => n.stroke_path().map(|bp| (bp, *rule)),
            _ => None,
        }
    } else {
        None
    };
    let stroke_hit = stroke_geometry.as_ref().is_some_and(|(bp, rule)| {
        n.appearance
            .items
            .iter()
            .any(|it| matches!(it, vectorcraft_doc::AppearanceItem::Stroke(st) if st.visible && painted_stroke_hit(st, bp, *rule, p, 0.0)))
    });
    // Sample from the top so paints hidden by opaque coverage consume no work.
    // Outline hits sample the fill even outside its geometry, within hit tolerance.
    for (index, item) in n.appearance.items.iter().enumerate().rev() {
        if !item.visible() || item.opacity() <= 0.0 || item.paint().is_none() || (!item.is_fill() && !stroke) || (item.is_fill() && !fill_hit) {
            continue;
        }
        if stroke_hit
            && let vectorcraft_doc::AppearanceItem::Stroke(st) = item
            && let Some((bp, rule)) = &stroke_geometry
            && !painted_stroke_hit(st, bp, *rule, p, 0.0)
        {
            continue;
        }
        s.alpha = 1.0;
        if let Some(color) = proxy_color(s, levels, n, !item.is_fill(), Some(index), p) {
            let alpha = item.opacity().clamp(0.0, 1.0) * s.alpha;
            sample = mix_sample(inks.as_deref(), (color, alpha), sample);
            if sample.1 >= 1.0 {
                break;
            }
        } else if !matches!(item.paint(), Paint::Pattern { .. }) {
            // Only a pattern leaves gaps: any other paint without a color here was not sampled.
            s.coverage_unknown = true;
        }
    }
    let alpha = sample.1 * n.opacity.clamp(0.0, 1.0);
    Some((sample.0, alpha))
}

/// Geometry for sampling, with one path per paint in appearance order. The hit-test
/// preview groups plain paints together, which can move them below effected paints. A path that is
/// drawn through the art its Transform effects make of it (scaled strokes, moved patterns, copies
/// painted apart) is sampled in that art, as the canvas draws it: each copy has its own arrowheads,
/// and its paints lie under those of the copy above.
fn path_paint_art(doc: &Document, n: &Node) -> Option<Node> {
    if vectorcraft_effects::has_transform_art(n)
        && let Some(mut art) = vectorcraft_effects::reshape(Some(doc), n, None)
    {
        // Past a budget an object keeps its effects: its art would be made again without end.
        let mut left = false;
        art.walk(&mut |c| left |= vectorcraft_effects::has_transform_art(c));
        if !left {
            // Before the raster effects go: a Transform effect of a paint measures those before it.
            split_paints(&mut art);
            paints_alone(&mut art);
            // The hit on the object already took these into account.
            (art.locked, art.blend) = (false, Default::default());
            return Some(art);
        }
    }
    paint_paths(n)
}

/// Path or compound path `n` as a group of one path per paint in appearance order, reshaped by the
/// geometry effects of `n` and of that paint. The paths clip nothing. `None` for other objects.
fn paint_paths(n: &Node) -> Option<Node> {
    use vectorcraft_effects::{GeomContext, apply_geometry_carrying, apply_geometry_with};
    let (path, rule) = match &n.kind {
        NodeKind::Path { path, rule, .. } => (path.clone(), *rule),
        NodeKind::Compound { children, rule } => {
            (craft_geom::PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule)
        }
        _ => return None,
    };
    let ctx = GeomContext::of(n);
    let (geometry, carry) = apply_geometry_carrying(&n.appearance.effects, &path, path.bounds().unwrap_or_default(), &ctx);
    // The items' effects measure their raster effects as the Transform effects that ran left them.
    let ctx = ctx.after(&carry);
    let bounds = geometry.bounds().unwrap_or_default();
    let mut pieces = Vec::new();
    let mut appearance_base = (*n.appearance).clone();
    appearance_base.items.clear();
    appearance_base.effects.clear();
    for item in n.appearance.items.iter().filter(|item| item.visible() && !item.paint().is_none()) {
        let path = apply_geometry_with(item.effects(), &geometry, bounds, &ctx.item(item));
        let mut appearance = appearance_base.clone();
        appearance.items = vec![item.clone()];
        appearance.items[0].effects_mut().clear();
        let mut piece = Node::path(n.id, path, appearance);
        if let NodeKind::Path { rule: r, .. } = &mut piece.kind {
            *r = rule;
        }
        pieces.push(Arc::new(piece));
    }
    Some(Node::group(n.id, pieces))
}

/// Each opaque path and compound path in groups of `art` as its [`paint_paths`], so that a fill over
/// a stroke is sampled over it, and a paint that effects of its own move where they draw it (random
/// effects go by the path's id, which the sampler changes). The clipping paths of clip groups in the
/// art stay as they are.
fn split_paints(art: &mut Node) {
    let clipping = art.clipping_path_index().filter(|_| art.clips());
    if let NodeKind::Group { children, .. } = &mut art.kind {
        children.iter_mut().enumerate().filter(|(i, _)| Some(*i) != clipping).for_each(|(_, c)| split_paints(Arc::make_mut(c)));
    } else if art.opacity >= 1.0
        && let Some(paints) = paint_paths(art)
    {
        *art = paints;
    }
}

/// Leave only the paints of `n` and the objects in it, and the geometry effects of their fills
/// and strokes: samples take no color from shadows and other raster effects, nor from masks.
fn paints_alone(n: &mut Node) {
    n.appearance.effects.clear();
    for item in &mut n.appearance.items {
        item.effects_mut().retain(|e| vectorcraft_effects::is_geometry(&e.id));
    }
    if n.extras().mask.is_some() {
        n.extras_mut().mask = None;
    }
    if matches!(n.kind, NodeKind::Group { .. }) {
        for c in n.children_mut().into_iter().flatten() {
            paints_alone(Arc::make_mut(c));
        }
    }
}

/// Source-over composition in document inks for CMYK, or display RGB otherwise.
/// Ink amounts remain in their model across appearance and nested-art boundaries.
fn mix_sample(inks: Option<&Cms>, below: (Color, f32), above: (Color, f32)) -> (Color, f32) {
    let (ab, at) = (below.1.clamp(0.0, 1.0), above.1.clamp(0.0, 1.0));
    // Preserve the original color model when no colors need to be mixed.
    if ab <= 0.0 || at >= 1.0 {
        return (above.0, at);
    }
    if at <= 0.0 {
        return (below.0, ab);
    }
    let alpha = at + ab * (1.0 - at);
    if alpha <= 0.0 {
        return (Color::BLACK, 0.0);
    }
    if let Some(cms) = inks {
        let b = cms.to_cmyk(&below.0, cms.settings().intent);
        let t = cms.to_cmyk(&above.0, cms.settings().intent);
        let [c, m, y, k] = std::array::from_fn(|i| (t[i] * at + b[i] * ab * (1.0 - at)) / alpha);
        return (Color::cmyk(c, m, y, k), alpha);
    }
    let [br, bg, bb] = below.0.to_rgb();
    let [tr, tg, tb] = above.0.to_rgb();
    let rgba = vectorcraft_color::blend::composite(vectorcraft_color::BlendMode::Normal, [br, bg, bb, ab], [tr, tg, tb, at]);
    let [r, g, b] = cms::active().srgb_to_rgb([rgba[0], rgba[1], rgba[2]]);
    (Color::rgb(r, g, b), rgba[3])
}

/// Combine translucent foreground solids, retaining coverage across nested art boundaries.
fn composite_sample(s: &mut Sampler, front: &[(Color, f32, NodeId)], below: Option<(Color, NodeId)>) -> Option<(Color, NodeId)> {
    let Some((_, _, source)) = front.first() else { return below };
    let inks = doc_inks(s.doc);
    let mut sample = below.map_or((Color::BLACK, 0.0), |(c, _)| (c, s.alpha));
    for (color, alpha, _) in front.iter().rev() {
        sample = mix_sample(inks.as_deref(), sample, (*color, *alpha));
    }
    s.alpha = sample.1;
    Some((sample.0, *source))
}

/// Whether the fill of path or compound path `n` covers `p`.
fn fill_covers(n: &Node, p: Point) -> bool {
    #[cfg(test)]
    FILL_TESTS.with(|n| n.set(n.get() + 1));
    match &n.kind {
        NodeKind::Path { path, rule, .. } => fill_contains(&path.to_bezpath(), *rule, p),
        NodeKind::Compound { rule, .. } => n.stroke_path().is_some_and(|bp| fill_contains(&bp, *rule, p)),
        _ => false,
    }
}

/// The outermost object in `ancestry`, a hit's path through `doc` with `opts`, of which the canvas
/// draws evaluated art, not the objects it holds: a blend, an envelope (other than one whose contents
/// are being edited), or a repeat, a mesh or a placed document that geometry effects of its own
/// reshape. The flag tells whether such effects reshape the art that was hit: not for a source that
/// isolation mode edits, nor for a placed document that is not read, whose effects draw nothing.
fn drawn_live<'d>(s: &Sampler, doc: &'d Document, ancestry: &[NodeId], opts: HitOptions) -> Option<(&'d Node, bool)> {
    let depth = |id: NodeId| ancestry.iter().position(|a| *a == id);
    // A page can also draw its saved preview, which is not read here.
    let draws = |n: &Node| {
        let boxes = s.doc.symbol_boxes();
        vectorcraft_effects::preview::drawn_own_art(&boxes, n).is_some_and(|art| art.reach_bounds_with(&boxes).is_some())
    };
    ancestry.iter().filter_map(|id| doc.node(*id)).find_map(|n| {
        let edited = ancestry.last() != Some(&n.id) && opts.scope.is_some_and(|scope| depth(scope) >= depth(n.id));
        let reshaped = !edited
            && own_effects_reshape(doc, n.id, opts)
            && !matches!(&n.kind, NodeKind::PlacedDocument(pd) if (s.placed)(s.doc, pd).is_none() && !draws(n));
        (reshaped || matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { editing: false, .. })).then_some((n, reshaped))
    })
}

/// The color the art blend or envelope `n` draws shows at `p`, sampled as [`art_color_at`] samples
/// art: a blend's keys and steps, an envelope's distorted contents, symbol instances in them by
/// their symbols' art. With `reshaped`, the art any live object draws with its own geometry effects.
/// Evaluating it counts the objects it holds, and the art made counts its objects. When less work is
/// left than the steps of its blends make in all, the steps that copy a nested blend included
/// ([`vectorcraft_doc::blend::blend_steps_made`]), it is not evaluated.
fn live_color_at(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, reshaped: bool, p: Point) -> Option<Color> {
    let steps = vectorcraft_doc::blend::blend_steps_made(n);
    if s.work < steps {
        // Too little work is left for the steps the blends make.
        s.spend(steps)?;
    }
    s.spend(n.count())?;
    #[cfg(test)]
    EXPANSIONS.with(|e| e.set(e.get() + 1));
    let boxes = s.doc.symbol_boxes();
    let drawn = if reshaped { vectorcraft_effects::preview::drawn_own_art(&boxes, n) } else { None };
    let art = drawn.unwrap_or_else(|| vectorcraft_effects::expand_live_deep(Some(s.doc), n));
    s.spend(art.count())?;
    // The art made of a placed document, `n` itself or one in it, names the images, symbols and patterns
    // of its file.
    let files = if placed::names_file_resources(&art) { boxes.placed_resources() } else { None };
    match files {
        Some(files) => {
            // A placed document that a symbol or a pattern shows is read from the document it is in. Those
            // of a placed file show their saved previews.
            let (doc, find) = (s.doc, s.placed);
            let read = |of: &Document, pd: &PlacedDocument| find(if std::ptr::eq(of, &*files) { doc } else { of }, pd);
            color_in(s, &files, &read, levels.len(), art, p)
        }
        None => art_color_at(s, levels, [art], p),
    }
}

#[cfg(test)]
thread_local! {
    static SOURCE_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FILL_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The blends and envelopes [`live_color_at`] has evaluated on this thread.
    static EXPANSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The objects the hit tests of [`color_under`] may have visited on this thread: every object
    /// of the document hit, and the symbols' art.
    static VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The color `n` shows at `p`: an image's pixels, a mesh's interpolated patch color, a symbol
/// instance's art, or the color of its fill (or its stroke, when the stroke was hit or there is no
/// fill) there. Images, symbols and patterns are looked up in the sampled document.
fn node_color_at(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, on_stroke: bool, p: Point) -> Option<Color> {
    match &n.kind {
        NodeKind::Image(_) => image_color_at(s, n, p),
        NodeKind::Mesh(m) => {
            // Finding the patch point looks at 17 × 17 points of every patch: a hundred count as one unit.
            s.spend((m.rows as usize).saturating_mul(m.cols as usize).saturating_mul(17 * 17) / 100)?;
            let (r, c, u, v) = m.locate(p)?;
            Some(m.color_at(r, c, u, v).0)
        }
        // The instance's fill only stains its art: where the art paints nothing, nothing shows.
        NodeKind::SymbolInstance { symbol, xf } => symbol_color_at(s, levels, n, symbol, *xf, p),
        NodeKind::PlacedDocument(pd) => placed_color_at(s, levels, pd, p),
        _ => paint_sample(s, levels, n, on_stroke, p),
    }
}

/// The color the art of placed document `pd` (a linked PDF page, a placed `.ai` or VectorCraft
/// file) shows at `p`. The sampler uses the file's own coordinates, images, symbols and patterns.
/// A nested placed document uses cached art only when its full bytes are accessible from storage
/// or the permission-checked file cache. With only a saved preview or at the art depth limit,
/// it samples that pixel. The art counts as work and uses two scratch levels per placement.
fn placed_color_at(s: &mut Sampler, levels: &mut [Option<Document>], pd: &PlacedDocument, p: Point) -> Option<Color> {
    // At the placed-art depth limit the canvas uses the saved preview too.
    if levels.is_empty() {
        return placed_preview_color_at(s, pd, p);
    }
    let Some(read) = (s.placed)(s.doc, pd) else {
        return placed_preview_color_at(s, pd, p);
    };
    let to_doc = s.require_coverage(pd.art_xf(read.frame))?;
    if to_doc.determinant().abs() < 1e-12 {
        s.coverage_unknown = true;
        return None;
    }
    s.spend(read.art.count())?;
    color_in(s, &read.doc, s.placed, levels.len(), (*read.art).clone(), to_doc.inverse() * p)
}

/// [`art_color_at`] of art whose images, symbols and patterns are those of `doc`, not of the sampled
/// document, and whose placed documents `placed` reads. It uses one of the `levels` left itself.
fn color_in(
    s: &mut Sampler,
    doc: &Document,
    placed: &dyn Fn(&Document, &PlacedDocument) -> Option<Arc<placed::ReadDocument>>,
    levels: usize,
    art: Node,
    p: Point,
) -> Option<Color> {
    let symbol_nodes = doc.symbols.iter().map(|x| x.art.count()).sum();
    let mut inner = Sampler {
        doc,
        placed,
        opts: s.opts,
        raster_sample: s.raster_sample,
        symbol_nodes,
        work: s.work,
        initial_hit: false,
        exhausted: false,
        no_memory: None,
        coverage_unknown: false,
        alpha: 1.0,
        patterns: s.patterns,
    };
    // The scratch documents hold the sampled document's symbols: this art gets its own.
    let mut deeper: Vec<Option<Document>> = (1..levels).map(|_| None).collect();
    let c = art_color_at(&mut inner, &mut deeper, [art], p);
    s.alpha = inner.alpha;
    s.work = inner.work;
    s.exhausted |= inner.exhausted;
    s.no_memory = s.no_memory.or(inner.no_memory);
    s.coverage_unknown |= inner.coverage_unknown;
    c
}

/// Sample only the placement's own saved preview, including at the art depth limit.
fn placed_preview_color_at(s: &mut Sampler, pd: &PlacedDocument, p: Point) -> Option<Color> {
    let blob = s.require_coverage(s.doc.images.get(&pd.key))?;
    let bytes = if blob.is_proxy() { &blob.bytes } else { s.require_coverage(blob.proxy.as_ref())? };
    let preview = s.require_coverage(pd.preview_image(bytes))?;
    if preview.xf.determinant().abs() < 1e-12 {
        s.coverage_unknown = true;
        return None;
    }
    let mime = if bytes.starts_with(&[0xff, 0xd8]) { "image/jpeg" } else { "image/png" };
    let preview_blob = ImageBlob { mime: mime.into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() };
    sample_image_blob(s, &preview_blob, preview.xf.inverse() * p, (preview.width, preview.height))
}

/// The color the art of symbol `name` shows at `p` as instance `inst` draws it: stained by the
/// instance's fill and placed in the document by `xf` (through the symbol's 9-slice guides when it
/// has them), its strokes and patterns unscaled. The objects the guides add count as work too.
fn symbol_color_at(s: &mut Sampler, levels: &mut [Option<Document>], inst: &Node, name: &str, xf: Affine, p: Point) -> Option<Color> {
    if xf.determinant().abs() < 1e-12 {
        s.coverage_unknown = true;
        return None;
    }
    let doc = s.doc;
    let sym = s.require_coverage(doc.symbols.iter().find(|s| s.name == name))?;
    s.spend(sym.art.count())?;
    let art = vectorcraft_brush::instance_art(&sym.art, inst);
    let art = match doc.symbol_slice_map(name, xf) {
        Some(m) => {
            let most = usize::try_from(m.most_placed(&art, doc)).unwrap_or(usize::MAX).saturating_sub(sym.art.count());
            if s.work < most {
                // Too little work is left for the most objects the guides can make.
                s.spend(most)?;
            }
            let placed = m.place(&art, doc);
            s.spend(placed.count().saturating_sub(sym.art.count()))?;
            placed
        }
        None => {
            let mut art = art;
            art.transform(xf, false);
            art
        }
    };
    art_color_at(s, levels, [art], p)
}

/// The `appearance.copyFrom` params that name `source` for a click at `p`: the object, and for type
/// whose characters or paragraphs differ, the character there (`at`).
pub(crate) fn source_params(cx: &ToolContext, source: NodeId, p: Point) -> Value {
    let at = cx.doc.node(source).and_then(|n| match &n.kind {
        NodeKind::Text(t) if t.runs.len() > 1 || !t.paras.is_empty() => {
            crate::touchtype::char_byte_at(n, t, crate::direct::to_stored(cx, source) * p)
        }
        _ => None,
    });
    match at {
        Some(at) => json!({ "source": source.0, "at": at }),
        None => json!({ "source": source.0 }),
    }
}

/// The style of the character of `n` at `p`, for type whose characters differ in fill, stroke or the
/// weight of a painted stroke. None for anything else, which gives the paint behind its proxy wherever it is clicked.
fn mixed_type_style(n: &Node, p: Point) -> Option<(&vectorcraft_doc::TextObject, &vectorcraft_doc::CharStyle)> {
    let t: &vectorcraft_doc::TextObject = if let NodeKind::Text(t) = &n.kind { t } else { return None };
    if n.extras().colorize.is_some() {
        return None;
    }
    let first = t.proxy_styles().next()?;
    if t.proxy_styles().all(|st| st.fill == first.fill && st.stroke == first.stroke && (st.stroke.is_none() || st.stroke_width == first.stroke_width))
    {
        return None;
    }
    Some((t, &t.run_with(crate::touchtype::char_byte_at(n, t, p)?)?.style))
}

/// Whether the source, clicked at `p`, has fill or stroke paint for an attribute sample.
pub(crate) fn has_sampleable_paint(cx: &ToolContext, id: vectorcraft_doc::NodeId, p: Point) -> bool {
    cx.doc.node(id).is_some_and(|n| {
        if let NodeKind::Text(t) = &n.kind
            && n.extras().colorize.is_none()
        {
            let st = mixed_type_style(n, crate::direct::to_stored(cx, id) * p).map(|(_, st)| st).or_else(|| t.proxy_styles().next());
            return [true, false].into_iter().any(|fill| {
                n.appearance
                    .paint_at(None, fill)
                    .or_else(|| st.map(|st| if fill { &st.fill } else { &st.stroke }))
                    .is_some_and(|paint| !paint.is_none())
            });
        }
        [false, true].into_iter().any(|stroke| n.proxy_paint_only(stroke, None).is_some_and(|paint| !paint.is_none()))
    })
}

/// Map `p` to flat text for type in perspective, returning None if the inverse fails.
/// Other objects keep the point.
fn flat_point(n: &Node, p: Point) -> Option<Point> {
    if matches!(n.kind, NodeKind::Text(_))
        && let Some(h) = n.projection()
    {
        h.inverse()?.apply(p)
    } else {
        Some(p)
    }
}

/// The color type `t` shows at `p` ([`flat_point`]), where its character has the style `st`: its
/// fill, or its stroke when the stroke was hit or there is no fill.
fn type_color_at(
    s: &mut Sampler,
    levels: &mut [Option<Document>],
    t: &vectorcraft_doc::TextObject,
    st: &vectorcraft_doc::CharStyle,
    on_stroke: bool,
    p: Point,
) -> Option<Color> {
    // A failed nested sample must not leave its coverage on the next paint.
    s.alpha = 1.0;
    let stroke = on_stroke || st.fill.is_none();
    let paint = if stroke { &st.stroke } else { &st.fill };
    if let Paint::Solid { color, .. } = paint {
        return Some(*color);
    }
    let own = t.local_bounds();
    let bounds = if stroke { vectorcraft_doc::appearance::stroke_paint_bounds(own, st.stroke_width) } else { own };
    paint_color(s, levels, paint, t.xf, bounds, p)
}

/// The colour of `n`'s fill (or its stroke, when the stroke was hit or there is no fill) at `p`,
/// sampled in the paint's own space (text space for type runs) and box. A pattern gives the color
/// of its tile art at `p` ([`pattern_color_at`]). Type with several fills or strokes gives those of
/// its character there.
fn paint_sample(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, on_stroke: bool, p: Point) -> Option<Color> {
    if let Some((t, st)) = mixed_type_style(n, p) {
        return type_color_at(s, levels, t, st, on_stroke, flat_point(n, p)?);
    }
    let fill_none = n.proxy_paint_only(false, None).is_none_or(Paint::is_none);
    let stroke = on_stroke || fill_none;
    // Type takes its paint from its characters, and a colorized object from its colorize paint.
    let mut items = n.appearance.items.iter().enumerate().filter(|(_, it)| it.is_fill() != stroke).peekable();
    if items.peek().is_none() || matches!(n.kind, NodeKind::Text(_)) || (!stroke && n.extras().colorize.is_some()) {
        return proxy_color(s, levels, n, stroke, None, p);
    }
    // The visible fills (or strokes) from the top: where one leaves a gap, the next shows. Of a
    // path's strokes, only the ones that reach `p` count, when any does (a click within the hit
    // tolerance of a stroke may reach none).
    let mut visible: Vec<usize> = items.filter_map(|(i, it)| it.visible().then_some(i)).collect();
    // With at most one visible stroke, reach testing cannot change which paint is sampled.
    // Avoid rebuilding a long path just to keep that same stroke in the list.
    if stroke
        && visible.len() > 1
        && let (NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. }, Some(bp)) = (&n.kind, n.stroke_path())
    {
        let reach = |i: &usize| matches!(n.appearance.items.get(*i), Some(vectorcraft_doc::AppearanceItem::Stroke(st)) if painted_stroke_hit(st, &bp, *rule, p, 0.0));
        if visible.iter().any(&reach) {
            visible.retain(&reach);
        }
    }
    for &i in visible.iter().rev() {
        if let Some(c) = proxy_color(s, levels, n, stroke, Some(i), p) {
            return Some(c);
        }
    }
    None
}

/// The color the paint behind `n`'s Fill (or Stroke) proxy for `item` ([`Node::proxy_paint`])
/// shows at `p`. Only a gradient or a pattern has `n` measured for the paint's space and box.
fn proxy_color(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, stroke: bool, item: Option<usize>, p: Point) -> Option<Color> {
    // A failed nested sample must not leave its coverage on the next paint.
    s.alpha = 1.0;
    let p = flat_point(n, p)?;
    match n.proxy_paint_only(stroke, item)? {
        Paint::None => None,
        Paint::Solid { color, .. } => Some(*color),
        _ => {
            let (paint, to_doc, bounds) = n.proxy_paint(stroke, item)?;
            paint_color(s, levels, paint, to_doc, bounds, p)
        }
    }
}

/// The color `paint`, in a space `to_doc` places in the document and with box `bounds` there,
/// shows at `p`. A pattern gives the color of its tile art at `p` ([`pattern_color_at`]).
fn paint_color(s: &mut Sampler, levels: &mut [Option<Document>], paint: &Paint, to_doc: Affine, bounds: Rect, p: Point) -> Option<Color> {
    if paint.is_none() {
        return None;
    }
    if let Paint::Pattern { pattern, xf } = paint {
        return pattern_color_at(s, levels, pattern, to_doc * *xf, p);
    }
    let p = if to_doc.determinant().abs() > 1e-12 { to_doc.inverse() * p } else { p };
    // Two spot inks side by side in a gradient print over each other, separated by the settings
    // the document's ink planes are drawn through.
    let settings = doc_inks(s.doc);
    let shown = match &settings {
        Some(cms) => cms::with_active(cms.clone(), || vectorcraft_doc::inks::shown_paint(s.doc, paint)),
        None => vectorcraft_doc::inks::shown_paint(s.doc, paint),
    };
    paint_color_at(&shown, Some(bounds), p, settings.as_deref())
}

/// The color pattern `name`, placed in the document by `xf`, shows at `p`: the color of the
/// composited tile art there. A point the tiles leave empty has no color. A pattern the document
/// lacks shows [`MISSING_PATTERN`], and one nested too deep for the canvas to draw its tiles the one
/// color the canvas fills with ([`vectorcraft_doc::PatternDef::stand_in_paint`]).
fn pattern_color_at(s: &mut Sampler, levels: &mut [Option<Document>], name: &str, xf: Affine, p: Point) -> Option<Color> {
    if xf.determinant().abs() < 1e-12 {
        return None;
    }
    let [r, g, b] = MISSING_PATTERN;
    let doc = s.doc;
    let Some(def) = doc.patterns.iter().find(|d| d.name == name) else { return Some(Color::rgb8(r, g, b)) };
    if def.art.is_empty() {
        return None;
    }
    if def.nests_too_deep(xf, s.patterns) {
        s.spend(def.stand_in_work())?;
        let brushes = vectorcraft_brush::BrushLookup::default();
        let Some(found) = def.stand_in_paint(false, &|st| brushes.stroke(doc, st).is_some()) else { return Some(Color::rgb8(r, g, b)) };
        let Paint::Solid { color, .. } = found.paint else { return None };
        s.alpha = found.opacity;
        return Some(color);
    }
    s.patterns += 1;
    let c = tiles_color_at(s, levels, def, xf, p);
    s.patterns -= 1;
    c
}

/// The color and coverage of all tile art of pattern `def`, placed in the document by `xf`, at `p`.
fn tiles_color_at(s: &mut Sampler, levels: &mut [Option<Document>], def: &vectorcraft_doc::PatternDef, xf: Affine, p: Point) -> Option<Color> {
    let doc = s.doc;
    // Sampled in pattern space, one tile at a time from the front, among the tiles whose art reaches
    // the point (or meets it at an edge). The art moves by whole tiles, and the patterns it is
    // painted with move with it.
    let q = xf.inverse() * p;
    let near = Rect::from_points(q, q).inflate(1e-6, 1e-6);
    let (mut art_nodes, mut instances) = (0, false);
    for a in &def.art {
        a.walk(&mut |n| {
            art_nodes += 1;
            instances |= matches!(n.kind, NodeKind::SymbolInstance { .. });
        });
    }
    // Symbol instances in the art are measured by their symbols' art.
    s.spend(1 + art_nodes + if instances { s.symbol_nodes } else { 0 })?;
    let (symbols, brushes) = (doc.symbol_boxes(), vectorcraft_effects::preview::BrushBoxes::default());
    // Geometry effects can move the art, except in Outline mode, which samples it without them.
    let measure = |a: &Node| {
        if s.opts.outline {
            return (a.visual_bounds_with(&symbols), None);
        }
        let boxes = vectorcraft_effects::preview::art_and_painted_bounds(&symbols, &brushes, a);
        (boxes.art, boxes.painted)
    };
    let (bounds, painted): (Vec<Option<Rect>>, Vec<Option<Rect>>) = def.art.iter().filter(|a| a.visible).map(|a| measure(a)).unzip();
    let reaches = |m: Affine| bounds.iter().any(|b| b.is_none_or(|b| m.transform_rect_bbox(b).inflate(1e-6, 1e-6).contains(q)));
    let scaling = vectorcraft_doc::Scaling { patterns: true, ..Default::default() };
    let own = def.art_bounds();
    // The canvas lists its tiles by the boxes of all that the art paints, with the room of its raster
    // effects and its brush art. These boxes have the same room, so a pattern past the limit on tile
    // positions is past it here too. Outline mode leaves the effects out.
    let outside = |b: &Rect| !def.tile.contains_rect(*b) && own.is_none_or(|own| !own.contains_rect(*b));
    let painted: Vec<Rect> = if s.opts.outline {
        bounds.iter().flatten().copied().filter(Rect::is_finite).reduce(|a, b| a.union(b)).filter(outside).into_iter().collect()
    } else {
        painted.into_iter().flatten().filter(Rect::is_finite).filter(outside).collect()
    };
    // Listing the tiles looks at every tile position near the point widened by the box around the
    // tile and its art, at most 250,000. A hundred positions count as one unit, counted first. So do
    // the positions of the painted boxes, near the point and in a whole period.
    let listed = own.map_or(def.tile, |b| def.tile.union(b));
    let (w, h) = (def.width(), def.height());
    let (sx, sy) = def.tile_type.steps(w, h);
    let n = ((near.width() + listed.width() + 2.0 * w) / sx + 3.0) * ((near.height() + listed.height() + 2.0 * h) / sy + 3.0);
    s.spend(if n.is_finite() && n > 0.0 { n.min(250_000.0) as usize / 100 } else { 0 })?;
    if !painted.is_empty() {
        s.spend(def.painted_positions(near, &painted) / 100)?;
    }
    let offsets = def.offsets_reaching(near, &painted);
    // Each tile position is checked against each piece of art: a hundred checks count as one unit.
    s.spend(offsets.len().saturating_mul(bounds.len().max(1)) / 100)?;
    let inks = doc_inks(doc);
    let mut sample = (Color::BLACK, 0.0);
    for (k, m) in offsets.into_iter().rev().map(|o| def.instance_xf(o)).filter(|m| reaches(*m)).enumerate() {
        // A tile past the limit may paint the point: the sample gives no color.
        if k == MAX_TILES {
            s.exhausted = true;
            return None;
        }
        s.spend(1 + art_nodes)?;
        let art = def.art.iter().map(|a| {
            let mut n = (**a).clone();
            vectorcraft_doc::pattern::place_art(&mut n, m, scaling);
            n
        });
        s.alpha = 1.0;
        if let Some(c) = art_color_at(s, levels, art, q) {
            // Reverse paint order: each remaining tile is below the accumulated foreground.
            sample = mix_sample(inks.as_deref(), (c, s.alpha), sample);
            if sample.1 >= 1.0 {
                break;
            }
        }
    }
    s.alpha = sample.1;
    (sample.1 > 0.0).then_some(sample.0)
}

/// The color the front-most of `art` (in paint order, in the space of `p`) shows at `p`, sampled
/// as [`node_color_at`] samples an object, with no tolerance around outlines and strokes: only
/// what it paints at `p` counts. The art is hit in the first of `levels`, a scratch document with
/// the sampled document's symbols, made on first use and emptied for each new piece of art; art
/// inside it uses the levels after it. With no level left, the whole sample gives no color.
fn art_color_at(s: &mut Sampler, levels: &mut [Option<Document>], art: impl IntoIterator<Item = Node>, p: Point) -> Option<Color> {
    let Some((slot, deeper)) = levels.split_first_mut() else {
        s.exhausted = true;
        return None;
    };
    let doc = s.doc;
    let scratch = slot.get_or_insert_with(|| {
        let mut d = Document::new(1.0, 1.0);
        d.symbols = doc.symbols.clone();
        d
    });
    let layer = s.require_coverage(scratch.layers.first())?;
    let (layer, placed) = (layer.id, layer.children().map(|c| c.iter().map(|n| n.id).collect::<Vec<_>>()).unwrap_or_default());
    for id in placed {
        s.require_coverage(scratch.remove(id).ok())?;
    }
    let mut seeded = false;
    for mut n in art {
        seeded |= paints_by_id(&n, s.opts.hide_templates);
        renumber(scratch, &mut n);
        s.require_coverage(scratch.insert(Some(layer), usize::MAX, n).ok())?;
    }
    let opts = HitOptions { scope: None, tol: 0.0, outline: false, ..s.opts };
    let color = color_under(s, scratch, deeper, p, opts).map(|(c, _)| c);
    // With their new ids, objects that a Random Transform effect places are not where the canvas draws them.
    s.coverage_unknown |= seeded && color.is_none();
    color
}

/// Does art `n` paint something that a Transform effect with Random places by the object's id?
fn paints_by_id(n: &Node, hide_templates: bool) -> bool {
    n.visible && n.opacity > 0.0 && !(hide_templates && n.is_template()) && placed_by_id(n, hide_templates, true)
}

/// Does a Transform effect with Random place `n` or something in it by its id? With `alone`, `n` is
/// drawn as itself, and a fill or stroke that draws nothing does not count. Otherwise `n` is a
/// clipping path or a part of an object made from its members, such as a blend, an envelope or a
/// group with a live effect, and its shape counts whatever it paints.
fn placed_by_id(n: &Node, hide_templates: bool, alone: bool) -> bool {
    let seeded = vectorcraft_effects::is_id_seeded;
    let own = if alone {
        has_live_effect(n, seeded)
    } else {
        n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|item| item.effects())).any(seeded)
    };
    let group = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    let plain = alone && group && n.extras().shaper.is_none() && !has_live_effect(n, |_| true);
    // Hidden members still shape the steps of a blend and the outline of a compound path.
    let takes_hidden = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Compound { .. });
    let clip_at = n.clipping_path_index();
    own || n.children().into_iter().flatten().enumerate().any(|(i, c)| {
        // A hidden clipping path still clips.
        let clip = clip_at == Some(i);
        let shown = c.visible && c.opacity > 0.0 && !(hide_templates && c.is_template());
        (clip || takes_hidden || shown) && placed_by_id(c, hide_templates, plain && !clip)
    })
}

/// Gives `n` and everything in it new ids from `doc` (pattern instances all have id 0).
fn renumber(doc: &mut Document, n: &mut Node) {
    n.id = doc.alloc_id();
    n.remap_blend_child_ids(|n| {
        for c in n.children_mut().into_iter().flatten() {
            renumber(doc, std::sync::Arc::make_mut(c));
        }
    });
}

/// The color of image `n`'s pixels at `p`, averaged over the raster sample size: a CMYK image's ink
/// amounts as they are, other images' sRGB pixels in the working RGB space (the color that shows
/// as that pixel). An image in the art that a blend or an envelope makes of a placed file, the file's
/// saved preview included, is looked up in that file.
fn image_color_at(s: &mut Sampler, n: &Node, p: Point) -> Option<Color> {
    let NodeKind::Image(im) = &n.kind else { return None };
    // A distorted image's pixel under `p` is found through its projective map.
    let px = if n.is_distorted_image() {
        s.require_coverage(n.image_map().and_then(|map| map.inverse()).and_then(|map| map.apply(p)))?
    } else {
        if im.xf.determinant().abs() < 1e-12 {
            s.coverage_unknown = true;
            return None;
        }
        im.xf.inverse() * p
    };
    let blob = s.require_coverage(s.doc.placed_blob(&im.key))?;
    sample_image_blob(s, &blob, px, (im.width, im.height))
}

/// The color of `blob`'s pixels at `px`, in the pixel space of an image object `object` pixels in
/// size, averaged over `raster_sample` pixels, as [`image_color_at`] gives it. Without the memory
/// for a CMYK image's ink amounts it ends the whole sample, so that neither the image's RGB nor the
/// art below it is taken for its color.
fn sample_image_blob(s: &mut Sampler, blob: &ImageBlob, px: Point, object: (u32, u32)) -> Option<Color> {
    let Ok(inks) = blob.try_sample_cmyk_object(px.x, px.y, object, s.raster_sample) else {
        s.no_memory.get_or_insert(s.work);
        s.work = 0;
        s.exhausted = true;
        return None;
    };
    if let Some(inks) = inks {
        let [c, m, y, k] = inks.map(|v| f32::from(v) / 255.0);
        return Some(Color::cmyk(c, m, y, k));
    }
    let [r, g, b, _] = match blob.sample_object_srgb(px.x, px.y, object, s.raster_sample) {
        ImageObjectSample::Color(rgba) => rgba,
        ImageObjectSample::Empty => return None,
        ImageObjectSample::Unavailable => {
            s.coverage_unknown = true;
            return None;
        }
    };
    let [r, g, b] = vectorcraft_color::cms::active().srgb_to_rgb([r, g, b].map(|v| f32::from(v) / 255.0));
    Some(Color::rgb(r, g, b))
}

/// The selected gradient mesh, editable and in isolation mode inside the isolated object, and its
/// points that an Eyedropper click at `p` recolors ([`crate::meshedit::color_points`]): the topmost
/// visible object within reach of `p` (locked art included, clipping applied) must be that mesh, or `p`
/// lies on the grid that the mesh's own effects draw it away from ([`crate::meshedit::moved_grid_at`]),
/// and the points are its point within reach of `p`, else the four points around its patch under `p`.
fn selected_mesh_points(cx: &ToolContext, p: Point) -> Option<(NodeId, Vec<usize>)> {
    let tol = cx.tol(5.0);
    let opt = sample_options(cx);
    let opt = HitOptions { tol: opt.tol.max(tol), ..opt };
    let hit = hit_test_visible(cx.doc, p, opt).map(|h| h.leaf);
    let leaf = crate::meshedit::moved_grid_at(cx.doc, cx.selection, p, opt, hit, crate::meshedit::is_gradient_mesh).or(hit)?;
    if !cx.selection.contains(leaf) || !cx.editable_in_isolation()(leaf) {
        return None;
    }
    Some((leaf, crate::meshedit::color_points(cx.doc, leaf, p, tol)?))
}

impl Tool for EyedropperTool {
    fn id(&self) -> &'static str {
        "eyedropper"
    }

    fn deactivate(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.text_selection.deactivate(cx)
    }

    fn press_shown(&mut self, shown: &ToolContext, _now: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        self.pointer(shown, ev)
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if ev.kind != PointerKind::Down {
            return vec![];
        }
        let Some(click) = self.click(cx, ev.pos, ev.mods, true) else { return vec![] };
        match click {
            Click::ImageTrace(binding) => {
                // The panel knows whether this hits an opaque source pixel. It clears the binding
                // and restores the previous tool only after accepting a color, not on a miss.
                vec![Action::Dialog("imageTraceIgnoreColor".into(), json!({ "binding": binding, "point": [ev.pos.x, ev.pos.y] }))]
            }
            Click::NoMemory => vec![Action::Status(NO_MEMORY.into())],
            Click::BrushKeyColor(c, _) => {
                let back = self.take_back();
                self.brush_key_color = false;
                vec![Action::Dialog("brushKeyColor".into(), json!({ "color": color_json(&c) })), Action::SwitchTool(back)]
            }
            Click::Back(back) => {
                self.stop = None;
                self.point = None;
                vec![Action::SwitchTool(back)]
            }
            Click::Paper(color) => vec![Action::Exec("paint.sampleColor".into(), json!({ "color": color_json(&color) }))],
            Click::SamplePoint(color, _, index, back) => {
                self.point = None;
                let mut params = json!({ "stroke": !cx.fill_active, "color": color_json(&color), "keepModel": true });
                // Without an index the color goes to the point added to each gradient, whose index can differ in each.
                if !cx.freeform_point_added {
                    params["index"] = json!(index);
                }
                vec![Action::Exec("paint.freeform.setPoint".into(), params), Action::SwitchTool(back)]
            }
            Click::SamplePaint(color, _, back) => {
                self.paint = None;
                vec![Action::Exec("paint.sampleColor".into(), json!({ "color": color_json(&color) })), Action::SwitchTool(back)]
            }
            Click::MeshPoints(id, points) => {
                let mut params = json!({ "id": id.0, "points": points });
                crate::params::add_point_paint(&mut params, cx.doc, &cx.paint.fill);
                vec![Action::Exec("object.mesh.setPointColor".into(), params)]
            }
            Click::CopyFrom(src, how) => {
                // Alt-click writes to the clicked object, so it samples no character there.
                let mut params = if how == Some("reverse") { json!({ "source": src.0 }) } else { source_params(cx, src, ev.pos) };
                if let Some(how) = how {
                    params[how] = json!(true);
                }
                vec![Action::Exec("appearance.copyFrom".into(), params)]
            }
            Click::Sample { color, meshes, stop, .. } => {
                let mut params = sample_target(&meshes);
                params["color"] = color_json(&color);
                let Some((back, i)) = stop.filter(|_| meshes.is_empty()) else {
                    return vec![Action::Exec("paint.sampleColor".into(), params)];
                };
                self.stop = None;
                params["stop"] = json!(i);
                vec![Action::Exec("paint.sampleColor".into(), params), Action::SwitchTool(back)]
            }
        }
    }

    /// An armed pick samples the document only, on the press.
    fn samples_screen(&self) -> bool {
        !self.picking()
    }

    fn screen_sample(&self, cx: &ToolContext) -> Value {
        sample_target(&picked_meshes(cx, &self.mesh_points))
    }

    /// The object a click there samples, recolors or copies attributes to, as [`Self::click`]
    /// finds it.
    fn hover_object(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<HoverTarget> {
        let source = std::cell::OnceCell::new();
        // With no saved preview or cached art, name the page without reading its file.
        // A saved preview must go through pixel sampling so transparent areas pass through.
        if !self.picking()
            && !mods.alt
            && picked_meshes(cx, &self.mesh_points).is_empty()
            && let Some((id, _)) = *source.get_or_init(|| sample_source(cx, p))
            && let Some(NodeKind::PlacedDocument(pd)) = cx.doc.node(id).map(|n| &n.kind)
            && !cx
                .doc
                .images
                .get(&pd.key)
                .is_some_and(|blob| placed::full_bytes_cached(pd, blob).and_then(|bytes| placed::read_cached_same_file(pd, &bytes)).is_some())
            && !cx.doc.images.get(&pd.key).is_some_and(|blob| blob.is_proxy() || blob.proxy.is_some())
        {
            return Some(HoverTarget { id, arrow: None });
        }
        self.click_with_source(cx, p, mods, false, &source)?.object().map(|id| HoverTarget { id, arrow: None })
    }

    /// Expose a transient text range alongside sampling state for stops, freeform points, paint and brush key colors.
    fn options(&self) -> Value {
        let selected = self.text_selection.options();
        let mut options = if selected.get("editing").is_some_and(|v| !v.is_null()) { selected } else { json!({}) };
        if let Some(o) = options.as_object_mut() {
            o.insert("stop".into(), json!(self.stop));
            if let Some(back) = &self.point {
                o.insert("freeformPoint".into(), json!(back));
            }
            if let Some(back) = &self.paint {
                o.insert("paint".into(), json!(back));
            }
            o.insert("brushKeyColor".into(), json!(self.brush_key_color));
            if let Some(binding) = &self.image_trace_ignore_color {
                o.insert("imageTraceIgnoreColor".into(), binding.clone());
            }
            if !self.mesh_points.is_empty() {
                let given = self.given_mesh_points.iter().filter(|point| self.mesh_points.contains(point));
                let points: Vec<Value> = given.map(|(id, index)| json!({"id": id.0, "index": index})).collect();
                o.insert("meshPoints".into(), Value::Array(points));
            }
        }
        options
    }
    fn held_mesh_points(&self) -> Option<&MeshPointSelection> {
        Some(&self.mesh_points)
    }
    fn keep_mesh_points(&mut self, picked: MeshPointSelection) {
        let given: HashSet<_> = self.given_mesh_points.iter().copied().collect();
        self.given_mesh_points.extend(picked.iter().filter(|point| !given.contains(*point)).copied());
        self.mesh_points = picked;
    }
    fn mesh_points_join_selection(&self) -> bool {
        self.mesh_points_join_selection
    }
    fn set_mesh_points_join_selection(&mut self, join: bool) {
        self.mesh_points_join_selection = join;
    }
    fn replace_text_reselection(&mut self, before: Option<DrawingSelection>) -> Option<DrawingSelection> {
        self.text_selection.replace_text_reselection(before)
    }
    fn edits_new_type(&self) -> bool {
        self.text_selection.edits_new_type()
    }
    fn set_new_type(&mut self, new_type: bool) {
        self.text_selection.set_new_type(new_type);
    }

    /// Accept a stop, freeform point or paint pick, or a text selection or picked mesh points transferred from the
    /// Type tool or a tool that picks mesh points.
    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "stop" => {
                self.stop = value.as_str().map(str::to_string);
                if self.stop.is_some() {
                    self.point = None;
                    self.paint = None;
                }
            }
            "freeformPoint" => {
                self.point = value.as_str().map(str::to_string);
                if self.point.is_some() {
                    self.stop = None;
                    self.paint = None;
                    self.disarm_dialog_picks();
                }
            }
            "paint" => {
                self.paint = value.as_str().map(str::to_string);
                if self.paint.is_some() {
                    self.stop = None;
                    self.point = None;
                    self.disarm_dialog_picks();
                }
            }
            "brushKeyColor" => self.brush_key_color = value.as_bool().unwrap_or(false),
            "imageTraceIgnoreColor" => self.image_trace_ignore_color = (!value.is_null()).then(|| value.clone()),
            "meshPoints" => {
                self.given_mesh_points = crate::meshedit::points_of(value);
                self.mesh_points = Arc::new(self.given_mesh_points.iter().copied().collect());
                self.mesh_points_join_selection = false;
            }
            // `prevTool` comes with the characters from the Type tool, and goes back to it with them.
            "textSelection" | "prevTool" => self.text_selection.set_option(key, value),
            _ => {}
        }
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        use crate::option_check as c;
        match key {
            "stop" | "freeformPoint" | "paint" => c::string_or_null(key, value),
            "brushKeyColor" => c::boolean(key, value),
            "textSelection" => self.text_selection.check_option(key, value),
            _ => Err(c::unknown(key)),
        }
    }

    /// Drop the range when its text is removed or no longer selected.
    fn after_command(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.text_selection.after_command(cx)
    }

    /// Keep the sampled character range highlighted without activating text input, and the picked
    /// points of selected gradient meshes filled, as the tools that picked them show them.
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out =
            if self.text_selection.options().get("editing").is_some_and(|v| !v.is_null()) { self.text_selection.overlays(cx) } else { vec![] };
        out.extend(live_points(cx, &self.mesh_points).map(|(_, p)| Overlay::Anchor { p, color: crate::draw2::FEEDBACK, filled: true, size: 5.0 }));
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::Eyedropper
    }

    /// Escape ends the armed pick without sampling; Image Trace receives its cancellation reply.
    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key != ToolKey::Escape || !self.picking() {
            return vec![];
        }
        if let Some(back) = self.point.take() {
            return vec![Action::SwitchTool(back)];
        }
        if let Some(binding) = self.image_trace_ignore_color.take() {
            let back = self.take_back();
            return vec![Action::Dialog("imageTraceIgnoreColor".into(), json!({ "binding": binding, "cancel": true })), Action::SwitchTool(back)];
        }
        let back = self.take_back();
        self.brush_key_color = false;
        vec![Action::SwitchTool(back)]
    }

    /// A dropped press (a long or canceled touch) leaves an armed pick waiting for its click.
    fn drop_press(&mut self, _cx: &ToolContext) -> Vec<Action> {
        vec![]
    }

    fn returns_to(&self) -> Option<&str> {
        let paints = self.stop.as_deref().or(self.paint.as_deref());
        self.point.as_deref().or_else(|| paints.filter(|_| !self.brush_key_color && self.image_trace_ignore_color.is_none()))
    }

    /// Escape is the tool's while a pick is armed, so it switches back and ends nothing else.
    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        key == ToolKey::Escape && self.picking()
    }

    fn ends_on_escape(&self, _cx: &ToolContext) -> bool {
        self.picking()
    }
}

/// What a click with the Eyedropper does, which [`EyedropperTool::pointer`] carries out.
enum Click {
    /// Image Trace's Ignore Color pick: the panel samples the image with this binding.
    ImageTrace(Value),
    /// Nothing: there isn't enough memory to sample the CMYK image there. An armed pick stays armed.
    NoMemory,
    /// Brush Options › Key Color: this color, sampled from this object.
    BrushKeyColor(Color, NodeId),
    /// The pick's target is no longer valid. Return to the previous tool without sampling.
    Back(String),
    /// This color, sampled from this object, goes to the armed freeform point.
    SamplePoint(Color, NodeId, usize, String),
    /// This color, sampled from this object, goes to the active fill or stroke for an armed `paint` pick.
    SamplePaint(Color, NodeId, String),
    /// The fill color goes to these points of this selected gradient mesh.
    MeshPoints(NodeId, Vec<usize>),
    /// `appearance.copyFrom` this source, with `reverse` or `append` or neither.
    CopyFrom(NodeId, Option<&'static str>),
    /// This color, sampled from `source`, goes to the picked points of `meshes`, else to the
    /// gradient stop of `stop` (the tool to switch back to and the stop), else to the active fill
    /// or stroke.
    Sample { color: Color, source: NodeId, meshes: Vec<NodeId>, stop: Option<(String, usize)> },
    /// The artboard's background, sampled where no visible art was hit.
    Paper(Color),
}

impl Click {
    /// The object of the document the click reads from or writes to.
    fn object(&self) -> Option<NodeId> {
        match self {
            Click::ImageTrace(_) | Click::NoMemory | Click::Back(_) | Click::Paper(_) => None,
            Click::BrushKeyColor(_, id)
            | Click::SamplePoint(_, id, ..)
            | Click::SamplePaint(_, id, _)
            | Click::MeshPoints(id, ..)
            | Click::CopyFrom(id, _)
            | Click::Sample { source: id, .. } => Some(*id),
        }
    }
}

impl EyedropperTool {
    /// An Eyedropper that samples art and never the artboard's paper, for the Live Paint Selection
    /// tool's Alt-click.
    pub(crate) fn art_only() -> Self {
        Self { art_only: true, ..Self::default() }
    }

    /// Is a gradient stop, freeform point, active paint, Brush Key Color or Image Trace Ignore Color pick armed?
    fn picking(&self) -> bool {
        self.stop.is_some() || self.point.is_some() || self.paint.is_some() || self.brush_key_color || self.image_trace_ignore_color.is_some()
    }

    /// Disarms the Brush Key Color and Image Trace Ignore Color picks, which would take the click before a `paint` pick
    /// armed after them. A `stop` leaves them armed: it names the tool they switch back to.
    fn disarm_dialog_picks(&mut self) {
        self.brush_key_color = false;
        self.image_trace_ignore_color = None;
    }

    /// Disarms a `stop` or `paint` pick and gives the tool to switch back to, the Selection tool when none was named.
    fn take_back(&mut self) -> String {
        self.stop.take().or_else(|| self.paint.take()).unwrap_or_else(|| "selection".to_string())
    }

    /// A click at `p`, where no art shows, as a sample of the paper the canvas shows there: the
    /// topmost artboard's color over the paper color, the paper alone with the artboards hidden, or
    /// white in Outline view. None for a tool that samples art only, for an armed pick, with Alt,
    /// with picked mesh points taking the samples, while a pattern is edited or an opacity mask is
    /// shown alone, on the transparency grid and outside every artboard.
    fn artboard_paper(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<Click> {
        if self.art_only || self.picking() || mods.alt || (cx.fill_active && !picked_meshes(cx, &self.mesh_points).is_empty()) {
            return None;
        }
        // The canvas shows the mask alone, or dimmed copies of the pattern tile that no click hits.
        if cx.mask_view || cx.doc.pattern_edit.is_some() {
            return None;
        }
        let board = cx.doc.artboards.iter().rev().find(|board| board.rect.contains(p))?;
        let paper = if cx.doc.setup.simulate_paper { cx.doc.setup.paper() } else { Color::WHITE };
        if cx.outline {
            return Some(Click::Paper(Color::WHITE));
        }
        if cx.show_artboards && cx.show_transparency_grid {
            return None;
        }
        let Some(own) = board.color.filter(|_| cx.show_artboards) else { return Some(Click::Paper(paper)) };
        let [r, g, b, _] = paper.to_rgba8(1.0);
        // White paper leaves the artboard's color as it is, inks included.
        if [r, g, b] == [255; 3] {
            return Some(Click::Paper(own));
        }
        let display = board.canvas_paper_rgb([r, g, b]).map(|v| f32::from(v) / 255.0);
        let [r, g, b] = vectorcraft_color::cms::active().srgb_to_rgb(display);
        Some(Click::Paper(Color::rgb(r, g, b)))
    }

    /// What a click at `p` with `mods` does, or None when it does nothing.
    fn click(&self, cx: &ToolContext, p: Point, mods: Mods, read_files: bool) -> Option<Click> {
        self.click_with_source(cx, p, mods, read_files, &std::cell::OnceCell::new())
    }

    fn click_with_source(
        &self,
        cx: &ToolContext,
        p: Point,
        mods: Mods,
        read_files: bool,
        source: &std::cell::OnceCell<Option<(NodeId, HitKind)>>,
    ) -> Option<Click> {
        // The click `with` makes of the color shown at `p` and its object.
        let sampled = |with: &dyn Fn(Color, NodeId) -> Click| match sample_under(cx, p, read_files, MAX_WORK) {
            PointSample::Color(color, source) => Some(with(color, source)),
            PointSample::Empty | PointSample::Unavailable => None,
            PointSample::NoMemory => Some(Click::NoMemory),
        };
        if let Some(back) = &self.point {
            let Some(index) = cx.freeform_point else { return Some(Click::Back(back.clone())) };
            return sampled(&|color, source| Click::SamplePoint(color, source, index, back.clone()));
        }
        if let Some(binding) = &self.image_trace_ignore_color {
            return Some(Click::ImageTrace(binding.clone()));
        }
        if self.brush_key_color {
            return sampled(&Click::BrushKeyColor);
        }
        if let Some(back) = &self.paint {
            return sampled(&|color, source| Click::SamplePaint(color, source, back.clone()));
        }
        // A pick for a stop of the gradient of a tool that paints with the chosen colors (the
        // default paint's: the Live Paint Bucket's, or the Shape Builder's fill) ends without
        // sampling once that stop is no longer selected (a Cmd-click selected another object) or no
        // longer there (another paint was chosen): the click switches back.
        let tool_paint = if cx.fill_active { &cx.paint.fill } else { &cx.paint.stroke };
        let tool_stop = cx.gradient_stop.filter(|i| matches!(tool_paint, Paint::Gradient(g) if *i < g.gradient.stops.len()));
        if cx.tool_paints
            && tool_stop.is_none()
            && let Some(back) = &self.stop
        {
            return Some(Click::Back(back.clone()));
        }
        let stop = self.stop.clone().zip(cx.gradient_stop);
        // A plain click on a selected gradient mesh gives the fill color to the point there, else
        // to the four points of the patch there.
        if stop.is_none()
            && !mods.alt
            && !mods.shift
            && matches!(cx.paint.fill, Paint::Solid { .. })
            && let Some((id, points)) = selected_mesh_points(cx, p)
        {
            return Some(Click::MeshPoints(id, points));
        }
        // Reading a source is independent of its editability. Only Alt's reverse operation
        // writes to the clicked object; Shift+Alt appends its appearance to the selection.
        let source = if mods.alt && !mods.shift && stop.is_none() {
            hit_test(cx.doc, p, sample_options(cx)).map(|h| (paint_owner(cx.doc, h.leaf), h.kind))
        } else {
            *source.get_or_init(|| sample_source(cx, p))
        };
        let Some((src, _)) = source else {
            return self.artboard_paper(cx, p, mods);
        };
        let n = cx.doc.node(src)?;
        if mods.alt && stop.is_none() {
            return Some(Click::CopyFrom(src, Some(if mods.shift { "append" } else { "reverse" })));
        }
        // An image or a placed document (a linked PDF page) has no attributes to copy: a click
        // samples the color it shows.
        let image = matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_));
        // Picked mesh points take only a color sampled from other art or an image: the sample goes
        // to them as a fill, and to nothing else that is selected. A click on a mesh with picked
        // points is handled as before.
        let meshes = if stop.is_none() { picked_meshes(cx, &self.mesh_points) } else { vec![] };
        let meshes = if meshes.contains(&src) { vec![] } else { meshes };
        if !(mods.shift || stop.is_some() || image || !meshes.is_empty()) {
            return Some(Click::CopyFrom(src, None));
        }
        match sample_under(cx, p, read_files, MAX_WORK) {
            PointSample::Color(color, source) => Some(Click::Sample { color, source, meshes, stop }),
            // No art paints the point: a gap in the source's own art, or in a path's pattern. The sample
            // of a path with a live effect can miss what the effect draws, so it gives no paper.
            PointSample::Empty if !cx.outline && (reports_empty(n) || !has_live_effect(n, |_| true)) => self.artboard_paper(cx, p, mods),
            PointSample::Empty | PointSample::Unavailable => None,
            PointSample::NoMemory => Some(Click::NoMemory),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    /// Upstream brush-key sampling and highlighted-text transfer keep independent state.
    #[test]
    fn text_range_and_brush_sampling_options_coexist() {
        let mut tool = EyedropperTool::default();
        tool.set_option("textSelection", &json!({"editing": 1, "anchor": 0, "caret": 4}));
        tool.set_option("stop", &json!("selection"));
        tool.set_option("brushKeyColor", &json!(true));
        let options = tool.options();
        assert_eq!((options["editing"].as_u64(), options["start"].as_u64(), options["end"].as_u64()), (Some(1), Some(0), Some(4)));
        assert_eq!(options["stop"], "selection");
        assert_eq!(options["brushKeyColor"], true);
        tool.set_option("brushKeyColor", &json!(false));
        assert_eq!(tool.options()["editing"], 1);
        assert_eq!(tool.options()["brushKeyColor"], false);
    }

    /// A click on type names the character there, and a Shift-click samples that character's color. Alt-click, which
    /// writes to the type, names none, and the Live Paint Bucket samples only a character that has paint.
    #[test]
    fn clicks_on_type_sample_the_character_there() {
        use vectorcraft_doc::{CharStyle, TextObject, TextRun};

        let mut d = Document::new(500.0, 500.0);
        let (layer, id) = (d.layers[0].id, d.alloc_id());
        let red = Color::rgb8(255, 0, 0);
        let unpainted = CharStyle { size: 40.0, fill: Paint::None, ..Default::default() };
        let mut text = TextObject::point(Point::new(100.0, 200.0), "Ty", unpainted.clone());
        text.runs.push(TextRun::new("pe", CharStyle { fill: Paint::solid(red), ..unpainted }));
        // A point inside each character, just right of its start on the baseline and above it.
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        let points: Vec<Point> = layout.glyphs.iter().map(|g| text.xf * (g.xf * Point::ZERO) + craft_geom::Vec2::new(4.0, -5.0)).collect();
        let [first, .., last] = points[..] else { panic!("{} glyphs", points.len()) };
        d.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let press =
            |at: Point, alt: bool, shift: bool| PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(Mods { alt, shift, ..Default::default() });
        let copy = |params: Value| vec![Action::Exec("appearance.copyFrom".into(), params)];
        let mut t = EyedropperTool::default();
        assert_eq!(t.pointer(&cx, &press(last, false, false)), copy(json!({"source": id.0, "at": 3})));
        assert_eq!(t.pointer(&cx, &press(first, false, false)), copy(json!({"source": id.0, "at": 0})));
        assert_eq!(t.pointer(&cx, &press(last, true, true)), copy(json!({"source": id.0, "at": 3, "append": true})));
        assert_eq!(t.pointer(&cx, &press(last, true, false)), copy(json!({"source": id.0, "reverse": true})));
        let sampled = vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&red)}))];
        assert_eq!(t.pointer(&cx, &press(last, false, true)), sampled);
        assert!(!has_sampleable_paint(&cx, id, first) && has_sampleable_paint(&cx, id, last));
        let mut bucket = crate::builder::LivePaintBucketTool::default();
        assert_eq!(bucket.pointer(&cx, &press(last, true, false)), copy(json!({"source": id.0, "at": 3, "defaultsOnly": true})));
        assert_eq!(bucket.pointer(&cx, &press(first, true, false)), vec![]);
        // Type in perspective gives the character drawn there.
        let mut attachment = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
        attachment.projection = Some([0.5, 0.0, 200.0, 0.0, 0.5, 50.0, 0.0002, 0.0, 1.0]);
        let projection = attachment.homography().unwrap();
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
        let mut flat = d.clone();
        let NodeKind::Text(text) = &mut flat.node_mut(id).unwrap().kind else { panic!("not type") };
        text.runs[1].style.fill = gradient;
        let mut turned = flat.clone();
        turned.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(attachment));
        let cx = self::cx(&turned, &s, &p);
        for (at, byte) in [(first, 0), (last, 3)] {
            assert_eq!(t.pointer(&cx, &press(projection.apply(at).unwrap(), false, false)), copy(json!({"source": id.0, "at": byte})));
        }
        // Its gradient gives the color the flat text has there.
        let color = |d: &Document, at: Point| {
            let (color, _) = sample_at(&self::cx(d, &s, &p), at, false).unwrap();
            color.to_rgba8(1.0)
        };
        let (plain, drawn) = (color(&flat, last), color(&turned, projection.apply(last).unwrap()));
        let close = [0, 1, 2, 3].map(|i| plain[i].abs_diff(drawn[i]) <= 1);
        assert_eq!(close, [true; 4], "{plain:?} and {drawn:?}");
    }

    /// A fitted stroke gradient samples against the clicked run's stroke width.
    #[test]
    fn a_type_stroke_gradient_samples_with_each_runs_weight() {
        use vectorcraft_doc::{CharStyle, TextObject, TextRun, appearance::stroke_paint_bounds};

        let mut d = Document::new(500.0, 500.0);
        let (layer, id) = (d.layers[0].id, d.alloc_id());
        let stroke = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
        let thin = CharStyle { size: 40.0, fill: Paint::None, stroke: stroke.clone(), stroke_width: 2.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(100.0, 200.0), "Ty", thin.clone());
        t.runs.push(TextRun::new("pe", CharStyle { stroke_width: 80.0, ..thin }));
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let click = t.xf * (layout.glyphs.last().unwrap().xf * Point::ZERO + craft_geom::Vec2::new(4.0, -5.0));
        let p = t.xf.inverse() * click;
        let expected = |width| paint_color_at(&stroke, Some(stroke_paint_bounds(t.local_bounds(), width)), p, None).unwrap();
        let color = expected(80.0);
        assert_ne!(color, expected(2.0));
        d.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        let (s, paint) = (Selection::default(), paint());
        assert_eq!(sample_at(&cx(&d, &s, &paint), click, false), Some((color, id)));
    }

    /// The bucket gives the topmost row precedence over character paint.
    #[test]
    fn an_unpainted_type_row_stands_in_for_the_paint_of_a_character() {
        use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer, TextObject, TextRun};

        let mut d = Document::new(500.0, 500.0);
        let (layer, id) = (d.layers[0].id, d.alloc_id());
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let text = TextObject::point(Point::new(100.0, 200.0), "Ty", Default::default());
        d.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(text.clone())))).unwrap();
        let (s, p) = (Selection::default(), paint());
        for fill in [true, false] {
            let style = |paint| {
                if fill {
                    vectorcraft_doc::CharStyle { size: 40.0, fill: paint, ..Default::default() }
                } else {
                    vectorcraft_doc::CharStyle { size: 40.0, fill: Paint::None, stroke: paint, stroke_width: 1.0, ..Default::default() }
                }
            };
            for mixed in [false, true] {
                for (character, row, sampled) in [(red.clone(), Paint::None, false), (Paint::None, red.clone(), true)] {
                    let n = d.node_mut(id).unwrap();
                    let NodeKind::Text(t) = &mut n.kind else { panic!("not type") };
                    **t = text.clone();
                    t.runs[0].style = style(character);
                    if mixed {
                        t.runs.push(TextRun::new("pe", style(row.clone())));
                    }
                    n.appearance.items =
                        vec![if fill { AppearanceItem::Fill(FillLayer::new(row)) } else { AppearanceItem::Stroke(StrokeLayer::new(row, 1.0)) }];
                    assert_eq!(has_sampleable_paint(&cx(&d, &s, &p), id, Point::new(101.0, 198.0)), sampled);
                }
            }
        }
    }

    #[test]
    fn click_copies_appearance_shift_samples_color() {
        let (d, id) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let cx = cx(&d, &s, &p);
        assert_eq!(sample_at(&cx, Point::new(150.0, 150.0), false), Some((Color::WHITE, id)));
        let mut t = EyedropperTool::default();
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        assert_eq!(a, vec![Action::Exec("appearance.copyFrom".into(), json!({"source": id.0}))]);
        let shift = Mods { shift: true, ..Default::default() };
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(shift));
        assert_eq!(a, vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::WHITE)}))]);
        // On the stroke edge → the stroke colour.
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 150.0).with_mods(shift));
        assert_eq!(a, vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::BLACK)}))]);
        // On the artboard, past every object: the paper colour.
        let paper = color_json(&d.setup.paper());
        assert_eq!(
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 400.0)),
            vec![Action::Exec("paint.sampleColor".into(), json!({"color": paper}))]
        );
        // Outside every artboard there is nothing to sample.
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 2000.0, 2000.0)).is_empty());
    }

    /// A click in the empty gap between two objects on one layer is a hit-test miss, so it
    /// samples the paper. The layer's bounding box covers that gap and must not count as art.
    #[test]
    fn a_gap_between_objects_on_one_layer_samples_the_paper() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;
        let (mut d, _) = doc_with_rect();
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(layer), 1, Node::path(id, shapes::rectangle(Rect::new(300.0, 100.0, 400.0, 200.0)), Appearance::default_art())).unwrap();
        let at = Point::new(250.0, 150.0);
        assert!(d.layers[0].geometric_bounds().is_some_and(|b| b.contains(at)));
        let (s, p) = (Selection::default(), paint());
        assert!(sample_source(&cx(&d, &s, &p), at).is_none());
        let paper = color_json(&d.setup.paper());
        assert_eq!(
            EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, at.x, at.y)),
            vec![Action::Exec("paint.sampleColor".into(), json!({"color": paper}))]
        );
    }

    #[test]
    fn an_empty_artboard_samples_its_own_background() {
        let (mut doc, _) = doc_with_rect();
        let fill = Color::rgb8(57, 164, 118);
        doc.artboards[0].color = Some(fill);
        let selection = Selection::default();
        let paint = paint();
        let at = Point::new(400.0, 400.0);
        let actions = EyedropperTool::default().pointer(&cx(&doc, &selection, &paint), &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert_eq!(actions, vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&fill)}))]);

        doc.setup.simulate_paper = true;
        doc.setup.grid_colors[0] = Color::rgb8(128, 128, 255);
        let tinted = EyedropperTool::default().pointer(&cx(&doc, &selection, &paint), &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let expected = Color::rgb8(29, 82, 118);
        assert_eq!(tinted, vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&expected)}))]);

        let click = PointerEvent::new(PointerKind::Down, at.x, at.y);
        let mut tool = EyedropperTool::default();
        let black_ink = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        doc.artboards[0].color = Some(black_ink);
        doc.setup.grid_colors[0] = Color::WHITE;
        assert_eq!(
            tool.pointer(&cx(&doc, &selection, &paint), &click),
            vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&black_ink)}))],
            "white simulated paper keeps the artboard's inks"
        );

        doc.artboards[0].color = None;
        let inks = Color::cmyk(0.2, 0.2, 0.2, 0.0);
        doc.setup.grid_colors[0] = inks;
        assert_eq!(
            tool.pointer(&cx(&doc, &selection, &paint), &click),
            vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&inks)}))]
        );

        let mut top = doc.artboards[0].clone();
        top.id += 1;
        let top_fill = Color::rgb8(144, 38, 93);
        top.color = Some(top_fill);
        doc.artboards.push(top);
        doc.setup.simulate_paper = false;
        let mut context = cx(&doc, &selection, &paint);
        assert_eq!(tool.pointer(&context, &click), vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&top_fill)}))]);
        let white = vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::WHITE)}))];
        context.outline = true;
        assert_eq!(tool.pointer(&context, &click), white);
        // Outline view stays white with the artboards hidden, whatever the simulated paper.
        let mut simulated = doc.clone();
        simulated.setup.simulate_paper = true;
        let mut outlined = cx(&simulated, &selection, &paint);
        (outlined.outline, outlined.show_artboards) = (true, false);
        assert_eq!(tool.pointer(&outlined, &click), white);
        outlined.outline = false;
        let inks = vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&inks)}))];
        assert_eq!(tool.pointer(&outlined, &click), inks, "hidden artboards show the simulated paper alone");
        context.outline = false;
        context.show_artboards = false;
        assert_eq!(tool.pointer(&context, &click), white);
        context.show_artboards = true;
        context.show_transparency_grid = true;
        assert!(tool.pointer(&context, &click).is_empty(), "the checkerboard is not a paper color");
        context.show_transparency_grid = false;
        context.mask_view = true;
        assert!(tool.pointer(&context, &click).is_empty(), "the canvas shows the opacity mask, not the paper");
        context.mask_view = false;
        let mut editing = doc.clone();
        editing.pattern_edit = Some(vectorcraft_doc::pattern::PatternEdit { pattern: "P".into(), layer: doc.layers[0].id, original: None });
        assert!(tool.pointer(&cx(&editing, &selection, &paint), &click).is_empty(), "a copy of the pattern tile may show there");
        let outside = PointerEvent::new(PointerKind::Down, -0.000_000_5, at.y);
        assert!(tool.pointer(&context, &outside).is_empty());
        tool.set_option("stop", &json!("gradient"));
        assert!(tool.pointer(&context, &click).is_empty(), "an armed gradient pick with no stop cannot apply an artboard fill");
    }

    /// With points of a selected gradient mesh picked, a click on other art samples the color under
    /// the cursor into those points as a fill, as a Shift-click does. Unselected, or with the picks
    /// out of range, on a locked mesh, or on the mesh itself, the click copies the appearance as
    /// before; Alt still applies in reverse.
    #[test]
    fn picked_mesh_points_take_the_color_a_click_samples() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let mesh = d.alloc_id();
        let grid = GradientMesh::from_surface(1, 1, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| Color::WHITE);
        d.insert(Some(l), 0, Node::new(mesh, NodeKind::Mesh(grid))).unwrap();
        let red = d.alloc_id();
        let mut art = (*filled_rect(Rect::new(300.0, 100.0, 350.0, 150.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)))).clone();
        art.id = red;
        d.insert(Some(l), usize::MAX, art).unwrap();
        let p = paint();
        let mut s = Selection::default();
        s.set([mesh]);
        let mut t = EyedropperTool::default();
        t.set_option("meshPoints", &json!([{"id": mesh.0, "index": 1}, {"id": "x"}, {"id": mesh.0, "index": 3}]));
        assert_eq!(t.options()["meshPoints"], json!([{"id": mesh.0, "index": 1}, {"id": mesh.0, "index": 3}]), "malformed entries are left out");
        // The picked points show filled while the mesh is selected.
        let anchors: Vec<Point> = t
            .overlays(&cx(&d, &s, &p))
            .into_iter()
            .filter_map(|o| match o {
                Overlay::Anchor { p, filled: true, .. } => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(anchors, [Point::new(200.0, 100.0), Point::new(200.0, 200.0)]);
        assert!(t.overlays(&cx(&d, &Selection::default(), &p)).is_empty());
        let click = |t: &mut EyedropperTool, s: &Selection, m: Mods| {
            t.pointer(&cx(&d, s, &p), &PointerEvent::new(PointerKind::Down, 325.0, 125.0).with_mods(m))
        };
        let sample = vec![Action::Exec(
            "paint.sampleColor".into(),
            json!({"color": color_json(&Color::rgb(1.0, 0.0, 0.0)), "stroke": false, "ids": [mesh.0]}),
        )];
        assert_eq!(click(&mut t, &s, Mods::default()), sample);
        assert_eq!(click(&mut t, &s, Mods { shift: true, ..Default::default() }), sample);
        let paper = PointerEvent::new(PointerKind::Down, 400.0, 400.0);
        let mut context = cx(&d, &s, &p);
        assert!(t.pointer(&context, &paper).is_empty(), "blank paper leaves the picked mesh fills alone");
        context.fill_active = false;
        assert_eq!(t.pointer(&context, &paper), vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::WHITE)}))]);
        // Other selected art does not take the sample.
        let mut both = Selection::default();
        both.set([mesh, red]);
        assert_eq!(click(&mut t, &both, Mods::default()), sample, "only the picked mesh");
        // A color from the screen goes to the same points, and with nothing picked to the active fill or stroke.
        assert_eq!(t.screen_sample(&cx(&d, &both, &p)), json!({"stroke": false, "ids": [mesh.0]}));
        assert_eq!(t.screen_sample(&cx(&d, &Selection::default(), &p)), json!({}));
        let alt = click(&mut t, &s, Mods { alt: true, ..Default::default() });
        assert_eq!(alt, vec![Action::Exec("appearance.copyFrom".into(), json!({"source": red.0, "reverse": true}))]);
        // The mesh deselected, the picks stand for nothing.
        let copy = vec![Action::Exec("appearance.copyFrom".into(), json!({"source": red.0}))];
        assert_eq!(click(&mut t, &Selection::default(), Mods::default()), copy);
        // Selected again, as Direct Selection keeps them, the picks take the sample again.
        assert_eq!(click(&mut t, &s, Mods::default()), sample, "the mesh selected again");
        // A click on the picked mesh itself (with no solid fill) copies its appearance as before, and
        // a Shift-click samples into the active fill as before.
        let mut unfilled = paint();
        unfilled.fill = Paint::None;
        let on_mesh =
            |t: &mut EyedropperTool, m: Mods| t.pointer(&cx(&d, &s, &unfilled), &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(m));
        let own = vec![Action::Exec("appearance.copyFrom".into(), json!({"source": mesh.0}))];
        assert_eq!(on_mesh(&mut t, Mods::default()), own, "a click on the mesh");
        let shift = on_mesh(&mut t, Mods { shift: true, ..Default::default() });
        assert_eq!(shift, vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::WHITE)}))], "a Shift-click on the mesh");
        // A locked mesh's picks stand for nothing.
        let mut locked = d.clone();
        locked.node_mut(mesh).unwrap().locked = true;
        let a = t.pointer(&cx(&locked, &s, &p), &PointerEvent::new(PointerKind::Down, 325.0, 125.0));
        assert_eq!(a, copy, "a locked mesh");
        assert!(t.overlays(&cx(&locked, &s, &p)).is_empty());
        // The points keep the order they were given in, without those that were unpicked since.
        t.set_option("meshPoints", &json!([{"id": mesh.0, "index": 3}, {"id": mesh.0, "index": 0}, {"id": mesh.0, "index": 1}]));
        t.keep_mesh_points(Arc::new([(mesh, 1), (mesh, 3)].into()));
        assert_eq!(t.options()["meshPoints"], json!([{"id": mesh.0, "index": 3}, {"id": mesh.0, "index": 1}]));
        t.keep_mesh_points(Arc::new([(mesh, 0), (mesh, 1), (mesh, 2), (mesh, 3)].into()));
        assert_eq!(
            t.options()["meshPoints"],
            json!([{"id": mesh.0, "index": 3}, {"id": mesh.0, "index": 0}, {"id": mesh.0, "index": 1}, {"id": mesh.0, "index": 2}])
        );
        t.set_option("meshPoints", &json!([{"id": mesh.0, "index": 4}]));
        assert_eq!(click(&mut t, &s, Mods::default()), copy, "a point the mesh does not have");
        t.set_option("meshPoints", &json!([]));
        assert!(t.options().get("meshPoints").is_none());
        assert_eq!(click(&mut t, &s, Mods::default()), copy);
        t.keep_mesh_points(Arc::new([(mesh, 1), (mesh, 3)].into()));
        assert_eq!(t.options()["meshPoints"], json!([{"id": mesh.0, "index": 1}, {"id": mesh.0, "index": 3}]));
    }

    /// An armed pick takes a color from the document on the press, so the press does not wait for the screen.
    #[test]
    fn an_armed_pick_does_not_sample_the_screen() {
        let mut t = EyedropperTool::default();
        assert!(t.samples_screen());
        for (key, armed, off) in [
            ("stop", json!("gradient"), Value::Null),
            ("freeformPoint", json!("gradient"), Value::Null),
            ("paint", json!("selection"), Value::Null),
            ("brushKeyColor", json!(true), json!(false)),
            ("imageTraceIgnoreColor", json!({}), Value::Null),
        ] {
            t.set_option(key, &armed);
            assert!(!t.samples_screen(), "{key}");
            t.set_option(key, &off);
            assert!(t.samples_screen(), "{key} disarmed");
        }
    }

    #[test]
    fn picked_meshes_follow_point_set_order_with_one_id_per_mesh() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let [a, b, c] = std::array::from_fn(|_| d.alloc_id());
        for id in [a, b, c] {
            let grid = GradientMesh::from_surface(1, 1, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| Color::WHITE);
            d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Mesh(grid))).unwrap();
        }
        let mut s = Selection::default();
        s.set([c, b, a]);
        let points = Arc::new([(c, 0), (a, 1), (a, 3), (b, 4), (c, 2)].into());
        assert_eq!(picked_meshes(&cx(&d, &s, &paint()), &points), [a, c]);
    }

    /// On a clip group's mask edge, where the art it clips lies over it, the eyedropper copies the
    /// art's appearance, not the unpainted clipping path's (the selection tools take the path there).
    #[test]
    fn on_a_masks_edge_the_eyedropper_copies_the_art() {
        let (d, _, _, art) = doc_with_masked_square();
        let (s, p) = (Selection::default(), paint());
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 498.5, 450.0));
        assert_eq!(a, vec![Action::Exec("appearance.copyFrom".into(), json!({"source": art.0}))]);
    }

    /// The tools that act on what is drawn hit with options that don't take a clipping path on
    /// its outline; only the selection tools' do.
    #[test]
    fn only_the_selection_options_take_clipping_paths_on_their_outline() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        assert!(!cx.hit_options().clip_outlines);
        assert!(cx.selection_hit_options().clip_outlines);
    }

    #[test]
    fn the_stop_option_samples_into_the_selected_stop_then_switches_back() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = EyedropperTool::default();
        t.set_option("stop", &json!("gradient"));
        assert_eq!(t.options(), json!({"stop": "gradient", "brushKeyColor": false}));
        // Without a selected stop the click copies the appearance as usual.
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        assert!(matches!(&a[0], Action::Exec(c, _) if c == "appearance.copyFrom"));
        cx.gradient_stop = Some(1);
        // Empty canvas: still waiting.
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 400.0)).is_empty());
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 150.0));
        assert_eq!(
            a,
            vec![
                Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::BLACK), "stop": 1})),
                Action::SwitchTool("gradient".into())
            ]
        );
        assert_eq!(t.options(), json!({"stop": null, "brushKeyColor": false}), "one sample only");
        // Armed for a tool that paints with the chosen colors (the Live Paint Bucket, or the Shape
        // Builder's fill) with its stop no longer selected, a click ends the pick.
        cx.tool_paints = true;
        for back in ["livePaintBucket", "shapeBuilder"] {
            cx.gradient_stop = None;
            t.set_option("stop", &json!(back));
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 150.0));
            assert_eq!(a, vec![Action::SwitchTool(back.into())]);
            assert_eq!(t.returns_to(), None);
            // So does a click once the default paint has no such stop (here, a solid fill).
            cx.gradient_stop = Some(1);
            assert!(!matches!(cx.paint.fill, Paint::Gradient(_)));
            t.set_option("stop", &json!(back));
            assert_eq!(t.returns_to(), Some(back));
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 150.0));
            assert_eq!(a, vec![Action::SwitchTool(back.into())]);
        }
        // Neither a Key Color pick nor an Image Trace ignored-color pick is a gradient stop's.
        t.set_option("brushKeyColor", &json!(true));
        t.set_option("stop", &json!("livePaintBucket"));
        assert_eq!(t.returns_to(), None);
        let mut t = EyedropperTool::default();
        t.set_option("imageTraceIgnoreColor", &json!({"dialog": "imageTrace"}));
        t.set_option("stop", &json!("livePaintBucket"));
        assert_eq!(t.returns_to(), None);
    }

    /// Armed with `paint`, one click samples the color alone into the active paint, also with Shift or Alt held,
    /// and switches back. A click where no art shows, and Escape, sample nothing.
    #[test]
    fn the_paint_option_samples_one_color_then_switches_back() {
        let (d, id) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = EyedropperTool::default();
        for mods in [Mods::default(), Mods { alt: true, ..Mods::default() }, Mods { shift: true, ..Mods::default() }] {
            t.set_option("paint", &json!("rectangle"));
            assert_eq!(t.returns_to(), Some("rectangle"));
            assert_eq!(t.hover_object(&cx, Point::new(100.0, 150.0), mods).map(|h| h.id), Some(id));
            assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 400.0).with_mods(mods)).is_empty(), "still armed");
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 150.0).with_mods(mods));
            let sample = Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::BLACK)}));
            assert_eq!(a, vec![sample, Action::SwitchTool("rectangle".into())]);
            assert_eq!(t.returns_to(), None, "one sample only");
        }
        t.set_option("paint", &json!("rectangle"));
        assert!(t.claims_key(&cx, ToolKey::Escape));
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::SwitchTool("rectangle".into())]);
        assert_eq!(t.returns_to(), None);
        // The last pick armed takes the click.
        for (first, last) in [("paint", "stop"), ("stop", "paint"), ("paint", "freeformPoint"), ("freeformPoint", "paint")] {
            let mut t = EyedropperTool::default();
            t.set_option(first, &json!("pen"));
            t.set_option(last, &json!("rectangle"));
            assert_eq!(t.returns_to(), Some("rectangle"), "{first} then {last}");
            assert_eq!(t.options()[first].as_str(), None, "{first} then {last}");
        }
        // Also after a pick for Brush Options or Image Trace, whose `stop` names the tool they switch back to.
        for (first, armed) in [("brushKeyColor", json!(true)), ("imageTraceIgnoreColor", json!({"doc": 7}))] {
            for last in ["paint", "freeformPoint"] {
                let mut t = EyedropperTool::default();
                t.set_option(first, &armed);
                t.set_option("stop", &json!("pen"));
                t.set_option(last, &json!("rectangle"));
                assert_eq!(t.returns_to(), Some("rectangle"), "{first} then {last}");
                assert_eq!(t.options(), json!({"stop": null, "brushKeyColor": false, last: "rectangle"}), "{first} then {last}");
            }
        }
    }

    /// #8024: Escape ends a gradient stop's pick and a Key Color pick without sampling and
    /// switches back; the plain Eyedropper leaves Escape alone.
    #[test]
    fn escape_ends_a_pick_and_switches_back() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        cx.gradient_stop = Some(1);
        let none = Mods::default();
        let mut t = EyedropperTool::default();
        assert!(!t.claims_key(&cx, ToolKey::Escape) && !t.ends_on_escape(&cx), "nothing armed");
        assert!(t.key(&cx, ToolKey::Escape, none).is_empty());

        t.set_option("stop", &json!("gradient"));
        assert!(t.claims_key(&cx, ToolKey::Escape) && t.ends_on_escape(&cx));
        assert!(!t.claims_key(&cx, ToolKey::Enter));
        assert!(t.drop_press(&cx).is_empty(), "a dropped press leaves the pick armed");
        assert_eq!(t.key(&cx, ToolKey::Escape, none), vec![Action::SwitchTool("gradient".into())]);
        assert_eq!(t.options(), json!({"stop": null, "brushKeyColor": false}));
        assert!(!t.claims_key(&cx, ToolKey::Escape) && t.key(&cx, ToolKey::Escape, none).is_empty(), "one cancel only");
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 150.0));
        assert!(!a.iter().any(|a| matches!(a, Action::Exec(_, v) if v.get("stop").is_some())), "no stop sample after the cancel: {a:?}");

        t.set_option("brushKeyColor", &json!(true));
        t.set_option("stop", &json!("paintbrush"));
        assert!(t.claims_key(&cx, ToolKey::Escape));
        assert_eq!(t.key(&cx, ToolKey::Escape, none), vec![Action::SwitchTool("paintbrush".into())]);
        assert_eq!(t.options(), json!({"stop": null, "brushKeyColor": false}));

        // A Key Color pick with no tool to return to goes back to the Selection tool.
        t.set_option("brushKeyColor", &json!(true));
        assert_eq!(t.key(&cx, ToolKey::Escape, none), vec![Action::SwitchTool("selection".into())]);
        assert_eq!(t.options(), json!({"stop": null, "brushKeyColor": false}));
    }

    #[test]
    fn brush_key_color_samples_into_the_dialog_then_switches_back() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = EyedropperTool::default();
        t.set_option("brushKeyColor", &json!(true));
        t.set_option("stop", &json!("selection"));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        assert_eq!(
            a,
            vec![Action::Dialog("brushKeyColor".into(), json!({ "color": color_json(&Color::WHITE) })), Action::SwitchTool("selection".into())]
        );
        assert_eq!(t.options(), json!({ "stop": null, "brushKeyColor": false }));
    }

    #[test]
    fn image_trace_sampling_keeps_forwarding_its_binding_until_the_panel_accepts_a_color() {
        let (d, id) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let binding = json!({"doc": 7, "target": id.0, "revision": 11});
        for mods in [Mods::default(), Mods { alt: true, ..Default::default() }, Mods { alt: true, shift: true, ..Default::default() }] {
            let mut t = EyedropperTool::default();
            t.set_option("stop", &json!("gradient"));
            t.set_option("imageTraceIgnoreColor", &binding);
            assert_eq!(t.options()["imageTraceIgnoreColor"], binding);
            assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Move, -25.5, 400.25)).is_empty());
            assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, -25.5, 400.25)).is_empty());
            assert_eq!(
                t.pointer(&cx, &PointerEvent::new(PointerKind::Down, -25.5, 400.25).with_mods(mods)),
                vec![Action::Dialog("imageTraceIgnoreColor".into(), json!({"binding": binding, "point": [-25.5, 400.25]}))]
            );
            assert_eq!(t.options()["imageTraceIgnoreColor"], binding, "a point is only a request until the panel accepts its source color");
            assert_eq!(t.options()["stop"], "gradient");
            assert!(t.claims_key(&cx, ToolKey::Escape));
            assert!(t.ends_on_escape(&cx));
            let next = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 20.0));
            assert_eq!(next, vec![Action::Dialog("imageTraceIgnoreColor".into(), json!({"binding": binding, "point": [10.0, 20.0]}))]);
            t.set_option("imageTraceIgnoreColor", &Value::Null);
            t.set_option("stop", &Value::Null);
            assert_eq!(t.options(), json!({"stop": null, "brushKeyColor": false}));
            assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
        }
    }

    #[test]
    fn image_trace_escape_cancels_its_binding_and_restores_the_tool_once() {
        let (d, id) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let binding = json!({"doc": 7, "target": id.0, "revision": 11});
        let mut t = EyedropperTool::default();
        assert!(!t.claims_key(&cx, ToolKey::Escape));
        assert!(!t.ends_on_escape(&cx));
        assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
        t.set_option("stop", &json!("selection"));
        t.set_option("imageTraceIgnoreColor", &binding);
        assert!(t.claims_key(&cx, ToolKey::Escape));
        assert!(t.ends_on_escape(&cx));
        assert!(!t.claims_key(&cx, ToolKey::Enter));
        assert!(t.key(&cx, ToolKey::Enter, Mods::default()).is_empty());
        assert_eq!(t.options()["imageTraceIgnoreColor"], binding);
        assert!(t.drop_press(&cx).is_empty(), "a dropped press leaves this pick waiting too");
        assert_eq!(t.options()["imageTraceIgnoreColor"], binding);
        assert_eq!(
            t.key(&cx, ToolKey::Escape, Mods::default()),
            vec![Action::Dialog("imageTraceIgnoreColor".into(), json!({"binding": binding, "cancel": true})), Action::SwitchTool("selection".into())]
        );
        assert_eq!(t.options(), json!({"stop": null, "brushKeyColor": false}));
        assert!(!t.claims_key(&cx, ToolKey::Escape));
        assert!(!t.ends_on_escape(&cx));
        assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
        // A binding without a saved tool still claims its one Escape and returns to Selection.
        t.set_option("imageTraceIgnoreColor", &binding);
        assert!(t.claims_key(&cx, ToolKey::Escape) && t.ends_on_escape(&cx));
        assert_eq!(
            t.key(&cx, ToolKey::Escape, Mods::default()),
            vec![Action::Dialog("imageTraceIgnoreColor".into(), json!({"binding": binding, "cancel": true})), Action::SwitchTool("selection".into())]
        );
        assert!(!t.claims_key(&cx, ToolKey::Escape) && !t.ends_on_escape(&cx));
    }

    #[test]
    fn clearing_image_trace_sampling_preserves_existing_brush_and_stop_options() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = EyedropperTool::default();
        t.set_option("brushKeyColor", &json!(true));
        t.set_option("stop", &json!("selection"));
        let original = t.options();
        t.set_option("imageTraceIgnoreColor", &json!({"doc": 7, "target": 8, "revision": 11}));
        t.set_option("imageTraceIgnoreColor", &Value::Null);
        assert_eq!(t.options(), original);
        // Clearing Trace leaves the ordinary Brush pick armed, including its upstream Escape.
        assert!(t.claims_key(&cx, ToolKey::Escape));
        assert!(t.ends_on_escape(&cx));
        assert!(t.key(&cx, ToolKey::Enter, Mods::default()).is_empty());
        assert_eq!(t.options(), original);
        assert_eq!(
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)),
            vec![Action::Dialog("brushKeyColor".into(), json!({"color": color_json(&Color::WHITE)})), Action::SwitchTool("selection".into())]
        );
    }

    /// The hex of the colour a `paint.sampleColor` action samples.
    fn sampled_hex(a: &[Action]) -> String {
        let [Action::Exec(c, p)] = a else { panic!("one action: {a:?}") };
        assert_eq!(c, "paint.sampleColor");
        let v: Vec<f32> = serde_json::from_value(p["color"].clone()).unwrap();
        Color::rgb(v[0], v[1], v[2]).to_hex()
    }

    #[test]
    fn alt_sends_reverse_and_shift_alt_append() {
        let (d, id) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let mut t = EyedropperTool::default();
        let at = |m: Mods| PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(m);
        let alt = Mods { alt: true, ..Default::default() };
        assert_eq!(t.pointer(&cx(&d, &s, &p), &at(alt)), vec![Action::Exec("appearance.copyFrom".into(), json!({"source": id.0, "reverse": true}))]);
        let both = Mods { alt: true, shift: true, ..Default::default() };
        assert_eq!(t.pointer(&cx(&d, &s, &p), &at(both)), vec![Action::Exec("appearance.copyFrom".into(), json!({"source": id.0, "append": true}))]);
    }

    #[test]
    fn sampling_keeps_the_colour_model() {
        let (mut d, id) = doc_with_rect();
        let cmyk = Color::cmyk(0.1, 0.2, 0.3, 0.4);
        d.node_mut(id).unwrap().appearance.set_fill(Paint::solid(cmyk));
        d.node_mut(id).unwrap().locked = true;
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(shift));
        assert_eq!(a, vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&cmyk)}))]);
        d.color_mode = ColorMode::Rgb;
        for color in [cmyk, Color::gray(0.4), Color::lab(55.0, 20.0, -30.0)] {
            let tile = filled_rect(Rect::new(0.0, 0.0, 20.0, 20.0), Paint::solid(color));
            d.patterns.clear();
            d.patterns.push(vectorcraft_doc::PatternDef::new("Solid tile", vec![tile]));
            d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Solid tile"));
            let got = sample_color_at(&cx(&d, &s, &p), Point::new(125.0, 155.0)).unwrap();
            assert_eq!(got, color, "an opaque pattern tile keeps its original color in an RGB document");
        }
    }

    #[test]
    fn clicking_an_image_samples_its_pixels() {
        use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        // Three pixels, red, green, blue, 10 pt each.
        let img = craft_image_codecs::Image::from_raw(
            3,
            1,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255],
        )
        .unwrap();
        let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        d.images.insert("px".into(), ImageBlob::png(png));
        let im = ImageObject {
            key: "px".into(),
            width: 3,
            height: 1,
            xf: craft_geom::Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let click = PointerEvent::new(PointerKind::Down, 15.0, 5.0);
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &click)), "#00ff00");
        cx.raster_sample = 3;
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &click)), "#555555", "3 x 3 average");
        // A template layer and a locked image still supply pixels. A hidden layer is not visible,
        // so the click falls through to the artboard paper.
        d.node_mut(id).unwrap().locked = true;
        if let NodeKind::Layer { template, .. } = &mut d.node_mut(l).unwrap().kind {
            *template = true;
        }
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&crate::testutil::cx(&d, &s, &p), &click)), "#00ff00");
        // A template layer that the view hides and a hidden layer are not hits. The click is still on the
        // artboard, so it samples the paper.
        let paper = vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&d.setup.paper())}))];
        let hidden_template = ToolContext { hide_templates: true, ..crate::testutil::cx(&d, &s, &p) };
        assert_eq!(EyedropperTool::default().pointer(&hidden_template, &click), paper, "View > Hide Template removes its pixels from sampling");
        d.node_mut(l).unwrap().visible = false;
        assert_eq!(EyedropperTool::default().pointer(&crate::testutil::cx(&d, &s, &p), &click), paper);
        // Distorted with its left and right swapped, the blue pixel is drawn at the left.
        d.node_mut(l).unwrap().visible = true;
        let q = [(30.0, 0.0), (0.0, 0.0), (0.0, 10.0), (40.0, 10.0)].map(|(x, y)| craft_geom::Point::new(x, y));
        d.node_mut(id).unwrap().set_image_corners(q).unwrap();
        let left = PointerEvent::new(PointerKind::Down, 4.0, 5.0);
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&crate::testutil::cx(&d, &s, &p), &left)), "#0000ff");
    }

    #[test]
    fn clicking_an_image_samples_its_profile_converted_color() {
        use vectorcraft_color::cms::{self, IccProfile, Intent};
        let raw = [200u8, 60, 40];
        let profile = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let srgb = raw.map(|v| f32::from(v) / 255.0);
        let converted = IccProfile::from_bytes(None, &profile).unwrap().to_srgb(&srgb, Intent::RelativeColorimetric).unwrap();
        let converted = converted.map(|v| v.clamp(0.0, 1.0));
        assert!(converted.iter().zip(srgb).any(|(&a, b)| (a - b).abs() > 8.0 / 255.0));

        for (icc, expected) in [(Some(profile), converted), (None, srgb)] {
            let image = craft_image_codecs::Image::from_u8(3, 3, craft_image_codecs::ChannelLayout::Rgb, raw.repeat(9)).unwrap().with_icc(icc);
            let opts = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
            let png = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &opts).unwrap();
            let doc = Document::new(10.0, 10.0);
            let (selection, paint) = (Selection::default(), paint());
            let mut sampler = Sampler {
                doc: &doc,
                placed: &|_, pd| placed::read_cached(pd),
                opts: sample_options(&cx(&doc, &selection, &paint)),
                raster_sample: 3,
                symbol_nodes: 0,
                work: MAX_WORK,
                initial_hit: true,
                exhausted: false,
                no_memory: None,
                coverage_unknown: false,
                alpha: 1.0,
                patterns: 0,
            };
            let color = sample_image_blob(&mut sampler, &ImageBlob::png(png), Point::new(1.5, 1.5), (3, 3)).unwrap();
            let Color::Rgb { r, g, b } = color else { panic!("expected RGB, got {color:?}") };
            let actual = cms::active().rgb_to_srgb([r, g, b]);
            assert!(actual.iter().zip(expected).all(|(&a, b)| (a - b).abs() <= 1.0 / 255.0), "sampled {actual:?}, expected {expected:?}");
        }
    }

    /// A linked PDF page (a placed document) gives the color its art shows under the pointer, to a
    /// plain click as to a Shift-click: a filled path's color, and the pixel of an image on the
    /// page at the image's own resolution.
    #[test]
    fn clicking_a_linked_page_samples_the_color_it_shows() {
        use craft_geom::shapes::rectangle;
        use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, LinkInfo, Node, NodeKind, PlacedDocument};
        // The page: a 50 × 20 pt frame, orange square, then red, blue, and transparent pixels.
        let mut page = Document::new(50.0, 20.0);
        page.layers.clear();
        let img = craft_image_codecs::Image::from_raw(
            3,
            1,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            vec![255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0],
        )
        .unwrap();
        let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        page.images.insert("px".into(), ImageBlob::png(png));
        let orange = Color::rgb8(255, 128, 0);
        let square = Node::path(NodeId(1), rectangle(Rect::new(0.0, 0.0, 15.0, 15.0)), Appearance::basic(Paint::solid(orange), Paint::None, 0.0));
        let im = ImageObject {
            key: "px".into(),
            width: 3,
            height: 1,
            xf: Affine::translate((20.0, 0.0)) * Affine::scale_non_uniform(10.0, 20.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let art = Node::group(NodeId(0), vec![Arc::new(square), Arc::new(Node::new(NodeId(2), NodeKind::Image(Box::new(im))))]);
        // Placed at twice its size, from (100, 100) to (200, 140).
        let placed = PlacedDocument {
            link: LinkInfo { page: Some(1), ..LinkInfo::new("/art/reference.pdf") },
            key: "eyedropper-linked-page".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 40.0,
            xf: Affine::translate((100.0, 100.0)),
            placement: Default::default(),
        };
        let bytes = Arc::new(b"eyedropper-linked-page".to_vec());
        vectorcraft_doc::placed_document::prime(&placed, bytes.clone(), (page, art, Rect::new(0.0, 0.0, 50.0, 20.0)));
        let mut d = Document::new(500.0, 500.0);
        // The document holds the very bytes the page was read from, as placing it leaves them.
        d.images.insert(placed.key.clone(), ImageBlob { mime: "application/pdf".into(), bytes, proxy: None, file_font: Default::default() });
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let first = placed.clone();
        d.insert(Some(l), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let shift = Mods { shift: true, ..Default::default() };
        for mods in [Mods::default(), shift] {
            let at = |x: f64| PointerEvent::new(PointerKind::Down, x, 120.0).with_mods(mods);
            assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(120.0))), orange.to_hex(), "the square, {mods:?}");
            assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(150.0))), "#ff0000", "the red pixel, {mods:?}");
            assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(170.0))), "#0000ff", "the blue pixel, {mods:?}");
            assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(190.0))), "#ffffff", "paper behind the transparent pixel, {mods:?}");
        }
        assert_eq!(EyedropperTool::default().hover_object(&cx, Point::new(150.0, 120.0), Mods::default()).map(|h| h.id), Some(id));
        let blank = Point::new(120.0, 137.0);
        let mut tool = EyedropperTool::default();
        assert_eq!(sample_source(&cx, blank).map(|(id, _)| id), Some(id));
        let click = PointerEvent::new(PointerKind::Down, blank.x, blank.y);
        assert_eq!(tool.pointer(&cx, &click), vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&Color::WHITE)}))]);
        assert!(tool.hover_object(&cx, blank, Mods::default()).is_none());

        // A page whose file can't be read shows its saved preview, and gives the preview's pixel.
        let preview = craft_image_codecs::Image::from_raw(
            2,
            1,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            vec![0, 255, 0, 255, 255, 255, 0, 255],
        )
        .unwrap();
        let png =
            Arc::new(craft_image_codecs::encode(&preview, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap());
        // Placed from (300, 100) to (400, 140), its file never read.
        let unread = PlacedDocument { key: "eyedropper-unread-page".into(), xf: Affine::translate((300.0, 100.0)), ..first };
        let mut d = d.clone();
        let unread_key = unread.key.clone();
        d.images
            .insert(unread_key.clone(), ImageBlob { mime: "image/png".into(), bytes: png.clone(), proxy: Some(png), file_font: Default::default() });
        let second = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(second, NodeKind::PlacedDocument(Box::new(unread)))).unwrap();
        let cx = crate::testutil::cx(&d, &s, &p);
        let at = |x: f64| PointerEvent::new(PointerKind::Down, x, 120.0);
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(320.0))), "#00ff00", "the preview's left pixel");
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(360.0))), "#ffff00", "the preview's right pixel");

        let blob = d.images.get_mut(&unread_key).unwrap();
        blob.mime = "application/pdf".into();
        blob.bytes = Arc::new(b"invalid PDF bytes".to_vec());
        assert!(!blob.is_proxy());
        let cx = crate::testutil::cx(&d, &s, &p);
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(320.0))), "#00ff00", "the saved preview of an unreadable file");

        linked_page_test_loader();
        d.images.get_mut(&unread_key).unwrap().bytes = Arc::new(b"eyedropper-loadable-page".to_vec());
        let cx = crate::testutil::cx(&d, &s, &p);
        let NodeKind::PlacedDocument(unread) = &d.node(second).unwrap().kind else { panic!("the second page is a placed document") };
        assert!(placed::read_cached(unread).is_none());
        let tool = EyedropperTool { brush_key_color: true, ..Default::default() };
        assert_eq!(tool.hover_object(&cx, Point::new(320.0, 120.0), shift).map(|h| h.id), Some(second));
        assert!(placed::read_cached(unread).is_none());
        assert_eq!(sampled_hex(&EyedropperTool::default().pointer(&cx, &at(320.0))), "#ff00ff");
        assert!(placed::read_cached(unread).is_some());
    }

    thread_local! {
        static LINKED_PAGE_FAILURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static DENY_LINKED_READS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static LINKED_FILE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn linked_page_test_reader() {
        placed::set_file_reader(|pd| {
            LINKED_FILE_READS.with(|n| n.set(n.get() + 1));
            if pd.key == "eyedropper-reopened-page" {
                return (!DENY_LINKED_READS.with(std::cell::Cell::get)).then(|| b"eyedropper-loadable-page".to_vec());
            }
            Some(pd.key.as_bytes().to_vec())
        });
        placed::set_read_check(|path| !path.contains("denied") && !DENY_LINKED_READS.with(std::cell::Cell::get));
        placed::set_scope_capture(|| {
            let deny = DENY_LINKED_READS.with(std::cell::Cell::get);
            Box::new(move |f| {
                let before = DENY_LINKED_READS.with(|d| d.replace(deny));
                f();
                DENY_LINKED_READS.with(|d| d.set(before));
            })
        });
    }

    fn linked_page_test_loader() {
        use craft_geom::shapes::rectangle;
        use vectorcraft_doc::Appearance;
        placed::set_loader(|pd, bytes| {
            let bytes = bytes.as_slice();
            if matches!(pd.key.as_str(), "exposed-lower" | "eyedropper-loader-failure") {
                LINKED_PAGE_FAILURES.with(|n| n.set(n.get() + 1));
            }
            if pd.key.starts_with("batch-order-child-") && bytes == pd.key.as_bytes() {
                let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
                let art = Node::path(
                    NodeId(1),
                    rectangle(Rect::new(0.0, 0.0, 10.0, 20.0)),
                    Appearance::basic(Paint::solid(Color::rgb8(255, 0, 255)), Paint::None, 0.0),
                );
                return Some((Document::new(20.0, 20.0), art, frame));
            }
            if !matches!(pd.key.as_str(), "eyedropper-unread-page" | "eyedropper-loader-color" | "eyedropper-reopened-page")
                || bytes != b"eyedropper-loadable-page"
            {
                return None;
            }
            let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
            let art = Node::path(NodeId(1), rectangle(frame), Appearance::basic(Paint::solid(Color::rgb8(255, 0, 255)), Paint::None, 0.0));
            Some((Document::new(frame.width(), frame.height()), art, frame))
        });
    }

    fn test_page(key: &str) -> PlacedDocument {
        PlacedDocument {
            key: key.into(),
            link: vectorcraft_doc::LinkInfo::new(format!("/art/{key}.pdf")),
            width: 20.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            bounding: false,
            page_box: Default::default(),
            placement: Default::default(),
        }
    }

    fn test_preview() -> ImageBlob {
        preview_pixel([255, 0, 0, 255])
    }

    fn preview_pixel(rgba: [u8; 4]) -> ImageBlob {
        let image =
            craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba.to_vec())
                .unwrap();
        let bytes =
            Arc::new(craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap());
        ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() }
    }

    fn test_page_art(pd: &PlacedDocument, color: Option<Color>) -> ImageBlob {
        let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
        let art = color.map_or_else(
            || Node::group(NodeId(0), vec![]),
            |c| Node::path(NodeId(1), craft_geom::shapes::rectangle(frame), vectorcraft_doc::Appearance::basic(Paint::solid(c), Paint::None, 0.0)),
        );
        let mut blob = test_preview();
        blob.mime = "application/pdf".into();
        blob.bytes = Arc::new(pd.key.as_bytes().to_vec());
        placed::prime(pd, blob.bytes.clone(), (Document::new(20.0, 20.0), art, frame));
        blob
    }

    #[test]
    fn missing_blob_keeps_the_completed_sample() {
        let (mut d, below) = doc_with_rect();
        let mut page = test_page("missing-blob");
        page.xf = Affine::translate((140.0, 140.0));
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(page.clone())))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(150.0, 150.0);
        let cost = d.layers.iter().map(|l| l.count()).sum::<usize>();
        assert_eq!(sample_with_work(&cx(&d, &selection, &paint), at, false, cost + 1), Some((Color::WHITE, below)));
        assert!(sample_with_work(&cx(&d, &selection, &paint), at, false, 0).is_none());
        d.images.insert(page.key.clone(), test_page_art(&page, Some(Color::BLACK)));
        assert!(sample_with_work(&cx(&d, &selection, &paint), at, false, cost + 1).is_none());
        assert_eq!(sample_at(&cx(&d, &selection, &paint), at, false).map(|x| x.0), Some(Color::BLACK));
    }

    #[test]
    fn nested_miss_retries_after_a_later_root_batch() {
        linked_page_test_loader();
        linked_page_test_reader();
        let child = test_page("batch-order-child-later");
        let parent = test_page("later-parent");
        let middle = test_page("later-middle");
        let mut file = Document::new(20.0, 20.0);
        file.images.insert(child.key.clone(), preview_pixel([0, 0, 0, 0]));
        let bytes = Arc::new(parent.key.as_bytes().to_vec());
        placed::prime(&parent, bytes.clone(), (file, Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(child.clone()))), parent.natural()));
        let mut d = Document::new(100.0, 100.0);
        let mut root = child.clone();
        root.xf = Affine::translate((-10.0, 0.0));
        d.images.insert(child.key.clone(), test_preview());
        d.images.insert(middle.key.clone(), test_page_art(&middle, None));
        d.images.insert(
            parent.key.clone(),
            ImageBlob { mime: "application/pdf".into(), bytes, proxy: Some(test_preview().bytes), file_font: Default::default() },
        );
        for pd in [root, middle, parent] {
            let id = d.alloc_id();
            d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(pd)))).unwrap();
        }
        let (selection, paint) = (Selection::default(), paint());
        assert_eq!(sample_at(&cx(&d, &selection, &paint), Point::new(5.0, 10.0), true).map(|x| x.0), Some(Color::rgb8(255, 0, 255)));
        assert!(sample_at(&cx(&d, &selection, &paint), Point::new(80.0, 80.0), true).is_none());
        assert!(sample_with_work(&cx(&d, &selection, &paint), Point::new(5.0, 10.0), true, 1).is_none());
    }

    #[test]
    fn solid_fill_samples_include_opacity() {
        let (selection, paint) = (Selection::default(), paint());
        for placed_art in [false, true] {
            for white_inside in [false, true] {
                for (stroke, opacity) in [false, true].into_iter().flat_map(|stroke| [0.0, 0.5, 1.0].map(|opacity| (stroke, opacity))) {
                    let pd = test_page(&format!("opacity-{placed_art}-{white_inside}-{stroke}-{opacity}"));
                    let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
                    let mut art = (*filled_rect(frame, Paint::solid(Color::rgb8(255, 0, 0)))).clone();
                    let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut art.appearance.items[0] else { panic!() };
                    fill.opacity = opacity;
                    if stroke {
                        art.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 4.0).into();
                        let vectorcraft_doc::AppearanceItem::Stroke(st) = &mut art.appearance.items[1] else { panic!() };
                        st.opacity = opacity;
                    }
                    let mut d = Document::new(100.0, 100.0);
                    if white_inside {
                        art = Node::group(NodeId(0), vec![filled_rect(frame, Paint::solid(Color::WHITE)), Arc::new(art)]);
                    } else {
                        let mut white = (*filled_rect(frame, Paint::solid(Color::WHITE))).clone();
                        white.id = d.alloc_id();
                        d.insert(Some(d.layers[0].id), 0, white).unwrap();
                    }
                    if placed_art {
                        let bytes = Arc::new(pd.key.as_bytes().to_vec());
                        placed::prime(&pd, bytes.clone(), (Document::new(20.0, 20.0), art, pd.natural()));
                        d.images
                            .insert(pd.key.clone(), ImageBlob { mime: "application/pdf".into(), bytes, proxy: None, file_font: Default::default() });
                        art = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(pd)));
                    }
                    renumber(&mut d, &mut art);
                    d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
                    let color = sample_at(&cx(&d, &selection, &paint), Point::new(1.0, 10.0), true).unwrap().0.to_rgb();
                    assert!((color[1] - (1.0 - opacity)).abs() < 0.01, "{placed_art}/{white_inside}/{opacity}: {color:?}");
                    assert!(sample_with_work(&cx(&d, &selection, &paint), Point::new(5.0, 10.0), true, 0).is_none());
                }
            }
        }
    }

    #[test]
    fn translucent_outline_samples_keep_the_stroke_fallback() {
        let (selection, paint) = (Selection::default(), paint());
        for object_opacity in [0.5, 1.0] {
            for stroke_opacity in [0.5, 1.0] {
                let mut d = Document::new(100.0, 100.0);
                let mut art = Node::path(
                    d.alloc_id(),
                    craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
                    vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 4.0),
                );
                art.opacity = object_opacity;
                let vectorcraft_doc::AppearanceItem::Stroke(st) = &mut art.appearance.items[1] else { panic!() };
                st.opacity = stroke_opacity;
                let id = art.id;
                d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
                let mut context = cx(&d, &selection, &paint);
                context.outline = true;
                let at = Point::new(0.0, 10.0);
                assert_eq!(sample_source(&context, at), Some((id, HitKind::Outline)));
                let got = sample_at(&context, at, false).unwrap().0.to_rgb();
                let uncovered = 1.0 - object_opacity * stroke_opacity;
                assert!((got[0] - 1.0).abs() < 0.01 && (got[1] - uncovered).abs() < 0.01 && (got[2] - uncovered).abs() < 0.01);
            }
        }
    }

    #[test]
    fn outline_samples_keep_the_fill_within_hit_tolerance() {
        let (selection, paint) = (Selection::default(), paint());
        for compound in [false, true] {
            for object_opacity in [0.5, 1.0] {
                for fill_opacity in [0.5, 1.0] {
                    let mut d = Document::new(100.0, 100.0);
                    let mut art = (*filled_rect(Rect::new(10.0, 10.0, 30.0, 30.0), Paint::solid(Color::rgb8(255, 0, 0)))).clone();
                    if compound {
                        art = Node::new(NodeId(0), NodeKind::Compound { children: vec![Arc::new(art)], rule: craft_geom::FillRule::NonZero });
                        art.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 1.0).into();
                    }
                    art.opacity = object_opacity;
                    let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut art.appearance.items[0] else { panic!() };
                    fill.opacity = fill_opacity;
                    renumber(&mut d, &mut art);
                    let id = art.id;
                    let at = Point::new(9.5, 20.0);
                    assert!(!fill_covers(&art, at));
                    d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
                    let mut context = cx(&d, &selection, &paint);
                    context.outline = true;
                    assert_eq!(sample_source(&context, at), Some((id, HitKind::Outline)));
                    let color = sample_at(&context, at, false).unwrap().0;
                    let got = color.to_rgb();
                    let uncovered = 1.0 - object_opacity * fill_opacity;
                    assert!((got[0] - 1.0).abs() < 0.01 && (got[1] - uncovered).abs() < 0.01 && (got[2] - uncovered).abs() < 0.01);
                    let actions = EyedropperTool::default()
                        .pointer(&context, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(Mods { shift: true, ..Default::default() }));
                    assert_eq!(actions, vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&color)}))]);
                    // Normal view also accepts outline hits near an unstroked edge.
                    context.outline = false;
                    assert_eq!(sample_at(&context, at, false).map(|s| s.0), Some(color));
                    // Outside hit tolerance, neither view may sample the fill.
                    for outline in [false, true] {
                        context.outline = outline;
                        assert!(sample_at(&context, Point::new(0.0, 20.0), false).is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn translucent_backdrops_require_painted_coverage() {
        let (selection, paint) = (Selection::default(), paint());
        for placed_art in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let mut blue = (*filled_rect(Rect::new(10.5, 0.0, 20.0, 20.0), Paint::solid(Color::rgb8(0, 0, 255)))).clone();
            if placed_art {
                let pd = test_page("backdrop-near-edge");
                let bytes = Arc::new(pd.key.as_bytes().to_vec());
                placed::prime(&pd, bytes.clone(), (Document::new(20.0, 20.0), blue, pd.natural()));
                d.images.insert(pd.key.clone(), ImageBlob { mime: "application/pdf".into(), bytes, proxy: None, file_font: Default::default() });
                blue = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(pd)));
            }
            renumber(&mut d, &mut blue);
            d.insert(Some(d.layers[0].id), usize::MAX, blue).unwrap();
            let mut red = (*filled_rect(Rect::new(10.0, 0.0, 30.0, 20.0), Paint::solid(Color::rgb8(255, 0, 0)))).clone();
            red.opacity = 0.5;
            renumber(&mut d, &mut red);
            d.insert(Some(d.layers[0].id), usize::MAX, red).unwrap();
            // Both points miss blue. The second also checks first-source outline tolerance.
            for at in [Point::new(10.25, 10.0), Point::new(9.5, 10.0)] {
                for outline in [false, true] {
                    let mut context = cx(&d, &selection, &paint);
                    context.outline = outline;
                    let got = sample_at(&context, at, true).unwrap().0.to_rgb();
                    assert!(
                        (got[0] - 1.0).abs() < 0.01 && (got[1] - 0.5).abs() < 0.01 && (got[2] - 0.5).abs() < 0.01,
                        "placed={placed_art}, outline={outline}, at={at:?}: {got:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn translucent_objects_skip_hidden_paints() {
        let (selection, paint) = (Selection::default(), paint());
        for stroke in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
            d.patterns.push(vectorcraft_doc::PatternDef::new("Hidden", vec![filled_rect(frame, Paint::solid(Color::BLACK))]));
            let hidden = Paint::Pattern { pattern: "Hidden".into(), xf: Affine::IDENTITY };
            let mut art = Node::path(
                d.alloc_id(),
                craft_geom::shapes::rectangle(frame),
                vectorcraft_doc::Appearance::basic(if stroke { Paint::None } else { hidden.clone() }, if stroke { hidden } else { Paint::None }, 4.0),
            );
            let index = usize::from(stroke);
            let mut top = art.appearance.items[index].clone();
            match &mut top {
                vectorcraft_doc::AppearanceItem::Fill(f) => f.paint = Paint::solid(Color::rgb8(255, 0, 0)),
                vectorcraft_doc::AppearanceItem::Stroke(st) => st.paint = Paint::solid(Color::rgb8(255, 0, 0)),
            }
            art.appearance.items.push(top);
            art.opacity = 0.5;
            let id = art.id;
            d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
            let at = Point::new(1.0, 10.0);
            let work = 1 + d.layers.iter().map(|l| l.count()).sum::<usize>();
            let got = sample_with_work(&cx(&d, &selection, &paint), at, false, work).unwrap().0.to_rgb();
            assert!((got[0] - 1.0).abs() < 0.01 && (got[1] - 0.5).abs() < 0.01 && (got[2] - 0.5).abs() < 0.01);
            // A translucent top paint exposes the pattern, which must still count as work.
            let art = d.node_mut(id).unwrap();
            match art.appearance.items.last_mut().unwrap() {
                vectorcraft_doc::AppearanceItem::Fill(f) => f.opacity = 0.5,
                vectorcraft_doc::AppearanceItem::Stroke(st) => st.opacity = 0.5,
            }
            assert!(sample_with_work(&cx(&d, &selection, &paint), at, false, work).is_none());
        }
    }

    #[test]
    fn translucent_fill_stacks_test_coverage_once() {
        use vectorcraft_doc::{AppearanceItem, FillLayer};
        let (mut d, id) = doc_with_rect();
        let (selection, paint) = (Selection::default(), paint());
        let mut fill = FillLayer::new(Paint::solid(Color::rgb8(255, 0, 0)));
        fill.opacity = 0.01;
        let mut previous_alpha = 0.0;
        for count in [1, 64] {
            d.node_mut(id).unwrap().appearance.items = vec![AppearanceItem::Fill(fill.clone()); count];
            let context = cx(&d, &selection, &paint);
            let mut sampler = Sampler {
                doc: &d,
                placed: &|_, pd| placed::read_cached(pd),
                opts: sample_options(&context),
                raster_sample: context.raster_sample,
                symbol_nodes: 0,
                work: MAX_WORK,
                initial_hit: true,
                exhausted: false,
                no_memory: None,
                coverage_unknown: false,
                alpha: 1.0,
                patterns: 0,
            };
            let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
            FILL_TESTS.with(|n| n.set(0));
            let (color, alpha) = path_paint_sample(&mut sampler, &mut levels, d.node(id).unwrap(), HitKind::Fill, Point::new(125.0, 155.0)).unwrap();
            assert_eq!(FILL_TESTS.with(std::cell::Cell::get), 1, "{count} fills");
            assert_eq!(color.to_hex(), "#ff0000");
            assert!(alpha > previous_alpha && alpha < 1.0, "{count} fills: {alpha}");
            previous_alpha = alpha;
        }
    }

    #[test]
    fn translucent_effect_fills_sample_the_drawn_geometry() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let (selection, paint) = (Selection::default(), paint());
        for on_fill in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let mut art = (*filled_rect(Rect::new(0.0, 0.0, 20.0, 20.0), Paint::solid(Color::rgb8(255, 0, 0)))).clone();
            let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut art.appearance.items[0] else { panic!() };
            fill.opacity = 0.5;
            let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 40}), visible: true };
            if on_fill {
                fill.effects.push(effect);
            } else {
                art.appearance.effects.push(effect);
            }
            renumber(&mut d, &mut art);
            d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
            let got = sample_at(&cx(&d, &selection, &paint), Point::new(50.0, 10.0), false).unwrap().0.to_rgb();
            assert!((got[0] - 1.0).abs() < 0.01 && (got[1] - 0.5).abs() < 0.01, "{on_fill}: {got:?}");
            assert!(sample_at(&cx(&d, &selection, &paint), Point::new(10.0, 10.0), false).is_none());
            let mut outline = cx(&d, &selection, &paint);
            outline.outline = true;
            let got = sample_at(&outline, Point::new(1.0, 10.0), false).unwrap().0.to_rgb();
            assert!((got[0] - 1.0).abs() < 0.01 && (got[1] - 0.5).abs() < 0.01, "outline {on_fill}: {got:?}");
        }
    }

    #[test]
    fn translucent_fill_over_effected_fill_keeps_paint_order() {
        use vectorcraft_doc::{AppearanceItem, Effect, FillLayer};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let (selection, paint) = (Selection::default(), paint());
        let mut d = Document::new(100.0, 100.0);
        let mut art = (*filled_rect(Rect::new(0.0, 0.0, 20.0, 20.0), Paint::solid(Color::rgb8(0, 0, 255)))).clone();
        art.appearance.items[0].effects_mut().push(Effect { id: "distort.transform".into(), params: json!({"moveH": 2}), visible: true });
        let mut red = FillLayer::new(Paint::solid(Color::rgb8(255, 0, 0)));
        red.opacity = 0.5;
        art.appearance.items.push(AppearanceItem::Fill(red));
        renumber(&mut d, &mut art);
        d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
        let got = sample_at(&cx(&d, &selection, &paint), Point::new(10.0, 10.0), false).unwrap().0.to_rgb();
        assert!((got[0] - 0.5).abs() < 0.01 && got[1] < 0.01 && (got[2] - 0.5).abs() < 0.01, "{got:?}");
    }

    #[test]
    fn translucent_cmyk_samples_composite_inks() {
        let (selection, paint) = (Selection::default(), paint());
        let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
        let top = Color::cmyk(0.8, 0.1, 0.2, 0.3);
        let bottom = Color::cmyk(0.1, 0.7, 0.3, 0.1);
        for placed_art in [false, true] {
            for inside in [false, true] {
                for stroke in [false, true] {
                    let mut d = Document::new(100.0, 100.0);
                    d.color_mode = ColorMode::Cmyk;
                    d.color_profiles.cmyk = Some(cms::GENERIC_CMYK.into());
                    let mut art = (*filled_rect(frame, Paint::solid(top))).clone();
                    if stroke {
                        art.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(top), 4.0).into();
                    }
                    for item in &mut art.appearance.items {
                        match item {
                            vectorcraft_doc::AppearanceItem::Fill(f) => f.opacity = 0.5,
                            vectorcraft_doc::AppearanceItem::Stroke(s) => s.opacity = 0.5,
                        }
                    }
                    let background = filled_rect(frame, Paint::solid(bottom));
                    if inside {
                        art = Node::group(NodeId(0), vec![background, Arc::new(art)]);
                    } else {
                        let mut background = (*background).clone();
                        renumber(&mut d, &mut background);
                        d.insert(Some(d.layers[0].id), usize::MAX, background).unwrap();
                    }
                    if placed_art {
                        let pd = test_page(&format!("ink-opacity-{inside}-{stroke}"));
                        let bytes = Arc::new(pd.key.as_bytes().to_vec());
                        let mut file = Document::new(20.0, 20.0);
                        file.color_mode = ColorMode::Cmyk;
                        file.color_profiles = d.color_profiles.clone();
                        placed::prime(&pd, bytes.clone(), (file, art, pd.natural()));
                        d.images
                            .insert(pd.key.clone(), ImageBlob { mime: "application/pdf".into(), bytes, proxy: None, file_font: Default::default() });
                        art = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(pd)));
                    }
                    renumber(&mut d, &mut art);
                    d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
                    let got = sample_at(&cx(&d, &selection, &paint), Point::new(1.0, 10.0), true).unwrap().0;
                    let want = std::array::from_fn(|i| (top.to_cmyk()[i] + bottom.to_cmyk()[i]) * 0.5);
                    assert!(got.model() == cms::Model::Cmyk && same_inks(got.to_cmyk(), want), "{placed_art}/{inside}/{stroke}: {got:?} vs {want:?}");
                }
            }
        }
        // Uncovered paper dilutes ink amounts without an RGB round trip.
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = ColorMode::Cmyk;
        let mut art = (*filled_rect(frame, Paint::solid(top))).clone();
        art.opacity = 0.5;
        renumber(&mut d, &mut art);
        d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
        let got = sample_at(&cx(&d, &selection, &paint), Point::new(10.0, 10.0), false).unwrap().0;
        assert!(same_inks(got.to_cmyk(), top.to_cmyk().map(|v| v * 0.5)), "{got:?}");
    }

    #[test]
    fn ordinary_hover_resolves_its_source_once() {
        let (d, id) = doc_with_rect();
        let (selection, paint) = (Selection::default(), paint());
        SOURCE_TESTS.with(|n| n.set(0));
        assert_eq!(
            EyedropperTool::default().hover_object(&cx(&d, &selection, &paint), Point::new(150.0, 150.0), Mods::default()).map(|h| h.id),
            Some(id)
        );
        assert_eq!(SOURCE_TESTS.with(std::cell::Cell::get), 1);
        assert!(EyedropperTool::default().hover_object(&cx(&d, &selection, &paint), Point::new(450.0, 450.0), Mods::default()).is_none());
    }

    #[test]
    fn linked_page_batch_loads_roots_before_nested_lookups() {
        linked_page_test_loader();
        let (selection, paint) = (Selection::default(), paint());
        // Independent cache keys exercise both hash iteration orders without cache carryover.
        for i in 0..32 {
            let child = test_page(&format!("batch-order-child-{i}"));
            let parent = test_page(&format!("batch-order-parent-{i}"));
            let mut file = Document::new(20.0, 20.0);
            let child_bytes = Arc::new(child.key.as_bytes().to_vec());
            let mut nested_blob = preview_pixel([0, 0, 0, 0]);
            nested_blob.mime = "application/pdf".into();
            nested_blob.bytes = child_bytes.clone();
            file.images.insert(child.key.clone(), nested_blob);
            let bytes = Arc::new(parent.key.as_bytes().to_vec());
            placed::prime(&parent, bytes.clone(), (file, Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(child.clone()))), parent.natural()));
            let mut d = Document::new(100.0, 100.0);
            let mut root = child.clone();
            root.xf = Affine::translate((-10.0, 0.0));
            let mut blob = test_preview();
            blob.mime = "application/pdf".into();
            blob.bytes = child_bytes;
            d.images.insert(child.key.clone(), blob);
            d.images.insert(
                parent.key.clone(),
                ImageBlob { mime: "application/pdf".into(), bytes, proxy: Some(test_preview().bytes), file_font: Default::default() },
            );
            for pd in [root, parent] {
                let id = d.alloc_id();
                d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(pd)))).unwrap();
            }
            assert_eq!(sample_at(&cx(&d, &selection, &paint), Point::new(5.0, 10.0), true).map(|x| x.0), Some(Color::rgb8(255, 0, 255)), "batch {i}");
            assert!(sample_at(&cx(&d, &selection, &paint), Point::new(80.0, 80.0), true).is_none());
        }
    }

    #[test]
    fn linked_page_failed_lookups_keep_the_completed_sample() {
        let (mut d, below) = doc_with_rect();
        let mut page = test_page("failed-replay-page");
        page.xf = Affine::translate((140.0, 140.0));
        d.images.insert(page.key.clone(), preview_pixel([0, 0, 0, 0]));
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(page.clone())))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(150.0, 150.0);
        let cost = d.layers.iter().map(|l| l.count()).sum::<usize>();
        assert_eq!(sample_with_work(&cx(&d, &selection, &paint), at, false, cost + 2), Some((Color::WHITE, below)));
        assert!(sample_with_work(&cx(&d, &selection, &paint), at, false, 1).is_none());
        d.images.insert(page.key.clone(), test_page_art(&page, Some(Color::rgb8(0, 0, 255))));
        assert_eq!(sample_at(&cx(&d, &selection, &paint), at, false), Some((Color::rgb8(0, 0, 255), id)), "successful lookups still replay");
    }

    #[test]
    fn linked_page_depth_limit_samples_its_saved_preview() {
        let (selection, paint) = (Selection::default(), paint());
        for (case, depth) in [8, 9, 9, 9, 9].into_iter().enumerate() {
            let mut child = test_page(&format!("depth-leaf-{case}"));
            let mut blob = test_page_art(&child, Some(Color::rgb8(0, 0, 255)));
            match case {
                2 => blob.proxy = Some(preview_pixel([0, 0, 0, 0]).bytes),
                3 => blob.proxy = Some(Arc::new(b"invalid preview".to_vec())),
                4 => blob.proxy = None,
                _ => {}
            }
            for i in 1..depth {
                let parent = test_page(&format!("depth-parent-{case}-{i}"));
                let mut file = Document::new(20.0, 20.0);
                file.images.insert(child.key.clone(), blob);
                let bytes = Arc::new(parent.key.as_bytes().to_vec());
                placed::prime(&parent, bytes.clone(), (file, Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(child))), parent.natural()));
                blob = ImageBlob { mime: "application/pdf".into(), bytes, proxy: Some(test_preview().bytes), file_font: Default::default() };
                child = parent;
            }
            let mut d = Document::new(100.0, 100.0);
            d.images.insert(child.key.clone(), blob);
            let id = d.alloc_id();
            d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(child)))).unwrap();
            let expected = match case {
                0 => Some((Color::rgb8(0, 0, 255), id)),
                1 => Some((Color::rgb8(255, 0, 0), id)),
                _ => None,
            };
            assert_eq!(sample_at(&cx(&d, &selection, &paint), Point::new(10.0, 10.0), false), expected, "case {case}");
            assert!(sample_at(&cx(&d, &selection, &paint), Point::new(80.0, 80.0), false).is_none());
        }
    }

    #[test]
    fn linked_page_hover_rejects_stale_full_art_without_a_preview() {
        linked_page_test_reader();
        let (mut d, below) = doc_with_rect();
        let mut page = test_page("stale-hover-page");
        page.xf = Affine::translate((140.0, 140.0));
        let mut blob = test_page_art(&page, Some(Color::rgb8(0, 0, 255)));
        blob.bytes = Arc::new(b"different revision".to_vec());
        blob.proxy = None;
        d.images.insert(page.key.clone(), blob.clone());
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(page.clone())))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(150.0, 150.0);
        let tool = EyedropperTool::default();
        let before = LINKED_FILE_READS.with(std::cell::Cell::get);
        assert_eq!(tool.hover_object(&cx(&d, &selection, &paint), at, Mods::default()).map(|h| h.id), Some(id));
        blob.proxy = Some(preview_pixel([0, 0, 0, 0]).bytes);
        d.images.insert(page.key.clone(), blob);
        assert_eq!(tool.hover_object(&cx(&d, &selection, &paint), at, Mods::default()).map(|h| h.id), Some(below));
        d.images.insert(page.key.clone(), test_page_art(&page, Some(Color::rgb8(0, 0, 255))));
        assert_eq!(tool.hover_object(&cx(&d, &selection, &paint), at, Mods::default()).map(|h| h.id), Some(id));
        assert_eq!(LINKED_FILE_READS.with(std::cell::Cell::get), before);
    }

    #[test]
    fn linked_page_root_lookup_survives_a_nested_proxy_miss() {
        let child = test_page("scope-collision-child");
        let root_blob = test_page_art(&child, Some(Color::rgb8(0, 0, 255)));
        let mut file = Document::new(20.0, 20.0);
        file.images.insert(child.key.clone(), preview_pixel([0, 0, 0, 0]));
        let parent = test_page("scope-collision-parent");
        let bytes = Arc::new(parent.key.as_bytes().to_vec());
        placed::prime(&parent, bytes.clone(), (file, Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(child.clone()))), parent.natural()));
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(child.key.clone(), root_blob);
        d.images.insert(
            parent.key.clone(),
            ImageBlob { mime: "application/pdf".into(), bytes, proxy: Some(test_preview().bytes), file_font: Default::default() },
        );
        for pd in [child.clone(), parent] {
            let id = d.alloc_id();
            d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(pd)))).unwrap();
        }
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(10.0, 10.0);
        for read_files in [false, true] {
            assert_eq!(sample_at(&cx(&d, &selection, &paint), at, read_files).map(|x| x.0), Some(Color::rgb8(0, 0, 255)));
        }
        d.images.remove(&child.key);
        assert!(sample_at(&cx(&d, &selection, &paint), at, true).is_none(), "failed lookups stay scoped and terminate");
    }

    #[test]
    fn linked_page_replayed_root_hit_tests_spend_the_full_work() {
        let mut d = Document::new(100.0, 100.0);
        let page = test_page("replay-budget-page");
        d.images.insert(page.key.clone(), test_page_art(&page, Some(Color::rgb8(0, 0, 255))));
        for _ in 0..30 {
            let id = d.alloc_id();
            d.insert(Some(d.layers[0].id), usize::MAX, Node::group(id, vec![])).unwrap();
        }
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(page)))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(10.0, 10.0);
        assert!(sample_with_work(&cx(&d, &selection, &paint), at, false, 10).is_none(), "a replay cannot afford the root traversal");
        assert_eq!(sample_with_work(&cx(&d, &selection, &paint), at, false, 200).map(|x| x.0), Some(Color::rgb8(0, 0, 255)));
        let (plain, _) = doc_with_rect();
        assert!(
            sample_with_work(&cx(&plain, &selection, &paint), Point::new(150.0, 150.0), false, 1).is_some(),
            "the initial root test still costs one"
        );
        assert!(sample_with_work(&cx(&plain, &selection, &paint), at, false, 0).is_none());
    }

    #[test]
    fn linked_page_cached_art_must_match_the_available_bytes() {
        let page = test_page("byte-identity-page");
        let mut blob = test_page_art(&page, Some(Color::rgb8(0, 255, 0)));
        let original = blob.bytes.clone();
        let mut d = Document::new(100.0, 100.0);
        // The cache now belongs to another revision of the same legacy link.
        let frame = page.natural();
        let art = Node::path(
            NodeId(1),
            craft_geom::shapes::rectangle(frame),
            vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0),
        );
        placed::prime(&page, Arc::new(b"different revision".to_vec()), (Document::new(20.0, 20.0), art.clone(), frame));
        d.images.insert(page.key.clone(), blob.clone());
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(page.clone())))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(10.0, 10.0);
        assert_eq!(
            sample_at(&cx(&d, &selection, &paint), at, false).map(|x| x.0),
            Some(Color::rgb8(255, 0, 0)),
            "stale full art falls back to this document's preview"
        );
        blob.proxy = None;
        d.images.insert(page.key.clone(), blob);
        assert!(sample_at(&cx(&d, &selection, &paint), at, false).is_none(), "a stale cache without a preview gives no color");
        placed::prime(&page, original, (Document::new(20.0, 20.0), art, frame));
        assert_eq!(sample_at(&cx(&d, &selection, &paint), at, false).map(|x| x.0), Some(Color::rgb8(0, 0, 255)), "matching bytes use cached art");
        d.images.get_mut(&page.key).unwrap().bytes = Arc::new(page.key.as_bytes().to_vec());
        let copied = sample_at(&cx(&d, &selection, &paint), at, false).map(|x| x.0);
        assert_eq!(copied, Some(Color::rgb8(0, 0, 255)), "so do the same bytes in another buffer");
    }

    #[test]
    fn linked_page_hover_skips_transparent_saved_preview_pixels() {
        linked_page_test_reader();
        let (mut d, below) = doc_with_rect();
        let mut page = test_page("transparent-hover-page");
        page.xf = Affine::translate((140.0, 140.0));
        d.images.insert(page.key.clone(), preview_pixel([0, 0, 0, 0]));
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(page.clone())))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(150.0, 150.0);
        let reads = LINKED_FILE_READS.with(std::cell::Cell::get);
        let tool = EyedropperTool::default();
        for mods in [Mods::default(), Mods { shift: true, ..Default::default() }] {
            assert_eq!(tool.hover_object(&cx(&d, &selection, &paint), at, mods).map(|x| x.id), Some(below));
        }
        d.remove(below).unwrap();
        assert!(tool.hover_object(&cx(&d, &selection, &paint), at, Mods::default()).is_none());
        d.images.insert(page.key.clone(), test_preview());
        assert_eq!(tool.hover_object(&cx(&d, &selection, &paint), at, Mods::default()).map(|x| x.id), Some(id));
        let invalid = Arc::new(b"invalid preview".to_vec());
        d.images.insert(
            page.key.clone(),
            ImageBlob { mime: "image/png".into(), bytes: invalid.clone(), proxy: Some(invalid), file_font: Default::default() },
        );
        assert!(tool.hover_object(&cx(&d, &selection, &paint), at, Mods::default()).is_none(), "an unreadable preview supplies no pixel");
        d.images.remove(&page.key);
        assert_eq!(
            tool.hover_object(&cx(&d, &selection, &paint), at, Mods::default()).map(|x| x.id),
            Some(id),
            "a page without any preview keeps its box target"
        );
        assert_eq!(LINKED_FILE_READS.with(std::cell::Cell::get), reads, "hover never reads the linked file");
    }

    /// A click on a transparent pixel of an image samples the paper that shows through it, but not
    /// where a fill or a live effect of the image or of its group may paint there, nor where its
    /// pixels can't be read.
    #[test]
    fn a_transparent_image_pixel_samples_the_artboard_that_shows_through() {
        use vectorcraft_doc::{Appearance, Effect, ImageObject};
        let mut doc = Document::new(500.0, 500.0);
        let paper = Color::rgb8(35, 166, 80);
        doc.artboards[0].color = Some(paper);
        doc.images.insert("clear".into(), preview_pixel([0, 0, 0, 0]));
        let image = ImageObject {
            key: "clear".into(),
            width: 1,
            height: 1,
            xf: Affine::translate((100.0, 100.0)) * Affine::scale(20.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::new(id, NodeKind::Image(Box::new(image)))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let sampled = |doc: &Document| {
            let cx = cx(doc, &selection, &paint);
            assert!(sample_source(&cx, Point::new(110.0, 110.0)).is_some(), "the click hits the image");
            EyedropperTool::default().pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 110.0))
        };
        assert_eq!(sampled(&doc), vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&paper)}))]);
        let mut filled = doc.clone();
        filled.node_mut(id).unwrap().appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        assert!(sampled(&filled).is_empty(), "the image's own fill shows there, not the paper");
        let mut grouped = Document::new(500.0, 500.0);
        grouped.images = doc.images.clone();
        let art = Arc::new(doc.node(id).unwrap().clone());
        let mut group = Node::group(NodeId(1_000), vec![art]);
        group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        grouped.insert(Some(grouped.layers[0].id), 0, group).unwrap();
        assert!(sampled(&grouped).is_empty(), "the group's fill shows there, not the paper");
        let mut shadowed = doc.clone();
        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": 0, "blur": 0}), visible: true };
        shadowed.node_mut(id).unwrap().appearance.effects.push(shadow);
        assert!(sampled(&shadowed).is_empty(), "a live effect may paint there");
        shadowed.node_mut(id).unwrap().appearance.effects[0].visible = false;
        assert_eq!(sampled(&shadowed), sampled(&doc), "a hidden effect paints nothing");
        doc.images.insert("clear".into(), ImageBlob::png(b"not an image".to_vec()));
        assert!(sampled(&doc).is_empty(), "unreadable pixels cannot prove the paper is visible");
    }

    /// Between the shapes of a symbol instance's art, a Shift-click samples the paper, and so does a
    /// click on a transparent image over the gap or on a placed page whose art is the instance. An
    /// effect on the instance or art that can't be read gives no sample. A plain click on the
    /// instance copies from it as before.
    #[test]
    fn a_gap_in_a_symbol_instance_samples_the_artboard_that_shows_through() {
        use vectorcraft_doc::{Effect, ImageObject, PerspectiveAttachment, Symbol};
        let paper = Color::rgb8(35, 166, 80);
        let black = || Paint::solid(Color::BLACK);
        let square = |x: f64| filled_rect(Rect::new(x, 0.0, x + 10.0, 10.0), black());
        let pair = |extra: Vec<Arc<Node>>| {
            let art = [square(0.0), square(20.0)].into_iter().chain(extra).collect();
            Symbol { dynamic: false, name: "Pair".into(), art: Arc::new(Node::group(NodeId(0), art)) }
        };
        let instance = |id, x, y| Node::new(id, NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::translate((x, y)) });
        let image = |x: f64, y: f64| {
            NodeKind::Image(Box::new(ImageObject {
                key: "clear".into(),
                width: 1,
                height: 1,
                xf: Affine::translate((x, y)) * Affine::scale(20.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            }))
        };
        let mut empty = Document::new(500.0, 500.0);
        empty.artboards[0].color = Some(paper);
        empty.images.insert("clear".into(), preview_pixel([0, 0, 0, 0]));
        let layer = empty.layers[0].id;
        let mut doc = empty.clone();
        doc.symbols.push(pair(vec![]));
        let id = doc.alloc_id();
        doc.insert(Some(layer), usize::MAX, instance(id, 100.0, 140.0)).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let click = |doc: &Document, mods: Mods| {
            let down = PointerEvent::new(PointerKind::Down, 115.0, 145.0).with_mods(mods);
            EyedropperTool::default().pointer(&cx(doc, &selection, &paint), &down)
        };
        let sample = vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&paper)}))];
        assert_eq!(click(&doc, shift), sample, "the gap shows the paper");
        assert_eq!(click(&doc, Mods::default()), vec![Action::Exec("appearance.copyFrom".into(), json!({"source": id.0}))]);

        let mut stained = doc.clone();
        stained.node_mut(id).unwrap().appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        assert_eq!(click(&stained, shift), sample, "a stain paints nothing in the gap");
        let mut shadowed = doc.clone();
        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": 0, "blur": 0}), visible: true };
        shadowed.node_mut(id).unwrap().appearance.effects.push(shadow.clone());
        assert!(click(&shadowed, shift).is_empty(), "the instance's effect may paint in the gap");
        let effects = std::mem::take(&mut shadowed.node_mut(id).unwrap().appearance.effects);
        let row = &mut shadowed.node_mut(id).unwrap().appearance;
        row.set_fill(Paint::None);
        *row.items[0].effects_mut() = effects;
        assert!(click(&shadowed, shift).is_empty(), "the effect of a fill without paint reaches the instance's art");
        let mut tilted = doc.clone();
        let projection = Some([1.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        tilted.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..Default::default() }));
        assert!(tilted.node(id).unwrap().projection().is_some());
        assert!(click(&tilted, shift).is_empty(), "an instance in perspective is not sampled as drawn");
        let mut unread = doc.clone();
        unread.symbols[0] = pair(vec![Arc::new(Node::new(NodeId(0), image(5.0, -5.0)))]);
        assert_eq!(click(&unread, shift), sample, "a transparent image in the symbol's art");
        unread.images.insert("clear".into(), ImageBlob::png(b"not an image".to_vec()));
        assert!(click(&unread, shift).is_empty(), "unreadable art cannot prove the paper is visible");

        let mut covered = doc.clone();
        let over = covered.alloc_id();
        covered.insert(Some(layer), usize::MAX, Node::new(over, image(105.0, 135.0))).unwrap();
        assert_eq!(click(&covered, Mods::default()), sample, "a transparent image over the gap");

        // The same image over a gap in a path's pattern fill, with and without a shadow on the path.
        let mut tiled = empty.clone();
        let mut dots = vectorcraft_doc::PatternDef::new("Dots", vec![square(0.0)]);
        dots.tile = Rect::new(0.0, 0.0, 20.0, 10.0);
        tiled.patterns.push(dots);
        let (dotted, over) = (tiled.alloc_id(), tiled.alloc_id());
        let mut art = (*filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), vectorcraft_doc::pattern::pattern_paint("Dots"))).clone();
        art.id = dotted;
        tiled.insert(Some(layer), usize::MAX, art).unwrap();
        tiled.insert(Some(layer), usize::MAX, Node::new(over, image(105.0, 135.0))).unwrap();
        assert_eq!(click(&tiled, Mods::default()), sample, "a gap in a pattern");
        let mut unpainted = tiled.clone();
        let row = &mut unpainted.node_mut(over).unwrap().appearance;
        row.set_fill(Paint::None);
        row.items[0].effects_mut().push(shadow.clone());
        assert_eq!(click(&unpainted, Mods::default()), sample, "an image draws nothing for a fill without paint");
        tiled.node_mut(dotted).unwrap().appearance.effects.push(shadow);
        assert!(click(&tiled, Mods::default()).is_empty(), "the path's shadow may show in its pattern's gap");
        tiled.node_mut(dotted).unwrap().opacity = 0.0;
        assert_eq!(click(&tiled, Mods::default()), sample, "a path at 0% opacity draws no shadow");

        let mut page = test_page("symbol-gap-page");
        page.xf = Affine::translate((105.0, 135.0));
        let mut file = Document::new(20.0, 20.0);
        file.symbols.push(pair(vec![]));
        let mut blob = test_preview();
        blob.mime = "application/pdf".into();
        blob.bytes = Arc::new(page.key.as_bytes().to_vec());
        placed::prime(&page, blob.bytes.clone(), (file, instance(NodeId(1), -5.0, 5.0), Rect::new(0.0, 0.0, 20.0, 20.0)));
        let mut placing = empty;
        placing.images.insert(page.key.clone(), blob);
        let placement = placing.alloc_id();
        placing.insert(Some(layer), usize::MAX, Node::new(placement, NodeKind::PlacedDocument(Box::new(page)))).unwrap();
        assert_eq!(click(&placing, Mods::default()), sample, "an instance in a placed page");
    }

    #[test]
    fn transparent_linked_page_preview_samples_the_artboard_only_when_it_shows_through() {
        let (mut doc, below) = doc_with_rect();
        let paper = Color::rgb8(35, 166, 80);
        doc.artboards[0].color = Some(paper);
        let mut page = test_page("transparent-paper-preview");
        page.xf = Affine::translate((140.0, 140.0));
        let key = page.key.clone();
        doc.images.insert(key.clone(), preview_pixel([0, 0, 0, 0]));
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(page)))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let click = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
        let mut tool = EyedropperTool::default();
        let sample = |color| vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&color)}))];
        assert_eq!(tool.pointer(&cx(&doc, &selection, &paint), &click), sample(Color::WHITE), "visible art underneath takes precedence");
        doc.remove(below).unwrap();
        assert_eq!(tool.pointer(&cx(&doc, &selection, &paint), &click), sample(paper), "transparent pixels leave the artboard visible");
        tool.set_option("stop", &json!("gradient"));
        let mut context = cx(&doc, &selection, &paint);
        context.gradient_stop = Some(0);
        assert!(tool.pointer(&context, &click).is_empty(), "a stop pick needs an object");
        assert_eq!(tool.options()["stop"], json!("gradient"));
        tool.set_option("stop", &Value::Null);
        context.show_transparency_grid = true;
        assert!(tool.pointer(&context, &click).is_empty(), "the transparency grid covers the paper");
        let invalid = Arc::new(b"invalid preview".to_vec());
        doc.images.insert(key.clone(), ImageBlob { mime: "image/png".into(), bytes: invalid, proxy: None, file_font: Default::default() });
        assert!(tool.pointer(&cx(&doc, &selection, &paint), &click).is_empty(), "a broken preview cannot prove the paper is visible");
        doc.images.remove(&key);
        assert!(tool.pointer(&cx(&doc, &selection, &paint), &click).is_empty(), "a missing file and preview cannot prove the paper is visible");
    }

    #[test]
    fn linked_page_sampling_resolves_newly_exposed_pages() {
        linked_page_test_loader();
        let failures_before = LINKED_PAGE_FAILURES.with(std::cell::Cell::get);
        let mut d = Document::new(100.0, 100.0);
        let lower = test_page("exposed-lower");
        let upper = test_page("exposed-upper");
        d.images.insert(lower.key.clone(), test_page_art(&lower, Some(Color::rgb8(0, 0, 255))));
        d.images.insert(upper.key.clone(), test_page_art(&upper, None));
        let layer = d.layers[0].id;
        for pd in [lower.clone(), upper] {
            let id = d.alloc_id();
            d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(pd)))).unwrap();
        }
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(10.0, 10.0);
        assert_eq!(sample_color_at(&cx(&d, &selection, &paint), at), Some(Color::rgb8(0, 0, 255)));
        for work in [0, 1, 4] {
            assert!(sample_with_work(&cx(&d, &selection, &paint), at, true, work).is_none(), "exhausted work gives no sample");
        }
        d.images.get_mut(&lower.key).unwrap().bytes = Arc::new(b"invalid".to_vec());
        assert_eq!(sample_color_at(&cx(&d, &selection, &paint), at), Some(Color::rgb8(255, 0, 0)));
        assert_eq!(LINKED_PAGE_FAILURES.with(std::cell::Cell::get) - failures_before, 1, "a failed lookup is not retried");
        assert!(sample_color_at(&cx(&d, &selection, &paint), Point::new(80.0, 80.0)).is_none());
    }

    #[test]
    fn linked_page_loader_supports_both_fixtures() {
        linked_page_test_loader();
        let failures_before = LINKED_PAGE_FAILURES.with(std::cell::Cell::get);
        let failed = test_page("eyedropper-loader-failure");
        assert!(placed::read(&failed, &Arc::new(b"invalid".to_vec())).is_none());
        assert_eq!(LINKED_PAGE_FAILURES.with(std::cell::Cell::get) - failures_before, 1);
        let pd = test_page("eyedropper-loader-color");
        let bytes = Arc::new(b"eyedropper-loadable-page".to_vec());
        assert!(placed::read(&pd, &bytes).is_some(), "the same loader also reads the color fixture");
    }

    #[test]
    fn linked_page_nested_proxy_uses_accessible_cached_art() {
        linked_page_test_reader();
        let child = test_page("nested-cached-child");
        let mut proxy = test_page_art(&child, Some(Color::rgb8(0, 0, 255)));
        proxy.mime = "image/png".into();
        proxy.bytes = proxy.proxy.clone().unwrap();
        let bytes = placed::full_bytes(&child, &proxy).unwrap();
        // Bind the parsed fixture to the exact bytes returned by the file cache, as a read does.
        let read = placed::read_cached(&child).unwrap();
        placed::prime(&child, bytes, ((*read.doc).clone(), (*read.art).clone(), read.frame));
        let mut file = Document::new(20.0, 20.0);
        file.images.insert(child.key.clone(), proxy);
        let nested = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(child.clone())));
        let parent = test_page("nested-cached-parent");
        let mut d = Document::new(100.0, 100.0);
        let bytes = Arc::new(parent.key.as_bytes().to_vec());
        placed::prime(&parent, bytes.clone(), (file.clone(), nested.clone(), Rect::new(0.0, 0.0, 20.0, 20.0)));
        d.images.insert(
            parent.key.clone(),
            ImageBlob { mime: "application/pdf".into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() },
        );
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(parent.clone())))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let at = Point::new(10.0, 10.0);
        assert_eq!(sample_at(&cx(&d, &selection, &paint), at, false).map(|x| x.0), Some(Color::rgb8(0, 0, 255)));
        let mut denied = child;
        denied.link.path = "/art/denied.pdf".into();
        // Cache the file under a denied path in a fresh key, then retain only its preview.
        denied.key = "nested-denied-child".into();
        let _ = test_page_art(&denied, Some(Color::rgb8(0, 0, 255)));
        let proxy = test_preview();
        assert!(placed::full_bytes(&denied, &proxy).is_some());
        assert!(placed::full_bytes_cached(&denied, &proxy).is_none());
        file.images.insert(denied.key.clone(), proxy);
        let nested = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(denied)));
        // As other contents of the parent: art read from the same bytes that found its links would stand in.
        let bytes = Arc::new(b"nested-cached-parent, changed".to_vec());
        d.images.get_mut(&parent.key).unwrap().bytes = bytes.clone();
        placed::prime(&parent, bytes, (file, nested, Rect::new(0.0, 0.0, 20.0, 20.0)));
        assert_eq!(sample_at(&cx(&d, &selection, &paint), at, false).map(|x| x.0), Some(Color::rgb8(255, 0, 0)));
        assert!(sample_at(&cx(&d, &selection, &paint), Point::new(80.0, 80.0), false).is_none());
    }

    #[test]
    fn linked_page_click_loads_readable_proxy_on_the_caller() {
        linked_page_test_reader();
        linked_page_test_loader();
        let pd = test_page("eyedropper-reopened-page");
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(pd.key.clone(), test_preview());
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(pd.clone())))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&d, &selection, &paint);
        let at = Point::new(10.0, 10.0);
        let before = LINKED_FILE_READS.with(std::cell::Cell::get);
        assert_eq!(sample_at(&cx, at, false).map(|x| x.0), Some(Color::rgb8(255, 0, 0)));
        assert_eq!(LINKED_FILE_READS.with(std::cell::Cell::get), before, "hover never reads a file");
        DENY_LINKED_READS.with(|deny| deny.set(true));
        let denied = sample_at(&cx, at, true);
        DENY_LINKED_READS.with(|deny| deny.set(false));
        assert_eq!(denied.map(|x| x.0), Some(Color::rgb8(255, 0, 0)), "failed reads retain the preview");
        assert!(placed::read_cached(&pd).is_none());
        assert_eq!(sample_at(&cx, at, true).map(|x| x.0), Some(Color::rgb8(255, 0, 255)));
        assert!(LINKED_FILE_READS.with(std::cell::Cell::get) > before, "file reads run on the calling thread");
    }

    #[test]
    fn linked_page_nested_cache_keeps_the_callers_read_scope() {
        linked_page_test_reader();
        let child = test_page("nested-scope-child");
        let mut proxy = test_page_art(&child, Some(Color::rgb8(0, 0, 255)));
        proxy.mime = "image/png".into();
        proxy.bytes = proxy.proxy.clone().unwrap();
        let bytes = placed::full_bytes(&child, &proxy).unwrap();
        // Bind the parsed fixture to the exact bytes returned by the file cache, as a read does.
        let read = placed::read_cached(&child).unwrap();
        placed::prime(&child, bytes, ((*read.doc).clone(), (*read.art).clone(), read.frame));
        let mut file = Document::new(20.0, 20.0);
        file.images.insert(child.key.clone(), proxy);
        let nested = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(child)));
        let parent = test_page("nested-scope-parent");
        let bytes = Arc::new(parent.key.as_bytes().to_vec());
        placed::prime(&parent, bytes.clone(), (file, nested, Rect::new(0.0, 0.0, 20.0, 20.0)));
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(
            parent.key.clone(),
            ImageBlob { mime: "application/pdf".into(), bytes, proxy: Some(test_preview().bytes), file_font: Default::default() },
        );
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(parent)))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&d, &selection, &paint);
        let at = Point::new(10.0, 10.0);
        let reads_before = LINKED_FILE_READS.with(std::cell::Cell::get);
        for read_files in [false, true] {
            assert_eq!(sample_at(&cx, at, read_files).map(|x| x.0), Some(Color::rgb8(0, 0, 255)));
            DENY_LINKED_READS.with(|deny| deny.set(true));
            let denied = sample_at(&cx, at, read_files);
            DENY_LINKED_READS.with(|deny| deny.set(false));
            assert_eq!(denied.map(|x| x.0), Some(Color::rgb8(255, 0, 0)), "denied cached art uses its preview");
        }
        assert_eq!(LINKED_FILE_READS.with(std::cell::Cell::get), reads_before, "nested links never read files");
        for work in [0, 1, 4] {
            assert!(sample_with_work(&cx, at, true, work).is_none(), "nested resolution shares the work limit");
        }
        assert!(sample_at(&cx, Point::new(80.0, 80.0), true).is_none());
    }

    /// A sample over an envelope or a blend that holds a placed file stored as just its preview takes
    /// the file's color only where the caller may read the file, and the preview's elsewhere.
    #[test]
    fn live_art_of_a_linked_page_keeps_the_callers_read_scope() {
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        linked_page_test_reader();
        // The file shows blue and its preview red, over 120 × 20 pt at (300, 300).
        let mut page = test_page("live-scope-page");
        page.xf = Affine::translate((300.0, 300.0)) * Affine::scale_non_uniform(6.0, 1.0);
        let mut proxy = test_page_art(&page, Some(Color::rgb8(0, 0, 255)));
        proxy.mime = "image/png".into();
        proxy.bytes = proxy.proxy.clone().unwrap();
        assert!(proxy.is_proxy() && placed::full_bytes(&page, &proxy).is_some(), "the file is read and kept");
        let envelope = |content: Node| {
            let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let (content, options) = (vec![Arc::new(content)], Default::default());
            NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame: Box::new(Affine::IDENTITY) }
        };
        let blend = |key: Node| {
            let mut below = key.clone();
            below.id = NodeId(key.id.0 + 1);
            below.transform(Affine::translate((0.0, 100.0)), false);
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            NodeKind::Blend { children: vec![Arc::new(key), Arc::new(below)], spec: Box::new(spec) }
        };
        for (name, live) in [("envelope", &envelope as &dyn Fn(Node) -> NodeKind), ("blend", &blend)] {
            let mut d = Document::new(500.0, 500.0);
            d.images.insert(page.key.clone(), proxy.clone());
            let [content, _second_key, id] = std::array::from_fn(|_| d.alloc_id());
            let live = Node::new(id, live(Node::new(content, NodeKind::PlacedDocument(Box::new(page.clone())))));
            d.insert(Some(d.layers[0].id), 0, live).unwrap();
            let (selection, paint) = (Selection::default(), paint());
            let cx = cx(&d, &selection, &paint);
            let at = Point::new(364.3, 309.1);
            for read_files in [false, true] {
                assert_eq!(sample_at(&cx, at, read_files), Some((Color::rgb8(0, 0, 255), id)), "{name}: the file");
                let access = placed::ReadAccess::some_files();
                DENY_LINKED_READS.with(|deny| deny.set(true));
                let denied = sample_at(&cx, at, read_files);
                DENY_LINKED_READS.with(|deny| deny.set(false));
                drop(access);
                assert_eq!(denied, Some((Color::rgb8(255, 0, 0), id)), "{name}: the preview of a refused file");
            }
        }
    }

    /// #2276: a CMYK image gives its ink amounts as they are, not the RGB its decoder shows.
    #[test]
    fn clicking_a_cmyk_image_samples_its_inks() {
        use vectorcraft_doc::cmyk::Inks;
        use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        // Two pixels, 10 pt each: C10 M20 Y30 K40 (in bytes), then K100.
        let inks = Inks::new(2, 1, vec![26, 51, 77, 102, 0, 0, 0, 255]).unwrap();
        d.images.insert("ink".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
        let im = ImageObject {
            key: "ink".into(),
            width: 2,
            height: 1,
            xf: craft_geom::Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let ink = |v: [u8; 4]| {
            let [c, m, y, k] = v.map(|b| f32::from(b) / 255.0);
            json!({ "color": color_json(&Color::cmyk(c, m, y, k)) })
        };
        let click = PointerEvent::new(PointerKind::Down, 5.0, 5.0);
        assert_eq!(EyedropperTool::default().pointer(&cx, &click), vec![Action::Exec("paint.sampleColor".into(), ink([26, 51, 77, 102]))]);
        cx.raster_sample = 3;
        assert_eq!(
            EyedropperTool::default().pointer(&cx, &click),
            vec![Action::Exec("paint.sampleColor".into(), ink([13, 26, 39, 179]))],
            "3 x 3 average of both pixels"
        );
    }

    /// [`doc_with_rect`] with a CMYK image of two pixels, 100 pt each, over it: `ink`, then K100. The
    /// rectangle's id, then the image's.
    fn doc_with_cmyk_image(ink: [u8; 4]) -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
        let (mut d, rect) = doc_with_rect();
        let layer = Some(d.layers[0].id);
        let inks = vectorcraft_doc::cmyk::Inks::new(2, 1, [ink, [0, 0, 0, 255]].concat()).unwrap();
        d.images.insert("ink".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
        let im = vectorcraft_doc::ImageObject {
            key: "ink".into(),
            width: 2,
            height: 1,
            xf: Affine::translate((100.0, 100.0)) * Affine::scale(100.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let id = d.alloc_id();
        d.insert(layer, usize::MAX, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        (d, rect, id)
    }

    /// Without the memory for its inks, a CMYK image gives no color, nor does the art below it: a
    /// click says so, in the Eyedropper and in the Live Paint Bucket's Alt pick, and an armed pick
    /// stays armed for the next click.
    #[test]
    fn a_cmyk_image_without_the_memory_for_its_inks_samples_nothing() {
        use vectorcraft_doc::cmyk::with_image_room;
        // The inks of the last image sampled are kept, and sampling them again takes no memory: each
        // image is one that nothing has sampled.
        let (d, rect, id) = doc_with_cmyk_image([26, 51, 77, 103]);
        // The image lies over the rectangle, but not over the outer half of its stroke.
        let below = Point::new(150.0, 150.0);
        let beside = Point::new(99.75, 150.0);
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        assert_eq!(sample_source(&cx, below).map(|(id, _)| id), Some(id));
        assert_eq!(sample_source(&cx, beside).map(|(id, _)| id), Some(id), "within reach of the image");
        let sampled = with_image_room(7, || sample_under(&cx, beside, true, MAX_WORK));
        assert!(matches!(sampled, PointSample::Color(_, source) if source == rect), "the image isn't at the point: {sampled:?}");
        let click = PointerEvent::new(PointerKind::Down, below.x, below.y);
        let refused = vec![Action::Status(NO_MEMORY.into())];
        let color = |k: u8| color_json(&Color::cmyk(26.0 / 255.0, 51.0 / 255.0, 77.0 / 255.0, f32::from(k) / 255.0));

        let mut tool = EyedropperTool::default();
        assert_eq!(with_image_room(7, || tool.pointer(&cx, &click)), refused);
        assert!(with_image_room(7, || tool.hover_object(&cx, below, Mods::default())).is_none());
        tool.set_option("brushKeyColor", &json!(true));
        assert_eq!(with_image_room(7, || tool.pointer(&cx, &click)), refused);
        assert_eq!(tool.options()["brushKeyColor"], true, "the pick stays armed");
        let picked = with_image_room(8, || tool.pointer(&cx, &click));
        assert_eq!(picked.first(), Some(&Action::Dialog("brushKeyColor".into(), json!({ "color": color(103) }))));

        for (shift, k) in [(false, 104), (true, 105)] {
            let (d, ..) = doc_with_cmyk_image([26, 51, 77, k]);
            let cx = self::cx(&d, &s, &p);
            let alt = click.with_mods(Mods { alt: true, shift, ..Default::default() });
            let mut bucket = crate::builder::LivePaintBucketTool::default();
            assert_eq!(with_image_room(7, || bucket.pointer(&cx, &alt)), refused, "shift: {shift}");
            let sampled = with_image_room(8, || bucket.pointer(&cx, &alt));
            assert!(matches!(&sampled[..], [Action::Exec(cmd, params)] if cmd == "paint.sampleColor" && params["color"] == color(k)), "{sampled:?}");
        }
    }

    /// A placed file without a preview, read only once a sample reaches it, gives its color over a
    /// CMYK image there isn't the memory to read. Where the file paints nothing, the image refuses.
    #[test]
    fn a_placed_file_is_read_before_the_cmyk_image_below_it_refuses() {
        use vectorcraft_doc::cmyk::with_image_room;
        let blue = Color::rgb8(0, 0, 255);
        for (key, art) in [("over-cmyk-page", Some(blue)), ("over-cmyk-empty-page", None)] {
            // An image that no other test samples, so that its inks are never kept.
            let (mut d, ..) = doc_with_cmyk_image([26, 51, 77, 106]);
            let layer = Some(d.layers[0].id);
            let mut page = test_page(key);
            page.xf = Affine::translate((140.0, 140.0));
            let mut blob = test_page_art(&page, art);
            blob.proxy = None;
            d.images.insert(page.key.clone(), blob);
            let id = d.alloc_id();
            d.insert(layer, usize::MAX, Node::new(id, NodeKind::PlacedDocument(Box::new(page)))).unwrap();
            let (s, p) = (Selection::default(), paint());
            let sampled = with_image_room(7, || sample_under(&cx(&d, &s, &p), Point::new(150.0, 150.0), false, MAX_WORK));
            assert_eq!(sampled, art.map_or(PointSample::NoMemory, |color| PointSample::Color(color, id)), "{key}");
            if art.is_none() {
                // Once there is work enough to reach the image, too little to sample again after
                // the file is read doesn't hide the reason.
                let short = |work| with_image_room(7, || sample_under(&cx(&d, &s, &p), Point::new(150.0, 150.0), false, work));
                let first = (0..100).find(|work| short(*work) == PointSample::NoMemory).expect("the image is reached");
                for work in first..first + 100 {
                    assert_eq!(short(work), PointSample::NoMemory, "work {work}, first {first}");
                }
            }
        }
    }

    /// An unstroked rectangle filled with `fill`, with id 0 (as pattern and symbol art is).
    fn filled_rect(r: craft_geom::Rect, fill: Paint) -> std::sync::Arc<Node> {
        let mut a = vectorcraft_doc::Appearance::default();
        a.set_fill(fill);
        std::sync::Arc::new(Node::path(vectorcraft_doc::NodeId(0), craft_geom::shapes::rectangle(r), a))
    }

    /// [`doc_with_rect`] plus the pattern "Halves": a 20 × 10 tile, red on its left half and blue
    /// on its right half.
    fn doc_with_halves() -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId) {
        use craft_geom::Rect;
        let (mut d, id) = doc_with_rect();
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let mut def = vectorcraft_doc::PatternDef::new(
            "Halves",
            vec![filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), red), filled_rect(Rect::new(10.0, 0.0, 20.0, 10.0), blue)],
        );
        def.tile = Rect::new(0.0, 0.0, 20.0, 10.0);
        d.patterns.push(def);
        (d, id)
    }

    /// Shift-click on a pattern fill samples the color of the tile art under the cursor, where the
    /// pattern's own transform puts it, however small the tiles are.
    #[test]
    fn shift_click_samples_the_pattern_tile_under_the_cursor() {
        use craft_geom::Affine;
        let (mut d, id) = doc_with_halves();
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Halves".into(), xf: Affine::translate((5.0, 0.0)) });
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let at = |d: &vectorcraft_doc::Document, x: f64| {
            EyedropperTool::default().pointer(&cx(d, &s, &p), &PointerEvent::new(PointerKind::Down, x, 155.0).with_mods(shift))
        };
        // Pattern space x 128 (8 into a tile), then x 137 (17 into a tile).
        assert_eq!(sampled_hex(&at(&d, 133.0)), "#ff0000");
        assert_eq!(sampled_hex(&at(&d, 142.0)), "#0000ff");
        assert_eq!(crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), Point::new(142.0, 155.0)).map(|c| c.to_hex()), Some("#0000ff".into()));
        // Art 300 pt wide on a 1 pt tile: about 90,000 tiles reach every point.
        let mut wide = vectorcraft_doc::PatternDef::new(
            "Wide",
            vec![filled_rect(craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0), Paint::solid(Color::rgb(0.0, 1.0, 0.0)))],
        );
        wide.tile = craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0);
        let mut wide_doc = d.clone();
        wide_doc.patterns.push(wide);
        wide_doc.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Wide"));
        assert_eq!(sampled_hex(&at(&wide_doc, 142.0)), "#00ff00");
        // Pattern space x 140, on the edge between two tiles.
        let edge = sampled_hex(&at(&d, 145.0));
        assert!(edge == "#ff0000" || edge == "#0000ff", "{edge}");
        // Tiles 0.2 × 0.1 pt, 0.05 pt down: pattern space y 15495, x 15005 (5 into a tile), then
        // x 15015 (15 into a tile).
        let tiny = Affine::translate((0.0, 0.05)) * Affine::scale(0.01);
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Halves".into(), xf: tiny });
        assert_eq!(sampled_hex(&at(&d, 150.05)), "#ff0000");
        assert_eq!(sampled_hex(&at(&d, 150.15)), "#0000ff");
    }

    #[test]
    fn hidden_template_layers_in_pattern_tiles_do_not_supply_color() {
        use craft_geom::Rect;
        use vectorcraft_doc::{LayerColor, NodeId};
        let (mut d, id) = doc_with_rect();
        let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        let blue = filled_rect(tile, Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let mut template = Node::layer(NodeId(0), "Template", LayerColor::Preset(0));
        if let NodeKind::Layer { template: is_template, children, .. } = &mut template.kind {
            *is_template = true;
            children.push(filled_rect(tile, Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
        }
        let mut pattern = vectorcraft_doc::PatternDef::new("Template tile", vec![blue, std::sync::Arc::new(template)]);
        pattern.tile = tile;
        d.patterns.push(pattern);
        d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Template tile"));
        let (s, p) = (Selection::default(), paint());
        let at = Point::new(135.0, 155.0);
        let shown = cx(&d, &s, &p);
        let hidden = ToolContext { hide_templates: true, ..cx(&d, &s, &p) };
        assert_eq!(sample_color_at(&shown, at).map(|c| c.to_hex()), Some("#ff0000".into()), "the template supplies color while shown");
        assert_eq!(sample_color_at(&hidden, at).map(|c| c.to_hex()), Some("#0000ff".into()), "hiding templates reveals the lower tile art");

        // With only the template layer in the tile, hiding it leaves a gap that shows the paper.
        d.patterns[0].art.remove(0);
        let shift = PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(Mods { shift: true, ..Default::default() });
        let click = |d: &Document, hide_templates: bool| {
            EyedropperTool::default().pointer(&ToolContext { hide_templates, ..crate::testutil::cx(d, &s, &p) }, &shift)
        };
        let paper = vec![Action::Exec("paint.sampleColor".into(), json!({"color": color_json(&d.setup.paper())}))];
        assert_eq!(sampled_hex(&click(&d, false)), "#ff0000", "the template is shown");
        assert_eq!(click(&d, true), paper, "the hidden template leaves the paper");
        // A live effect of the path may paint there, also when the path lies under another one with a gap.
        let mut covered = d.clone();
        let above = covered.alloc_id();
        let mut top = d.node(id).unwrap().clone();
        top.id = above;
        covered.insert(Some(d.layers[0].id), usize::MAX, top).unwrap();
        assert_eq!(click(&covered, true), paper, "two paths with gaps");
        for (effect, params) in [
            ("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 0})),
            ("distort.transform", json!({"moveH": 5, "patterns": true})),
            ("distort.transform", json!({"scaleH": 110, "strokes": true})),
        ] {
            let effect = vectorcraft_doc::Effect { id: effect.into(), params, visible: true };
            for d in [&d, &covered] {
                let mut changed = d.clone();
                changed.node_mut(id).unwrap().appearance.effects.push(effect.clone());
                assert!(click(&changed, true).is_empty(), "{effect:?}");
            }
        }
        let mut moved = d.clone();
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
        moved.node_mut(id).unwrap().appearance.effects.push(effect);
        assert!(click(&moved, true).is_empty(), "an effect that changes only the outline");
        // A Random Transform effect in the tile places its art elsewhere than the sample does.
        let mut random = d.clone();
        let mut dot = (*filled_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Paint::solid(Color::BLACK))).clone();
        let effect =
            |random: bool| vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 0.5, "random": random}), visible: true };
        dot.appearance.effects = vec![effect(false)];
        random.patterns[0].art.push(std::sync::Arc::new(dot.clone()));
        assert_eq!(click(&random, true), paper, "a gap beside the dot");
        dot.appearance.effects = vec![effect(true)];
        let dot = std::sync::Arc::new(dot);
        *random.patterns[0].art.last_mut().unwrap() = dot.clone();
        assert!(click(&random, true).is_empty(), "the canvas may show the dot there");
        // The effect of a fill counts when the fill has a paint.
        let mut row = (*dot).clone();
        let effects = std::mem::take(&mut row.appearance.effects);
        *row.appearance.items[0].effects_mut() = effects.clone();
        *random.patterns[0].art.last_mut().unwrap() = std::sync::Arc::new(row.clone());
        assert!(click(&random, true).is_empty(), "the effect of a painted fill");
        row.appearance.set_fill(Paint::None);
        assert_eq!(*row.appearance.items[0].effects(), effects, "the fill without paint keeps its effect");
        *random.patterns[0].art.last_mut().unwrap() = std::sync::Arc::new(row);
        assert_eq!(click(&random, true), paper, "a fill without paint draws nothing");
        // A symbol instance's art takes the effects of its fill, also of one without paint.
        let art = filled_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Paint::solid(Color::BLACK));
        random.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art });
        let mut instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY });
        *random.patterns[0].art.last_mut().unwrap() = std::sync::Arc::new(instance.clone());
        assert_eq!(click(&random, true), paper, "a gap beside the instance");
        instance.appearance.set_fill(Paint::None);
        *instance.appearance.items[0].effects_mut() = effects;
        *random.patterns[0].art.last_mut().unwrap() = std::sync::Arc::new(instance);
        assert!(click(&random, true).is_empty(), "the canvas may show the instance's dot there");
        // The effect of a clipping path's fill moves the region it clips to, also without paint and while hidden.
        let mut clip = (*filled_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Paint::None)).clone();
        clip.set_clipping_path(true);
        for (is_random, visible) in [(false, true), (true, true), (true, false)] {
            clip.visible = visible;
            *clip.appearance.items[0].effects_mut() = vec![effect(is_random)];
            let clipped = filled_rect(tile, Paint::solid(Color::BLACK));
            let mut group = Node::group(NodeId(0), vec![std::sync::Arc::new(clip.clone()), clipped]);
            group.set_clips(true);
            *random.patterns[0].art.last_mut().unwrap() = std::sync::Arc::new(group);
            let clicked = click(&random, true);
            if is_random {
                assert!(clicked.is_empty(), "the canvas may show the clipped art there, visible: {visible}");
            } else {
                assert_eq!(clicked, paper, "a gap beside the clipped art");
            }
        }
        // The effect paints nothing in a template layer that is hidden.
        let mut in_template = d.clone();
        let template = std::sync::Arc::make_mut(&mut in_template.patterns[0].art[0]);
        *template.children_mut().unwrap() = vec![dot];
        assert_eq!(click(&in_template, true), paper, "a hidden template layer with the dot");
        // The art of a brush may reach into the gap from a stroke that the click does not hit.
        let mut brushed = d.clone();
        let look = &mut brushed.node_mut(id).unwrap().appearance;
        look.set_stroke(Paint::solid(Color::BLACK));
        assert_eq!(click(&brushed, true), paper, "a plain stroke does not reach the gap");
        brushed.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
        assert!(click(&brushed, true).is_empty(), "the brush's art may paint in the gap");
        let look = &mut d.node_mut(id).unwrap().appearance;
        look.set_fill(Paint::None);
        look.set_stroke(vectorcraft_doc::pattern::pattern_paint("Template tile"));
        look.stroke_mut().unwrap().width = 100.0;
        assert_eq!(click(&d, true), paper, "a gap in the pattern of a stroke");
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
        assert!(click(&d, true).is_empty(), "the brush's art may paint in the gap");
    }

    /// Tile art painted with another pattern is sampled where that tile draws it: the inner
    /// pattern moves with each tile. A symbol instance is sampled from its symbol's art.
    #[test]
    fn shift_click_samples_patterns_and_symbols_inside_art() {
        use craft_geom::{Affine, Rect};
        let (mut d, id) = doc_with_halves();
        // A 30 pt tile filled with "Halves": every other tile starts halfway through a "Halves" tile.
        let mut outer = vectorcraft_doc::PatternDef::new(
            "Outer",
            vec![filled_rect(Rect::new(0.0, 0.0, 30.0, 10.0), vectorcraft_doc::pattern::pattern_paint("Halves"))],
        );
        outer.tile = Rect::new(0.0, 0.0, 30.0, 10.0);
        d.patterns.push(outer);
        d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Outer"));
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        // The tile at x 150 draws "Halves" from x 150: x 165 is 15 into it.
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 165.0, 155.0).with_mods(shift));
        assert_eq!(sampled_hex(&a), "#0000ff");
        // A symbol of a green square, placed at (300, 300) and doubled.
        d.symbols.push(vectorcraft_doc::Symbol {
            dynamic: false,
            name: "Green".into(),
            art: filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb(0.0, 1.0, 0.0))),
        });
        let l = d.layers[0].id;
        let inst = d.alloc_id();
        let kind = NodeKind::SymbolInstance { symbol: "Green".into(), xf: Affine::translate((300.0, 300.0)) * Affine::scale(2.0) };
        d.insert(Some(l), usize::MAX, Node::new(inst, kind)).unwrap();
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 310.0, 310.0).with_mods(shift));
        assert_eq!(sampled_hex(&a), "#00ff00");
    }

    /// With Don't Fill Open Paths on, a click samples what shows under an open path's hidden fill,
    /// in the document and in a symbol's art.
    #[test]
    fn the_hidden_fill_of_an_open_path_is_not_sampled() {
        let square = |hex: Color| filled_rect(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::solid(hex));
        let mut open = (*square(Color::rgb(1.0, 0.0, 0.0))).clone();
        if let NodeKind::Path { path, .. } = &mut open.kind {
            path.subpaths[0].closed = false;
        }
        let pair = || Node::group(vectorcraft_doc::NodeId(0), vec![square(Color::rgb(0.0, 0.0, 1.0)), std::sync::Arc::new(open.clone())]);
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let mut art = pair();
        renumber(&mut d, &mut art);
        d.insert(Some(l), usize::MAX, art).unwrap();
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Pair".into(), art: std::sync::Arc::new(pair()) });
        let inst = d.alloc_id();
        let kind = NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::translate((100.0, 100.0)) };
        d.insert(Some(l), usize::MAX, Node::new(inst, kind)).unwrap();
        let (s, p) = (Selection::default(), paint());
        for (on, hex) in [(false, "#ff0000"), (true, "#0000ff")] {
            d.setup.dont_fill_open_paths = on;
            for at in [Point::new(20.0, 20.0), Point::new(120.0, 120.0)] {
                assert_eq!(sample_color_at(&cx(&d, &s, &p), at).map(|c| c.to_hex()).as_deref(), Some(hex), "{on} {at:?}");
            }
        }
    }

    /// A symbol instance is sampled as it draws: its art stained by the instance's fill, and a
    /// pattern in its art left where the document puts it when the instance moves.
    #[test]
    fn symbol_samples_follow_the_instances_stain_and_placement() {
        use craft_geom::{Affine, Rect};
        let (mut d, _) = doc_with_halves();
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Red".into(), art: filled_rect(Rect::new(0.0, 0.0, 20.0, 10.0), red) });
        d.symbols.push(vectorcraft_doc::Symbol {
            dynamic: false,
            name: "Tiled".into(),
            art: filled_rect(Rect::new(0.0, 0.0, 20.0, 10.0), vectorcraft_doc::pattern::pattern_paint("Halves")),
        });
        let l = d.layers[0].id;
        let place = |d: &mut vectorcraft_doc::Document, name: &str, at: (f64, f64), stain: Option<Color>| {
            let id = d.alloc_id();
            let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate(at) });
            if let Some(c) = stain {
                n.appearance.set_fill(Paint::solid(c));
            }
            d.insert(Some(l), usize::MAX, n).unwrap();
        };
        place(&mut d, "Red", (300.0, 300.0), Some(Color::rgb(0.0, 0.0, 1.0)));
        place(&mut d, "Tiled", (310.0, 400.0), None);
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let at = |x: f64, y: f64| {
            sampled_hex(&EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, x, y).with_mods(shift)))
        };
        assert_eq!(at(305.0, 305.0), "#0000ff", "stained");
        // Document x 312 is 12 into a "Halves" tile, though only 2 into the instance's art.
        assert_eq!(at(312.0, 405.0), "#0000ff", "pattern in place");
    }

    /// Between the shapes of a stained instance's art, the eyedropper samples what lies below, not
    /// the stain; and a pattern tile is sampled wherever its symbol art reaches.
    #[test]
    fn symbol_art_decides_where_an_instance_paints() {
        use craft_geom::{Affine, Rect};
        use std::sync::Arc;
        use vectorcraft_doc::NodeId;
        let (mut d, id) = doc_with_rect();
        let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let pair =
            Node::group(NodeId(0), vec![filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), red()), filled_rect(Rect::new(20.0, 0.0, 30.0, 10.0), red())]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Pair".into(), art: Arc::new(pair) });
        let (l, inst) = (d.layers[0].id, d.alloc_id());
        let mut n = Node::new(inst, NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::translate((100.0, 140.0)) });
        n.appearance.set_fill(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        d.insert(Some(l), usize::MAX, n).unwrap();
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let at = |d: &vectorcraft_doc::Document, x: f64, y: f64| {
            sampled_hex(&EyedropperTool::default().pointer(&cx(d, &s, &p), &PointerEvent::new(PointerKind::Down, x, y).with_mods(shift)))
        };
        assert_eq!((at(&d, 105.0, 145.0), at(&d, 115.0, 145.0)), ("#0000ff".to_string(), "#ffffff".to_string()));
        // A 200 pt tile holding an instance of a 180 pt green bar, which reaches far past the
        // square an instance is measured by without its symbol.
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bar".into(), art: filled_rect(Rect::new(0.0, 0.0, 180.0, 10.0), green) });
        let bar = Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Bar".into(), xf: Affine::IDENTITY }));
        let mut bars = vectorcraft_doc::PatternDef::new("Bars", vec![bar]);
        bars.tile = Rect::new(0.0, 0.0, 200.0, 10.0);
        d.patterns.push(bars);
        d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Bars"));
        assert_eq!(at(&d, 150.0, 155.0), "#00ff00");
    }

    /// An instance of a symbol with 9-slice guides is sampled as it is drawn: scaled twice, its
    /// 10 pt red corner square stays 10 pt, so 15 pt in from the corner shows the green art behind it.
    #[test]
    fn a_scaled_nine_slice_instance_is_sampled_as_it_is_drawn() {
        use craft_geom::{Affine, Rect};
        use std::sync::Arc;
        use vectorcraft_doc::{NodeId, SymbolNineSlice};
        let (mut d, _) = doc_with_rect();
        let green = filled_rect(Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
        let red = filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(Node::group(NodeId(0), vec![green, red])) });
        let (l, inst) = (d.layers[0].id, d.alloc_id());
        let xf = Affine::translate((250.0, 250.0)) * Affine::scale(2.0);
        d.insert(Some(l), usize::MAX, Node::new(inst, NodeKind::SymbolInstance { symbol: "Panel".into(), xf })).unwrap();
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let at = |d: &vectorcraft_doc::Document, x: f64, y: f64| {
            sampled_hex(&EyedropperTool::default().pointer(&cx(d, &s, &p), &PointerEvent::new(PointerKind::Down, x, y).with_mods(shift)))
        };
        assert_eq!(at(&d, 265.0, 265.0), "#ff0000", "without guides the corner scales");
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        assert_eq!((at(&d, 255.0, 255.0), at(&d, 265.0, 265.0)), ("#ff0000".to_string(), "#00ff00".to_string()));
    }

    /// A scaled 9-slice instance of a symbol with 40,000 objects in its corner is sampled within
    /// the work limit, as it is without guides: objects that stay in one cell are not reserved for
    /// as if each were drawn in nine.
    #[test]
    fn a_large_nine_slice_instance_with_its_art_in_one_cell_is_sampled() {
        use craft_geom::{Affine, Rect};
        use std::sync::Arc;
        use vectorcraft_doc::{NodeId, SymbolNineSlice};
        let (mut d, _) = doc_with_rect();
        let mut art = vec![filled_rect(Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(Color::rgb(0.0, 1.0, 0.0)))];
        art.extend((0..40_000).map(|_| filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)))));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(Node::group(NodeId(0), art)) });
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let (l, inst) = (d.layers[0].id, d.alloc_id());
        let xf = Affine::translate((250.0, 250.0)) * Affine::scale(2.0);
        d.insert(Some(l), usize::MAX, Node::new(inst, NodeKind::SymbolInstance { symbol: "Panel".into(), xf })).unwrap();
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let ev = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 255.0, 255.0).with_mods(shift));
        assert_eq!(sampled_hex(&ev), "#ff0000");
    }

    /// A pattern nested more than four patterns deep samples as the one color the canvas draws it
    /// with, and as gray when its art gives none, as a pattern the document lacks does.
    #[test]
    fn deep_and_missing_patterns_sample_as_the_canvas_draws_them() {
        use craft_geom::Rect;
        use vectorcraft_doc::pattern::pattern_paint;
        let (mut d, id) = doc_with_rect();
        // "P0" to "P4": a 10 pt tile filled with the next; "P5" a tile whose left half is green.
        for i in 0..6 {
            let (width, fill) = if i == 5 { (5.0, Paint::solid(Color::rgb(0.0, 1.0, 0.0))) } else { (10.0, pattern_paint(&format!("P{}", i + 1))) };
            let mut def = vectorcraft_doc::PatternDef::new(&format!("P{i}"), vec![filled_rect(Rect::new(0.0, 0.0, width, 10.0), fill)]);
            def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            d.patterns.push(def);
        }
        let (s, p) = (Selection::default(), paint());
        let mut at = |name: &str, x: f64| {
            d.node_mut(id).unwrap().appearance.set_fill(pattern_paint(name));
            sample_color_at(&cx(&d, &s, &p), Point::new(x, 150.5)).map(|c| c.to_hex())
        };
        // The right half of the tile is empty where its own art is drawn.
        assert_eq!(at("P2", 152.5).as_deref(), Some("#00ff00"), "four patterns deep");
        assert_ne!(at("P2", 157.5).as_deref(), Some("#00ff00"), "the gap, four patterns deep");
        assert_eq!(at("P1", 157.5).as_deref(), Some("#00ff00"), "five patterns deep");
        assert_eq!(at("P0", 152.5).as_deref(), Some("#808080"), "six patterns deep");
        assert_eq!(at("Nope", 152.5).as_deref(), Some("#808080"), "missing");
    }

    /// The search for the one color of a pattern nested too deep counts the objects of its art.
    #[test]
    fn the_color_of_a_pattern_nested_too_deep_counts_its_art() {
        use craft_geom::Rect;
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let blank = filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::None);
        d.patterns.push(vectorcraft_doc::PatternDef::new("Blank", vec![blank; 1_000]));
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        for (work, left, exhausted) in [(5_000, 3_999, false), (1_000, 0, true)] {
            let mut s = Sampler {
                doc: &d,
                placed: &|_, pd| placed::read_cached(pd),
                opts: sample_options(&cx),
                raster_sample: cx.raster_sample,
                symbol_nodes: 0,
                work,
                initial_hit: false,
                exhausted: false,
                no_memory: None,
                coverage_unknown: false,
                alpha: 1.0,
                patterns: vectorcraft_doc::pattern::MAX_TILE_DEPTH,
            };
            assert!(pattern_color_at(&mut s, &mut [], "Blank", craft_geom::Affine::IDENTITY, Point::new(5.0, 5.0)).is_none());
            assert_eq!((s.work, s.exhausted), (left, exhausted), "{work} units of work");
        }
    }

    /// Art nested deeper than a sample follows gives no color, rather than the color of what lies
    /// below it.
    #[test]
    fn art_nested_past_the_limit_gives_no_color() {
        use craft_geom::{Affine, Rect};
        use std::sync::Arc;
        use vectorcraft_doc::{NodeId, Symbol};
        let (mut d, _) = doc_with_rect();
        // "Deep0" to "Deep19": one instance of the next; "Deep20" a green square over the white
        // rectangle.
        for i in 0..20 {
            let next = Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: format!("Deep{}", i + 1), xf: Affine::IDENTITY }));
            d.symbols.push(Symbol { dynamic: false, name: format!("Deep{i}"), art: next });
        }
        d.symbols.push(Symbol {
            dynamic: false,
            name: "Deep20".into(),
            art: filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), Paint::solid(Color::rgb(0.0, 1.0, 0.0))),
        });
        let (l, inst) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(l), usize::MAX, Node::new(inst, NodeKind::SymbolInstance { symbol: "Deep0".into(), xf: Affine::IDENTITY })).unwrap();
        let (s, p) = (Selection::default(), paint());
        assert_eq!(sample_color_at(&cx(&d, &s, &p), Point::new(150.5, 150.5)).map(|c| c.to_hex()), None);
    }

    /// A pattern with more tiles over the point than a sample looks at gives no color, rather than
    /// the color of what lies below it.
    #[test]
    fn too_many_tiles_over_the_point_give_no_color() {
        use craft_geom::{PathData, Rect, SubPath};
        use vectorcraft_doc::pattern::pattern_paint;
        let (mut d, _) = doc_with_rect();
        // An L 0.1 pt thick along the top and left of (0, 0)–(200, 200) on 1 pt tiles: thousands of
        // tiles reach (150.5, 150.5), and none of them paints it.
        let l: Vec<Point> = [(0.0, 0.0), (200.0, 0.0), (200.0, 0.1), (0.1, 0.1), (0.1, 200.0), (0.0, 200.0)].map(|(x, y)| Point::new(x, y)).into();
        let mut el = (*filled_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Paint::solid(Color::BLACK))).clone();
        if let NodeKind::Path { path, .. } = &mut el.kind {
            *path = PathData::single(SubPath::polyline(&l, true));
        }
        let mut def = vectorcraft_doc::PatternDef::new("Ls", vec![std::sync::Arc::new(el)]);
        def.tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        d.patterns.push(def);
        let (l, top) = (d.layers[0].id, d.alloc_id());
        let mut over = (*filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), pattern_paint("Ls"))).clone();
        over.id = top;
        d.insert(Some(l), usize::MAX, over).unwrap();
        let (s, p) = (Selection::default(), paint());
        assert_eq!(sample_color_at(&cx(&d, &s, &p), Point::new(150.5, 150.5)).map(|c| c.to_hex()), None);
    }

    /// Art that an effect moves into another tile is sampled where the canvas draws it, and gives no
    /// color in its own place.
    #[test]
    fn art_moved_into_another_tile_samples_as_the_canvas_draws_it() {
        use craft_geom::Rect;
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        for by in [30, 110] {
            let (mut d, id) = doc_with_rect();
            // The square fills the left half of its 20 pt tile. The effect moves it over the right half
            // of another tile.
            let mut moved = (*filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb(0.0, 1.0, 0.0)))).clone();
            moved.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": by}), visible: true });
            let mut def = vectorcraft_doc::PatternDef::new("Moved", vec![Arc::new(moved)]);
            def.tile = Rect::new(0.0, 0.0, 20.0, 10.0);
            d.patterns.push(def);
            d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Moved"));
            let (s, p) = (Selection::default(), paint());
            let at = |x: f64| sample_color_at(&cx(&d, &s, &p), Point::new(x, 155.0)).map(|c| c.to_hex());
            assert_eq!((at(165.0), at(175.0)), (None, Some("#00ff00".into())), "moved by {by} pt");
        }
    }

    /// A blur beside moved art takes the pattern past the limit on tile positions in a sample exactly when
    /// its room on the canvas does, which is 1.5 times its radius. The moved art then shows in neither.
    #[test]
    fn art_moved_beside_a_large_blur_samples_as_the_canvas_draws_it() {
        use craft_geom::Rect;
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        let art = |r: Rect, effect: &str, params: serde_json::Value| {
            let mut n = (*filled_rect(r, green.clone())).clone();
            n.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
            Arc::new(n)
        };
        // On the 4 by 2 pt tile, a box that is 1,100 pt wide and high takes about 150,000 positions and
        // one of 1,650 pt about 340,000. The limit is 250,000.
        for (radius, color) in [(1.0, Some("#00ff00")), (550.0, None)] {
            let (mut d, id) = doc_with_rect();
            let speck = art(Rect::new(0.2, 0.2, 0.8, 0.8), "blur.gaussian", json!({"radius": radius}));
            // The square fills the left half of its tile. The effect moves it over the right half of the next one.
            let moved = art(Rect::new(0.0, 0.0, 2.0, 2.0), "distort.transform", json!({"moveH": 6}));
            let mut def = vectorcraft_doc::PatternDef::new("Blurred", vec![speck, moved]);
            def.tile = Rect::new(0.0, 0.0, 4.0, 2.0);
            d.patterns.push(def);
            d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Blurred"));
            let (s, p) = (Selection::default(), paint());
            let sampled = sample_color_at(&cx(&d, &s, &p), Point::new(151.0, 151.0)).map(|c| c.to_hex());
            assert_eq!(sampled.as_deref(), color, "a blur of {radius} pt");
        }
    }

    /// Symbol art that lies in another tile is sampled where the canvas draws it.
    #[test]
    fn symbol_art_far_outside_its_tile_samples_as_the_canvas_draws_it() {
        use craft_geom::{Affine, Rect};
        use std::sync::Arc;
        use vectorcraft_doc::NodeId;
        let (mut d, id) = doc_with_rect();
        // A 20 pt tile holding an instance of a 10 pt green square that sits 100 pt right of it.
        // The square of the tile at x 60 covers x 165. No square covers x 175.
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Away".into(), art: filled_rect(Rect::new(100.0, 0.0, 110.0, 10.0), green) });
        let away = Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Away".into(), xf: Affine::IDENTITY }));
        let mut def = vectorcraft_doc::PatternDef::new("Away", vec![away]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 10.0);
        d.patterns.push(def);
        d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Away"));
        let (s, p) = (Selection::default(), paint());
        let at = |x: f64| sample_color_at(&cx(&d, &s, &p), Point::new(x, 155.0)).map(|c| c.to_hex());
        assert_eq!((at(165.0), at(175.0)), (Some("#00ff00".into()), None));
    }

    /// Patterns whose tile art is painted with the next one, on tiles far smaller than their art,
    /// symbols whose art holds four instances of the next, and symbols nested far deeper than a
    /// sample follows: each sample stops within its work limit and gives no color, instead of
    /// trying every tile or instance at every level or running out of stack.
    #[test]
    fn nested_patterns_and_symbols_sample_within_the_work_limit() {
        use craft_geom::{Affine, Rect};
        use std::sync::Arc;
        use vectorcraft_doc::pattern::pattern_paint;
        use vectorcraft_doc::{NodeId, Symbol};
        let (mut d, id) = doc_with_rect();
        // "Gap": an L 0.1 pt thick along the top and left of (0, 0)–(20, 20) on 1 pt tiles, which
        // reaches every point from hundreds of tiles and paints none at x.5, y.5.
        let l: Vec<Point> = [(0.0, 0.0), (20.0, 0.0), (20.0, 0.1), (0.1, 0.1), (0.1, 20.0), (0.0, 20.0)].map(|(x, y)| Point::new(x, y)).into();
        let mut el = (*filled_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Paint::solid(Color::BLACK))).clone();
        if let NodeKind::Path { path, .. } = &mut el.kind {
            *path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&l, true));
        }
        let mut gap = vectorcraft_doc::PatternDef::new("Gap", vec![Arc::new(el)]);
        gap.tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        d.patterns.push(gap);
        // "Nest0" and "Nest1": 300 pt art on 1 pt tiles, painted with the next ("Gap" after
        // "Nest1"), so no tile gives a color and every one is tried.
        for i in 0..2 {
            let next = if i == 1 { "Gap".to_string() } else { format!("Nest{}", i + 1) };
            let mut def =
                vectorcraft_doc::PatternDef::new(&format!("Nest{i}"), vec![filled_rect(Rect::new(0.0, 0.0, 300.0, 300.0), pattern_paint(&next))]);
            def.tile = Rect::new(0.0, 0.0, 1.0, 1.0);
            d.patterns.push(def);
        }
        d.node_mut(id).unwrap().appearance.set_fill(pattern_paint("Nest0"));
        // "Fan0" to "Fan11": four instances of the next symbol; "Fan12" a square filled with "Gap".
        let instance = |name: String| Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY }));
        for i in 0..12 {
            let art = Node::group(NodeId(0), (0..4).map(|_| instance(format!("Fan{}", i + 1))).collect());
            d.symbols.push(Symbol { dynamic: false, name: format!("Fan{i}"), art: Arc::new(art) });
        }
        d.symbols.push(Symbol {
            dynamic: false,
            name: "Fan12".into(),
            art: filled_rect(Rect::new(300.0, 300.0, 400.0, 400.0), pattern_paint("Gap")),
        });
        // "Deep0" to "Deep99": one instance of the next; "Deep100" a green square.
        for i in 0..100 {
            d.symbols.push(Symbol { dynamic: false, name: format!("Deep{i}"), art: instance(format!("Deep{}", i + 1)) });
        }
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        d.symbols.push(Symbol { dynamic: false, name: "Deep100".into(), art: filled_rect(Rect::new(300.0, 0.0, 400.0, 100.0), green) });
        let l = d.layers[0].id;
        for name in ["Fan0", "Deep0"] {
            let inst = d.alloc_id();
            d.insert(Some(l), usize::MAX, Node::new(inst, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })).unwrap();
        }
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let opts = sample_options(&cx);
        let symbol_nodes = d.symbols.iter().map(|s| s.art.count()).sum();
        for at in [Point::new(150.5, 150.5), Point::new(350.5, 350.5), Point::new(350.5, 50.5)] {
            assert_eq!(sample_color_at(&cx, at), None, "{at:?}");
            // Sampled on this thread, so the count is this sample's. Each hit test counts the
            // objects it may visit against the limit first, except the first one in the document,
            // which a click makes anyway.
            VISITED.with(|v| v.set(0));
            let mut s = Sampler {
                doc: &d,
                placed: &|_, pd| placed::read_cached(pd),
                opts,
                raster_sample: cx.raster_sample,
                symbol_nodes,
                work: MAX_WORK,
                initial_hit: true,
                exhausted: false,
                no_memory: None,
                coverage_unknown: false,
                alpha: 1.0,
                patterns: 0,
            };
            let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
            let c = color_under(&mut s, &d, &mut levels, at, opts);
            assert!(c.is_none() || s.exhausted, "{at:?}");
            let allowed = MAX_WORK + symbol_nodes + d.layers.iter().map(|l| l.count()).sum::<usize>();
            let visited = VISITED.with(|v| v.get());
            assert!(visited <= allowed, "{at:?}: hit tests may have visited {visited} objects, {allowed} allowed");
        }
    }

    /// Each hit test in a tile's art may measure the art of every symbol, so it counts the symbols'
    /// objects, also when it is the first one in that art and hits nothing.
    #[test]
    fn hit_tests_in_tile_art_count_the_symbols_they_may_measure() {
        use craft_geom::{Affine, PathData, Rect, SubPath};
        use std::sync::Arc;
        use vectorcraft_doc::pattern::pattern_paint;
        use vectorcraft_doc::{NodeId, Symbol};
        let (mut d, id) = doc_with_rect();
        // Tile art: an L 0.1 pt thick along the top and left of (0, 0)–(200, 200), which no 1 pt
        // tile places over (150.5, 150.5) though the art of a thousand tiles reaches it, and below
        // it an instance of "Dots" (200 squares), which most of those tiles place away from it.
        let l: Vec<Point> = [(0.0, 0.0), (200.0, 0.0), (200.0, 0.1), (0.1, 0.1), (0.1, 200.0), (0.0, 200.0)].map(|(x, y)| Point::new(x, y)).into();
        let el = filled_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Paint::solid(Color::BLACK));
        let mut el = (*el).clone();
        if let NodeKind::Path { path, .. } = &mut el.kind {
            *path = PathData::single(SubPath::polyline(&l, true));
        }
        let green = || Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        let dots = (0..200).map(f64::from).map(|k| filled_rect(Rect::new(k, k, k + 0.1, k + 0.1), green())).collect();
        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(Node::group(NodeId(0), dots)) });
        let far = Affine::translate((0.0, -250.0));
        let inst = Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: far }));
        let mut def = vectorcraft_doc::PatternDef::new("Dotted", vec![Arc::new(el), inst]);
        def.tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        d.patterns.push(def);
        d.node_mut(id).unwrap().appearance.set_fill(pattern_paint("Dotted"));
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let opts = sample_options(&cx);
        let symbol_nodes = d.symbols.iter().map(|s| s.art.count()).sum();
        let mut s = Sampler {
            doc: &d,
            placed: &|_, pd| placed::read_cached(pd),
            opts,
            raster_sample: cx.raster_sample,
            symbol_nodes,
            work: MAX_WORK,
            initial_hit: true,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
        color_under(&mut s, &d, &mut levels, Point::new(150.5, 150.5), opts);
        // The symbols' objects count for each of at least a hundred tiles, not once for the pattern.
        assert!(MAX_WORK - s.work >= 100 * symbol_nodes, "{} spent, {symbol_nodes} symbol objects", MAX_WORK - s.work);
    }

    /// A gap in an object's top pattern fill shows the object's own fill below it.
    #[test]
    fn a_gap_in_a_top_fill_samples_the_fill_below() {
        use craft_geom::Rect;
        use vectorcraft_doc::pattern::pattern_paint;
        use vectorcraft_doc::{AppearanceItem, FillLayer};
        // The rectangle (100, 100)–(200, 200) filled with red 10 pt squares 20 pt apart over blue.
        let (mut d, id) = doc_with_rect();
        let mut gappy =
            vectorcraft_doc::PatternDef::new("Gappy", vec![filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)))]);
        gappy.tile = Rect::new(0.0, 0.0, 20.0, 10.0);
        d.patterns.push(gappy);
        let ap = &mut d.node_mut(id).unwrap().appearance;
        ap.set_fill(pattern_paint("Gappy"));
        ap.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)))));
        let (s, p) = (Selection::default(), paint());
        let at = |x: f64| sample_color_at(&cx(&d, &s, &p), Point::new(x, 155.0)).map(|c| c.to_hex());
        // x 125 is 5 into a tile, on a red square; x 133 is 13 into one, between them.
        assert_eq!((at(125.0), at(133.0)), (Some("#ff0000".to_string()), Some("#0000ff".to_string())));
        // A hidden top fill is not drawn, so the fill below shows on the squares too.
        let mut d = d.clone();
        d.node_mut(id).unwrap().appearance.fill_mut().unwrap().visible = false;
        let at = |x: f64| sample_color_at(&cx(&d, &s, &p), Point::new(x, 155.0)).map(|c| c.to_hex());
        assert_eq!(at(125.0), Some("#0000ff".to_string()));
    }

    /// A clipping path's translucent stroke is sampled over the art it clips, not over the path's
    /// own fill, which is drawn behind that art and shows only where the art leaves the point empty.
    #[test]
    fn a_clipping_paths_stroke_samples_over_the_art_it_clips() {
        use vectorcraft_doc::AppearanceItem;
        let (red, green, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        for last in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let layer = d.layers[0].id;
            // A red clipping path with a 40 pt green stroke at 50%, over art in the left half only.
            let mut clip = (*filled_rect(Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(red))).clone();
            clip.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(red), Paint::solid(green), 40.0).into();
            for item in &mut clip.appearance.items {
                if let AppearanceItem::Stroke(stroke) = item {
                    stroke.opacity = 0.5;
                }
            }
            clip.set_clipping_path(true);
            let art = (*filled_rect(Rect::new(0.0, 0.0, 50.0, 100.0), Paint::solid(blue))).clone();
            let members = if last { vec![art, clip] } else { vec![clip, art] };
            let mut group = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
            group.set_clips(true);
            renumber(&mut d, &mut group);
            d.insert(Some(layer), usize::MAX, group).unwrap();
            let (selection, paint) = (Selection::default(), paint());
            let at = |x: f64| sample_color_at(&cx(&d, &selection, &paint), Point::new(x, 50.0)).unwrap().to_rgb();
            let near = |got: [f32; 3], want: [f32; 3]| got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01);
            assert!(near(at(10.0), [0.0, 0.5, 0.5]), "last {last}: over the art {:?}", at(10.0));
            assert!(near(at(90.0), [0.5, 0.5, 0.0]), "last {last}: over the path's fill {:?}", at(90.0));
        }
    }

    /// Where only the moved stroke of a clipping path covers the point, its fill gives no color.
    #[test]
    fn a_clipping_paths_moved_stroke_samples_without_the_fill_it_left() {
        use vectorcraft_doc::{AppearanceItem, Effect};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_clip_region(vectorcraft_effects::reshaped_clip_outline);
        let mut d = Document::new(300.0, 200.0);
        let layer = d.layers[0].id;
        let mut clip = (*filled_rect(Rect::new(0.0, 0.0, 100.0, 100.0), Paint::None)).clone();
        let (red, green) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
        clip.appearance = vectorcraft_doc::Appearance::basic(red, green, 40.0).into();
        for item in &mut clip.appearance.items {
            if let AppearanceItem::Stroke(stroke) = item {
                stroke.opacity = 0.5;
                stroke.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 150}), visible: true });
            }
        }
        clip.set_clipping_path(true);
        let art = (*filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::BLACK))).clone();
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        renumber(&mut d, &mut group);
        d.insert(Some(layer), usize::MAX, group).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let got = sample_color_at(&cx(&d, &selection, &paint), Point::new(160.0, 50.0)).unwrap().to_rgb();
        assert_eq!(got.map(|v| (v * 50.0).round()), [25.0, 50.0, 25.0], "green over paper: {got:?}");
    }

    /// A stroke that a Transform effect widens with Scale Strokes & Effects is sampled as wide as it
    /// is drawn, on a clipping path and on a path of its own.
    #[test]
    fn a_stroke_widened_by_its_transform_samples_where_it_is_drawn() {
        use vectorcraft_doc::Effect;
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_clip_region(vectorcraft_effects::reshaped_clip_outline);
        let (green, blue) = (Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        for clips in [true, false] {
            let mut d = Document::new(300.0, 300.0);
            let layer = d.layers[0].id;
            // The square is drawn from 50 to 250 and its 20 pt stroke 40 pt wide: from 30 to 70 on
            // the left. A 20 pt stroke would end at 60.
            let square = filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), Paint::None);
            let mut stroked = Node::new(NodeId(0), NodeKind::Compound { children: vec![square], rule: Default::default() });
            stroked.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(green), 20.0).into();
            stroked.appearance.effects.push(Effect {
                id: "distort.transform".into(),
                params: json!({"scaleH": 200, "scaleV": 200, "strokes": true}),
                visible: true,
            });
            stroked.opacity = 0.5;
            stroked.set_clipping_path(clips);
            let art = (*filled_rect(Rect::new(0.0, 0.0, 300.0, 300.0), Paint::solid(blue))).clone();
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(stroked)]);
            group.set_clips(clips);
            renumber(&mut d, &mut group);
            d.insert(Some(layer), usize::MAX, group).unwrap();
            let (selection, paint) = (Selection::default(), paint());
            let got = sample_color_at(&cx(&d, &selection, &paint), Point::new(65.0, 150.0)).unwrap().to_rgb();
            assert_eq!(got.map(|v| (v * 50.0).round()), [0.0, 25.0, 25.0], "clips {clips}: {got:?}");
        }
    }

    /// A fill over a stroke that a Transform effect widens is sampled over it, and the stroke where
    /// it shows outside the fill.
    #[test]
    fn a_fill_over_a_stroke_widened_by_its_transform_samples_over_it() {
        let (red, green) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0));
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let mut d = Document::new(300.0, 300.0);
        let layer = d.layers[0].id;
        // Drawn from 50 to 250, with a 40 pt stroke from 30 to 70 on the left under the fill. A 20 pt
        // stroke would start at 40.
        let mut square = (*filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), Paint::None)).clone();
        square.id = d.alloc_id();
        square.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(red), Paint::solid(green), 20.0).into();
        square.appearance.items.sort_by_key(|item| item.is_fill());
        square.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({"scaleH": 200, "scaleV": 200, "strokes": true}),
            visible: true,
        });
        square.opacity = 0.5;
        d.insert(Some(layer), usize::MAX, square).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let sample = |x| sample_color_at(&cx(&d, &selection, &paint), Point::new(x, 150.0)).unwrap().to_rgb();
        for (x, want) in [(60.0, [50.0, 25.0, 25.0]), (35.0, [25.0, 50.0, 25.0])] {
            let got = sample(x);
            assert_eq!(got.map(|v| (v * 50.0).round()), want, "at {x} over paper: {got:?}");
        }
    }

    /// A gradient that an effect of its own fill moves is sampled along the moved fill when a
    /// Transform effect of the path scales strokes.
    #[test]
    fn a_moved_gradient_fill_of_a_path_with_scaled_strokes_samples_where_it_is_drawn() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let transform = |params| vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
        let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let mut d = Document::new(500.0, 300.0);
        let layer = d.layers[0].id;
        // Scaled to 50 to 250, and the fill moved to 200 to 400: its distance is scaled too.
        let mut square = (*filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), gradient)).clone();
        square.id = d.alloc_id();
        square.appearance.items[0].effects_mut().push(transform(json!({"moveH": 75})));
        square.appearance.effects.push(transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true})));
        square.opacity = 0.5;
        d.insert(Some(layer), usize::MAX, square).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let got = sample_color_at(&cx(&d, &selection, &paint), Point::new(210.0, 150.0)).unwrap().to_rgb();
        // Near the red end. Along the unmoved fill it would be near the blue end.
        assert!(got[0] > 0.9 && got[2] < 0.65, "red over paper: {got:?}");
    }

    /// The upper stroke of a compound clipping path is sampled where an effect of its own draws it
    /// over a wider one, when a Transform effect of the path scales strokes.
    #[test]
    fn the_upper_stroke_of_a_transformed_clipping_path_samples_over_the_lower_one() {
        use vectorcraft_doc::{AppearanceItem, StrokeLayer};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_clip_region(vectorcraft_effects::reshaped_clip_outline);
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let (red, green) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0));
        let mut d = Document::new(300.0, 300.0);
        let layer = d.layers[0].id;
        // Drawn from 50 to 250: the green stroke from 30 to 70 on the left, and the red one, 4 pt
        // wide, 8 pt inside the edge. The clip region starts at the edge.
        let square = filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), Paint::None);
        let mut clipping = Node::new(NodeId(0), NodeKind::Compound { children: vec![square], rule: Default::default() });
        let mut upper = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red), 2.0));
        upper.effects_mut().push(effect("path.offsetPath", json!({"offset": -4})));
        clipping.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(green), 20.0)), upper];
        clipping.appearance.effects.push(effect("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": true})));
        clipping.set_clipping_path(true);
        let art = (*filled_rect(Rect::new(0.0, 0.0, 300.0, 300.0), Paint::solid(Color::rgb(0.0, 0.0, 1.0)))).clone();
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(clipping)]);
        group.set_clips(true);
        renumber(&mut d, &mut group);
        d.insert(Some(layer), usize::MAX, group).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let sample = |x| sample_color_at(&cx(&d, &selection, &paint), Point::new(x, 150.0)).unwrap().to_rgb();
        assert_eq!((sample(58.0), sample(64.0)), ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]));
    }

    /// A fill or stroke with a Transform effect of its own is sampled where it is drawn, and the
    /// fill under it where it is not: on an opaque and a translucent object, and on its copies.
    #[test]
    fn a_paint_moved_by_its_own_effect_is_sampled_where_it_is_drawn() {
        use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, StrokeLayer};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let moved = |params: Value| Effect { id: "distort.transform".into(), params, visible: true };
        let (green, blue) = (Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(blue)));
        let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(blue), 10.0));
        // Where the blue paint would be without its effect, and where the effect moves it.
        for (top, from, to) in [(fill, 150.0, 250.0), (stroke, 103.0, 302.0)] {
            for (opacity, copies) in [(1.0, 0), (1.0, 1), (0.5, 0), (0.5, 1)] {
                // The square (100, 100)–(200, 200), green under the blue paint, and its copy 120 pt below.
                let (mut d, id) = doc_with_rect();
                let n = d.node_mut(id).unwrap();
                n.opacity = opacity;
                let mut top = top.clone();
                top.effects_mut().push(moved(json!({"moveH": 100})));
                n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(green))), top];
                if copies > 0 {
                    n.appearance.effects.push(moved(json!({"moveV": 120, "copies": copies})));
                }
                let (selection, paint) = (Selection::default(), paint());
                for copy in 0..=copies {
                    let y = 150.0 + 120.0 * f64::from(copy);
                    for (x, color) in [(from, green), (to, blue)] {
                        let got = sample_color_at(&cx(&d, &selection, &paint), Point::new(x, y)).unwrap().to_rgb();
                        // Over white paper.
                        let want = color.to_rgb().map(|c| c * opacity + 1.0 - opacity);
                        assert!((0..3).map(|i| (got[i] - want[i]).abs()).sum::<f32>() < 0.01, "{opacity} {copies} ({x}, {y}): {got:?}, not {want:?}");
                    }
                }
            }
        }
    }

    /// A copy's fill that its own effects move is sampled where the canvas draws it: by a random
    /// Transform, which goes by the object's id, and by one that measures the shadow before it.
    #[test]
    fn a_copys_fill_moved_by_its_own_effects_is_sampled_where_it_is_drawn() {
        use vectorcraft_doc::{AppearanceItem, Effect, FillLayer};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let fx = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let random = vec![fx("distort.transform", json!({"moveH": 3000, "random": true}))];
        let shadow = vec![fx("stylize.dropShadow", json!({"x": 1000, "y": 0, "blur": 0})), fx("distort.transform", json!({"reflectX": true}))];
        for own in [random, shadow] {
            let (mut d, id) = doc_with_rect();
            let n = d.node_mut(id).unwrap();
            n.opacity = 0.5;
            let mut top = AppearanceItem::Fill(FillLayer::new(Paint::solid(blue)));
            *top.effects_mut() = own.clone();
            n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)))), top];
            n.appearance.effects.push(fx("distort.transform", json!({"moveV": 120, "copies": 1})));
            let art = vectorcraft_effects::preview::drawn_art(&d.symbol_boxes(), d.node(id).unwrap()).unwrap();
            let mut centers = vec![];
            art.walk(&mut |c| {
                if c.path_data().is_some() && c.appearance.fill_paint() == Paint::solid(blue) {
                    centers.push(c.geometric_bounds().unwrap().center());
                }
            });
            assert_eq!(centers.len(), 2, "the original and its copy: {own:?}");
            let (selection, paint) = (Selection::default(), paint());
            for at in centers {
                assert!((at.x - 150.0).abs() > 100.0, "{own:?} moves the fill off the square: {at:?}");
                // The blue fill at 50% over white paper.
                let got = sample_color_at(&cx(&d, &selection, &paint), at).unwrap_or_else(|| panic!("{own:?}: no color at {at:?}")).to_rgb();
                assert!((got[0] - 0.5).abs() < 0.01 && (got[1] - 0.5).abs() < 0.01 && got[2] > 0.99, "{own:?} {at:?}: {got:?}");
            }
        }
    }

    /// Each copy that a Transform effect makes of a line has an arrowhead to sample, and the
    /// object's opacity counts once where copies overlap.
    #[test]
    fn the_arrowheads_of_translucent_copies_are_sampled() {
        use craft_geom::{PathData, SubPath};
        use vectorcraft_doc::{Appearance, Arrowhead, Effect};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        for step in [20.0, 6.0] {
            // A blue 4 pt line from (110, 110) to (150, 110) and three copies of it below one
            // another, over the red square (100, 100)–(200, 200).
            let (mut d, below) = doc_with_rect();
            d.node_mut(below).unwrap().appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
            let line = PathData::single(SubPath::polyline(&[Point::new(110.0, 110.0), Point::new(150.0, 110.0)], false));
            let id = d.alloc_id();
            let mut n = Node::path(id, line, Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0));
            n.opacity = 0.5;
            n.appearance.stroke_mut().unwrap().end_arrow = Some(Arrowhead::Triangle);
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveV": step, "copies": 3}), visible: true });
            d.insert(Some(d.layers[0].id), usize::MAX, n).unwrap();
            let (selection, paint) = (Selection::default(), paint());
            let at = |x: f64, y: f64| sample_color_at(&cx(&d, &selection, &paint), Point::new(x, y)).unwrap().to_rgb();
            for copy in 0..4 {
                // On the head, beside the line.
                let got = at(145.0, 114.5 + step * f64::from(copy));
                assert!((got[0] - 0.5).abs() < 0.01 && got[1] < 0.01 && (got[2] - 0.5).abs() < 0.01, "step {step}, copy {copy}: {got:?}");
            }
            assert_eq!(at(180.0, 114.5), [1.0, 0.0, 0.0], "beside the copies");
        }
    }

    #[test]
    fn translucent_pattern_art_samples_over_the_lower_fill() {
        use vectorcraft_doc::pattern::pattern_paint;
        use vectorcraft_doc::{AppearanceItem, FillLayer};
        let (mut d, id) = doc_with_rect();
        let mut tile = (*filled_rect(Rect::new(0.0, 0.0, 20.0, 20.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)))).clone();
        tile.opacity = 0.5;
        d.patterns.push(vectorcraft_doc::PatternDef::new("Translucent", vec![Arc::new(tile)]));
        let ap = &mut d.node_mut(id).unwrap().appearance;
        ap.set_fill(pattern_paint("Translucent"));
        ap.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)))));
        let (selection, paint) = (Selection::default(), paint());
        let got = sample_color_at(&cx(&d, &selection, &paint), Point::new(125.0, 155.0)).unwrap().to_rgb();
        assert!((got[0] - 0.5).abs() < 0.01 && got[1] < 0.01 && (got[2] - 0.5).abs() < 0.01, "{got:?}");
    }

    #[test]
    fn overlapping_translucent_pattern_tiles_composite_over_paper() {
        use vectorcraft_doc::pattern::pattern_paint;
        let (mut d, id) = doc_with_rect();
        let mut tile = (*filled_rect(Rect::new(0.0, 0.0, 30.0, 20.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)))).clone();
        tile.opacity = 0.5;
        let mut def = vectorcraft_doc::PatternDef::new("Overlap", vec![Arc::new(tile)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(def);
        d.node_mut(id).unwrap().appearance.set_fill(pattern_paint("Overlap"));
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&d, &selection, &paint);
        let at = Point::new(125.0, 155.0);
        let mut sampler = Sampler {
            doc: &d,
            placed: &|_, pd| placed::read_cached(pd),
            opts: sample_options(&cx),
            raster_sample: cx.raster_sample,
            symbol_nodes: 0,
            work: MAX_WORK,
            initial_hit: false,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
        let color = pattern_color_at(&mut sampler, &mut levels, "Overlap", Affine::IDENTITY, at).unwrap();
        assert!((sampler.alpha - 0.75).abs() < 0.001, "coverage: {}", sampler.alpha);
        assert_eq!(color.to_hex(), "#ff0000");
        // Two half-covered red tiles leave one quarter of the white paper visible.
        let got = sample_color_at(&cx, at).unwrap().to_rgb();
        assert!((got[0] - 1.0).abs() < 0.01 && (got[1] - 0.25).abs() < 0.01 && (got[2] - 0.25).abs() < 0.01, "{got:?}");
    }

    /// Of an object's strokes, the topmost one that reaches the point is sampled.
    #[test]
    fn the_topmost_stroke_that_reaches_the_point_is_sampled() {
        use vectorcraft_doc::{AppearanceItem, StrokeLayer};
        // The rectangle (100, 100)–(200, 200) with a 20 pt blue stroke under a 2 pt red one.
        let (mut d, id) = doc_with_rect();
        let ap = &mut d.node_mut(id).unwrap().appearance;
        ap.items.retain(|it| it.is_fill());
        ap.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 20.0)));
        ap.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0)));
        let (s, p) = (Selection::default(), paint());
        let at = |x: f64| sample_color_at(&cx(&d, &s, &p), Point::new(x, 150.0)).map(|c| c.to_hex());
        // x 100 is on both strokes; x 94 is on the blue one only.
        assert_eq!((at(100.0), at(94.0)), (Some("#ff0000".to_string()), Some("#0000ff".to_string())));
    }

    /// A lower stroke's projecting caps show through a removed lobe under opaque and translucent strokes.
    #[test]
    fn a_trimmed_stroke_lobe_reveals_the_stroke_below() {
        use craft_geom::{BezPath, PathData};
        use vectorcraft_doc::{Appearance, AppearanceItem, LineCap, StrokeLayer};
        use vectorcraft_effects::stroke::{curve_may_have_inner_lobe, trimmed_stroke_hit, trimmed_stroke_hit_segment};

        vectorcraft_doc::hit::set_trimmed_stroke_hit(trimmed_stroke_hit, trimmed_stroke_hit_segment, trims_inner_lobes, curve_may_have_inner_lobe);
        let center = Point::new(200.0, 150.0);
        let mut path = BezPath::new();
        path.move_to(center + (30.0, 0.0));
        let arc = kurbo::Arc::new(center, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
        arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
        let mut lower = StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 255)), 150.0);
        lower.cap = LineCap::Square;
        let upper = StrokeLayer::new(Paint::solid(Color::rgb8(255, 0, 0)), 150.0);
        let appearance = Appearance { items: vec![AppearanceItem::Stroke(lower), AppearanceItem::Stroke(upper)], ..Default::default() };
        let mut d = Document::new(400.0, 300.0);
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(layer), 0, Node::path(id, PathData::from_bezpath(&path), appearance)).unwrap();
        let (s, p) = (Selection::default(), paint());
        let sample = |d: &Document| sample_color_at(&cx(d, &s, &p), center + (14.0, -14.0)).map(|c| c.to_hex());
        assert_eq!(with_trim_inner_lobes(false, || sample(&d)).as_deref(), Some("#ff0000"));
        assert_eq!(with_trim_inner_lobes(true, || sample(&d)).as_deref(), Some("#0000ff"));
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().opacity = 0.5;
        assert_eq!(with_trim_inner_lobes(true, || sample(&d)).as_deref(), Some("#0000ff"));
    }

    /// The color of `n`'s fill (or stroke) at `p` from its measured proxy paints: the reference
    /// [`paint_sample`] is checked against.
    fn measured_sample(s: &mut Sampler, levels: &mut [Option<Document>], n: &Node, on_stroke: bool, p: Point) -> Option<Color> {
        let fill_none = n.proxy_paint(false, None).is_none_or(|(p, ..)| p.is_none());
        let stroke = on_stroke || fill_none;
        let items: Vec<usize> = n.appearance.items.iter().enumerate().filter(|(_, it)| it.is_fill() != stroke).map(|(i, _)| i).collect();
        if items.is_empty() || matches!(n.kind, NodeKind::Text(_)) || (!stroke && n.extras().colorize.is_some()) {
            let (paint, to_doc, bounds) = n.proxy_paint(stroke, None)?;
            return paint_color(s, levels, paint, to_doc, bounds, p);
        }
        let mut visible: Vec<usize> = items.into_iter().filter(|&i| n.appearance.items.get(i).is_some_and(|it| it.visible())).collect();
        if stroke && let (NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. }, Some(bp)) = (&n.kind, n.stroke_path()) {
            let reach =
                |i: &usize| matches!(n.appearance.items.get(*i), Some(vectorcraft_doc::AppearanceItem::Stroke(st)) if st.hits(&bp, *rule, p, 0.0));
            if visible.iter().any(&reach) {
                visible.retain(&reach);
            }
        }
        for &i in visible.iter().rev() {
            let Some((paint, to_doc, bounds)) = n.proxy_paint(stroke, Some(i)) else { continue };
            if let Some(c) = paint_color(s, levels, paint, to_doc, bounds, p) {
                return Some(c);
            }
        }
        None
    }

    /// Color samples follow the measured proxy paints, and the bucket checks the top rows or colorize paint.
    #[test]
    fn samples_give_the_measured_proxy_paints_colors() {
        use craft_geom::Rect;
        use craft_geom::shapes::rectangle;
        use std::sync::Arc;
        use vectorcraft_doc::{AppearanceItem, CharStyle, FillLayer, StrokeLayer, TextObject};
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let square = |id| Node::path(id, rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Default::default());
        let ids: Vec<NodeId> = (0..5).map(|_| d.alloc_id()).collect();
        let (outer, hole, inner) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let hole = Node::path(hole, rectangle(Rect::new(120.0, 120.0, 180.0, 180.0)), Default::default());
        let text = TextObject::point(Point::new(100.0, 150.0), "Type", CharStyle { size: 40.0, ..Default::default() });
        let objects = [
            square(ids[0]),
            Node::new(ids[1], NodeKind::Compound { children: vec![Arc::new(square(outer)), Arc::new(hole)], rule: Default::default() }),
            Node::group(ids[2], vec![Arc::new(square(inner))]),
            Node::new(ids[3], NodeKind::Text(Box::new(text))),
            Node::new(ids[4], NodeKind::SymbolInstance { symbol: "Missing".into(), xf: Affine::translate((100.0, 100.0)) }),
        ];
        for (k, n) in objects.into_iter().enumerate() {
            d.insert(Some(l), k + 1, n).unwrap();
        }
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
        let paints = [Paint::None, Paint::solid(Color::rgb8(200, 40, 10)), gradient];
        let points = [Point::new(150.0, 150.0), Point::new(100.0, 150.0), Point::new(130.0, 110.0)];
        let (sel, pd) = (Selection::default(), paint());
        let (mut checked, mut colored) = (0, 0);
        for &id in &ids {
            for top in &paints {
                for below in &paints {
                    for colorize in [None, Some(&paints[1]), Some(&paints[2])] {
                        let mut d = d.clone();
                        let n = d.node_mut(id).unwrap();
                        n.appearance.items = vec![
                            AppearanceItem::Fill(FillLayer::new(below.clone())),
                            AppearanceItem::Stroke(StrokeLayer::new(below.clone(), 4.0)),
                            AppearanceItem::Fill(FillLayer::new(top.clone())),
                            AppearanceItem::Stroke(StrokeLayer::new(top.clone(), 2.0)),
                        ];
                        n.extras_mut().colorize = colorize.map(|c| Box::new(c.clone()));
                        if let NodeKind::Text(t) = &mut n.kind {
                            for run in &mut t.runs {
                                (run.style.fill, run.style.stroke, run.style.stroke_width) = (top.clone(), below.clone(), 2.0);
                            }
                        }
                        let cx = cx(&d, &sel, &pd);
                        let n = d.node(id).unwrap();
                        assert_eq!(has_sampleable_paint(&cx, id, points[0]), colorize.is_some() || !top.is_none(), "{n:?}");
                        for on_stroke in [false, true] {
                            for p in points {
                                let mut s = Sampler {
                                    doc: &d,
                                    placed: &|_, pd| placed::read_cached(pd),
                                    opts: sample_options(&cx),
                                    raster_sample: 1,
                                    symbol_nodes: 0,
                                    work: MAX_WORK,
                                    initial_hit: true,
                                    exhausted: false,
                                    no_memory: None,
                                    coverage_unknown: false,
                                    alpha: 1.0,
                                    patterns: 0,
                                };
                                let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
                                let sampled = paint_sample(&mut s, &mut levels, n, on_stroke, p);
                                assert_eq!(sampled, measured_sample(&mut s, &mut levels, n, on_stroke, p), "{n:?} stroke {on_stroke} at {p:?}");
                                checked += 1;
                                colored += usize::from(sampled.is_some());
                            }
                        }
                    }
                }
            }
        }
        assert!(colored > checked / 4 && colored < checked, "both answers come up: {colored} of {checked} gave a color");
    }

    /// A gap between a pattern's tile art shows what lies below it, in the document and in the tile
    /// art of another pattern.
    #[test]
    fn a_gap_in_a_pattern_samples_what_lies_below() {
        use craft_geom::Rect;
        use vectorcraft_doc::pattern::pattern_paint;
        // The white rectangle (100, 100)–(200, 200), under one filled with red 10 pt squares 20 pt apart.
        let (mut d, _) = doc_with_rect();
        let mut gappy =
            vectorcraft_doc::PatternDef::new("Gappy", vec![filled_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)))]);
        gappy.tile = Rect::new(0.0, 0.0, 20.0, 10.0);
        d.patterns.push(gappy);
        let (l, top) = (d.layers[0].id, d.alloc_id());
        let mut over = (*filled_rect(Rect::new(100.0, 100.0, 200.0, 200.0), pattern_paint("Gappy"))).clone();
        over.id = top;
        d.insert(Some(l), usize::MAX, over).unwrap();
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let at = |d: &vectorcraft_doc::Document, x: f64| {
            sampled_hex(&EyedropperTool::default().pointer(&cx(d, &s, &p), &PointerEvent::new(PointerKind::Down, x, 155.0).with_mods(shift)))
        };
        // x 125 is 5 into a tile, on a red square; x 133 is 13 into one, between them.
        assert_eq!((at(&d, 125.0), at(&d, 133.0)), ("#ff0000".to_string(), "#ffffff".to_string()));
        // Tile art: a green rectangle behind one filled with "Gappy".
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        let mut lined = vectorcraft_doc::PatternDef::new(
            "Lined",
            vec![filled_rect(Rect::new(0.0, 0.0, 20.0, 10.0), green), filled_rect(Rect::new(0.0, 0.0, 20.0, 10.0), pattern_paint("Gappy"))],
        );
        lined.tile = Rect::new(0.0, 0.0, 20.0, 10.0);
        d.patterns.push(lined);
        d.node_mut(top).unwrap().appearance.set_fill(pattern_paint("Lined"));
        assert_eq!((at(&d, 125.0), at(&d, 133.0)), ("#ff0000".to_string(), "#00ff00".to_string()));
        // A blue fill under a 20 pt stroke of "Gappy", 5 pt left: x 107 is 12 into a tile, in a gap
        // of the stroke over the fill.
        let shape = &mut d.node_mut(top).unwrap().appearance;
        shape.set_fill(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        shape.set_stroke(Paint::Pattern { pattern: "Gappy".into(), xf: craft_geom::Affine::translate((-5.0, 0.0)) });
        shape.stroke_mut().unwrap().width = 20.0;
        assert_eq!((at(&d, 103.0), at(&d, 107.0)), ("#ff0000".to_string(), "#0000ff".to_string()));
    }

    /// Shift-click on a gradient mesh samples the patch color interpolated at the cursor.
    #[test]
    fn shift_click_samples_the_mesh_color_under_the_cursor() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        // Black on the left edge, white on the right edge.
        let mesh = GradientMesh::from_surface(1, 1, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|u, _| {
            if u < 0.5 { Color::rgb(0.0, 0.0, 0.0) } else { Color::rgb(1.0, 1.0, 1.0) }
        });
        d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(mesh))).unwrap();
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 125.0, 150.0).with_mods(shift));
        assert_eq!(sampled_hex(&a), "#404040");
    }

    /// With a gradient mesh selected, a click on one of its points gives that point the fill color,
    /// and a click inside a patch gives it to the patch's four points. Unselected, a click copies
    /// the mesh's appearance as before, and Shift still samples.
    #[test]
    fn a_click_on_a_selected_mesh_gives_its_point_or_patch_the_fill_color() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mesh = GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| Color::WHITE);
        d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(mesh))).unwrap();
        let mut p = paint();
        p.fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let red = color_json(&Color::rgb(1.0, 0.0, 0.0));
        let set = |points: Value| {
            vec![Action::Exec("object.mesh.setPointColor".into(), json!({"id": id.0, "points": points, "color": red, "keepModel": true}))]
        };
        let mut s = Selection::default();
        let click = |s: &Selection, p: &crate::PaintDefaults, x: f64, y: f64, m: Mods| {
            EyedropperTool::default().pointer(&cx(&d, s, p), &PointerEvent::new(PointerKind::Down, x, y).with_mods(m))
        };
        let plain = Mods::default();
        let a = click(&s, &p, 125.0, 125.0, plain);
        assert_eq!(a, vec![Action::Exec("appearance.copyFrom".into(), json!({"source": id.0}))], "an unselected mesh");
        s.set([id]);
        assert_eq!(click(&s, &p, 151.0, 149.0, plain), set(json!([4])), "the point near the click");
        assert_eq!(click(&s, &p, 125.0, 125.0, plain), set(json!([0, 1, 3, 4])), "the patch's four points");
        assert_eq!(click(&s, &p, 175.0, 175.0, plain), set(json!([4, 5, 7, 8])));
        let shift = Mods { shift: true, ..Default::default() };
        assert!(matches!(&click(&s, &p, 125.0, 125.0, shift)[0], Action::Exec(c, _) if c == "paint.sampleColor"));
        let alt = Mods { alt: true, ..Default::default() };
        assert!(matches!(&click(&s, &p, 125.0, 125.0, alt)[0], Action::Exec(c, v) if c == "appearance.copyFrom" && v["reverse"] == true));
        // Off the mesh the click hits no art, so it samples the paper and does not paint the points.
        // A fill that is not a solid color also leaves the points alone.
        let paper = color_json(&d.setup.paper());
        assert_eq!(click(&s, &p, 400.0, 400.0, plain), vec![Action::Exec("paint.sampleColor".into(), json!({"color": paper}))]);
        p.fill = Paint::None;
        assert!(matches!(&click(&s, &p, 125.0, 125.0, plain)[0], Action::Exec(c, _) if c == "appearance.copyFrom"));
    }

    /// A blend, an envelope, a repeat, a mesh and a placed document that a Transform effect of their own
    /// moves give their color where they are drawn, and the paper shows at their own place.
    #[test]
    fn a_moved_live_object_gives_its_color_where_it_is_drawn() {
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, GradientMesh};
        use vectorcraft_doc::pattern::{RepeatKind, RepeatSpec, TileType};
        use vectorcraft_doc::{Document, Effect, PlacedDocument};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_live_reshapes(|n| vectorcraft_effects::has_geometry(&n.appearance.effects));
        let red = Color::rgb8(255, 0, 0);
        let square = |x: f64, y: f64| filled_rect(craft_geom::Rect::new(x, y, x + 50.0, y + 50.0), Paint::solid(red));
        let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let grid =
            RepeatKind::Grid { h_spacing: 0.0, v_spacing: 10.0, rows: 2, cols: 1, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
        let placed = PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/moved-sample.vectorcraft"),
            key: "eyedropper-moved-sample".into(),
            bounding: false,
            page_box: Default::default(),
            width: 50.0,
            height: 50.0,
            xf: Affine::translate((100.0, 100.0)),
            placement: Default::default(),
        };
        let bytes = Arc::new(b"eyedropper-moved-sample".to_vec());
        // The page: a red square with a blue image of its own over its bottom right corner.
        let pixel = craft_image_codecs::Image::from_raw(
            1,
            1,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            vec![0, 0, 255, 255],
        )
        .unwrap();
        let png = craft_image_codecs::encode(&pixel, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let mut page = Document::new(50.0, 50.0);
        page.images.insert("blue".into(), ImageBlob::png(png));
        let image = vectorcraft_doc::ImageObject {
            key: "blue".into(),
            width: 1,
            height: 1,
            xf: Affine::translate((35.0, 35.0)) * Affine::scale(15.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let art = vec![square(0.0, 0.0), Arc::new(Node::new(NodeId(0), NodeKind::Image(Box::new(image))))];
        let read = (page, Node::group(NodeId(0), art), craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
        vectorcraft_doc::placed_document::prime(&placed, bytes.clone(), read);
        let kinds = [
            ("blend", NodeKind::Blend { children: vec![square(100.0, 100.0), square(100.0, 200.0)], spec: Default::default() }),
            (
                "envelope",
                NodeKind::Envelope {
                    content: vec![square(100.0, 100.0)],
                    kind: Box::new(warp),
                    fidelity: 100.0,
                    editing: false,
                    options: EnvelopeOptions::default(),
                    frame: Box::new(Affine::IDENTITY),
                },
            ),
            ("repeat", NodeKind::Repeat(RepeatSpec { kind: grid, source: vec![square(100.0, 100.0)] })),
            ("mesh", NodeKind::Mesh(GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 50.0 * u, 100.0 + 50.0 * v), &|_, _| red))),
            ("placed document", NodeKind::PlacedDocument(Box::new(placed.clone()))),
        ];
        for (name, kind) in kinds {
            let mut d = Document::new(500.0, 500.0);
            d.images.insert(
                placed.key.clone(),
                ImageBlob { mime: "application/pdf".into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() },
            );
            let mut live = Node::new(NodeId(0), kind);
            live.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true });
            renumber(&mut d, &mut live);
            let id = d.insert(Some(d.layers[0].id), usize::MAX, live).unwrap();
            let (s, p) = (Selection::default(), paint());
            if name == "mesh" {
                let mut isolated = cx(&d, &s, &p);
                isolated.isolation = Some(id);
                let color = sample_at(&isolated, Point::new(325.0, 125.0), false).map(|(c, _)| c.to_hex());
                assert_eq!(color, Some(red.to_hex()), "an isolated mesh");
            }
            let at = |x: f64| sample_at(&cx(&d, &s, &p), Point::new(x, 125.0), false).map(|(c, _)| c.to_hex());
            assert_eq!(at(325.0), Some(red.to_hex()), "{name}: where it is drawn");
            assert_eq!(at(125.0), None, "{name}: its own place");
            if name == "placed document" {
                let color = sample_at(&cx(&d, &s, &p), Point::new(342.0, 142.0), false).map(|(c, _)| c.to_hex());
                assert_eq!(color, Some("#0000ff".into()), "the image on the moved page");
            }
        }
        // The page inside another live object, with that object's Transform and, in a blend or an envelope,
        // without it, and in the art of a symbol.
        let page = || Arc::new(Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed.clone()))));
        let instance = NodeKind::SymbolInstance { symbol: "Page".into(), xf: Affine::IDENTITY };
        let below = PlacedDocument { xf: Affine::translate((100.0, 300.0)), ..placed.clone() };
        let below = Arc::new(Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(below))));
        let blend = |first, last| NodeKind::Blend { children: vec![first, last], spec: Default::default() };
        let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = NodeKind::Envelope {
            content: vec![page()],
            kind: Box::new(warp),
            fidelity: 100.0,
            editing: false,
            options: EnvelopeOptions::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let grid =
            RepeatKind::Grid { h_spacing: 0.0, v_spacing: 10.0, rows: 2, cols: 1, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
        let holders = [
            ("blend", blend(square(100.0, 200.0), page())),
            ("envelope", envelope),
            ("repeat", NodeKind::Repeat(RepeatSpec { kind: grid, source: vec![page()] })),
            ("blend of a page and an instance", blend(below, Arc::new(Node::new(NodeId(0), instance)))),
        ];
        for (name, kind) in holders {
            let mut d = Document::new(500.0, 500.0);
            d.images.insert(
                placed.key.clone(),
                ImageBlob { mime: "application/pdf".into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() },
            );
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Page".into(), art: page() });
            let mut live = Node::new(NodeId(0), kind);
            live.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true });
            renumber(&mut d, &mut live);
            let id = d.insert(Some(d.layers[0].id), usize::MAX, live).unwrap();
            let (s, p) = (Selection::default(), paint());
            let at = |d: &Document, x: f64, y: f64| sample_at(&cx(d, &s, &p), Point::new(x, y), false).map(|(c, _)| c.to_hex());
            assert_eq!(at(&d, 342.0, 142.0), Some("#0000ff".into()), "{name}: the image on the page it draws");
            assert_eq!(at(&d, 325.0, 125.0), Some(red.to_hex()), "{name}: the page it draws");
            if name != "repeat" {
                d.node_mut(id).unwrap().appearance.effects.clear();
                assert_eq!(at(&d, 142.0, 142.0), Some("#0000ff".into()), "{name}: the image at its own place");
            }
        }
    }

    /// A selected mesh that its own Transform draws elsewhere takes the fill color on its grid.
    #[test]
    fn a_click_on_the_grid_of_a_selected_mesh_its_own_transform_moves_recolors_it() {
        use vectorcraft_doc::{Document, Effect, GradientMesh};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_live_reshapes(|n| vectorcraft_effects::has_geometry(&n.appearance.effects));
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mesh = GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| Color::WHITE);
        let mut node = Node::new(id, NodeKind::Mesh(mesh));
        node.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true });
        d.insert(Some(l), 0, node).unwrap();
        let mut p = paint();
        p.fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut s = Selection::default();
        s.set([id]);
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 125.0, 125.0));
        assert!(
            matches!(&a[..], [Action::Exec(cmd, v)] if cmd == "object.mesh.setPointColor" && v["id"] == json!(id.0) && v["points"] == json!([0, 1, 3, 4])),
            "{a:?}"
        );
        // While another object is isolated the mesh takes no color, moved by effects or not.
        let other = d.alloc_id();
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 30.0, 30.0));
        d.insert(Some(l), 0, Node::path(other, square, vectorcraft_doc::Appearance::default_art())).unwrap();
        for moved in [true, false] {
            if !moved {
                d.node_mut(id).unwrap().appearance.effects.clear();
            }
            let points = |isolation| selected_mesh_points(&ToolContext { isolation, ..cx(&d, &s, &p) }, Point::new(125.0, 125.0));
            assert_eq!(points(None), Some((id, vec![0, 1, 3, 4])), "moved {moved}");
            assert_eq!(points(Some(id)), Some((id, vec![0, 1, 3, 4])), "isolated itself, moved {moved}");
            assert_eq!(points(Some(other)), None, "outside the isolated object, moved {moved}");
        }
    }

    /// A selected mesh that is the key of a blend, which draws it a quarter turn from where it is
    /// stored, takes the fill color at the patch drawn under the click.
    #[test]
    fn a_click_on_a_turned_blend_key_recolors_the_patch_drawn_there() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let id = d.alloc_id();
        let mesh = GradientMesh::from_surface(2, 2, &|u, v| Point::new(40.0 + 120.0 * u, 60.0 + 80.0 * v), &|_, _| Color::WHITE);
        // The middle of the first patch, drawn at (120, 70), where the second patch is stored.
        let at = add_turned_blend_key(&mut d, Node::new(id, NodeKind::Mesh(mesh))) * Point::new(70.0, 80.0);
        let mut p = paint();
        p.fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut s = Selection::default();
        s.set([id]);
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(
            matches!(&a[..], [Action::Exec(cmd, v)] if cmd == "object.mesh.setPointColor" && v["id"] == json!(id.0) && v["points"] == json!([0, 1, 3, 4])),
            "{a:?}"
        );
    }

    /// An unselected object on top of a selected mesh's point keeps the click: it copies that
    /// object's appearance, and the mesh's points keep their colors.
    #[test]
    fn a_click_on_an_object_over_a_selected_mesh_copies_that_object() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mesh = GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| Color::WHITE);
        d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(mesh))).unwrap();
        let top = d.alloc_id();
        let mut cover = (*filled_rect(craft_geom::Rect::new(140.0, 140.0, 160.0, 160.0), Paint::solid(Color::BLACK))).clone();
        cover.id = top;
        d.insert(Some(l), usize::MAX, cover).unwrap();
        let mut p = paint();
        p.fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut s = Selection::default();
        s.set([id]);
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        assert_eq!(a, vec![Action::Exec("appearance.copyFrom".into(), json!({"source": top.0}))]);
        // Locked, it is still what the click samples.
        d.node_mut(top).unwrap().locked = true;
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        assert_eq!(a, vec![Action::Exec("appearance.copyFrom".into(), json!({"source": top.0}))], "a locked object on top");
    }

    /// Finding the point in a mesh counts the points it looks at in every patch: a 20 × 20 mesh
    /// takes more than a thousand units of work.
    #[test]
    fn mesh_samples_count_the_work_of_finding_the_point() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mesh = GradientMesh::from_surface(20, 20, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| Color::rgb(0.0, 1.0, 0.0));
        d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(mesh))).unwrap();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let opts = sample_options(&cx);
        let mut s = Sampler {
            doc: &d,
            placed: &|_, pd| placed::read_cached(pd),
            opts,
            raster_sample: cx.raster_sample,
            symbol_nodes: 0,
            work: 1_000,
            initial_hit: true,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
        assert_eq!(color_under(&mut s, &d, &mut levels, Point::new(150.0, 150.0), opts).map(|(c, _)| c.to_hex()), None);
        assert!(s.exhausted);
    }

    #[test]
    fn gradient_sampled_along_vector() {
        let g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        let paint = Paint::Gradient(Box::new(g));
        let r = craft_geom::Rect::new(0.0, 0.0, 100.0, 10.0);
        assert_eq!(paint_color_at(&paint, Some(r), Point::new(0.0, 5.0), None).unwrap().to_hex(), "#ffffff");
        assert_eq!(paint_color_at(&paint, Some(r), Point::new(100.0, 5.0), None).unwrap().to_hex(), "#000000");
    }

    #[test]
    fn type_gradients_are_sampled_in_text_space() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientPaint};
        use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        // Type turned 90°: its baseline runs down from (100, 100).
        let mut t = TextObject::point(Point::ZERO, "Gradient", CharStyle { size: 20.0, ..Default::default() });
        t.xf = craft_geom::Affine::translate((100.0, 100.0)) * craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_2);
        let mut g = GradientPaint::new(Gradient::default());
        g.geom = Some(GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None });
        t.runs[0].style.fill = Paint::Gradient(Box::new(g));
        d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        // 80 % along the baseline (text space (80, -5)).
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 105.0, 180.0).with_mods(shift));
        assert_eq!(sampled_hex(&a), "#333333");
    }

    #[test]
    fn radial_sample_honours_aspect() {
        let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient {
            kind: vectorcraft_color::GradientKind::Radial,
            ..Default::default()
        });
        // Radius 100 along x, 50 across: 50 pt above the centre is already the outer (black) edge.
        g.geom = Some(vectorcraft_color::GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 0.5, focal: None });
        let paint = Paint::Gradient(Box::new(g));
        assert_eq!(paint_color_at(&paint, None, Point::new(0.0, -50.0), None).unwrap().to_hex(), "#000000");
        assert_eq!(paint_color_at(&paint, None, Point::new(50.0, 0.0), None).unwrap().to_hex(), "#808080");
    }

    /// `doc_with_rect`'s rectangle (100, 100)–(200, 200) filled with a linear gradient from `a`
    /// at x 100 to `b` at x 200, in a document of color mode `mode`.
    fn doc_with_gradient_rect(mode: vectorcraft_doc::ColorMode, a: Color, b: Color) -> vectorcraft_doc::Document {
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let (mut d, id) = doc_with_rect();
        d.color_mode = mode;
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]));
        g.geom = Some(GradientGeom { start: Point::new(100.0, 150.0), end: Point::new(200.0, 150.0), aspect: 1.0, focal: None });
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(Box::new(g)));
        d
    }

    /// Whether inks `a` and `b` are the same, to within rounding.
    fn same_inks(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    /// In a CMYK document the canvas draws a gradient's stops separated into inks and mixes them
    /// linearly as inks: a Shift-click samples that CMYK color, halfway between the stops' own
    /// inks. An RGB document keeps the display mix.
    #[test]
    fn cmyk_documents_sample_gradients_as_their_inks_mix() {
        use vectorcraft_doc::ColorMode;
        let (cyan, red) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
        let (s, p) = (Selection::default(), paint());
        let mid = Point::new(150.0, 150.0);
        let d = doc_with_gradient_rect(ColorMode::Cmyk, cyan, red);
        let inks = doc_inks(&d).unwrap_or_else(|| panic!("a CMYK document draws ink planes"));
        let red_inks = inks.to_cmyk(&red, inks.settings().intent);
        let sampled = sample_color_at(&cx(&d, &s, &p), mid).unwrap_or_else(|| panic!("a color"));
        assert_eq!(sampled.model(), cms::Model::Cmyk, "{sampled:?}");
        let half: [f32; 4] = std::array::from_fn(|i| (cyan.to_cmyk()[i] + red_inks[i]) / 2.0);
        assert!(same_inks(sampled.to_cmyk(), half), "{sampled:?} vs {half:?}");
        // The display mix of the same stops is another color.
        let rgb = doc_with_gradient_rect(ColorMode::Rgb, cyan, red);
        assert!(doc_inks(&rgb).is_none());
        let shown = sample_color_at(&cx(&rgb, &s, &p), mid).unwrap_or_else(|| panic!("a color"));
        assert_eq!(shown.model(), cms::Model::Rgb, "{shown:?}");
        let off = inks.to_cmyk(&shown, inks.settings().intent).iter().zip(half).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
        assert!(off > 0.02, "the display mix separates to other inks: {shown:?}");
        // Stops that are all CMYK keep their model: a quarter of the way, three quarters of one
        // stop's inks and a quarter of the other's.
        let magenta = Color::cmyk(0.0, 1.0, 0.0, 0.2);
        let d = doc_with_gradient_rect(ColorMode::Cmyk, cyan, magenta);
        let quarter = sample_color_at(&cx(&d, &s, &p), Point::new(125.0, 150.0)).unwrap_or_else(|| panic!("a color"));
        assert!(same_inks(quarter.to_cmyk(), [0.75, 0.25, 0.0, 0.05]), "{quarter:?}");
        // A Shift-click on the canvas sends that CMYK color.
        let shift = Mods { shift: true, ..Default::default() };
        let a = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 125.0, 150.0).with_mods(shift));
        assert_eq!(a, vec![Action::Exec("paint.sampleColor".into(), json!({ "color": color_json(&quarter) }))]);
    }

    /// A gradient in a pattern's tile art mixes as inks in a CMYK document, and as display colors
    /// in an RGB one.
    #[test]
    fn pattern_tile_gradients_follow_the_document_color_mode() {
        use craft_geom::{Affine, Rect};
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        use vectorcraft_doc::ColorMode;
        let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.2))];
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
        g.geom = Some(GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(100.0, 50.0), aspect: 1.0, focal: None });
        let (s, p) = (Selection::default(), paint());
        let at = |mode| {
            let (mut d, id) = doc_with_rect();
            d.color_mode = mode;
            let mut def =
                vectorcraft_doc::PatternDef::new("Fade", vec![filled_rect(Rect::new(0.0, 0.0, 100.0, 100.0), Paint::Gradient(Box::new(g.clone())))]);
            def.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
            d.patterns.push(def);
            d.node_mut(id).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Fade".into(), xf: Affine::translate((100.0, 100.0)) });
            // A quarter of the way along the tile's gradient.
            sample_color_at(&cx(&d, &s, &p), Point::new(125.0, 150.0)).unwrap_or_else(|| panic!("a color"))
        };
        let inked = at(ColorMode::Cmyk);
        assert!(inked.model() == cms::Model::Cmyk && same_inks(inked.to_cmyk(), [0.75, 0.25, 0.0, 0.05]), "{inked:?}");
        assert_eq!(at(ColorMode::Rgb).model(), cms::Model::Rgb);
    }

    /// Between two spot inks a gradient gives the color of the inks printed over each other, as
    /// the canvas draws it: display colors in an RGB document, inks in a CMYK one.
    #[test]
    fn a_gradient_between_two_spot_inks_samples_their_overprint() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Swatch};
        use vectorcraft_doc::ColorMode;
        let (s, p) = (Selection::default(), paint());
        let sampled = |mode, colors: [Color; 2]| {
            let (mut d, id) = doc_with_rect();
            d.color_mode = mode;
            let stops = ["Warm", "Cool"].into_iter().zip(colors).zip([0.0, 1.0]).map(|((name, color), at)| {
                d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
                GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) }
            });
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops.collect()));
            g.geom = Some(GradientGeom { start: Point::new(100.0, 150.0), end: Point::new(200.0, 150.0), aspect: 1.0, focal: None });
            d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(Box::new(g)));
            sample_color_at(&cx(&d, &s, &p), Point::new(150.0, 150.0)).unwrap_or_else(|| panic!("a color"))
        };
        let [r, g, b] = sampled(ColorMode::Rgb, [Color::rgb(1.0, 0.3, 0.0), Color::BLACK]).to_rgb();
        assert!((r - 0.5).abs() < 0.005 && (g - 0.325).abs() < 0.005 && (b - 0.25).abs() < 0.005, "red {r}, green {g}, blue {b}");
        let Color::Cmyk { m, y, .. } = sampled(ColorMode::Cmyk, [Color::cmyk(0.0, 0.6, 1.0, 0.0), Color::cmyk(0.0, 1.0, 0.4, 0.0)]) else {
            panic!("a CMYK document gives inks")
        };
        assert!((m - 0.65).abs() < 0.005 && (y - 0.6).abs() < 0.005, "magenta {m}, yellow {y}");
    }

    /// A radial gradient in a CMYK document mixes as inks along its radius too.
    #[test]
    fn cmyk_radial_gradients_sample_as_inks() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Radial, stops));
        g.geom = Some(GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None });
        let paint = Paint::Gradient(Box::new(g));
        let inks = cms::for_document(None, None);
        let blue = inks.to_cmyk(&Color::rgb(0.0, 0.0, 1.0), inks.settings().intent);
        // 50 pt from the centre, straight down: halfway along the radius.
        let c = paint_color_at(&paint, None, Point::new(0.0, 50.0), Some(&inks)).unwrap_or_else(|| panic!("a color"));
        let half: [f32; 4] = std::array::from_fn(|i| ([1.0, 0.0, 0.0, 0.0][i] + blue[i]) / 2.0);
        assert!(c.model() == cms::Model::Cmyk && same_inks(c.to_cmyk(), half), "{c:?} vs {half:?}");
    }

    /// Generated midpoint colors separate before the sampler mixes adjacent ink stops, just as
    /// the canvas expands the gradient before painting its ink planes.
    #[test]
    fn moved_midpoint_samples_match_expanded_ink_stops() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let inks = cms::Cms::new(&cms::ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap();
        for (a, b) in [
            (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.2)),
            (Color::gray(0.1), Color::gray(0.9)),
            (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(1.0, 0.0, 0.0)),
        ] {
            let mut gradient = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]);
            gradient.stops[0].midpoint = 0.25;
            let stops = cms::with_active(Arc::new(inks.clone()), || gradient.with_ink_midpoints().as_ref().unwrap_or(&gradient).expanded_stops());
            let mut g = GradientPaint::new(gradient);
            g.geom = Some(GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None });
            let paint = Paint::Gradient(Box::new(g));
            for t in [0.125, 0.25, 0.625] {
                let pair = stops.windows(2).find(|w| t >= w[0].0 && t <= w[1].0).unwrap();
                let fraction = (t - pair[0].0) / (pair[1].0 - pair[0].0);
                let left = inks.to_cmyk(&pair[0].1, inks.settings().intent);
                let right = inks.to_cmyk(&pair[1].1, inks.settings().intent);
                let want = std::array::from_fn(|i| left[i] + (right[i] - left[i]) * fraction);
                let got = paint_color_at(&paint, None, Point::new(f64::from(t) * 100.0, 0.0), Some(&inks)).unwrap();
                assert!(same_inks(got.to_cmyk(), want), "{a:?} to {b:?} at {t}: {got:?} vs {want:?}");
                let Paint::Gradient(g) = &paint else { panic!("a gradient paint") };
                let rgb = paint_color_at(&paint, None, Point::new(f64::from(t) * 100.0, 0.0), None).unwrap();
                assert_eq!(rgb, g.gradient.sample(t).0, "RGB documents retain their display mix");
            }
            let Paint::Gradient(mut g) = paint else { panic!("a gradient paint") };
            g.geom = None;
            assert!(paint_color_at(&Paint::Gradient(g), None, Point::ZERO, Some(&inks)).is_none(), "no geometry or bounds gives no sample");
        }
    }

    /// A supplied document profile controls generated colors even when another document is active.
    #[test]
    fn supplied_ink_context_controls_midpoints_and_restores_active_settings() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let supplied = Arc::new(Cms::new(&cms::ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap());
        let other = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        for midpoint in [0.25, 0.5] {
            let mut gradient = Gradient::new(
                GradientKind::Linear,
                vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.2))],
            );
            gradient.stops[0].midpoint = midpoint;
            let mut g = GradientPaint::new(gradient);
            g.geom = Some(GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None });
            let paint = Paint::Gradient(Box::new(g));
            let at = Point::new(25.0, 0.0);
            let want = cms::with_active(supplied.clone(), || paint_color_at(&paint, None, at, Some(&supplied)).unwrap());
            cms::with_active(other.clone(), || {
                let got = paint_color_at(&paint, None, at, Some(&supplied)).unwrap();
                assert!(same_inks(got.to_cmyk(), want.to_cmyk()), "midpoint {midpoint}: {got:?} vs {want:?}");
                assert!(Arc::ptr_eq(&cms::active(), &other), "sampling restores the active context");
                let Paint::Gradient(g) = &paint else { panic!("gradient") };
                assert_eq!(paint_color_at(&paint, None, at, None).unwrap(), g.gradient.sample(0.25).0);
                let mut missing = g.clone();
                missing.geom = None;
                assert!(paint_color_at(&Paint::Gradient(missing), None, at, Some(&supplied)).is_none());
                assert!(Arc::ptr_eq(&cms::active(), &other), "failed sampling preserves the active context");
            });
        }
    }

    /// An unstroked rectangle of `d` filled with `color`.
    fn solid_rect(d: &mut vectorcraft_doc::Document, r: craft_geom::Rect, color: Color) -> Node {
        let a = vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), a)
    }

    /// [`doc_with_rect`] plus a green rectangle (290, 290)–(430, 350) and, over it, `live` made by
    /// `make` from the document.
    fn doc_with_live_over_green(make: impl FnOnce(&mut vectorcraft_doc::Document) -> Node) -> vectorcraft_doc::Document {
        use craft_geom::Rect;
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let green = solid_rect(&mut d, Rect::new(290.0, 290.0, 430.0, 350.0), Color::rgb(0.0, 1.0, 0.0));
        d.insert(Some(l), usize::MAX, green).unwrap();
        let live = make(&mut d);
        d.insert(Some(l), usize::MAX, live).unwrap();
        d
    }

    #[test]
    fn renumbering_sampled_art_keeps_blend_matches() {
        use craft_geom::{PathData, SubPath};
        use vectorcraft_doc::blend::{blend_expand, blend_matches};
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec};

        let mut doc = Document::new(100.0, 100.0);
        let mut children: Vec<_> = [[(-4.0, 0.0), (4.0, -1.0), (0.0, 2.0)], [(0.0, -2.0), (2.0, 1.0), (-1.0, 1.0)]]
            .into_iter()
            .map(|points| {
                let path = PathData::single(SubPath::polyline(&points.map(|(x, y)| Point::new(x, y)), true));
                Arc::new(Node::path(doc.alloc_id(), path, Appearance::default_art()))
            })
            .collect();
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let spec = BlendSpec { matches: blend_matches(&children, &plain), ..plain.clone() };
        for child in &mut children {
            Arc::make_mut(child).transform(Affine::scale_non_uniform(1.0, 4.0), false);
        }
        let middle = |keys: &[Arc<Node>], spec: &BlendSpec| blend_expand(keys, spec)[1].path_data().unwrap().clone();
        let expected = middle(&children, &spec);
        assert_ne!(middle(&children, &plain), expected);
        let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
        renumber(&mut doc, &mut blend);
        let NodeKind::Blend { children, spec } = &blend.kind else { panic!("expected a blend") };
        assert_eq!(middle(children, spec), expected);
    }

    /// Shift-click on a blend samples the step drawn under the cursor, and a gap between its steps
    /// samples what lies below.
    #[test]
    fn shift_click_samples_the_blend_step_under_the_cursor() {
        use craft_geom::Rect;
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        // Red (300, 300)–(320, 320) and blue (400, 300)–(420, 320) with 1 step, half red and half
        // blue, at x 350 to 370.
        let d = doc_with_live_over_green(|d| {
            let red = solid_rect(d, Rect::new(300.0, 300.0, 320.0, 320.0), Color::rgb(1.0, 0.0, 0.0));
            let blue = solid_rect(d, Rect::new(400.0, 300.0, 420.0, 320.0), Color::rgb(0.0, 0.0, 1.0));
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            Node::new(d.alloc_id(), NodeKind::Blend { children: vec![std::sync::Arc::new(red), std::sync::Arc::new(blue)], spec: Box::new(spec) })
        });
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let at = |x: f64| EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, x, 310.0).with_mods(shift));
        let mid = Color::rgb(0.5, 0.0, 0.5).to_hex();
        assert_eq!(sampled_hex(&at(360.0)), mid);
        assert_eq!(crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), Point::new(360.0, 310.0)).map(|c| c.to_hex()), Some(mid));
        assert_eq!(sampled_hex(&at(310.0)), "#ff0000");
        // Between the red key and the step (x 320 to 350), and below the step.
        assert_eq!(sampled_hex(&at(335.0)), "#00ff00");
        let below = EyedropperTool::default().pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 360.0, 325.0).with_mods(shift));
        assert_eq!(sampled_hex(&below), "#00ff00");
    }

    /// The object the hover names for a Shift-click is the one whose color the click samples: the
    /// blend where a step is drawn, and the rectangle below it in a gap between the steps. Away
    /// from all art it names none.
    #[test]
    fn shift_hover_names_the_object_the_sample_comes_from() {
        use craft_geom::Rect;
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        let d = doc_with_live_over_green(|d| {
            let red = solid_rect(d, Rect::new(300.0, 300.0, 320.0, 320.0), Color::rgb(1.0, 0.0, 0.0));
            let blue = solid_rect(d, Rect::new(400.0, 300.0, 420.0, 320.0), Color::rgb(0.0, 0.0, 1.0));
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            Node::new(d.alloc_id(), NodeKind::Blend { children: vec![std::sync::Arc::new(red), std::sync::Arc::new(blue)], spec: Box::new(spec) })
        });
        let ids: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let [.., green, blend] = ids[..] else { panic!("two objects over the rectangle expected") };
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let t = EyedropperTool::default();
        let names = |x: f64, y: f64| t.hover_object(&cx(&d, &s, &p), Point::new(x, y), shift).map(|t| t.id);
        assert_eq!(names(360.0, 310.0), Some(blend), "a blend step");
        assert_eq!(names(335.0, 310.0), Some(green), "a gap between the steps");
        assert_eq!(names(480.0, 480.0), None, "no art");
    }

    /// A blend's steps count as work before it is evaluated: the steps of every blend it holds
    /// are counted, and with less work left than that the sample gives no color and the blend is
    /// not evaluated.
    #[test]
    fn blend_steps_count_before_the_blend_is_evaluated() {
        use craft_geom::Rect;
        use vectorcraft_doc::Document;
        use vectorcraft_doc::blend::blend_steps_made;
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        let blend = |d: &mut Document, steps: u32| {
            let red = solid_rect(d, Rect::new(300.0, 300.0, 320.0, 320.0), Color::rgb(1.0, 0.0, 0.0));
            let blue = solid_rect(d, Rect::new(400.0, 300.0, 420.0, 320.0), Color::rgb(0.0, 0.0, 1.0));
            let spec = BlendSpec { spacing: BlendSpacing::Steps(steps), ..Default::default() };
            Node::new(d.alloc_id(), NodeKind::Blend { children: vec![std::sync::Arc::new(red), std::sync::Arc::new(blue)], spec: Box::new(spec) })
        };
        let mut scratch = Document::new(500.0, 500.0);
        let (big, small) = (blend(&mut scratch, 1000), blend(&mut scratch, 3));
        let rect = solid_rect(&mut scratch, Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb(0.0, 1.0, 0.0));
        assert_eq!(blend_steps_made(&big), 1000);
        assert_eq!(blend_steps_made(&rect), 0);
        let group =
            Node::new(scratch.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(big), std::sync::Arc::new(small)], clip: false });
        assert_eq!(blend_steps_made(&group), 1003, "every blend in the group");

        let d = doc_with_live_over_green(|d| blend(d, 1000));
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let opts = sample_options(&cx);
        let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
        let at = Point::new(360.0, 310.0);
        let evaluated = || EXPANSIONS.with(std::cell::Cell::get);
        let before = evaluated();
        let mut s = Sampler {
            doc: &d,
            placed: &|_, pd| placed::read_cached(pd),
            opts,
            raster_sample: cx.raster_sample,
            symbol_nodes: 0,
            work: 900,
            initial_hit: true,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        assert_eq!(color_under(&mut s, &d, &mut levels, at, opts).map(|(c, _)| c.to_hex()), None);
        assert!(s.exhausted, "less work left than the blend's 1,000 steps");
        assert_eq!(evaluated(), before, "the blend is not evaluated");
        let mut s = Sampler {
            doc: &d,
            placed: &|_, pd| placed::read_cached(pd),
            opts,
            raster_sample: cx.raster_sample,
            symbol_nodes: 0,
            work: MAX_WORK,
            initial_hit: true,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        assert!(color_under(&mut s, &d, &mut levels, at, opts).is_some(), "a step is drawn at the point");
        assert!(evaluated() > before, "with enough work the blend is evaluated");
    }

    /// Each step of a blend whose keys are blends is a copy of one of them, so the steps it makes
    /// in all count before it is evaluated: an outer blend of 20 steps between two blends of 100
    /// steps makes more than 2,000, though its blends have 220 steps between their own keys.
    #[test]
    fn steps_that_copy_a_nested_blend_count_before_it_is_evaluated() {
        use craft_geom::Rect;
        use vectorcraft_doc::Document;
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        let blend = |d: &mut Document, keys: Vec<Node>, steps: u32| {
            let spec = BlendSpec { spacing: BlendSpacing::Steps(steps), ..Default::default() };
            Node::new(d.alloc_id(), NodeKind::Blend { children: keys.into_iter().map(std::sync::Arc::new).collect(), spec: Box::new(spec) })
        };
        let inner = |d: &mut Document, y: f64| {
            let red = solid_rect(d, Rect::new(300.0, y, 320.0, y + 10.0), Color::rgb(1.0, 0.0, 0.0));
            let blue = solid_rect(d, Rect::new(400.0, y, 420.0, y + 10.0), Color::rgb(0.0, 0.0, 1.0));
            blend(d, vec![red, blue], 100)
        };
        let d = doc_with_live_over_green(|d| {
            let (a, b) = (inner(d, 300.0), inner(d, 330.0));
            blend(d, vec![a, b], 20)
        });
        let outer = d.layers[0].children().unwrap().last().unwrap();
        assert!(vectorcraft_doc::blend::blend_steps_made(outer) > 2_000, "the copies' steps count");
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let opts = sample_options(&cx);
        let mut levels: Vec<Option<Document>> = (0..MAX_NESTING).map(|_| None).collect();
        let at = Point::new(310.0, 305.0);
        let evaluated = || EXPANSIONS.with(std::cell::Cell::get);
        let before = evaluated();
        let mut s = Sampler {
            doc: &d,
            placed: &|_, pd| placed::read_cached(pd),
            opts,
            raster_sample: cx.raster_sample,
            symbol_nodes: 0,
            work: 1_000,
            initial_hit: true,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        assert_eq!(color_under(&mut s, &d, &mut levels, at, opts).map(|(c, _)| c.to_hex()), None);
        assert!(s.exhausted, "less work left than the steps the outer blend makes");
        assert_eq!(evaluated(), before, "the outer blend is not evaluated");
        let mut s = Sampler {
            doc: &d,
            placed: &|_, pd| placed::read_cached(pd),
            opts,
            raster_sample: cx.raster_sample,
            symbol_nodes: 0,
            work: MAX_WORK,
            initial_hit: true,
            exhausted: false,
            no_memory: None,
            coverage_unknown: false,
            alpha: 1.0,
            patterns: 0,
        };
        assert!(color_under(&mut s, &d, &mut levels, at, opts).is_some(), "a key is drawn at the point");
        assert!(evaluated() > before, "with enough work the outer blend is evaluated");
    }

    /// For a Shift-click on an envelope, the hover names the envelope where its distorted contents
    /// are drawn, and the rectangle below where they leave the point empty.
    #[test]
    fn shift_hover_names_the_envelope_where_its_art_is_drawn() {
        use craft_geom::{Affine, Rect};
        let d = doc_with_live_over_green(|d| {
            let red = solid_rect(d, Rect::new(300.0, 300.0, 420.0, 320.0), Color::rgb(1.0, 0.0, 0.0));
            let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let content = vec![std::sync::Arc::new(red)];
            let options = Default::default();
            Node::new(
                d.alloc_id(),
                NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame: Box::new(Affine::IDENTITY) },
            )
        });
        let ids: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let [.., green, envelope] = ids[..] else { panic!("two objects over the rectangle expected") };
        let (s, p) = (Selection::default(), paint());
        let shift = Mods { shift: true, ..Default::default() };
        let t = EyedropperTool::default();
        let names = |x: f64, y: f64| t.hover_object(&cx(&d, &s, &p), Point::new(x, y), shift).map(|t| t.id);
        assert_eq!(names(360.0, 310.0), Some(envelope), "the distorted contents");
        assert_eq!(names(360.0, 332.0), Some(green), "a point the contents leave empty");
    }

    /// A plain click on a selected gradient mesh recolors its points, and the hover names that
    /// mesh; Image Trace's Ignore Color pick, which the panel samples, names nothing.
    #[test]
    fn hover_names_the_selected_mesh_a_click_recolors() {
        use vectorcraft_doc::{Document, GradientMesh};
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let mesh = d.alloc_id();
        let grid = GradientMesh::from_surface(1, 1, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| Color::WHITE);
        d.insert(Some(l), 0, Node::new(mesh, NodeKind::Mesh(grid))).unwrap();
        let p = paint();
        let mut s = Selection::default();
        s.set([mesh]);
        let mut t = EyedropperTool::default();
        let at = Point::new(150.0, 150.0);
        let a = t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(matches!(a.first(), Some(Action::Exec(id, _)) if id == "object.mesh.setPointColor"), "{a:?}");
        assert_eq!(t.hover_object(&cx(&d, &s, &p), at, Mods::default()).map(|t| t.id), Some(mesh));
        t.set_option("imageTraceIgnoreColor", &json!({"binding": 1}));
        assert_eq!(t.hover_object(&cx(&d, &s, &p), at, Mods::default()), None);
    }

    /// A blend of two instances of one symbol draws its steps as instances too: Shift-click on a
    /// step samples the symbol's art there, and where that art leaves the point empty, what lies
    /// below.
    #[test]
    fn shift_click_samples_symbol_art_in_a_blends_steps() {
        use craft_geom::{Affine, Rect};
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        // A red 20 pt square at the symbol's origin, placed at x 300 and 400, with 1 step at x 350.
        let d = doc_with_live_over_green(|d| {
            let art = solid_rect(d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::rgb(1.0, 0.0, 0.0));
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: std::sync::Arc::new(art) });
            let mut instance = |x: f64| {
                let kind = NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((x, 300.0)) };
                std::sync::Arc::new(Node::new(d.alloc_id(), kind))
            };
            let children = vec![instance(300.0), instance(400.0)];
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) })
        });
        let (s, p) = (Selection::default(), paint());
        let sample = |x: f64, y: f64| crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), Point::new(x, y)).map(|c| c.to_hex());
        assert_eq!(sample(360.0, 310.0), Some("#ff0000".into()));
        assert_eq!(sample(335.0, 310.0), Some("#00ff00".into()));
        assert_eq!(sample(360.0, 325.0), Some("#00ff00".into()));
    }

    /// Align to Path turns a blend's keys and steps with its spine, past the keys' bounds: a click
    /// there hits the turned key inside the blend and samples what the blend draws.
    #[test]
    fn shift_click_samples_blend_art_turned_past_its_bounds() {
        use craft_geom::{PathData, Rect, SubPath};
        use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec};
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let green = solid_rect(&mut d, Rect::new(20.0, 20.0, 280.0, 280.0), Color::rgb(0.0, 1.0, 0.0));
        d.insert(Some(l), usize::MAX, green).unwrap();
        // 100 × 10 keys centered on (100, 100) and (200, 200), on a spine that runs right and then
        // down to the blue key: Align to Path turns the blue key a quarter turn, upright, and it
        // reaches (200, 240), below the keys' and the spine's bounds (y 95 to 205).
        let red = solid_rect(&mut d, Rect::new(50.0, 95.0, 150.0, 105.0), Color::rgb(1.0, 0.0, 0.0));
        let blue = solid_rect(&mut d, Rect::new(150.0, 195.0, 250.0, 205.0), Color::rgb(0.0, 0.0, 1.0));
        let bent = |points: &[Point]| Some(PathData::single(SubPath::polyline(points, false)));
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(1),
            orientation: BlendOrientation::AlignToPath,
            spine: bent(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0)]),
            key_anchors: vec![0, 2],
            ..Default::default()
        };
        let (id, blue_id) = (d.alloc_id(), blue.id);
        let blend = Node::new(id, NodeKind::Blend { children: vec![std::sync::Arc::new(red), std::sync::Arc::new(blue)], spec: Box::new(spec) });
        d.insert(Some(l), usize::MAX, blend).unwrap();
        let (s, p) = (Selection::default(), paint());
        let at = Point::new(200.0, 240.0);
        assert!(d.node(id).unwrap().geometric_bounds().is_some_and(|b| !b.contains(at)));
        // The turned key is hit where it is drawn, inside the blend.
        assert_eq!(hit_test(&d, at, cx(&d, &s, &p).hit_options()).map(|h| (h.leaf, h.top_object(None))), Some((blue_id, id)));
        assert_eq!(crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), at).map(|c| c.to_hex()), Some("#0000ff".into()));
        // Where the turned key leaves the point empty, the click passes the blend by.
        assert_eq!(crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), Point::new(240.0, 200.0)).map(|c| c.to_hex()), Some("#00ff00".into()));
        // A hidden blue key does not hit there.
        if let Some(NodeKind::Blend { children, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
            std::sync::Arc::make_mut(&mut children[1]).visible = false;
        }
        assert_eq!(hit_test(&d, at, cx(&d, &s, &p).hit_options()).map(|h| h.leaf), Some(d.layers[0].children().unwrap()[1].id));
        // A blue key clipped to its right half, centered on (225, 200), which a spine arriving from
        // the right turns a half turn: its hidden left half reaches (270, 200), right of the keys'
        // and the spine's bounds (x 50 to 250).
        let mut clip = solid_rect(&mut d, Rect::new(200.0, 195.0, 250.0, 205.0), Color::BLACK);
        clip.appearance = Default::default();
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let blue = solid_rect(&mut d, Rect::new(150.0, 195.0, 250.0, 205.0), Color::rgb(0.0, 0.0, 1.0));
        let key = Node::new(d.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(clip), std::sync::Arc::new(blue)], clip: true });
        if let Some(NodeKind::Blend { children, spec }) = d.node_mut(id).map(|n| &mut n.kind) {
            children[1] = std::sync::Arc::new(key);
            spec.spine = bent(&[Point::new(100.0, 100.0), Point::new(250.0, 100.0), Point::new(250.0, 200.0), Point::new(225.0, 200.0)]);
            spec.key_anchors = vec![0, 3];
        }
        let hidden = Point::new(270.0, 200.0);
        assert!(d.node(id).unwrap().geometric_bounds().is_some_and(|b| !b.contains(hidden)));
        assert_eq!(hit_test(&d, hidden, cx(&d, &s, &p).hit_options()).map(|h| h.leaf), Some(d.layers[0].children().unwrap()[1].id));
        assert_eq!(crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), hidden).map(|c| c.to_hex()), Some("#00ff00".into()));
    }

    /// The stroke of an envelope's distorted contents paints past the envelope's bounds: a click
    /// there hits the envelope and samples the stroke.
    #[test]
    fn shift_click_samples_an_envelopes_stroke_past_its_bounds() {
        use craft_geom::{Affine, Rect};
        let mut id = None;
        let d = doc_with_live_over_green(|d| {
            let a = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 10.0);
            let red = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 420.0, 320.0)), a);
            let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let content = vec![std::sync::Arc::new(red)];
            let n = Node::new(
                d.alloc_id(),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(kind),
                    fidelity: 50.0,
                    editing: false,
                    options: Default::default(),
                    frame: Box::new(Affine::IDENTITY),
                },
            );
            id = Some(n.id);
            n
        });
        let (s, p) = (Selection::default(), paint());
        // The middle of the band's top edge stays at y 300, and its 10 pt stroke reaches y 295.
        let at = Point::new(360.0, 296.0);
        assert!(d.node(id.unwrap()).unwrap().geometric_bounds().is_some_and(|b| !b.inflate(3.0, 3.0).contains(at)));
        assert_eq!(hit_test(&d, at, cx(&d, &s, &p).hit_options()).map(|h| h.leaf), id);
        assert_eq!(crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), at).map(|c| c.to_hex()), Some("#0000ff".into()));
    }

    /// An object's Transform effect left out past the effects budget does not move the reference
    /// point of its fill's Transform effect: the fill is sampled where it is drawn, as without it.
    #[test]
    fn a_skipped_transform_leaves_the_sampled_fill_in_place() {
        use craft_geom::{Anchor, PathData, SubPath};
        let anchors = (0..=30_000).map(|i| {
            let x = 2.0 * f64::from(i);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        });
        let wavy = PathData::single(SubPath::new(anchors.collect(), true));
        let fx = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let mut n = Node::path(NodeId(1), wavy, vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
        *n.appearance.items[0].effects_mut() =
            vec![fx("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0})), fx("distort.transform", json!({"reflectX": true}))];
        let drawn = path_paint_art(&Document::new(100.0, 100.0), &n).unwrap().geometric_bounds().unwrap();
        n.appearance.effects = vec![fx("distort.transform", json!({"scaleH": 100_000, "scaleV": 100_000}))];
        let sampled = path_paint_art(&Document::new(100.0, 100.0), &n).unwrap().geometric_bounds().unwrap();
        assert!((sampled.x0 - drawn.x0).abs() < 1e-6 && (sampled.x1 - drawn.x1).abs() < 1e-6, "{sampled:?}, not {drawn:?}");
    }

    /// Shift-click on an envelope samples its distorted contents where they are drawn, and a point
    /// in its bounds that they leave empty samples what lies below.
    #[test]
    fn shift_click_samples_the_envelopes_distorted_contents() {
        use craft_geom::{Affine, Rect};
        let d = doc_with_live_over_green(|d| {
            let red = solid_rect(d, Rect::new(300.0, 300.0, 420.0, 320.0), Color::rgb(1.0, 0.0, 0.0));
            let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let content = vec![std::sync::Arc::new(red)];
            let options = Default::default();
            Node::new(
                d.alloc_id(),
                NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame: Box::new(Affine::IDENTITY) },
            )
        });
        let (s, p) = (Selection::default(), paint());
        let sample = |x: f64, y: f64| crate::xform::eyedropper::sample_color_at(&cx(&d, &s, &p), Point::new(x, y)).map(|c| c.to_hex());
        let art = vectorcraft_effects::expand_live_deep(Some(&d), d.layers[0].children().unwrap().last().unwrap());
        let b = art.geometric_bounds().unwrap();
        // The arc bends the ends of the band down, below the 20 pt it was, and keeps its middle.
        assert!(b.y1 > 330.0, "{b:?}");
        assert_eq!(sample(360.0, 310.0), Some("#ff0000".into()));
        assert_eq!(sample(310.0, 332.0), Some("#ff0000".into()));
        // Only what the art paints counts: just past the bent end's edge, within the click
        // tolerance of it, the green below shows.
        assert_eq!(sample(305.0, 332.0), Some("#00ff00".into()));
        assert_eq!(sample(360.0, 332.0), Some("#00ff00".into()));
        assert_eq!(sample(b.x0 + 0.5, b.y0 + 1.0), Some("#00ff00".into()));
    }
}
