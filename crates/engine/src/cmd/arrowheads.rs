//! Custom arrowheads (Stroke panel menu › Edit Arrowheads…). The arrowheads file is a native
//! document kept next to the preferences ([`Session::attach_arrowheads_file`]). Each of its symbols
//! is one arrowhead, listed by the symbol's name after the built-in heads in the Stroke panel's
//! arrowhead menus. A head points right (+x): the symbol's registration point is its tip, and the
//! art's height (its extent across the line) is drawn as wide as the built-in heads, four times
//! the head's weight. The head has the proportions of the art at the symbol's natural size
//! ([`Document::symbol_natural_xf`]). A head covers what its art paints: the visible fills, and the visible
//! strokes outlined, of the paths, compound paths and groups in it, and its gradient meshes, with
//! their geometry effects applied and clip groups clipped. A head is one solid shape in the stroke's paint: art at 0 %
//! opacity is left out, and other opacities, blend modes and opacity masks do not change the
//! shape. Saving the file reloads the heads, and the warnings of the save name the symbols that make no
//! head. A stroke that uses a custom head carries a copy of its art
//! ([`vectorcraft_doc::CustomArrowhead`]), so its document draws it anywhere.

use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, SubPath};
use craft_pathops::BoolOp;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{Appearance, AppearanceItem, CustomArrowhead, Document, Node, NodeId, NodeKind, Scaling, Symbol, SymbolRegistration};
use vectorcraft_flatten::gradient_inks::in_one_set;

use super::{CommandSpec, EngineError, Result, Session, always, bad, cmd};

/// The arrowheads file's name, in the folder of the preferences.
pub const FILE_NAME: &str = "Arrowheads.vectorcraft";
/// The largest arrowheads file read, and the most its document or its images may unpack to when
/// compressed.
pub const MAX_FILE_BYTES: u64 = 64 << 20;
/// The most heads read from the file; symbols past it are skipped.
pub const MAX_HEADS: usize = 256;
/// The most anchors a symbol's art, and the shapes it paints, may have; a symbol past it is skipped.
pub const MAX_ART_ANCHORS: usize = 16 * CustomArrowhead::MAX_ANCHORS;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "stroke.arrowheads.list",
            "Arrowheads",
            [],
            None,
            "{} → {arrowheads: [{name (stroke.set `startArrow`/`endArrow` as {custom: name}), reach, halfWidth (in head weights)}], file: the arrowheads file's path or null (no file here, as on the web, or the file is outside the automation read roots), skipped: [{name, reason}] symbols of the file that are not heads, error: why the file could not be read (naming the file by its file name outside the read roots), or null} the custom arrowheads, listed after the built-in ones in the Stroke panel's arrowhead menus",
            always,
            list
        ),
        cmd!(
            "stroke.arrowheads.edit",
            "Edit Arrowheads",
            [],
            None,
            "{} open the arrowheads file (a native document next to the preferences; created first with one example head when it is missing). Each symbol in it is one custom arrowhead named after the symbol: it points right, its registration point is the tip, and its height is drawn as wide as the built-in heads, with its length in proportion; its visible fills and outlined strokes make the head. Saving the file reloads the heads, and the `warnings` of a finished save name the symbols that make no head (a save that replies before the file is written does not list them). Under automation read roots, a file outside them is an error, and nothing is made or opened → {path, created: whether the file was made now}",
            has_file,
            edit
        ),
        cmd!(
            "stroke.arrowheads.reload",
            "Reload Arrowheads",
            [],
            None,
            "{} read the arrowheads file again (a save of it from VectorCraft does this already; under automation read roots, a file outside them is an error and is not read) → {count, skipped: [{name, reason}]}",
            has_file,
            reload
        ),
    ]
}

/// The custom arrowheads read from the arrowheads file.
#[derive(Default)]
pub struct Arrowheads {
    path: Option<String>,
    heads: Vec<Arc<CustomArrowhead>>,
    skipped: Vec<(String, String)>,
    error: Option<String>,
}

impl Arrowheads {
    /// The arrowheads file's path; `None` without one (the web, runs without preferences).
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }
    /// The heads, in the order of the file's symbols.
    pub fn heads(&self) -> &[Arc<CustomArrowhead>] {
        &self.heads
    }
    /// Head `name`.
    pub fn get(&self, name: &str) -> Option<Arc<CustomArrowhead>> {
        self.heads.iter().find(|h| h.name == name).cloned()
    }
    fn set(&mut self, read: Read) {
        (self.heads, self.skipped) = (read.heads.into_iter().map(Arc::new).collect(), read.skipped);
        self.error = None;
    }
}

/// The heads a document holds, and the symbols that are not heads with the reason.
#[derive(Debug, Default)]
pub struct Read {
    pub heads: Vec<CustomArrowhead>,
    pub skipped: Vec<(String, String)>,
}

/// The heads of document `doc`: one per symbol, up to [`MAX_HEADS`] (see the module docs).
pub fn heads_of(doc: &Document) -> Read {
    vectorcraft_render::effects::stroke::with_trim_inner_lobes(false, || heads_with_lobes(doc))
}

/// Convert the document's symbols while keeping the inner lobes of its strokes.
fn heads_with_lobes(doc: &Document) -> Read {
    let mut d = doc.clone();
    let brushes = vectorcraft_brush::library(&d);
    let mut out = Read::default();
    for (i, sym) in doc.listed_symbols().enumerate() {
        if i >= MAX_HEADS {
            out.skipped.push((sym.name.clone(), format!("only the first {MAX_HEADS} symbols are read")));
            continue;
        }
        if out.heads.iter().any(|h| h.name == sym.name) {
            out.skipped.push((sym.name.clone(), "another symbol has this name".into()));
            continue;
        }
        match head(&mut d, &brushes, sym) {
            Ok(h) => out.heads.push(h),
            Err(why) => out.skipped.push((sym.name.clone(), why.into())),
        }
    }
    out
}

/// Symbol `sym` of `d` as a head.
fn head(d: &mut Document, brushes: &[vectorcraft_brush::Brush], sym: &Symbol) -> std::result::Result<CustomArrowhead, &'static str> {
    const TOO_DETAILED: &str = "its art is too long or too detailed for a head";
    const UNITED: &str = "its shapes could not be combined into one";
    if art_anchors(&sym.art) > MAX_ART_ANCHORS {
        return Err(TOO_DETAILED);
    }
    let scale = shape_scale(d, sym);
    // Baking the art outlines strokes too, for its Outline Stroke effects.
    let shapes = vectorcraft_render::effects::with_outlines_placed(Affine::scale(scale), || {
        vectorcraft_brush::with_placement_scale(scale, || {
            let art = baked_art(d, sym)?;
            let mut shapes = Shapes::new(scale);
            painted(d, brushes, &art, &mut shapes);
            Some(shapes)
        })
    });
    let shapes = shapes.ok_or(TOO_DETAILED)?;
    if shapes.too_detailed {
        return Err(TOO_DETAILED);
    }
    if shapes.failed {
        return Err(UNITED);
    }
    let area = shapes.united().ok_or(UNITED)?;
    let b = area.bounds().filter(|b| b.height() > 1e-9 && b.is_finite()).ok_or("its art paints nothing")?;
    let tip = b.center() + d.symbol_registration(&sym.name).offset_from_center(b.width(), b.height());
    // Head units: x back from the tip, y across to the right of +x, 4 units to the art's height.
    let k = 4.0 / b.height();
    let local = Affine::new([-k, 0.0, 0.0, k, k * tip.x, -k * tip.y]);
    let h = CustomArrowhead::new(sym.name.clone(), area.transformed(local));
    if h.path.subpaths.is_empty() {
        return Err(TOO_DETAILED);
    }
    Ok(h)
}

/// How much larger the shapes of `sym` are when strokes are outlined and shapes clipped and united than
/// in the art at its natural size. These steps drop what is thinner than 0.01 pt, so the shapes of art
/// with a side shorter than that of the 20 × 20 square that New Symbol stores it in are at least as
/// large as in that square. The art keeps its natural size because effects, the least weight of a
/// stroke's arrowhead and the random variation of a brush depend on it.
fn shape_scale(d: &Document, sym: &Symbol) -> f64 {
    let [x, _, _, y, ..] = d.symbol_natural_xf(&sym.name).as_coeffs();
    (1.0 / x.min(y)).clamp(1.0, 20.0)
}

/// The anchors of the paths in `n` and of the pieces of its gradient meshes ([`mesh_anchors`]), its
/// members' included.
fn art_anchors(n: &Node) -> usize {
    let own = match &n.kind {
        NodeKind::Mesh(m) => mesh_anchors(m),
        _ => n.path_data().map_or(0, PathData::anchor_count),
    };
    n.children().map_or(own, |c| c.iter().fold(own, |sum, c| sum.saturating_add(art_anchors(c))))
}

/// The art of symbol `sym` of `d` with every geometry effect in it applied (its objects', fills',
/// strokes' and groups'), as an instance at the symbol's natural size draws it on the canvas: the
/// art with a visible root ([`root_shown`]), placed at that size with its strokes and effects at
/// their own ([`Document::place_symbol_art`]), then baked as for export on a copy of `d`. `None`
/// when the art cannot be placed.
fn baked_art(d: &Document, sym: &Symbol) -> Option<Node> {
    let art = Arc::new(d.place_symbol_art(&sym.name, &root_shown(&sym.art), d.symbol_natural_xf(&sym.name))?);
    // A plain new layer, so the file's own layers' effects stay out of the art.
    let mut tmp = d.clone();
    tmp.layers = Document::new(1.0, 1.0).layers;
    if let Some(children) = tmp.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
        *children = vec![art.clone()];
    }
    let baked = vectorcraft_render::effects::bake_document(&tmp);
    let baked = baked.as_ref().and_then(|b| b.layers.first()?.children()?.first().map(|c| (**c).clone()));
    Some(baked.unwrap_or_else(|| Arc::unwrap_or_clone(art)))
}

/// The shapes a symbol's art paints, up to [`MAX_ART_ANCHORS`] anchors in all.
struct Shapes {
    list: Vec<(PathData, FillRule)>,
    anchors: usize,
    /// How much larger than in the art the shapes are ([`shape_scale`]).
    scale: f64,
    /// More anchors were asked for than fit; the shapes past the limit were not made.
    too_detailed: bool,
    /// A stroke outline or clip group operation failed, leaving a painted shape missing.
    failed: bool,
}

impl Shapes {
    /// An empty set, for shapes `scale` times as large as in the art.
    fn new(scale: f64) -> Self {
        Self { list: Vec::new(), anchors: 0, scale, too_detailed: false, failed: false }
    }
    /// An empty set for the art of a clip group, which is clipped before it joins these shapes. It
    /// counts against the same anchor limit.
    fn for_clipped_art(&self) -> Self {
        Self { anchors: self.anchors, ..Self::new(self.scale) }
    }
    /// Whether `anchors` more fit; when they do not, the shapes are too detailed.
    fn room(&mut self, anchors: usize) -> bool {
        self.too_detailed |= self.anchors.saturating_add(anchors) > MAX_ART_ANCHORS;
        !self.too_detailed
    }
    /// Enlarge a shape of the art by `scale` and add it.
    fn push(&mut self, (path, rule): (PathData, FillRule)) {
        let path = if self.scale > 1.0 { path.transformed(Affine::scale(self.scale)) } else { path };
        self.push_scaled((path, rule));
    }
    /// Add `shape`, which already is `scale` times as large as in the art.
    fn push_scaled(&mut self, shape: (PathData, FillRule)) {
        if self.room(shape.0.anchor_count()) {
            self.anchors += shape.0.anchor_count();
            self.list.push(shape);
        }
    }
    /// The shapes united, or `None` when one of them could not be (the union would miss it).
    fn united(&self) -> Option<PathData> {
        let refs: Vec<(&PathData, FillRule)> = self.list.iter().map(|(p, r)| (p, *r)).collect();
        craft_pathops::try_unite_all(&refs).ok()
    }
    /// The shapes of `inside` clipped to `outline` (filled under `rule`), added as one.
    fn push_clipped(&mut self, inside: Shapes, outline: &PathData, rule: FillRule) {
        if inside.too_detailed || !self.room(inside.anchors) {
            self.too_detailed = true;
            return;
        }
        self.failed |= inside.failed;
        let clip = |art: PathData| {
            craft_pathops::try_boolean(&art, FillRule::NonZero, outline, rule, BoolOp::Intersect, craft_pathops::DEFAULT_PRECISION).ok()
        };
        let Some(clipped) = inside.united().and_then(clip) else {
            self.failed = true;
            return;
        };
        if !clipped.subpaths.is_empty() {
            self.push_scaled((clipped, FillRule::NonZero));
        }
    }
}

/// The shapes the shown paths and compound paths in `n` (baked art) paint: their filled areas and
/// their strokes' outlines, its groups' members included (baking has already made a group's own
/// fills and strokes art among its members), and the areas its gradient meshes cover. A clip
/// group's clipped art is clipped to
/// its clipping path, whose own fill and stroke paint unclipped, as on the canvas; a group used as
/// the clipping path paints nothing ([`clip_paint`]). Hidden or fully
/// transparent art is left out.
fn painted(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &Node, out: &mut Shapes) {
    if !n.visible || n.opacity <= 0.0 || out.too_detailed {
        return;
    }
    match &n.kind {
        NodeKind::Path { guide: true, .. } => {}
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            fills(n, out);
            // The outline holds a copy of the path for each fill too, which adds nothing new.
            match in_one_set(|| super::pathops::try_outline_strokes_with_retry(d, brushes, n)) {
                Ok((Some(o), _)) => fills_in(&o, out),
                Ok((None, _)) => {}
                Err(_) => out.failed = true,
            }
        }
        NodeKind::Group { children, clip: true } => {
            let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
            clip_paint(clip).iter().for_each(|part| painted(d, brushes, part, out));
            // Nothing to clip by hides the clipped art, as on the canvas.
            let Some((outline, rule)) = clip_outline(clip, out.scale) else { return };
            let mut inside = out.for_clipped_art();
            rest.for_each(|c| painted(d, brushes, c, &mut inside));
            inside.anchors -= out.anchors;
            out.push_clipped(inside, &outline, rule);
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().for_each(|c| painted(d, brushes, c, out)),
        NodeKind::Mesh(_) => mesh_area(n, out),
        _ => {}
    }
}

/// The area that clipping path `clip` clips to, with its fill rule, `scale` times as large as in the
/// art. The clipping path itself is enlarged, so a narrow overlap of its members stays.
fn clip_outline(clip: &Node, scale: f64) -> Option<(PathData, FillRule)> {
    let mut scaled;
    let clip = if scale > 1.0 {
        scaled = clip.clone();
        scaled.transform(Affine::scale(scale), Scaling { effects: Some(vectorcraft_render::effects::scale_effect), ..true.into() });
        &scaled
    } else {
        clip
    };
    let (outline, rule) = vectorcraft_render::effects::clip_outline(clip)?;
    Some((PathData::from_bezpath(&outline), rule))
}

/// What clipping path `clip` paints ([`Node::clip_paint`]): its fills and its strokes, each as a
/// copy of it keeping only those. A group or another object that does not paint as a clipping
/// path gives neither.
fn clip_paint(clip: &Node) -> Vec<Node> {
    let paint = clip.clip_paint();
    [paint.background, paint.fill, paint.stroke].into_iter().flatten().collect()
}

/// The areas the shown paths, compound paths and gradient meshes in `n` (an outlined stroke) fill, clipped by its
/// clip groups, whose clipping paths' own fills paint unclipped. A stroke with a gradient along or
/// across it is outlined as gradient meshes clipped to the stroke's outline.
fn fills_in(n: &Node, out: &mut Shapes) {
    if !n.visible || n.opacity <= 0.0 || out.too_detailed {
        return;
    }
    match &n.kind {
        NodeKind::Mesh(_) => mesh_area(n, out),
        NodeKind::Group { children, clip: true } => {
            let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
            clip_paint(clip).iter().for_each(|part| fills_in(part, out));
            let Some((outline, rule)) = clip_outline(clip, out.scale) else { return };
            let mut inside = out.for_clipped_art();
            rest.for_each(|c| fills_in(c, &mut inside));
            inside.anchors -= out.anchors;
            out.push_clipped(inside, &outline, rule);
        }
        // An outline with a hole is a compound path, which has the fill that its contours lack.
        NodeKind::Path { .. } | NodeKind::Compound { .. } => fills(n, out),
        _ => n.children().into_iter().flatten().for_each(|c| fills_in(c, out)),
    }
}

/// The anchors [`mesh_area`] makes at most of mesh `m`: its outline's, one a patch along each side,
/// when no point of it is fully transparent, else four by four quads of four anchors a patch.
fn mesh_anchors(m: &vectorcraft_doc::GradientMesh) -> usize {
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    if opaque(m) { rows.saturating_add(cols).saturating_mul(2) } else { rows.saturating_mul(cols).saturating_mul(64) }
}

fn opaque(m: &vectorcraft_doc::GradientMesh) -> bool {
    m.points.iter().all(|p| p.opacity > 0.0)
}

/// The area gradient mesh `n` paints: its outline when no point of it is fully transparent, else
/// the pieces of it that are not fully transparent (four by four quads a patch). A mesh whose
/// pieces do not fit in `out` makes the shapes too detailed.
fn mesh_area(n: &Node, out: &mut Shapes) {
    let NodeKind::Mesh(m) = &n.kind else { return };
    if !out.room(mesh_anchors(m)) {
        return;
    }
    if opaque(m) {
        let outline = m.outline();
        if !outline.subpaths.is_empty() {
            out.push((outline, FillRule::NonZero));
        }
        return;
    }
    for q in m.quads(4) {
        if q.opacity > 0.0 || q.corners.iter().any(|(_, o)| *o > 0.0) {
            out.push((PathData::single(SubPath::polyline(&q.pts, true)), FillRule::NonZero));
        }
    }
}

/// The area path `n` fills, when a shown fill paints it.
fn fills(n: &Node, out: &mut Shapes) {
    let paints = |i: &AppearanceItem| matches!(i, AppearanceItem::Fill(f) if f.visible && f.opacity > 0.0 && !f.paint.is_none());
    if n.appearance.items.iter().any(paints)
        && let Some(shape) = super::pathops::node_path(n)
    {
        out.push(shape);
    }
}

/// The document a missing arrowheads file starts as: one example head, a solid triangle.
pub fn starter() -> Document {
    let mut doc = Document::new(612.0, 792.0);
    doc.title = "Arrowheads".into();
    let name = "Example Arrowhead";
    let tri = SubPath::polyline(&[Point::new(-10.0, -8.0), Point::new(10.0, 0.0), Point::new(-10.0, 8.0)], true);
    let art = Node::path(NodeId(0), PathData::single(tri), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0));
    let art = doc.reid(&art);
    doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    // The tip is the right edge's middle.
    doc.set_symbol_registration(name, SymbolRegistration(5));
    let id = doc.alloc_id();
    let instance = Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((306.0, 396.0)) });
    let layer = doc.layers.first().map(|l| l.id);
    let _ = doc.insert(layer, 0, instance);
    doc
}

impl Session {
    /// Keep the custom arrowheads in the file at `path` and read the heads it holds (none while it
    /// is missing; an unreadable file is reported by `stroke.arrowheads.list`).
    pub fn attach_arrowheads_file(&mut self, path: String) {
        self.arrowheads.path = Some(path);
        self.reload_arrowheads();
    }

    /// Read the arrowheads file again.
    fn reload_arrowheads(&mut self) {
        let Some(path) = self.arrowheads.path.clone() else { return };
        match read(&path) {
            Ok(Some(doc)) => self.arrowheads.set(heads_of(&doc)),
            Ok(None) => self.arrowheads.set(Read::default()),
            Err(e) => {
                self.arrowheads.set(Read::default());
                self.arrowheads.error = Some(e);
            }
        }
    }

    /// A document was saved to `path`: when that is the arrowheads file, its heads are read back
    /// from what was written. Returns the warnings about the symbols that the arrowhead menus do not
    /// list ([`left_out`]).
    pub(crate) fn arrowheads_saved(&mut self, path: &str) -> Vec<String> {
        if !self.arrowheads.path.as_deref().is_some_and(|a| same_file(a, path)) {
            return vec![];
        }
        self.reload_arrowheads();
        let Arrowheads { path, error, skipped, .. } = &self.arrowheads;
        if let Some(error) = error {
            return vec![format!("the arrowhead menus leave out every symbol of this file: {}", shown_error(error, path.as_deref()))];
        }
        left_out(
            skipped,
            |name, reason| format!("the arrowhead menus leave out the symbol “{name}”: {reason}"),
            |more| format!("the arrowhead menus leave out {more} more of this file's symbols"),
        )
    }
}

/// The most symbols that the warnings of a save name.
const MAX_NAMED: usize = 20;

/// The warnings of a save about the symbols `skipped` when its file was read back: `symbol` of the name
/// and the reason of each of the first [`MAX_NAMED`], then `more` of how many others there are.
pub(super) fn left_out(skipped: &[(String, String)], symbol: impl Fn(&str, &str) -> String, more: impl Fn(usize) -> String) -> Vec<String> {
    let (named, others) = skipped.split_at(skipped.len().min(MAX_NAMED));
    let mut warnings: Vec<String> = named.iter().map(|(name, reason)| symbol(name, reason)).collect();
    if !others.is_empty() {
        warnings.push(more(others.len()));
    }
    warnings
}

pub(super) fn same_file(a: &str, b: &str) -> bool {
    let canon = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| std::path::PathBuf::from(p));
    std::path::Path::new(a) == std::path::Path::new(b) || canon(a) == canon(b)
}

/// The document in the arrowheads file at `path` (or another such file of the user's, as the
/// bevels file); `None` when there is no file.
pub(super) fn read(path: &str) -> std::result::Result<Option<Document>, String> {
    let size = match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{path}: {e}")),
        Ok(m) if !m.is_file() => return Err(format!("{path}: not a file")),
        Ok(m) => m.len(),
    };
    if size > MAX_FILE_BYTES {
        return Err(format!("{path}: larger than {} MB", MAX_FILE_BYTES >> 20));
    }
    let bytes = crate::file_access::unconfined(|| super::fileio::read_file(path)).map_err(|e| e.to_string())?;
    // A compressed file's document, and its images, may unpack to no more than an uncompressed
    // file may hold.
    let parse = || vectorcraft_format::load_file_capped(&bytes, MAX_FILE_BYTES).map(|f| f.doc).map_err(|e| format!("{path}: {e}"));
    crate::guard::catch_panic(parse).map_err(|_| format!("{path}: could not be read"))?.map(Some)
}

fn has_file(s: &Session) -> std::result::Result<(), String> {
    if s.arrowheads.path.is_some() { Ok(()) } else { Err("no arrowheads file here".into()) }
}

fn skipped(s: &Session) -> Vec<Value> {
    s.arrowheads.skipped.iter().map(|(name, reason)| json!({"name": name, "reason": reason})).collect()
}

/// The arrowheads file at `path` checked for reading against the automation roots in force: an agent
/// confined to read roots reaches the file only inside them. The error names the file by its file
/// name outside them.
pub(super) fn may_reach(path: &str) -> Result<()> {
    crate::file_access::check_read(path).map_err(|e| super::fileio::naming_in_error(EngineError::Other(e), path))
}

/// `msg`, an error about the arrowheads file at `path`, as the request being served may see it: the
/// file named whole inside the read roots, else by its file name.
pub(super) fn shown_error(msg: &str, path: Option<&str>) -> String {
    let Some(path) = path else { return msg.to_string() };
    match super::fileio::naming_in_error(EngineError::Other(msg.to_string()), path) {
        EngineError::Other(m) => m,
        e => e.to_string(),
    }
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let heads: Vec<Value> = s.arrowheads.heads.iter().map(|h| json!({"name": h.name, "reach": h.reach(), "halfWidth": h.half_width()})).collect();
    let path = s.arrowheads.path.as_deref();
    let file = path.filter(|p| crate::file_access::check_read(p).is_ok());
    let error = s.arrowheads.error.as_deref().map(|e| shown_error(e, path));
    Ok(json!({"arrowheads": heads, "file": file, "skipped": skipped(s), "error": error}))
}

fn reload(s: &mut Session, _: &Value) -> Result<Value> {
    const C: &str = "stroke.arrowheads.reload";
    if let Some(path) = &s.arrowheads.path {
        may_reach(path)?;
    }
    s.reload_arrowheads();
    if let Some(e) = &s.arrowheads.error {
        return Err(bad(C, e.clone()));
    }
    Ok(json!({"count": s.arrowheads.heads.len(), "skipped": skipped(s)}))
}

fn edit(s: &mut Session, _: &Value) -> Result<Value> {
    const C: &str = "stroke.arrowheads.edit";
    let path = s.arrowheads.path.clone().ok_or_else(|| bad(C, "no arrowheads file here"))?;
    // Checked before anything is made, brought to the front or opened.
    may_reach(&path)?;
    if let Some(dir) = std::path::Path::new(&path).parent()
        && !dir.is_dir()
    {
        let dir = dir.to_string_lossy();
        crate::file_access::unconfined(|| super::fileio::create_dir(&dir))
            .map_err(|e| super::fileio::naming_in_error(bad(C, e.to_string()), &dir))?;
    }
    // Made only when no file is there, also when another run makes one at the same moment.
    let doc = starter();
    let bytes = vectorcraft_format::save_with(&doc, &vectorcraft_format::SaveOptions::for_doc(&doc)).map_err(|e| bad(C, e.to_string()))?;
    let created = match crate::file_access::unconfined(|| super::fileio::write_new_file(&path, &bytes)) {
        Ok(()) => true,
        Err(_) if std::path::Path::new(&path).exists() => false,
        Err(e) => return Err(bad(C, e.to_string())),
    };
    if created {
        s.reload_arrowheads();
    }
    // Already open: that document comes to the front.
    let open = s.documents().iter().position(|st| st.path.as_deref().is_some_and(|p| same_file(p, &path)));
    match open {
        Some(i) => {
            s.set_active(i);
        }
        None => {
            // Opened in the request's own scope, so the document keeps the roots it was opened under.
            s.execute("document.open", &json!({ "path": path }))?;
        }
    }
    Ok(json!({"path": path, "created": created}))
}
